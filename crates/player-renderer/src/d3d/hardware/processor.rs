use super::*;
use std::mem::ManuallyDrop;

pub(super) struct Processor {
    storage: [u32; 2],
    color: DXGI_COLOR_SPACE_TYPE,
    device: ID3D11VideoDevice,
    context: ID3D11VideoContext1,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    output: ID3D11VideoProcessorOutputView,
    texture: ID3D11Texture2D,
    inputs: Vec<Option<ID3D11VideoProcessorInputView>>,
    number: u32,
}

impl Processor {
    fn new(
        gpu: &Gpu,
        texture: &ID3D11Texture2D,
        storage: [u32; 2],
        color: DXGI_COLOR_SPACE_TYPE,
    ) -> Result<Self> {
        let device: ID3D11VideoDevice = gpu.device.cast()?;
        let context: ID3D11VideoContext1 = gpu.context.cast()?;
        // 单帧逐行模式，输入输出速率相同，禁用自动补帧、降噪等后处理。
        let rate = DXGI_RATIONAL {
            Numerator: 60,
            Denominator: 1,
        };
        let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            OutputFrameRate: rate,
            InputWidth: storage[0],
            InputHeight: storage[1],
            OutputWidth: gpu.size[0],
            OutputHeight: gpu.size[1],
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        };
        let output_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };
        let black = D3D11_VIDEO_COLOR {
            Anonymous: D3D11_VIDEO_COLOR_0 {
                RGBA: D3D11_VIDEO_COLOR_RGBA {
                    A: 1.,
                    ..Default::default()
                },
            },
        };
        // SAFETY: 所有对象均来自同一设备。输出视图持有交换链后缓冲，调整大小前清空。
        // 描述符和颜色数据在调用前初始化，各自的判别字段与联合体成员一致。
        let (enumerator, processor, output) = unsafe {
            let enumerator = device.CreateVideoProcessorEnumerator(&desc)?;
            let ext: ID3D11VideoProcessorEnumerator1 = enumerator.cast()?;
            if !ext
                .CheckVideoProcessorFormatConversion(
                    DXGI_FORMAT_NV12,
                    color,
                    DXGI_FORMAT_B8G8R8A8_UNORM,
                    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
                )?
                .as_bool()
            {
                bail!("驱动未声明支持 NV12 {color:?} 到 BGRA8 的转换");
            }
            let processor = device.CreateVideoProcessor(&enumerator, 0)?;
            let back: ID3D11Texture2D = gpu.swap.GetBuffer(0)?;
            let mut output = None;
            device.CreateVideoProcessorOutputView(
                &back,
                &enumerator,
                &output_desc,
                Some(&mut output),
            )?;
            context.VideoProcessorSetOutputColorSpace1(
                &processor,
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
            );
            context.VideoProcessorSetOutputBackgroundColor(&processor, false, &black);
            context.VideoProcessorSetStreamFrameFormat(
                &processor,
                0,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            );
            context.VideoProcessorSetStreamColorSpace1(&processor, 0, color);
            context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            (
                enumerator,
                processor,
                output.context("video output missing")?,
            )
        };
        Ok(Self {
            storage,
            color,
            device,
            context,
            enumerator,
            processor,
            output,
            texture: texture.clone(),
            inputs: Vec::new(),
            number: 0,
        })
    }

    fn input(&mut self, frame: &HardwareView<'_>) -> Result<ID3D11VideoProcessorInputView> {
        if self.texture.as_raw() != frame.texture.as_raw() {
            self.inputs.clear();
            self.texture = frame.texture.clone();
        }
        let index = frame.slice as usize;
        if self.inputs.len() <= index {
            self.inputs.resize_with(index + 1, || None);
        }
        let view = &mut self.inputs[index];
        if view.is_none() {
            let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                FourCC: 0,
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPIV {
                        MipSlice: 0,
                        ArraySlice: frame.slice,
                    },
                },
            };
            // SAFETY: 已检查数组边界、设备和唯一 mip 层，视图只缓存绑定信息，不代表帧租约。
            unsafe {
                self.device.CreateVideoProcessorInputView(
                    frame.texture,
                    &self.enumerator,
                    &desc,
                    Some(view),
                )?;
            }
        }
        view.clone().context("video input missing")
    }

    pub(super) fn process(
        cache: &mut Option<Self>,
        gpu: &Gpu,
        frame: &HardwareView<'_>,
        storage: [u32; 2],
        viewport: [f32; 4],
    ) -> Result<()> {
        let color = match (frame.matrix, frame.full_range) {
            (ColorMatrix::Bt601, false) => DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P601,
            (ColorMatrix::Bt601, true) => DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P601,
            (ColorMatrix::Bt709, false) => DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
            (ColorMatrix::Bt709, true) => DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P709,
        };
        let state = match cache {
            Some(p) if p.storage == storage && p.color == color => p,
            _ => cache.insert(Self::new(gpu, frame.texture, storage, color)?),
        };
        let [x, y] = frame.crop_origin;
        let src = RECT {
            left: x as i32,
            top: y as i32,
            right: (x + frame.size[0]) as i32,
            bottom: (y + frame.size[1]) as i32,
        };
        let [x, y, w, h] = viewport;
        let dst = RECT {
            left: x.round() as i32,
            top: y.round() as i32,
            right: (x + w).round() as i32,
            bottom: (y + h).round() as i32,
        };
        let stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: ManuallyDrop::new(Some(state.input(frame)?)),
            ..Default::default()
        };
        let ctx = &state.context;
        let vp = &state.processor;
        // SAFETY: 仅操作本处理器的流 0。调用期间输入视图和帧租约有效，矩形在有效范围，
        // 不提交前后参考帧。D3D11 多线程保护使该提交与解码器对上下文的操作串行。
        let result = unsafe {
            gpu.context.OMSetRenderTargets(None, None);
            ctx.VideoProcessorSetStreamSourceRect(vp, 0, true, Some(&src));
            ctx.VideoProcessorSetStreamDestRect(vp, 0, true, Some(&dst));
            ctx.VideoProcessorBlt(vp, &state.output, state.number, slice::from_ref(&stream))
        };
        // windows-rs 的结构字段为 ManuallyDrop，无论 Blt 成败都归还临时引用。
        drop(ManuallyDrop::into_inner(stream.pInputSurface));
        result.context("VideoProcessorBlt")?;
        state.number = state.number.wrapping_add(1);
        Ok(())
    }
}
