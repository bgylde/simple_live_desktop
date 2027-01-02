use crate::{
    Frame, MediaError, av, check,
    frame::{FrameInfo, HeaderPool, Lease, RawFrame, Timing},
    input::{Input, TrackInfo},
    live::Shared,
};
use serde::Serialize;
use std::{
    mem,
    path::Path,
    ptr,
    sync::atomic::{AtomicBool, Ordering},
};

#[derive(Debug, Default, Serialize)]
pub struct DecodeStats {
    pub frames: u64,
    /// 解封装到 EOF 且成功送入空包后收到的延迟帧数。
    pub drained: u64,
    pub first_pts_us: Option<i64>,
    pub last_pts_us: Option<i64>,
    pub non_monotonic: u64,
    pub missing_pts: u64,
    pub fps: [u32; 2],
    pub cancelled: bool,
    /// FLV 恰好在完整标签处结束，但缺少 AVC 序列结束标志，无法排除提前截断。
    pub partial: bool,
}

impl DecodeStats {
    fn record(&mut self, pts: Option<i64>, draining: bool) {
        if let Some(pts) = pts {
            self.first_pts_us.get_or_insert(pts);
            if self.last_pts_us.is_some_and(|last| last > pts) {
                self.non_monotonic += 1;
            }
            self.last_pts_us = Some(pts);
        } else {
            self.missing_pts += 1;
        }
        self.frames += 1;
        self.drained += u64::from(draining);
    }
}

pub(crate) struct Packet(pub *mut av::AVPacket);

// SAFETY: 只在 av_read_frame 返回后移动包，数据由 AVBufferRef 持有，包头无共享写入。
// 单一解码器接管所有权，FFmpeg 引用计数允许在接收线程释放。
unsafe impl Send for Packet {}

impl Packet {
    pub fn allocate() -> Result<Self, MediaError> {
        // SAFETY: FFmpeg 创建空包，唯一所有者在 Drop 时归还。
        let packet = Self(unsafe { av::av_packet_alloc() });
        if packet.0.is_null() {
            return Err(MediaError::new("read", "allocation", "分配输入包失败"));
        }
        Ok(packet)
    }

    pub fn data(&self) -> Result<&av::AVPacket, MediaError> {
        // SAFETY: 仅在读包成功后借用，直到下一次读包或释放。
        let data = unsafe { &*self.0 };
        if data.flags & av::AV_PKT_FLAG_CORRUPT != 0 {
            return Err(MediaError::new("read", "corrupt_packet", "输入包已损坏"));
        }
        Ok(data)
    }
}

pub(crate) enum Feed<'a> {
    Local(Input),
    Live(&'a Shared),
}

impl<'a> Feed<'a> {
    pub fn select(&self, audio: bool, stop: &AtomicBool) -> Result<TrackInfo, MediaError> {
        match self {
            Self::Local(input) => input.select(audio),
            Self::Live(shared) => shared.track(audio, stop),
        }
    }

    pub fn live(&self) -> Option<&'a Shared> {
        match self {
            Self::Local(_) => None,
            Self::Live(shared) => Some(shared),
        }
    }
}

impl Drop for Packet {
    fn drop(&mut self) {
        // SAFETY: Packet 独占包头，包括出错或提前返回时尚未 unref 的包数据。
        unsafe { av::av_packet_free(&mut self.0) }
    }
}

pub(crate) struct Codec(pub *mut av::AVCodecContext);

impl Drop for Codec {
    fn drop(&mut self) {
        // SAFETY: Codec 只存在于工作线程，此时没有并发的 send 或 receive 调用。
        unsafe { av::avcodec_free_context(&mut self.0) }
    }
}

