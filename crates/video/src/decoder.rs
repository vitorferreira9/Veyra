//! Decoder H.264 da Microsoft com aceleração DXVA/D3D11.

use veyra_core::Ticks;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Variant::VARIANT;
use windows::core::Interface;

use crate::{Context, Gpu, Result, VideoError, mf};

/// Imagem NV12 ainda no pool do decoder. Soltar devolve a superfície.
pub struct DecodedFrame {
    pub texture: ID3D11Texture2D,
    pub slice: u32,
    /// Área visível.
    pub size: (u32, u32),
    /// Tamanho da superfície, alinhado a macroblocos (1080 vira 1088).
    pub coded_size: (u32, u32),
    pub captured_at: Ticks,
    _sample: IMFSample,
}

pub struct H264Decoder {
    mft: IMFTransform,
    visible: (u32, u32),
}

impl H264Decoder {
    pub fn new(gpu: &Gpu) -> Result<Self> {
        mf::init_thread();
        let mft: IMFTransform =
            unsafe { CoCreateInstance(&CLSID_MSH264DecoderMFT, None, CLSCTX_INPROC_SERVER) }
                .context("CLSID_MSH264DecoderMFT")?;
        unsafe {
            let manager = mf::device_manager(gpu)?;
            mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)
                .context("SET_D3D_MANAGER (decoder)")?;
            // Sem isto o decoder segura um quadro (~17 ms a 60 FPS). Ele exige VT_UI4,
            // ao contrário do encoder, que usa VT_BOOL na mesma propriedade.
            let codec: ICodecAPI = mft.cast().context("ICodecAPI (decoder)")?;
            codec
                .SetValue(&CODECAPI_AVLowLatencyMode, &VARIANT::from(1u32))
                .context("modo de baixa latência do decoder")?;
            let input = MFCreateMediaType().context("MFCreateMediaType")?;
            input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).context("MAJOR_TYPE")?;
            input.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264).context("SUBTYPE")?;
            mft.SetInputType(0, &input, 0).context("SetInputType (decoder)")?;
        }
        let mut decoder = Self { mft, visible: (0, 0) };
        decoder.select_output()?;
        unsafe {
            decoder
                .mft
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
                .context("BEGIN_STREAMING (decoder)")?;
        }
        Ok(decoder)
    }

    fn select_output(&mut self) -> Result<()> {
        for index in 0.. {
            let media = unsafe { self.mft.GetOutputAvailableType(0, index) }
                .context("GetOutputAvailableType (decoder)")?;
            if unsafe { media.GetGUID(&MF_MT_SUBTYPE) }.context("SUBTYPE")? != MFVideoFormat_NV12 {
                continue;
            }
            unsafe { self.mft.SetOutputType(0, &media, 0) }.context("SetOutputType (decoder)")?;
            let coded = unsafe { media.GetUINT64(&MF_MT_FRAME_SIZE) }.map(mf::unpack).unwrap_or_default();
            self.visible = aperture(&media).unwrap_or(coded);
            return Ok(());
        }
        Err(VideoError::Missing("saída NV12 do decoder"))
    }

    /// Decodifica um quadro completo e entrega cada imagem resultante a `present`.
    pub fn decode(
        &mut self,
        data: &[u8],
        captured_at: Ticks,
        mut present: impl FnMut(DecodedFrame) -> Result<()>,
    ) -> Result<()> {
        let buffer =
            unsafe { MFCreateMemoryBuffer(data.len() as u32) }.context("MFCreateMemoryBuffer")?;
        unsafe {
            let mut target = std::ptr::null_mut();
            buffer.Lock(&mut target, None, None).context("Lock H.264")?;
            std::ptr::copy_nonoverlapping(data.as_ptr(), target, data.len());
            buffer.Unlock().context("Unlock H.264")?;
            buffer.SetCurrentLength(data.len() as u32).context("SetCurrentLength")?;
        }
        let sample = mf::sample_from(&buffer, captured_at, 0)?;
        match unsafe { self.mft.ProcessInput(0, &sample, 0) } {
            Err(e) if e.code() == MF_E_NOTACCEPTING => {
                self.drain(&mut present)?;
                unsafe { self.mft.ProcessInput(0, &sample, 0) }.context("ProcessInput (decoder)")?;
            }
            other => other.context("ProcessInput (decoder)")?,
        }
        self.drain(&mut present)
    }

    fn drain(&mut self, present: &mut impl FnMut(DecodedFrame) -> Result<()>) -> Result<()> {
        loop {
            match mf::process_output(&self.mft, None) {
                Ok(Some(sample)) => present(self.wrap(sample)?)?,
                Ok(None) => return Ok(()),
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => self.select_output()?,
                Err(source) => {
                    return Err(VideoError::Windows { context: "ProcessOutput (decoder)", source });
                }
            }
        }
    }

    fn wrap(&self, sample: IMFSample) -> Result<DecodedFrame> {
        unsafe {
            let buffer: IMFDXGIBuffer = sample
                .GetBufferByIndex(0)
                .and_then(|b| b.cast())
                .context("o decoder não está usando a GPU")?;
            let mut texture: Option<ID3D11Texture2D> = None;
            buffer
                .GetResource(&ID3D11Texture2D::IID, (&raw mut texture).cast())
                .context("IMFDXGIBuffer::GetResource")?;
            let texture = texture.context("textura decodificada")?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut desc);
            Ok(DecodedFrame {
                slice: buffer.GetSubresourceIndex().context("GetSubresourceIndex")?,
                texture,
                size: self.visible,
                coded_size: (desc.Width, desc.Height),
                captured_at: sample.GetSampleTime().context("GetSampleTime (decoder)")?,
                _sample: sample,
            })
        }
    }
}

fn aperture(media: &IMFMediaType) -> Option<(u32, u32)> {
    let mut area = MFVideoArea::default();
    let bytes = unsafe {
        std::slice::from_raw_parts_mut((&raw mut area).cast::<u8>(), size_of::<MFVideoArea>())
    };
    unsafe { media.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, bytes, None) }.ok()?;
    (area.Area.cx > 0 && area.Area.cy > 0).then_some((area.Area.cx as u32, area.Area.cy as u32))
}
