import CoreImage
import CoreMedia
import Foundation
import Photos
import UIKit
import VideoToolbox

/// Captures a clean video-only frame directly from the latest decoded `CVPixelBuffer` (zero-copy fast path),
/// with an on-demand VideoToolbox GOP decode fallback when only compressed sample buffers were recorded.
public final class FrameSnapshotter: @unchecked Sendable {
    private let lock = NSLock()
    private var latestPixelBuffer: CVPixelBuffer?
    private var formatDescription: CMVideoFormatDescription?
    private var gopSamples: [CMSampleBuffer] = []
    private static let maxGopSamples = 60
    private static let ciContext = CIContext(options: [.useSoftwareRenderer: false])

    public init() {}

    public func reset() {
        lock.lock()
        latestPixelBuffer = nil
        formatDescription = nil
        gopSamples.removeAll()
        lock.unlock()
    }

    /// O(1) fast path called by `SampleBufferEngine` when a hardware-decoded `CVPixelBuffer` arrives.
    public func recordPixelBuffer(_ pixelBuffer: CVPixelBuffer) {
        lock.lock()
        latestPixelBuffer = pixelBuffer
        lock.unlock()
    }

    public func record(sampleBuffer: CMSampleBuffer, format: CMVideoFormatDescription, isKeyframe: Bool) {
        lock.lock()
        if formatDescription == nil || isKeyframe {
            formatDescription = format
            if isKeyframe {
                gopSamples.removeAll(keepingCapacity: true)
            }
        }
        if gopSamples.count >= Self.maxGopSamples {
            if !isKeyframe {
                lock.unlock()
                return
            }
        }
        gopSamples.append(sampleBuffer)
        lock.unlock()
    }

    public func captureLatestImage() async -> UIImage? {
        enum CaptureSource: @unchecked Sendable {
            case pixelBuffer(CVPixelBuffer)
            case gop(CMVideoFormatDescription, [CMSampleBuffer])
        }
        let source: CaptureSource? = {
            lock.lock()
            defer { lock.unlock() }
            if let pixelBuffer = latestPixelBuffer {
                return .pixelBuffer(pixelBuffer)
            }
            guard let format = formatDescription, !gopSamples.isEmpty else { return nil }
            return .gop(format, gopSamples)
        }()
        guard let source else { return nil }

        return await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async {
                let image: UIImage?
                switch source {
                case .pixelBuffer(let pixelBuffer):
                    image = Self.renderImage(from: pixelBuffer)
                case .gop(let format, let samples):
                    image = Self.decodeLatest(format: format, samples: samples)
                }
                continuation.resume(returning: image)
            }
        }
    }

    private static func renderImage(from pixelBuffer: CVPixelBuffer) -> UIImage? {
        let ciImage = CIImage(cvPixelBuffer: pixelBuffer)
        let extent = ciImage.extent
        guard extent.width > 0, extent.height > 0,
              let cgImage = ciContext.createCGImage(ciImage, from: extent) else {
            return nil
        }
        return UIImage(cgImage: cgImage)
    }

    private static func decodeLatest(format: CMVideoFormatDescription, samples: [CMSampleBuffer]) -> UIImage? {
        final class Box {
            var lastPixelBuffer: CVPixelBuffer?
        }
        let box = Box()

        var session: VTDecompressionSession?
        let attrs: [String: Any] = [
            kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA,
        ]
        let callback: VTDecompressionOutputCallback = { refCon, _, status, _, imageBuffer, _, _ in
            guard status == noErr, let refCon, let pixelBuffer = imageBuffer else { return }
            let box = Unmanaged<Box>.fromOpaque(refCon).takeUnretainedValue()
            box.lastPixelBuffer = pixelBuffer
        }
        var record = VTDecompressionOutputCallbackRecord(
            decompressionOutputCallback: callback,
            decompressionOutputRefCon: Unmanaged.passUnretained(box).toOpaque()
        )
        let status = VTDecompressionSessionCreate(
            allocator: kCFAllocatorDefault,
            formatDescription: format,
            decoderSpecification: nil,
            imageBufferAttributes: attrs as CFDictionary,
            outputCallback: &record,
            decompressionSessionOut: &session
        )
        guard status == noErr, let session else { return nil }
        defer { VTDecompressionSessionInvalidate(session) }

        for sample in samples {
            var infoFlags: VTDecodeInfoFlags = []
            VTDecompressionSessionDecodeFrame(
                session,
                sampleBuffer: sample,
                flags: [],
                frameRefcon: nil,
                infoFlagsOut: &infoFlags
            )
        }
        VTDecompressionSessionWaitForAsynchronousFrames(session)

        guard let pixelBuffer = box.lastPixelBuffer else { return nil }
        let ciImage = CIImage(cvPixelBuffer: pixelBuffer)
        let extent = ciImage.extent
        guard extent.width > 0, extent.height > 0,
              let cgImage = ciContext.createCGImage(ciImage, from: extent) else {
            return nil
        }
        return UIImage(cgImage: cgImage)
    }

    public static func saveToPhotos(_ image: UIImage) async -> Bool {
        let status = await PHPhotoLibrary.requestAuthorization(for: .addOnly)
        guard status == .authorized || status == .limited else {
            return false
        }
        return await withCheckedContinuation { continuation in
            PHPhotoLibrary.shared().performChanges({
                PHAssetChangeRequest.creationRequestForAsset(from: image)
            }, completionHandler: { success, _ in
                continuation.resume(returning: success)
            })
        }
    }
}