fn ratio(value: av::AVRational) -> Option<[u32; 2]> {
    (value.num > 0 && value.den > 0).then_some([value.num as u32, value.den as u32])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VideoCodec {
    H264,
    Hevc,
}

impl VideoCodec {
    // 在选择软件或硬件后端前执行，避免对 Main10 反复尝试不支持的 NV12 / YUV420P 路径。
    fn select(id: av::AVCodecID, profile: i32, format: i32, bits: i32) -> Result<Self, MediaError> {
        use av::{AVCodecID::*, AVPixelFormat::*};
        match id {
            AV_CODEC_ID_H264 => Ok(Self::H264),
            AV_CODEC_ID_HEVC
                if profile == av::AV_PROFILE_HEVC_MAIN
                    && matches!(bits, 0 | 8)
                    && (format == AV_PIX_FMT_YUV420P as i32
                        || format == AV_PIX_FMT_YUVJ420P as i32) =>
            {
                Ok(Self::Hevc)
            }
            AV_CODEC_ID_HEVC => Err(MediaError::new(
                "decode",
                "unsupported_codec",
                "HEVC 仅支持 Main 8 位 4:2:0，不支持 Main10 或未确认的格式",
            )),
            _ => Err(MediaError::new(
                "decode",
                "unsupported_codec",
                "仅支持 H.264 或 HEVC Main 视频",
            )),
        }
    }

    fn decoder_name(self) -> &'static std::ffi::CStr {
        match self {
            Self::H264 => c"h264",
            Self::Hevc => c"hevc",
        }
    }

    pub(crate) fn name(self) -> &'static str {
        self.decoder_name().to_str().expect("内置解码器名为 ASCII")
    }
}

/// 直播短探测时，毫秒整帧时长会扭曲 avg_frame_rate。优先使用帧间距推算的候选，
/// 排除以时间基频率代替帧率的情况。轨道展示和解码器的缺失时长回退共用选取规则。
pub(crate) fn live_rate(nominal: av::AVRational, average: av::AVRational) -> Option<[u32; 2]> {
    ratio(nominal)
        .filter(|[n, d]| n <= &d.saturating_mul(240))
        .or_else(|| ratio(average))
}

/// 共享解封装、收发、取消和 EOF 排空。后端决定格式协商、错误分类和可交付的帧类型。
pub(crate) trait Backend {
    type Output;

    fn configure(
        &self,
        _ctx: &mut av::AVCodecContext,
        _codec: &av::AVCodec,
        _par: &av::AVCodecParameters,
    ) -> Result<(), MediaError> {
        Ok(())
    }

    fn check_result(&self, code: i32) -> Result<(), MediaError> {
        check("decode", code)
    }

    fn wrap(&mut self, lease: Lease, info: FrameInfo) -> Result<Self::Output, MediaError>;
}

pub(crate) struct Software;

impl Backend for Software {
    type Output = Frame;

    fn wrap(&mut self, lease: Lease, info: FrameInfo) -> Result<Frame, MediaError> {
        Frame::new(lease, info)
    }
}

/// 视频移交整帧的引用，音频只在回调中借用帧。false 表示消费者主动取消。
pub(crate) trait Consumer {
    const STAGE: &'static str;

    fn check_result(&self, code: i32) -> Result<(), MediaError> {
        check(Self::STAGE, code)
    }
    fn frame(&mut self, scratch: &mut RawFrame, draining: bool) -> Result<bool, MediaError>;
}

pub(crate) struct Decoder<C> {
    // codec 先销毁，保证后端的格式协商回调状态在 avcodec_free_context 期间仍存活。
    pub codec: Codec,
    pub consumer: C,
    pub scratch: RawFrame,
    pub index: i32,
}

struct Video<B, F> {
    backend: B,
    output: F,
    pool: HeaderPool,
    timing: Timing,
    stats: DecodeStats,
}

impl<B: Backend, F: FnMut(B::Output) -> bool> Consumer for Video<B, F> {
    const STAGE: &'static str = "decode";

    fn check_result(&self, code: i32) -> Result<(), MediaError> {
        self.backend.check_result(code)
    }

