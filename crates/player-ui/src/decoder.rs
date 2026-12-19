//! 设备选择与硬解错误分类。软件重开只由调用方按当前播放意图触发一次。
use crate::cli::Simulation;
use player_core::DecoderMode;
use player_ffmpeg::{DecodeStats, Frame, HardwareFrame, MediaError};
use player_renderer::{HardwareView, Renderer};
use std::{path::Path, sync::atomic::AtomicBool};
use windows::Win32::Graphics::{
    Direct3D11::ID3D11Device,
    Dxgi::{
        DXGI_ERROR_DEVICE_HUNG, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
        DXGI_ERROR_DRIVER_INTERNAL_ERROR,
    },
};

pub fn mode_name(mode: DecoderMode) -> &'static str {
    match mode {
        DecoderMode::Software => "software",
        DecoderMode::Hardware => "hardware",
        DecoderMode::Auto => "auto",
    }
}

pub(crate) fn device_lost_code(code: i32) -> bool {
    [
        DXGI_ERROR_DEVICE_REMOVED,
        DXGI_ERROR_DEVICE_HUNG,
        DXGI_ERROR_DEVICE_RESET,
        DXGI_ERROR_DRIVER_INTERNAL_ERROR,
    ]
    .iter()
    .any(|reason| reason.0 == code)
}

pub fn hardware_error(error: anyhow::Error, kind: &'static str) -> MediaError {
    let native_code = error
        .downcast_ref::<windows::core::Error>()
        .map(|e| e.code().0);
    let lost = native_code.is_some_and(device_lost_code);
    MediaError {
        stage: "hardware",
        native_code,
        kind: if lost { "device_lost" } else { kind },
        description: if lost {
            "D3D11 设备已移除"
        } else {
            "D3D11 硬解设备或视频呈现不可用"
        },
    }
}

pub fn can_fallback(requested: DecoderMode, already_switched: bool, error: &MediaError) -> bool {
    requested == DecoderMode::Auto && !already_switched && error.stage == "hardware"
}

pub trait DeviceFactory {
    fn create(&self) -> Result<ID3D11Device, MediaError>;
}

pub struct WindowDevice<'a> {
    pub renderer: &'a Renderer,
    pub simulation: Option<Simulation>,
}

impl DeviceFactory for WindowDevice<'_> {
    fn create(&self) -> Result<ID3D11Device, MediaError> {
        if self.simulation == Some(Simulation::Unsupported) {
            return Err(MediaError {
                stage: "hardware",
                kind: "unsupported",
                native_code: None,
                description: "模拟设备不支持 D3D11VA",
            });
        }
        self.renderer
            .decoder_device()
            .map_err(|e| hardware_error(e, "unsupported"))
    }
}

pub enum Video {
    Cpu(Frame),
    Gpu(HardwareFrame),
}

impl Video {
    pub fn codec_name(&self) -> &'static str {
        match self {
            Self::Cpu(f) => f.codec_name(),
            Self::Gpu(f) => f.codec_name(),
        }
    }

    pub fn pts_us(&self) -> Option<i64> {
        match self {
            Self::Cpu(f) => f.pts_us(),
            Self::Gpu(f) => f.pts_us(),
        }
    }
    pub fn duration_us(&self) -> i64 {
        match self {
            Self::Cpu(f) => f.duration_us(),
            Self::Gpu(f) => f.duration_us(),
        }
    }
    pub fn format(&self) -> &'static str {
        match self {
            Self::Cpu(f) => f.pixel_format(),
            Self::Gpu(f) => f.pixel_format(),
        }
    }
}

pub fn surface(frame: &HardwareFrame) -> HardwareView<'_> {
    HardwareView {
        texture: frame.texture(),
        slice: frame.slice(),
        size: frame.size(),
        crop_origin: frame.crop_origin(),
        matrix: frame.matrix(),
        full_range: frame.full_range(),
        sar: frame.sar(),
    }
}

pub enum Backend {
    Software,
    Hardware(Result<ID3D11Device, MediaError>),
}

impl Backend {
    pub fn select(mode: DecoderMode, factory: &impl DeviceFactory) -> Self {
        match mode {
            DecoderMode::Software => Self::Software,
            DecoderMode::Hardware | DecoderMode::Auto => Self::Hardware(factory.create()),
        }
    }

    pub fn decode(
        self,
        path: &Path,
        cancelled: &AtomicBool,
        mut output: impl FnMut(Video) -> bool,
    ) -> Result<DecodeStats, MediaError> {
        match self {
            Self::Software => player_ffmpeg::decode_cancellable(path, cancelled, |frame| {
                output(Video::Cpu(frame))
            }),
            Self::Hardware(device) => {
                player_ffmpeg::decode_hardware(path, &device?, cancelled, |frame| {
                    output(Video::Gpu(frame))
                })
            }
        }
    }
}

struct HeadlessDevice;

impl DeviceFactory for HeadlessDevice {
    fn create(&self) -> Result<ID3D11Device, MediaError> {
        player_renderer::create_decoder_device().map_err(|e| hardware_error(e, "unsupported"))
    }
}

pub fn headless(
    path: &Path,
    mode: DecoderMode,
    mut output: impl FnMut(Video) -> bool,
) -> anyhow::Result<serde_json::Value> {
    let cancelled = AtomicBool::new(false);
    let mut delivered = 0u64;
    let mut fallback = None;
    let mut hardware = false;
    let result = Backend::select(mode, &HeadlessDevice).decode(path, &cancelled, |frame| {
        hardware = matches!(frame, Video::Gpu(_));
        delivered += 1;
        output(frame)
    });
    let stats = match result {
        Err(e) if can_fallback(mode, false, &e) => {
            fallback = Some(e.kind);
            hardware = false;
            // 从头重建视频参考帧。已交付的时间戳不可重复写入输出。
            let mut index = 0u64;
            Backend::Software.decode(path, &cancelled, |frame| {
                index += 1;
                index <= delivered || output(frame)
            })?
        }
        other => other?,
    };
    let mut json = serde_json::to_value(stats)?;
    json["decoder_requested"] = mode_name(mode).into();
    json["decoder"] = if hardware { "hardware" } else { "software" }.into();
    json["fallback_reason"] = fallback.into();
    Ok(json)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Unsupported;
    impl DeviceFactory for Unsupported {
        fn create(&self) -> Result<ID3D11Device, MediaError> {
            Err(hardware_error(
                anyhow::anyhow!("unsupported"),
                "unsupported",
            ))
        }
    }

    #[test]
    fn fallback_only_for_hardware_errors_and_only_once() {
        let Backend::Hardware(Err(error)) = Backend::select(DecoderMode::Auto, &Unsupported) else {
            panic!("expected unavailable hardware")
        };
        assert!(can_fallback(DecoderMode::Auto, false, &error));
        assert!(!can_fallback(DecoderMode::Auto, true, &error));
        assert!(!can_fallback(DecoderMode::Hardware, false, &error));
        assert!(!can_fallback(
            DecoderMode::Auto,
            false,
            &MediaError {
                stage: "read",
                ..error
            }
        ));
        assert!(matches!(
            Backend::select(DecoderMode::Software, &Unsupported),
            Backend::Software
        ));
        let error = hardware_error(
            windows::core::Error::from_hresult(DXGI_ERROR_DEVICE_REMOVED).into(),
            "present",
        );
        assert_eq!(error.kind, "device_lost");
        assert_eq!(error.exit_code(), 4);
    }
}
