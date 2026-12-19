//! GPUI 0.3 的 Metal surface 固定按全范围 BT.601 读取双平面的 420f。
use anyhow::{Context, Result, ensure};
use objc2_core_foundation::{CFDictionary, CFRetained, CFType};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferCreate, CVPixelBufferGetBaseAddressOfPlane,
    CVPixelBufferGetBytesPerRowOfPlane, CVPixelBufferGetHeightOfPlane, CVPixelBufferGetPlaneCount,
    CVPixelBufferGetWidthOfPlane, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags,
    CVPixelBufferUnlockBaseAddress, kCVPixelBufferIOSurfacePropertiesKey,
    kCVPixelFormatType_420YpCbCr8BiPlanarFullRange, kCVReturnSuccess,
};
use player_core::{ColorMatrix, Plane, Yuv420};
use std::{mem::MaybeUninit, ptr, slice};

pub(super) struct Picture {
    pub(super) buffer: CFRetained<CVPixelBuffer>,
    pub(super) aspect: f32,
}

// SAFETY: 独立创建的 IOSurface 在解码线程填充、解锁，之后只转移所有权给 UI。
// 不转移 CPU 地址或 FFmpeg 借用，UI 仅保留 Core Video 引用供 Metal 读取。
unsafe impl Send for Picture {}

pub(super) fn convert(view: Yuv420<'_>) -> Result<Picture> {
    ensure!(view.validate(), "视频平面尺寸或像素比例无效");
    // 令两平面的纹理尺寸严格为 2:1。奇数边长复制最后一列或一行，显示比例仍用原尺寸。
    let width = (view.width as usize).next_multiple_of(2);
    let height = (view.height as usize).next_multiple_of(2);
    let aspect =
        (view.width as f32 * view.sar[0] as f32) / (view.height as f32 * view.sar[1] as f32);
    // SAFETY: 读取系统静态常量，按 Core Video 要求用空 CFDictionary 请求 IOSurface。
    let key = unsafe { kCVPixelBufferIOSurfacePropertiesKey };
    let attributes =
        CFDictionary::from_slices(&[key], &[&*CFDictionary::<CFType, CFType>::empty()]);
    let mut raw = ptr::null_mut();
    // SAFETY: 属性字典和输出地址在调用期间有效。成功时按 Create 规则接管一次引用。
    let buffer = unsafe {
        let status = CVPixelBufferCreate(
            None,
            width,
            height,
            kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
            Some(attributes.as_opaque()),
            ptr::NonNull::from(&mut raw),
        );
        ensure!(status == kCVReturnSuccess, "创建视频缓冲区失败 ({status})");
        CFRetained::from_raw(ptr::NonNull::new(raw).context("视频缓冲区为空")?)
    };
    // SAFETY: 此时独占新创建的两平面缓冲区，写入结束后才交给 UI。
    unsafe { upload(&buffer, view, width, height)? };
    Ok(Picture { buffer, aspect })
}

struct Unlock<'a>(&'a CVPixelBuffer);
impl Drop for Unlock<'_> {
    fn drop(&mut self) {
        // SAFETY: 仅在锁定成功后创建，使用相同的标志配对解锁，包含中途出错的路径。
        unsafe { CVPixelBufferUnlockBaseAddress(self.0, CVPixelBufferLockFlags::empty()) };
    }
}

type Pair = MaybeUninit<[u8; 2]>;

/// 调用方必须独占新分配的 420f 缓冲区，保证无并发读写。
unsafe fn upload(
    buffer: &CVPixelBuffer,
    view: Yuv420<'_>,
    width: usize,
    height: usize,
) -> Result<()> {
    // SAFETY: 独占有效的 Core Video 对象，CPU 读写前先锁定。
    let status = unsafe { CVPixelBufferLockBaseAddress(buffer, CVPixelBufferLockFlags::empty()) };
    ensure!(status == kCVReturnSuccess, "锁定视频缓冲区失败 ({status})");
    let _unlock = Unlock(buffer);
    ensure!(CVPixelBufferGetPlaneCount(buffer) == 2, "需要双平面视频帧");
    let plane = |index: usize| -> Result<_> {
        let base = CVPixelBufferGetBaseAddressOfPlane(buffer, index).cast::<Pair>();
        let stride = CVPixelBufferGetBytesPerRowOfPlane(buffer, index);
        let rows = height >> index;
        ensure!(
            !base.is_null()
                && CVPixelBufferGetWidthOfPlane(buffer, index) == width >> index
                && CVPixelBufferGetHeightOfPlane(buffer, index) == rows
                && stride >= width
                && stride.is_multiple_of(2)
                && stride <= isize::MAX as usize / rows,
            "视频缓冲区布局无效"
        );
        // SAFETY: 已校验地址、尺寸和行距。各独立平面只借用一次，填充字节不读。
        let bytes = unsafe { slice::from_raw_parts_mut(base, rows * stride / 2) };
        Ok((bytes, stride / 2))
    };
    let (y, pitch) = plane(0)?;
    let (uv, uv_pitch) = plane(1)?;
    let matrix = Matrix::new(view.matrix, view.full_range);
    let [luma, cb, cr] = view.planes;
    for (r, (lines, chroma)) in y
        .chunks_exact_mut(pitch * 2)
        .zip(uv.chunks_exact_mut(uv_pitch))
        .enumerate()
    {
        let r = r as u32;
        let (top, bottom) = lines.split_at_mut(pitch);
        matrix.write(
            [
                row(luma, 2 * r),
                row(luma, (2 * r + 1).min(view.height - 1)),
                row(cb, r),
                row(cr, r),
            ],
            [top, bottom, chroma],
        );
    }
    Ok(())
}