    fn frame(&mut self, scratch: &mut RawFrame, draining: bool) -> Result<bool, MediaError> {
        let raw = mem::replace(scratch, self.pool.take()?);
        let lease = self.pool.lease(raw);
        let info = FrameInfo::new(lease.data(), &self.timing)?;
        let pts = info.pts;
        let frame = self.backend.wrap(lease, info)?;
        self.stats.record(pts, draining);
        Ok((self.output)(frame))
    }
}

impl<B: Backend, F: FnMut(B::Output) -> bool> Decoder<Video<B, F>> {
    fn open(stream: TrackInfo, live: bool, backend: B, output: F) -> Result<Self, MediaError> {
        if ratio(stream.time_base).is_none() {
            return Err(MediaError::decode("视频时基无效"));
        }
        let fps = if live {
            live_rate(stream.r_frame_rate, stream.avg_frame_rate)
        } else {
            ratio(stream.avg_frame_rate).or_else(|| ratio(stream.r_frame_rate))
        }
        .unwrap_or([0, 1]);
        let par = stream.params();
        let video = VideoCodec::select(
            par.codec_id,
            par.profile,
            par.format,
            par.bits_per_raw_sample,
        )?;
        let timing = Timing {
            codec: video,
            time_base: stream.time_base,
            fps,
            sar: ratio(stream.sample_aspect_ratio).unwrap_or([1, 1]),
        };
        // 在把回调状态交给 FFmpeg 之前完成可失败的帧头分配。
        let scratch = RawFrame::allocate()?;
        let pool = HeaderPool::new();
        // SAFETY: 参数快照由本线程独占。仅使用固定名称的原生 H.264 或 HEVC 解码器，
        // 上下文在成功分配后由 Codec 独占，参数复制完成后不再依赖流指针。
        let codec = unsafe {
            if !av::av_packet_side_data_get(
                par.coded_side_data,
                par.nb_coded_side_data,
                av::AVPacketSideDataType::AV_PKT_DATA_DISPLAYMATRIX,
            )
            .is_null()
            {
                return Err(MediaError::new(
                    "decode",
                    "display_matrix",
                    "暂不支持旋转或镜像视频",
                ));
            }
            let decoder = av::avcodec_find_decoder_by_name(video.decoder_name().as_ptr());
            if decoder.is_null() {
                return Err(MediaError::native("decode", av::AVERROR_DECODER_NOT_FOUND));
            }
            let codec = Codec(av::avcodec_alloc_context3(decoder));
            if codec.0.is_null() {
                return Err(MediaError::decode("分配解码器失败"));
            }
            check("decode", av::avcodec_parameters_to_context(codec.0, par))?;
            (*codec.0).pkt_timebase = timing.time_base;
            (*codec.0).thread_count = std::thread::available_parallelism()
                .map_or(2, |n| n.get().clamp(2, 4)) as i32;
            (*codec.0).max_pixels = 4096 * 2304;
            (*codec.0).apply_cropping = 1;
            (*codec.0).err_recognition |= av::AV_EF_EXPLODE;
            backend.configure(&mut *codec.0, &*decoder, par)?;
            backend.check_result(av::avcodec_open2(codec.0, decoder, ptr::null_mut()))?;
            codec
        };
        Ok(Self {
            codec,
            index: stream.index,
            scratch,
            consumer: Video {
                backend,
                output,
                pool,
                timing,
                stats: DecodeStats {
                    fps,
                    partial: stream.partial,
                    ..Default::default()
                },
            },
        })
    }
}

