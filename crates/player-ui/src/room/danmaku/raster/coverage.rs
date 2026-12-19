//! 透明窗口上 GPUI 0.3 的直接字形走 monochrome_sprite_fragment。预合成分片
//! 走图片着色器，须在此补同一份灰度覆盖率校正，避免调低不透明度时字重突变。
use std::sync::LazyLock;
use windows::{
    Win32::Graphics::DirectWrite::{
        DWRITE_FACTORY_TYPE_SHARED, DWriteCreateFactory, IDWriteFactory, IDWriteRenderingParams1,
    },
    core::Interface,
};

#[derive(Default)]
struct Correction {
    gamma: [f32; 4],
    contrast: f32,
}

impl Correction {
    fn system() -> windows::core::Result<Self> {
        // SAFETY: Windows 负责创建并引用计数共享工厂和默认参数；查询全程保有
        // 接口且不修改参数。所有 COM 引用在本线程释放，进程快照只保存数值。
        unsafe {
            let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let params: IDWriteRenderingParams1 = factory.CreateRenderingParams()?.cast()?;
            Ok(Self {
                gamma: gpui::get_gamma_correction_ratios(params.GetGamma()),
                contrast: params.GetGrayscaleEnhancedContrast(),
            })
        }
    }

    fn table(&self, rgb: u32, opacity: f32) -> [u8; 256] {
        // 与 GPUI D3D11 灰度着色器一致。阴影自身的透明度乘在校正之后，
        // 整行用户透明度仍由 GPUI 提交图像时统一应用。
        let [b, g, r, _] = rgb.to_le_bytes();
        let luma = (0.30 * f32::from(r) + 0.59 * f32::from(g) + 0.11 * f32::from(b)) / 255.;
        let k = self.contrast * (4. * (0.75 - luma)).clamp(0., 1.);
        let [a, b, c, d] = self.gamma;
        let slope = a * luma + b;
        let intercept = c * luma + d;
        std::array::from_fn(|i| {
            let t = i as f32 * (k + 1.) / (255. + i as f32 * k);
            let corrected = t + t * (1. - t) * (t * slope + intercept);
            (corrected * opacity * 255.).round() as u8
        })
    }
}

pub(super) fn table(rgb: u32, opacity: f32) -> [u8; 256] {
    // 与 GPUI 一样只读取一次系统参数。不可读时保留原始蒙版和阴影透明度。
    static SYSTEM: LazyLock<Correction> =
        LazyLock::new(|| Correction::system().unwrap_or_default());
    SYSTEM.table(rgb, opacity)
}

#[cfg(test)]
pub(super) fn shader_reference(rgb: u32) -> [u8; 256] {
    // 独立按 GPUI 0.3 灰度片元的归一化采样顺序计算；禁用参数缺失时的回退。
    let Correction { gamma, contrast } = Correction::system().expect("DirectWrite 默认参数");
    let [b, g, r, _] = rgb.to_le_bytes().map(|v| f32::from(v) / 255.);
    let y = r * 0.30 + g * 0.59 + b * 0.11;
    let k = contrast * (4. * (0.75 - y)).clamp(0., 1.);
    std::array::from_fn(|i| {
        let sample = i as f32 / 255.;
        let a = sample * (k + 1.) / (sample * k + 1.);
        let correction = (gamma[0] * y + gamma[1]) * a + (gamma[2] * y + gamma[3]);
        ((a + a * (1. - a) * correction) * 255.).round() as u8
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn white_black_color_and_shadow_follow_grayscale_shader() {
        let correction = Correction {
            gamma: gpui::get_gamma_correction_ratios(2.2),
            contrast: 0.5,
        };
        // 固定输入按 GPUI 0.3 shaders.hlsl 灰度片元公式独立计算的 8-bit 结果。
        let samples = |rgb, opacity| {
            let table = correction.table(rgb, opacity);
            assert!(table.windows(2).all(|pair| pair[0] <= pair[1]));
            [0, 32, 64, 128, 192, 224, 255].map(|i| table[i])
        };
        assert_eq!(samples(0, 1.), [0, 23, 39, 81, 153, 201, 255]);
        assert_eq!(samples(0xffffff, 1.), [0, 74, 129, 195, 228, 241, 255]);
        assert_eq!(samples(0x169bdb, 1.), [0, 59, 95, 143, 192, 222, 255]);
        assert_eq!(samples(0, 0.32), [0, 7, 12, 26, 49, 64, 82]);
    }

    #[test]
    fn missing_rendering_parameters_preserve_original_coverage() {
        for rgb in [0, 0x169bdb, 0xffffff] {
            let table = Correction::default().table(rgb, 1.);
            assert_eq!(table, std::array::from_fn(|i| i as u8));
        }
    }
}
