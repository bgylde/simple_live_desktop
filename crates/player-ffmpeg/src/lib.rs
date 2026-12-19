//! 本地和直播输入边界。解封装和解码调用均为阻塞操作，请在工作线程执行。
#![cfg(any(windows, target_os = "macos", target_os = "linux"))]

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod accelerated;
mod audio;
mod decode;
mod frame;
#[cfg(windows)]
mod hardware;
mod input;
pub mod live;

use ffmpeg_sys_next as av;
use serde::Serialize;
use std::{fmt, sync::Once};

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub use accelerated::decode_with_mode;
pub use audio::{AudioBlock, AudioFormat, AudioStats, LocalAudio, decode_audio, decode_audio_from};
pub use decode::{DecodeStats, decode, decode_cancellable};
pub use frame::Frame;
#[cfg(target_os = "linux")]
pub use frame::{Chroma, VideoView};
#[cfg(windows)]
pub use hardware::{HardwareFrame, HardwareLeases, decode_hardware, live_hardware_frames};
pub use input::{Probe, Track, probe};

#[derive(Debug, Clone, Copy, Serialize)]
pub struct MediaError {
    pub stage: &'static str,
    pub kind: &'static str,
    pub native_code: Option<i32>,
    pub description: &'static str,
}

impl MediaError {
    fn new(stage: &'static str, kind: &'static str, description: &'static str) -> Self {
        Self {
            stage,
            kind,
            native_code: None,
            description,
        }
    }

    fn native(stage: &'static str, code: i32) -> Self {
        Self {
            stage,
            kind: "ffmpeg",
            native_code: Some(code),
            description: "FFmpeg 调用失败",
        }
    }

    fn decode(description: &'static str) -> Self {
        Self::new("decode", "invalid_data", description)
    }

    pub fn exit_code(&self) -> u8 {
        if self.kind == "timeout" {
            return 7;
        }
        match self.stage {
            "abi" => 8,
            "audio" => 6,
            "decode" | "hardware" => 4,
            _ => 3,
        }
    }
}

impl fmt::Display for MediaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{} {}", self.stage, self.kind, self.description)?;
        if let Some(code) = self.native_code {
            write!(f, " ({code})")?;
        }
        Ok(())
    }
}

impl std::error::Error for MediaError {}

fn check(stage: &'static str, code: i32) -> Result<(), MediaError> {
    if code < 0 {
        return Err(MediaError::native(stage, code));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Versions {
    pub avformat: [u32; 3],
    pub avcodec: [u32; 3],
    pub avutil: [u32; 3],
    pub swresample: [u32; 3],
}

fn version(actual: u32, expected: [i32; 3]) -> Result<[u32; 3], MediaError> {
    let parts = [actual >> 16, (actual >> 8) & 255, actual & 255];
    if parts != expected.map(|part| part as u32) {
        return Err(MediaError::new(
            "abi",
            "version_mismatch",
            "FFmpeg 运行库与构建头文件版本不同",
        ));
    }
    Ok(parts)
}

/// 在访问任何版本相关的结构体字段之前核对实际加载的共享库。
pub fn versions() -> Result<Versions, MediaError> {
    static QUIET: Once = Once::new();
    QUIET.call_once(|| {
        // SAFETY: 首次调用其他库函数前统一关闭默认日志，不注册 Rust 回调。
        unsafe { av::av_log_set_level(av::AV_LOG_QUIET) };
    });
    // SAFETY: 版本查询函数无指针参数，只读取已加载库中的版本常量。
    unsafe {
        Ok(Versions {
            avformat: version(
                av::avformat_version(),
                [
                    av::LIBAVFORMAT_VERSION_MAJOR,
                    av::LIBAVFORMAT_VERSION_MINOR,
                    av::LIBAVFORMAT_VERSION_MICRO,
                ],
            )?,
            avcodec: version(
                av::avcodec_version(),
                [
                    av::LIBAVCODEC_VERSION_MAJOR,
                    av::LIBAVCODEC_VERSION_MINOR,
                    av::LIBAVCODEC_VERSION_MICRO,
                ],
            )?,
            avutil: version(
                av::avutil_version(),
                [
                    av::LIBAVUTIL_VERSION_MAJOR,
                    av::LIBAVUTIL_VERSION_MINOR,
                    av::LIBAVUTIL_VERSION_MICRO,
                ],
            )?,
            swresample: version(
                av::swresample_version(),
                [
                    av::LIBSWRESAMPLE_VERSION_MAJOR,
                    av::LIBSWRESAMPLE_VERSION_MINOR,
                    av::LIBSWRESAMPLE_VERSION_MICRO,
                ],
            )?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_loaded_versions() {
        versions().unwrap();
        assert_eq!(version(0x3e0102, [62, 1, 2]).unwrap(), [62, 1, 2]);
        assert_eq!(version(0x3e0102, [62, 2, 2]).unwrap_err().exit_code(), 8);
    }
}