impl<C: Consumer> Decoder<C> {
    fn submit(
        &mut self,
        packet: Option<&Packet>,
        video: Option<&Shared>,
    ) -> Result<bool, MediaError> {
        let record = |stage, error: &MediaError| {
            if let Some(shared) = video {
                shared.failure_at(stage, error);
            }
        };
        const AGAIN: i32 = av::AVERROR(av::EAGAIN);
        let ptr = packet.map_or(ptr::null(), |packet| packet.0.cast_const());
        loop {
            // SAFETY: 只读包一直借用到发送成功或退出。仅 EOF 时用空指针请求排空。
            let sent = unsafe { av::avcodec_send_packet(self.codec.0, ptr) };
            if sent != AGAIN {
                self.consumer
                    .check_result(sent)
                    .inspect_err(|e| record("video_send", e))?;
            }
            let draining = packet.is_none() && sent == 0;
            let mut received = false;
            loop {
                // SAFETY: scratch 是独占的帧头，receive 会先 unref 上次内容。
                // 仅在完成调用后才移交给消费者，且下次调用前消费者已结束借用。
                let result = unsafe { av::avcodec_receive_frame(self.codec.0, self.scratch.0) };
                if result == AGAIN {
                    if draining || (sent == AGAIN && !received) {
                        return Err(MediaError::new(
                            C::STAGE,
                            "invalid_data",
                            "解码器收发未取得进展",
                        ));
                    }
                    break;
                }
                if result == av::AVERROR_EOF && draining {
                    return Ok(true);
                }
                self.consumer
                    .check_result(result)
                    .inspect_err(|e| record("video_receive", e))?;
                received = true;
                if !self
                    .consumer
                    .frame(&mut self.scratch, draining)
                    .inspect_err(|e| record("video_frame", e))?
                {
                    return Ok(false);
                }
            }
            if sent != AGAIN {
                return Ok(true);
            }
            // 只有 send 返回 EAGAIN 才重送原包，期间不能 unref 或读取下一包。
        }
    }

    /// 本地独占解封装器，直播只从对应有界队列消费。true 表示排空，false 表示取消。
    pub fn read(
        &mut self,
        feed: &mut Feed<'_>,
        cancelled: &AtomicBool,
    ) -> Result<bool, MediaError> {
        let input = match feed {
            Feed::Local(input) => input,
            Feed::Live(shared) => {
                let audio = C::STAGE == "audio";
                let video = (!audio).then_some(*shared);
                while let Some(packet) = shared.pop(audio, cancelled).inspect_err(|e| {
                    if !audio {
                        shared.failure_at("video_sync", e);
                    }
                })? {
                    if !self.submit(Some(&packet), video)? {
                        return Ok(false);
                    }
                }
                if shared.stopped(audio) || cancelled.load(Ordering::Acquire) {
                    return Ok(false);
                }
                return self.submit(None, video);
            }
        };
        let packet = Packet::allocate()?;
        loop {
            if cancelled.load(Ordering::Acquire) {
                return Ok(false);
            }
            // SAFETY: 解封装器和空包均未跨线程使用，流信息的借用已结束。
            let result = unsafe { av::av_read_frame(input.format, packet.0) };
            if result == av::AVERROR_EOF {
                input.read_error()?;
                return self.submit(None, None);
            }
            check("read", result)?;
            let data = packet.data()?;
            if data.stream_index == self.index
                && data.size > 0
                && !self.submit(Some(&packet), None)?
            {
                return Ok(false);
            }
            // SAFETY: 解码器已接受当前包或该包属于其他轨道，所有 Rust 借用均已结束。
            unsafe { av::av_packet_unref(packet.0) };
        }
    }
}

/// 顺序解码并按显示顺序移交只读帧。回调返回 false 立即取消，不排空旧会话。
pub fn decode(path: &Path, on_frame: impl FnMut(Frame) -> bool) -> Result<DecodeStats, MediaError> {
    decode_cancellable(path, &AtomicBool::new(false), on_frame)
}

/// 在探测前后、每次本地读包之间及输出前响应取消。不会中断系统正在执行的磁盘读取。
pub fn decode_cancellable(
    path: &Path,
    cancelled: &AtomicBool,
    on_frame: impl FnMut(Frame) -> bool,
) -> Result<DecodeStats, MediaError> {
    run(
        || Input::open(path).map(Feed::Local),
        cancelled,
        Software,
        on_frame,
    )
}