fn row(plane: Plane<'_>, y: u32) -> &[u8] {
    let base = plane.row_ptr(y).expect("已校验平面高度");
    // SAFETY: Plane 保证每行可见像素已初始化，row_ptr 已处理负步长。
    unsafe { slice::from_raw_parts(base, plane.width() as usize) }
}

// 将源 YUV → RGB → BT.601 的矩阵及 219/224 范围展开合并为 Q14 系数。
// 一组色度只需计算一次，可直接调整对应 2×2 的亮度，无中间 RGB 帧。
struct Matrix {
    y: i32,
    black: i32,
    offsets: [[i32; 2]; 3],
}

impl Matrix {
    fn new(matrix: ColorMatrix, full: bool) -> Self {
        use ColorMatrix::*;
        let offsets = match (matrix, full) {
            (Bt601, true) => [[0, 0], [16384, 0], [0, 16384]],
            (Bt601, false) => [[0, 0], [18651, 0], [0, 18651]],
            (Bt709, true) => [[1664, 3213], [16218, -1813], [-1187, 16112]],
            (Bt709, false) => [[1895, 3657], [18462, -2064], [-1351, 18342]],
        };
        Self {
            y: if full { 16384 } else { 19077 },
            black: if full { 0 } else { 16 },
            offsets,
        }
    }

    fn write(&self, [a, b, u, v]: [&[u8]; 4], [top, bottom, chroma]: [&mut [Pair]; 3]) {
        let n = u.len();
        let (top, bottom, chroma) = (&mut top[..n], &mut bottom[..n], &mut chroma[..n]);
        let v = &v[..n];
        let (a, last_a) = a.as_chunks::<2>();
        let (b, last_b) = b.as_chunks::<2>();
        let b = &b[..a.len()];
        for i in 0..a.len() {
            let (x, y, uv) = self.convert_block(a[i], b[i], u[i], v[i]);
            top[i].write(x);
            bottom[i].write(y);
            chroma[i].write(uv);
        }
        if let [last] = last_a {
            let i = a.len();
            let (x, y, uv) = self.convert_block([*last; 2], [last_b[0]; 2], u[i], v[i]);
            top[i].write(x);
            bottom[i].write(y);
            chroma[i].write(uv);
        }
    }

    #[inline]
    fn convert_block(&self, a: [u8; 2], b: [u8; 2], u: u8, v: u8) -> ([u8; 2], [u8; 2], [u8; 2]) {
        let (u, v) = (i32::from(u) - 128, i32::from(v) - 128);
        let delta = |[x, y]: [i32; 2]| x * u + y * v;
        let byte = |x: i32| ((x + 8192) >> 14).clamp(0, 255) as u8;
        let [luma, cb, cr] = self.offsets;
        let offset = delta(luma) - self.black * self.y;
        let scale = |x: u8| byte(i32::from(x) * self.y + offset);
        let chroma = |coeff| byte((128 << 14) + delta(coeff));
        (a.map(scale), b.map(scale), [chroma(cb), chroma(cr)])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_sdr_red_to_full_range_601() {
        use ColorMatrix::*;
        for (matrix, full, [y, u, v]) in [
            (Bt601, false, [81, 90, 240]),
            (Bt601, true, [76, 85, 255]),
            (Bt709, false, [63, 102, 240]),
            (Bt709, true, [54, 99, 255]),
        ] {
            let m = Matrix::new(matrix, full);
            let (a, b, [cb, cr]) = m.convert_block([y; 2], [y; 2], u, v);
            assert_eq!(a, b);
            assert!(a[0].abs_diff(76) <= 1 && cb.abs_diff(85) <= 1 && cr.abs_diff(255) <= 1);
        }
    }

    #[test]
    fn odd_frame_with_negative_stride() -> Result<()> {
        let picture = convert(Yuv420 {
            width: 3,
            height: 3,
            matrix: ColorMatrix::Bt709,
            full_range: false,
            sar: [4, 3],
            planes: [
                Plane::new(&[16, 16, 16, 16, 16, 16, 235, 235, 235], -3, 3, 3).unwrap(),
                Plane::new(&[128; 4], 2, 2, 2).unwrap(),
                Plane::new(&[128; 4], 2, 2, 2).unwrap(),
            ],
        })?;
        assert_eq!(picture.aspect, 4. / 3.);
        let buffer = &picture.buffer;
        // SAFETY: 此时尚未提交给 GPU，独占已填充的四行亮度。
        unsafe {
            assert_eq!(
                CVPixelBufferLockBaseAddress(buffer, CVPixelBufferLockFlags::empty()),
                kCVReturnSuccess
            );
            let _unlock = Unlock(buffer);
            let y = CVPixelBufferGetBaseAddressOfPlane(buffer, 0).cast::<u8>();
            let stride = CVPixelBufferGetBytesPerRowOfPlane(buffer, 0);
            assert_eq!(slice::from_raw_parts(y, 4), &[255; 4]);
            assert_eq!(slice::from_raw_parts(y.add(3 * stride), 4), &[0; 4]);
        }
        Ok(())
    }
}
