//! 在视频线程将 FFmpeg 的 NV12 或 YUV420P 直接转成 GPUI RenderImage 所需的 BGRA。
//! 渲染线程只取最新画面，视频、弹幕、控制栏按 GPUI 场景顺序合成。
use anyhow::{Context, Result, ensure};
use ffmpeg_sys_next as av;
use gpui::RenderImage;
use player_core::ColorMatrix;
use player_ffmpeg::{Chroma, VideoView};
use std::{
    cell::Cell,
    ptr::{self, NonNull},
    sync::Arc,
};

pub(super) struct Picture {
    pub(super) buffer: Arc<RenderImage>,
    pub(super) aspect: f32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Format {
    width: i32,
    height: i32,
    output: [i32; 2],
    nv12: bool,
    matrix: ColorMatrix,
    full: bool,
}

struct Scaler {
    ctx: NonNull<av::SwsContext>,
    format: Format,
}

impl Drop for Scaler {
    fn drop(&mut self) {
        // SAFETY: 当前视频线程独占由 sws_getContext 返回的上下文。
        unsafe { av::sws_freeContext(self.ctx.as_ptr()) };
    }
}

impl Scaler {
    fn new(format: Format) -> Result<Self> {
        let Format {
            width,
            height,
            output: [out_width, out_height],
            nv12,
            matrix,
            full,
        } = format;
        // SAFETY: 仅查询已加载的库版本，核对后才创建转换器。
        let version = unsafe { av::swscale_version() };
        ensure!(
            version
                == ((av::LIBSWSCALE_VERSION_MAJOR as u32) << 16
                    | (av::LIBSWSCALE_VERSION_MINOR as u32) << 8
                    | av::LIBSWSCALE_VERSION_MICRO as u32),
            "swscale 与构建版本不匹配"
        );
        // SAFETY: 已校验尺寸，源和目标格式固定，默认滤镜及参数可传空。
        let ctx = unsafe {
            av::sws_getContext(
                width,
                height,
                if nv12 {
                    av::AVPixelFormat::AV_PIX_FMT_NV12
                } else {
                    av::AVPixelFormat::AV_PIX_FMT_YUV420P
                },
                out_width,
                out_height,
                av::AVPixelFormat::AV_PIX_FMT_BGRA,
                av::SwsFlags::SWS_BILINEAR as i32,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null(),
            )
        };
        let scaler = Self {
            ctx: NonNull::new(ctx).context("创建视频颜色转换器失败")?,
            format,
        };
        let colors = match matrix {
            ColorMatrix::Bt601 => av::SWS_CS_ITU601,
            ColorMatrix::Bt709 => av::SWS_CS_ITU709,
        };
        // SAFETY: FFmpeg 提供两种标准矩阵的静态系数表。输出为全范围 RGB。
        let status = unsafe {
            let table = av::sws_getCoefficients(colors);
            av::sws_setColorspaceDetails(ctx, table, i32::from(full), table, 1, 0, 1 << 16, 1 << 16)
        };
        ensure!(status >= 0, "设置视频色彩矩阵失败");
        Ok(scaler)
    }
}

// 按物理像素宽度分档，以免小窗仍按整张 2K/4K 纹理上传，拖动边框也无需逐像素重建。
fn texture_size(width: u32, height: u32, display_width: u32) -> [u32; 2] {
    if display_width == 0 || display_width >= width {
        return [width, height];
    }
    let w = display_width.next_multiple_of(64).min(width);
    let h = (u64::from(w) * u64::from(height)).div_ceil(u64::from(width)) as u32;
    [w, h.next_multiple_of(2).min(height)]
}

pub(super) fn convert(view: VideoView<'_>, display_width: u32) -> Result<Picture> {
    ensure!(view.validate(), "视频平面尺寸或像素比例无效");
    let [width, height] = texture_size(view.width, view.height, display_width);
    let format = Format {
        output: [width.try_into()?, height.try_into()?],
        nv12: matches!(view.chroma, Chroma::Interleaved(_)),
        width: view.width.try_into()?,
        height: view.height.try_into()?,
        full: view.full_range,
        matrix: view.matrix,
    };
    let pitch = format.output[0].checked_mul(4).context("视频行宽溢出")?;
    let len = (pitch as usize)
        .checked_mul(height as usize)
        .context("视频尺寸溢出")?;
    // 与视频线程同寿命，不把 SwsContext 指针交给 GPUI 或下一个播放会话。
    thread_local! {
        static SCALER: Cell<Option<Scaler>> = const { Cell::new(None) };
    }
    let scaler = match SCALER.take() {
        Some(old) if old.format == format => old,
        _ => Scaler::new(format)?,
    };
    let mut bgra = Vec::new();
    bgra.try_reserve_exact(len.checked_add(64).context("画面缓冲区过大")?)?;
    bgra.resize(len + 64, 0u8);
    let y = view.y;
    let (u, v) = match view.chroma {
        Chroma::Planar(u, v) => (u, Some(v)),
        Chroma::Interleaved(uv) => (uv, None),
    };
    let src = [
        y.row_ptr(0).unwrap(),
        u.row_ptr(0).unwrap(),
        v.map_or(ptr::null(), |p| p.row_ptr(0).unwrap()),
        ptr::null(),
    ];
    let lines = [y.stride(), u.stride(), v.map_or(0, |p| p.stride()), 0];
    let dst = [
        bgra.as_mut_ptr(),
        ptr::null_mut(),
        ptr::null_mut(),
        ptr::null_mut(),
    ];
    // SAFETY: 当前帧持有与源格式一致的已验证平面，按带符号行距从首行读取。
    // 输出缓冲含整帧和 SIMD 尾部空间，调用期间不移动。sws_scale 不保留地址。
    let rows = unsafe {
        av::sws_scale(
            scaler.ctx.as_ptr(),
            src.as_ptr(),
            lines.as_ptr(),
            0,
            format.height,
            dst.as_ptr(),
            [pitch, 0, 0, 0].as_ptr(),
        )
    };
    ensure!(rows == format.output[1], "视频颜色转换失败");
    SCALER.set(Some(scaler));
    bgra.truncate(len);
    let buffer = image::RgbaImage::from_raw(width, height, bgra).context("视频缓冲区无效")?;
    Ok(Picture {
        buffer: Arc::new(RenderImage::new([image::Frame::new(buffer)])),
        aspect: view.width as f32 * view.sar[0] as f32 / (view.height as f32 * view.sar[1] as f32),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use player_core::Plane;

    #[test]
    fn texture_tracks_display_size_without_upscaling() {
        assert_eq!(texture_size(2560, 1440, 0), [2560, 1440]);
        assert_eq!(texture_size(2560, 1440, 510), [512, 288]);
        assert_eq!(texture_size(2560, 1440, 962), [1024, 576]);
        assert_eq!(texture_size(641, 359, 1920), [641, 359]);
    }

    #[test]
    fn renders_bgra_with_negative_pitch_and_updates_color_range() {
        let mut y = [16u8; 32 * 8 + 64];
        y[7 * 32..8 * 32].fill(235);
        let gray = [128u8; 16 * 4 + 64];
        let chroma = Plane::new(&gray, 16, 16, 4).unwrap();
        let mut frame = VideoView {
            width: 32,
            height: 8,
            y: Plane::new(&y, -32, 32, 8).unwrap(),
            chroma: Chroma::Planar(chroma, chroma),
            matrix: ColorMatrix::Bt709,
            full_range: false,
            sar: [1, 2],
        };
        let pic = convert(frame, 0).unwrap();
        assert_eq!(pic.aspect, 2.);
        let data = pic.buffer.as_bytes(0).unwrap();
        assert!(data[0] >= 253 && data[128] <= 1);
        assert_eq!(data[3], 255);
        frame.full_range = true;
        let pic = convert(frame, 0).unwrap();
        let data = pic.buffer.as_bytes(0).unwrap();
        assert!(data[0].abs_diff(235) <= 1 && data[128].abs_diff(16) <= 1);
        frame.matrix = ColorMatrix::Bt601;
        frame.chroma = Chroma::Planar(chroma, Plane::new(&[220; 128 + 64], 16, 16, 4).unwrap());
        let pic = convert(frame, 0).unwrap();
        let data = pic.buffer.as_bytes(0).unwrap();
        assert!(data[130] > data[128]);
    }

    #[test]
    fn padded_nv12_and_planar_sources_have_the_same_scaled_colors() {
        let y = [103; 160 * 8 + 64];
        let u = [84; 80 * 4 + 64];
        let v = [191; 80 * 4 + 64];
        let mut uv = [0; 160 * 4 + 64];
        for row in uv.as_chunks_mut::<160>().0 {
            row[..128].as_chunks_mut::<2>().0.fill([84, 191]);
        }
        let mut frame = VideoView {
            width: 128,
            height: 8,
            y: Plane::new(&y, 160, 128, 8).unwrap(),
            chroma: Chroma::Planar(
                Plane::new(&u, 80, 64, 4).unwrap(),
                Plane::new(&v, 80, 64, 4).unwrap(),
            ),
            matrix: ColorMatrix::Bt709,
            full_range: false,
            sar: [1, 1],
        };
        let planar = convert(frame, 64).unwrap();
        frame.chroma = Chroma::Interleaved(Plane::new(&uv, 160, 128, 4).unwrap());
        let nv12 = convert(frame, 64).unwrap();
        let source = planar.buffer.as_bytes(0).unwrap();
        let actual = nv12.buffer.as_bytes(0).unwrap();
        assert_eq!(actual.len(), 64 * 4 * 4);
        assert!(source.iter().zip(actual).all(|(a, b)| a.abs_diff(*b) <= 2));
        frame.chroma = Chroma::Interleaved(Plane::new(&uv, 160, 127, 4).unwrap());
        assert!(convert(frame, 64).is_err());
    }
}