pub(crate) fn run<'a, B: Backend>(
    open: impl FnOnce() -> Result<Feed<'a>, MediaError>,
    cancelled: &AtomicBool,
    backend: B,
    mut on_frame: impl FnMut(B::Output) -> bool,
) -> Result<DecodeStats, MediaError> {
    let stopped = || cancelled.load(Ordering::Acquire);
    let before_decode = || DecodeStats {
        cancelled: true,
        ..Default::default()
    };
    if stopped() {
        return Ok(before_decode());
    }
    let mut input = open()?;
    let live = input.live();
    let stopped = || stopped() || live.is_some_and(|s| s.stopped(false));
    if stopped() {
        return Ok(before_decode());
    }
    let stream = match input.select(false, cancelled) {
        Err(_) if stopped() => return Ok(before_decode()),
        result => result?,
    };
    let mut count = 0;
    let output = |frame| {
        if let Some(shared) = live {
            count += 1;
            shared.video_frames.store(count, Ordering::Relaxed);
        }
        !stopped() && on_frame(frame)
    };
    let mut decoder = Decoder::open(stream, live.is_some(), backend, output).inspect_err(|e| {
        if let Some(shared) = live {
            shared.failure_at("video_open", e)
        }
    })?;
    let complete = decoder.read(&mut input, cancelled).inspect_err(|e| {
        if let Some(shared) = live {
            shared.failure_at("video_decode", e)
        }
    })?;
    let mut stats = decoder.consumer.stats;
    if complete && stats.frames == 0 {
        return Err(live
            .and_then(Shared::failure)
            .unwrap_or_else(|| MediaError::decode("输入结束前没有有效视频帧")));
    }
    stats.cancelled = !complete;
    Ok(stats)
}

