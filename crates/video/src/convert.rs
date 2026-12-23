//! Conversão de cor e escala pelo processador de vídeo da GPU.

use std::mem::ManuallyDrop;

use windows::Win32::Foundation::RECT;
pub use windows::Win32::Foundation::RECT as Rect;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

use crate::{Context, Gpu, Result};

/// Limite do cache de views. As fontes (WGC, decoder) reciclam poucas texturas.
const MAX_CACHED_INPUTS: usize = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// Tela (RGB completo) para o encoder (BT.709 limitado).
    RgbToVideo,
    /// Decoder (BT.709 limitado) para a janela (RGB completo).
    VideoToRgb,
}

pub struct Converter {
    device: ID3D11VideoDevice,
    context: ID3D11VideoContext1,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    inputs: Vec<(usize, u32, ID3D11VideoProcessorInputView)>,
}

impl Converter {
    pub fn new(gpu: &Gpu, input: (u32, u32), output: (u32, u32), direction: Direction) -> Result<Self> {
        let device: ID3D11VideoDevice = gpu.device.cast().context("ID3D11VideoDevice")?;
        let context: ID3D11VideoContext1 = gpu.context.cast().context("ID3D11VideoContext1")?;
        let rate = DXGI_RATIONAL { Numerator: 60, Denominator: 1 };
        let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: input.0,
            InputHeight: input.1,
            OutputFrameRate: rate,
            OutputWidth: output.0,
            OutputHeight: output.1,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        };
        let rgb = DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709;
        let video = DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709;
        let (from, to) = match direction {
            Direction::RgbToVideo => (rgb, video),
            Direction::VideoToRgb => (video, rgb),
        };
        unsafe {
            let enumerator = device
                .CreateVideoProcessorEnumerator(&desc)
                .context("CreateVideoProcessorEnumerator")?;
            let processor =
                device.CreateVideoProcessor(&enumerator, 0).context("CreateVideoProcessor")?;
            // Sem isto o driver pode aplicar "melhorias" que custam GPU e alteram a cor.
            context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            context.VideoProcessorSetStreamFrameFormat(
                &processor,
                0,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            );
            context.VideoProcessorSetStreamColorSpace1(&processor, 0, from);
            context.VideoProcessorSetOutputColorSpace1(&processor, to);
            Ok(Self { device, context, enumerator, processor, inputs: Vec::new() })
        }
    }

    pub fn output_view(&self, texture: &ID3D11Texture2D) -> Result<ID3D11VideoProcessorOutputView> {
        let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };
        let mut view = None;
        unsafe {
            self.device.CreateVideoProcessorOutputView(
                texture,
                &self.enumerator,
                &desc,
                Some(&mut view),
            )
        }
        .context("CreateVideoProcessorOutputView")?;
        view.context("ID3D11VideoProcessorOutputView")
    }

    fn input_view(&mut self, texture: &ID3D11Texture2D, slice: u32) -> Result<ID3D11VideoProcessorInputView> {
        // A view mantém a textura viva, então o ponteiro não é reutilizado enquanto está no cache.
        let key = texture.as_raw() as usize;
        if let Some((_, _, view)) = self.inputs.iter().find(|(t, s, _)| (*t, *s) == (key, slice)) {
            return Ok(view.clone());
        }
        let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: slice },
            },
        };
        let mut view = None;
        unsafe {
            self.device.CreateVideoProcessorInputView(
                texture,
                &self.enumerator,
                &desc,
                Some(&mut view),
            )
        }
        .context("CreateVideoProcessorInputView")?;
        let view: ID3D11VideoProcessorInputView = view.context("ID3D11VideoProcessorInputView")?;
        if self.inputs.len() >= MAX_CACHED_INPUTS {
            self.inputs.clear();
        }
        self.inputs.push((key, slice, view.clone()));
        Ok(view)
    }

    /// Desenha `source` de `texture` em `target`. O resto da saída fica preto.
    pub fn convert(
        &mut self,
        texture: &ID3D11Texture2D,
        slice: u32,
        source: RECT,
        output: &ID3D11VideoProcessorOutputView,
        target: RECT,
    ) -> Result<()> {
        let input = self.input_view(texture, slice)?;
        let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: ManuallyDrop::new(Some(input)),
            ..Default::default()
        };
        let result = unsafe {
            self.context.VideoProcessorSetStreamSourceRect(&self.processor, 0, true, Some(&source));
            self.context.VideoProcessorSetStreamDestRect(&self.processor, 0, true, Some(&target));
            self.context.VideoProcessorBlt(
                &self.processor,
                output,
                0,
                std::slice::from_ref(&stream),
            )
        };
        // O campo é ManuallyDrop na binding: a referência precisa ser solta aqui.
        unsafe { ManuallyDrop::drop(&mut stream.pInputSurface) };
        result.context("VideoProcessorBlt")
    }
}

pub fn full_rect(size: (u32, u32)) -> RECT {
    RECT { left: 0, top: 0, right: size.0 as i32, bottom: size.1 as i32 }
}

/// Maior retângulo centralizado em `outer` com a proporção de `inner`.
pub fn letterbox(inner: (u32, u32), outer: (u32, u32)) -> RECT {
    let (iw, ih) = (f64::from(inner.0.max(1)), f64::from(inner.1.max(1)));
    let (ow, oh) = (f64::from(outer.0), f64::from(outer.1));
    let scale = (ow / iw).min(oh / ih);
    let (w, h) = ((iw * scale).round() as i32, (ih * scale).round() as i32);
    let (left, top) = ((outer.0 as i32 - w) / 2, (outer.1 as i32 - h) / 2);
    RECT { left, top, right: left + w, bottom: top + h }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letterbox_centers_and_preserves_aspect() {
        let r = letterbox((1920, 1080), (1000, 1000));
        assert_eq!((r.left, r.right), (0, 1000));
        assert_eq!((r.bottom - r.top, r.top), (563, 218));
        let same = letterbox((1920, 1080), (1920, 1080));
        assert_eq!((same.left, same.top, same.right, same.bottom), (0, 0, 1920, 1080));
    }
}
