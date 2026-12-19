//! 软解帧从源平面直接上传到三个 R8 纹理。分辨率不变时只更新内容。

use super::*;
use player_core::{ColorMatrix, Plane};

const SOURCE: &[u8] = include_bytes!("yuv.hlsl");
type Params = [[f32; 4]; 5];

pub(super) struct Video {
    pub(super) display: [f32; 2],
    shader: PixelShader<5>,
    sampler: Option<ID3D11SamplerState>,
    planes: Textures,
    params: Params,
}

struct Textures {
    size: [u32; 2],
    resources: [ID3D11Texture2D; 3],
    views: [Option<ID3D11ShaderResourceView>; 3],
}

impl Textures {
    fn new(device: &ID3D11Device, frame: &Yuv420<'_>) -> Result<Self> {
        let mut views = [None, None, None];
        let mut create = |index: usize| -> Result<ID3D11Texture2D> {
            let plane = frame.planes[index];
            let desc = D3D11_TEXTURE2D_DESC {
                Width: plane.width(),
                Height: plane.height(),
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_R8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                ..Default::default()
            };
            let mut texture = None;
            // SAFETY: 描述符和输出槽在调用期间有效，视图和纹理来自同一设备。
            unsafe {
                device.CreateTexture2D(&desc, None, Some(&mut texture))?;
                let texture = texture.context("YUV texture missing")?;
                device.CreateShaderResourceView(&texture, None, Some(&mut views[index]))?;
                Ok(texture)
            }
        };
        Ok(Self {
            size: [frame.width, frame.height],
            resources: [create(0)?, create(1)?, create(2)?],
            views,
        })
    }
}

impl Video {
    fn new(device: &ID3D11Device, frame: &Yuv420<'_>) -> Result<Self> {
        let desc = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            ComparisonFunc: D3D11_COMPARISON_NEVER,
            MaxAnisotropy: 1,
            ..Default::default()
        };
        let mut sampler = None;
        // SAFETY: 只读取栈上描述符，采样器的引用由本对象持有。
        unsafe { device.CreateSamplerState(&desc, Some(&mut sampler))? };
        Ok(Self {
            display: [0.; 2],
            shader: PixelShader::new(device, SOURCE)?,
            sampler,
            planes: Textures::new(device, frame)?,
            params: [[0.; 4]; 5],
        })
    }

    pub(super) fn bind(&self, context: &ID3D11DeviceContext) {
        self.shader.bind(context, &self.params);
        // SAFETY: 三个视图与采样器均来自当前设备，绑定后由上下文持有直到解除绑定。
        unsafe {
            context.PSSetSamplers(0, Some(slice::from_ref(&self.sampler)));
            context.PSSetShaderResources(0, Some(&self.planes.views));
        }
    }
}

pub(super) fn upload(
    cache: &mut Option<Video>,
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    frame: &Yuv420<'_>,
) -> Result<()> {
    if !frame.validate() || frame.width.max(frame.height) > D3D11_REQ_TEXTURE2D_U_OR_V_DIMENSION {
        bail!("无效的 YUV420P 平面、尺寸或像素宽高比");
    }
    let video = match cache {
        Some(video) => video,
        None => cache.insert(Video::new(device, frame)?),
    };
    if video.planes.size != [frame.width, frame.height] {
        video.planes = Textures::new(device, frame)?;
    }

    for (texture, plane) in video.planes.resources.iter().zip(frame.planes) {
        // SAFETY: Plane 保证最低地址起的有效跨度和行距，validate 确认各平面与
        // 纹理尺寸一致。DXGI 只复制各行的有效字节。返回前已取得源数据副本，
        // 无需跨调用保留解码帧。负行距在着色器中按平面独立翻转。
        unsafe {
            context.UpdateSubresource(
                texture,
                0,
                None,
                plane.as_ptr().cast(),
                plane.stride().unsigned_abs(),
                0,
            );
        }
    }
    video.display = [
        frame.width as f32 * frame.sar[0] as f32,
        frame.height as f32 * frame.sar[1] as f32,
    ];
    video.params = parameters(frame);
    Ok(())
}

// R8_UNORM 的采样值已归一到 [0,1]。矩阵把码值范围展开和色度中点偏移合并在一起。
fn parameters(frame: &Yuv420<'_>) -> Params {
    let (kr, kb) = match frame.matrix {
        ColorMatrix::Bt601 => (0.299, 0.114),
        ColorMatrix::Bt709 => (0.2126, 0.0722),
    };
    let kg = 1. - kr - kb;
    let (luma, chroma, black) = if frame.full_range {
        (1., 1., 0.)
    } else {
        (255. / 219., 255. / 224., 16. / 219.)
    };
    let rv = 2. * (1. - kr) * chroma;
    let bu = 2. * (1. - kb) * chroma;
    let row = |u, v| [luma, u, v, -black - (u + v) * (128. / 255.)];
    let [y, u, v] = frame
        .planes
        .map(|p: Plane<'_>| if p.stride() < 0 { 1. } else { 0. });
    let cw = frame.planes[1].width() as f32;
    let ch = frame.planes[1].height() as f32;
    let scale = frame.height as f32 / (2. * ch);
    [
        row(0., rv),
        row(-kb * bu / kg, -kr * rv / kg),
        row(bu, 0.),
        // H.264 默认色度位置为左中。奇数尺寸下按实际色度纹理大小归一化。
        [y, u, v, 0.25 / cw],
        [
            1. - 2. * y,
            (1. - 2. * u) * scale,
            (1. - 2. * v) * scale,
            frame.width as f32 / (2. * cw),
        ],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compile_yuv() -> Result<()> {
        compile(SOURCE, s!("pixel"), s!("ps_5_0"))?;
        Ok(())
    }
}