/// A04 短样本由调用方提供。只接收本机磁盘上的文件，沿用正式解码的路径限制。
#[cfg(test)]
pub(crate) fn hevc_fixture() -> std::path::PathBuf {
    std::env::var_os("SIMPLE_LIVE_DESKTOP_HEVC_FIXTURE")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/fixtures/enhanced-hevc-aac.flv")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hevc_requires_confirmed_main_8bit_420() {
        use av::{AVCodecID::*, AVPixelFormat::*};
        let select =
            |profile, fmt, bits| VideoCodec::select(AV_CODEC_ID_HEVC, profile, fmt as i32, bits);
        let main = av::AV_PROFILE_HEVC_MAIN;
        assert_eq!(select(main, AV_PIX_FMT_YUV420P, 8).unwrap().name(), "hevc");
        assert_eq!(
            select(main, AV_PIX_FMT_YUVJ420P, 0).unwrap(),
            VideoCodec::Hevc
        );
        for (profile, fmt, bits) in [
            (av::AV_PROFILE_HEVC_MAIN_10, AV_PIX_FMT_YUV420P10LE, 10),
            (av::AV_PROFILE_HEVC_MAIN_10, AV_PIX_FMT_YUV420P, 8),
            (av::AV_PROFILE_UNKNOWN, AV_PIX_FMT_YUV420P, 0),
            (main, AV_PIX_FMT_YUV420P, 10),
            (main, AV_PIX_FMT_YUV420P10LE, 0),
            (main, AV_PIX_FMT_YUV422P, 8),
            (main, AV_PIX_FMT_NONE, 0),
        ] {
            let err = select(profile, fmt, bits).unwrap_err();
            assert_eq!(
                (err.stage, err.kind, err.exit_code()),
                ("decode", "unsupported_codec", 4)
            );
        }
        assert_eq!(
            VideoCodec::select(AV_CODEC_ID_H264, av::AV_PROFILE_UNKNOWN, -1, 0)
                .unwrap()
                .name(),
            "h264"
        );
        assert_eq!(
            VideoCodec::select(AV_CODEC_ID_AV1, main, AV_PIX_FMT_YUV420P as i32, 8)
                .unwrap_err()
                .kind,
            "unsupported_codec"
        );
    }

    #[test]
    #[ignore = "需要 SIMPLE_LIVE_DESKTOP_HEVC_FIXTURE 指向 8 位 HEVC Main + AAC 的 Enhanced FLV 短样本"]
    fn fixture_a04_software() {
        let path = hevc_fixture();
        let probe = crate::probe(&path).unwrap();
        assert_eq!(probe.format, "flv");
        assert!(
            probe
                .tracks
                .iter()
                .any(|t| t.codec_name == "hevc" && t.pix_fmt.as_deref() == Some("yuv420p"))
        );
        assert!(probe.tracks.iter().any(|t| t.codec_name == "aac"));
        let stats = decode(&path, |frame| {
            assert_eq!(frame.codec_name(), "hevc");
            assert!(frame.view().validate());
            true
        })
        .unwrap();
        assert!(!stats.cancelled && !stats.partial && stats.frames > 1);
        assert_eq!((stats.non_monotonic, stats.missing_pts), (0, 0));
        assert!(stats.last_pts_us > stats.first_pts_us);
        let cancelled = decode(&path, |_| false).unwrap();
        assert!(cancelled.cancelled && cancelled.frames == 1);
        println!("software {stats:?}");
    }

    #[test]
    fn cancellation_precedes_file_access() {
        let result = decode_cancellable(
            Path::new("missing"),
            &AtomicBool::new(true),
            |_| unreachable!(),
        )
        .unwrap();
        assert!(result.cancelled);
        assert_eq!(result.frames, 0);
    }

    #[test]
    #[ignore = "需要按开发文档准备 target/fixtures/av.flv 及 av-truncated.flv"]
    fn fixture_v03() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/fixtures");
        let file = dir.join("av.flv");
        let probe = crate::probe(&file).unwrap();
        assert_eq!(probe.format, "flv");
        assert!(
            probe
                .tracks
                .iter()
                .any(|t| t.codec_name == "h264" && t.pix_fmt.as_deref() == Some("yuv420p"))
        );
        assert!(
            probe
                .tracks
                .iter()
                .any(|t| t.codec_name == "aac" && t.sample_rate == Some(48000))
        );
        let mut held = None;
        let stats = decode(&file, |frame| {
            assert_eq!(frame.codec_name(), "h264");
            assert_eq!(frame.pixel_format(), "yuv420p");
            assert!(frame.view().validate());
            if held.is_none() {
                held = Some(frame);
            }
            true
        })
        .unwrap();
        println!("{stats:?}");
        assert_eq!(stats.frames, 720);
        assert!(stats.drained > 0);
        assert_eq!(stats.first_pts_us, Some(33000));
        assert_eq!(stats.last_pts_us, Some(12016000));
        assert_eq!((stats.non_monotonic, stats.missing_pts), (0, 0));
        assert!(!stats.cancelled && !stats.partial);
        // 保留首帧直至解码器销毁，在另一个线程读取并归还。
        std::thread::spawn(move || {
            let frame = held.unwrap();
            let yuv = frame.view();
            assert_eq!((yuv.width, yuv.height), (1920, 1080));
            assert_eq!(frame.pts_us(), Some(33000));
            assert!(frame.duration_us() > 0);
        })
        .join()
        .unwrap();
        let cancelled = decode(&file, |_| false).unwrap();
        assert!(cancelled.cancelled);
        assert_eq!((cancelled.frames, cancelled.drained), (1, 0));
        let error = decode(&dir.join("av-truncated.flv"), |_| true).unwrap_err();
        assert_eq!(error.kind, "truncated");
    }

    #[test]
    fn decode_timestamp_accounting() {
        let mut stats = DecodeStats::default();
        for pts in [Some(-1), None, Some(33), Some(17)] {
            stats.record(pts, false);
        }
        stats.record(Some(50), true);
        assert_eq!(stats.frames, 5);
        assert_eq!(stats.drained, 1);
        assert_eq!(stats.first_pts_us, Some(-1));
        assert_eq!(stats.last_pts_us, Some(50));
        assert_eq!(stats.missing_pts, 1);
        assert_eq!(stats.non_monotonic, 1);
    }
}
