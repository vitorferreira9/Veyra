//! Encoder H.264 via Media Foundation.
//!
//! O MFT de hardware é a interface comum para AMD AMF, NVIDIA NVENC e Intel
//! Quick Sync, sem SDK de fabricante. Sem hardware, cai no encoder da Microsoft.

use std::collections::VecDeque;
use std::str::FromStr;
use std::sync::{Arc, Mutex, PoisonError};

use veyra_core::{EncodedFrame, TICKS_PER_SECOND, Ticks};
use veyra_platform::{Signal, now_ticks};
use windows::Win32::Foundation::{E_NOTIMPL, RECT};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_NV12;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Variant::VARIANT;
use windows::core::{Interface, PWSTR};

use crate::convert::{Converter, Direction, full_rect, letterbox};
use crate::{CapturedFrame, Context, Gpu, Result, VideoError, mf};

/// Texturas NV12 em rodízio. Precisa superar `MAX_IN_FLIGHT` com folga.
const RING: usize = 6;
/// Mais que isto dentro do encoder é fila, e fila é latência.
const MAX_IN_FLIGHT: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EncoderPreference {
    /// Hardware quando existir, software caso contrário.
    #[default]
    Auto,
    Hardware,
    Software,
}

impl FromStr for EncoderPreference {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "auto" => Ok(Self::Auto),
            "hardware" => Ok(Self::Hardware),
            "software" => Ok(Self::Software),
            _ => Err(format!("encoder desconhecido: {s}")),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct EncoderConfig {
    pub size: (u32, u32),
    pub fps: u32,
    pub bitrate: u32,
    pub preference: EncoderPreference,
}

#[derive(Default)]
struct EventState {
    needs_input: usize,
    has_output: usize,
    failure: Option<windows::core::Error>,
}

enum Mode {
    /// MFT assíncrono: uma thread repassa os eventos e dispara o sinal do laço.
    Hardware { events: Arc<Mutex<EventState>> },
    Software { staging: ID3D11Texture2D },
}

struct Slot {
    texture: ID3D11Texture2D,
    view: Option<ID3D11VideoProcessorOutputView>,
}

pub struct H264Encoder {
    gpu: Gpu,
    mft: IMFTransform,
    codec: ICodecAPI,
    mode: Mode,
    config: EncoderConfig,
    name: String,
    converter: Option<(Converter, (u32, u32))>,
    ring: Vec<Slot>,
    next_slot: usize,
    last_slot: Option<usize>,
    /// Imagem convertida que ainda não foi codificada.
    staged: Option<(usize, Ticks)>,
    /// (instante da captura, instante do envio ao encoder)
    in_flight: VecDeque<(Ticks, Ticks)>,
    force_keyframe: bool,
    sequence_header: Vec<u8>,
}

/// Quadro pronto e o tempo gasto dentro do encoder.
pub struct EncoderOutput {
    pub frame: EncodedFrame,
    pub encode_time: Ticks,
}

impl H264Encoder {
    /// `signal` dispara sempre que o encoder aceita entrada ou tem saída.
    pub fn new(gpu: &Gpu, config: EncoderConfig, signal: Signal) -> Result<Self> {
        if config.preference != EncoderPreference::Software {
            for (activate, name) in hardware_encoders(gpu)? {
                match Self::open_hardware(gpu, config, &activate, name.clone(), signal.clone()) {
                    Ok(encoder) => return Ok(encoder),
                    Err(error) => tracing::warn!(name, %error, "encoder de hardware recusado"),
                }
            }
            if config.preference == EncoderPreference::Hardware {
                return Err(VideoError::NoEncoder);
            }
        }
        Self::open_software(gpu, config)
    }

    fn open_hardware(
        gpu: &Gpu,
        config: EncoderConfig,
        activate: &IMFActivate,
        name: String,
        signal: Signal,
    ) -> Result<Self> {
        let mft: IMFTransform =
            unsafe { activate.ActivateObject() }.context("ActivateObject (encoder)")?;
        unsafe {
            let attributes = mft.GetAttributes().context("GetAttributes (encoder)")?;
            attributes
                .SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)
                .context("MF_TRANSFORM_ASYNC_UNLOCK")?;
            let manager = mf::device_manager(gpu)?;
            mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)
                .context("SET_D3D_MANAGER (encoder)")?;
        }
        let events = Arc::new(Mutex::new(EventState::default()));
        let mode = Mode::Hardware { events: Arc::clone(&events) };
        let encoder = Self::configure(gpu, mft, mode, config, name)?;
        let generator: IMFMediaEventGenerator =
            encoder.mft.cast().context("IMFMediaEventGenerator")?;
        spawn_event_pump(generator, events, signal);
        encoder.begin()?;
        Ok(encoder)
    }

    fn open_software(gpu: &Gpu, config: EncoderConfig) -> Result<Self> {
        let mft: IMFTransform = unsafe {
            windows::Win32::System::Com::CoCreateInstance(
                &CLSID_MSH264EncoderMFT,
                None,
                windows::Win32::System::Com::CLSCTX_INPROC_SERVER,
            )
        }
        .context("CLSID_MSH264EncoderMFT")?;
        let staging = gpu.texture(config.size, DXGI_FORMAT_NV12, D3D11_BIND_FLAG(0), true)?;
        let name = "Microsoft H264 Encoder MFT (software)".to_owned();
        let encoder = Self::configure(gpu, mft, Mode::Software { staging }, config, name)?;
        encoder.begin()?;
        Ok(encoder)
    }

    fn configure(
        gpu: &Gpu,
        mft: IMFTransform,
        mode: Mode,
        config: EncoderConfig,
        name: String,
    ) -> Result<Self> {
        let codec: ICodecAPI = mft.cast().context("ICodecAPI")?;
        let set = |name, property, value| mf::try_set(&codec, name, property, value);
        set("LowLatency", &CODECAPI_AVLowLatencyMode, VARIANT::from(true));
        set(
            "RateControl",
            &CODECAPI_AVEncCommonRateControlMode,
            VARIANT::from(eAVEncCommonRateControlMode_CBR.0 as u32),
        );
        set("MeanBitRate", &CODECAPI_AVEncCommonMeanBitRate, VARIANT::from(config.bitrate));
        set("BPictures", &CODECAPI_AVEncMPVDefaultBPictureCount, VARIANT::from(0u32));

        let output = mf::video_type(&MFVideoFormat_H264, config.size, config.fps)?;
        unsafe {
            output.SetUINT32(&MF_MT_AVG_BITRATE, config.bitrate).context("MF_MT_AVG_BITRATE")?;
            output
                .SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)
                .context("MF_MT_MPEG2_PROFILE")?;
            set_bt709(&output)?;
            mft.SetOutputType(0, &output, 0).context("SetOutputType (encoder)")?;
            let input = mf::video_type(&MFVideoFormat_NV12, config.size, config.fps)?;
            set_bt709(&input)?;
            mft.SetInputType(0, &input, 0).context("SetInputType (encoder)")?;
        }
        // Keyframes só sob demanda: um IDR periódico causa picos de bitrate sem necessidade.
        set("GOPSize", &CODECAPI_AVEncMPVGOPSize, VARIANT::from(u32::from(u16::MAX)));

        // Encoders e processadores de vídeo diferem nas flags que aceitam.
        let bind = D3D11_BIND_RENDER_TARGET | D3D11_BIND_VIDEO_ENCODER;
        let allocate = |bind| {
            (0..RING)
                .map(|_| {
                    let texture = gpu.texture(config.size, DXGI_FORMAT_NV12, bind, false)?;
                    Ok(Slot { texture, view: None })
                })
                .collect::<Result<Vec<_>>>()
        };
        let ring = allocate(bind).or_else(|_| allocate(D3D11_BIND_RENDER_TARGET))?;

        Ok(Self {
            gpu: gpu.clone(),
            mft,
            codec,
            mode,
            config,
            name,
            converter: None,
            ring,
            next_slot: 0,
            last_slot: None,
            staged: None,
            in_flight: VecDeque::with_capacity(MAX_IN_FLIGHT + 1),
            force_keyframe: true,
            sequence_header: Vec::new(),
        })
    }

    fn begin(&self) -> Result<()> {
        unsafe {
            self.mft
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
                .context("BEGIN_STREAMING")?;
            self.mft
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
                .context("START_OF_STREAM")
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn is_hardware(&self) -> bool {
        matches!(self.mode, Mode::Hardware { .. })
    }

    /// Pode receber um quadro sem criar fila interna.
    pub fn is_ready(&self) -> bool {
        self.in_flight.len() < MAX_IN_FLIGHT
            && match &self.mode {
                Mode::Hardware { events } => lock(events).needs_input > 0,
                Mode::Software { .. } => true,
            }
    }

    pub fn request_keyframe(&mut self) {
        self.force_keyframe = true;
    }

    pub fn keyframe_pending(&self) -> bool {
        self.force_keyframe
    }

    pub fn set_bitrate(&mut self, bitrate: u32) {
        if bitrate != self.config.bitrate
            && mf::try_set(
                &self.codec,
                "MeanBitRate",
                &CODECAPI_AVEncCommonMeanBitRate,
                VARIANT::from(bitrate),
            )
        {
            self.config.bitrate = bitrate;
        }
    }

    /// Converte e envia um quadro capturado. Só chame com [`Self::is_ready`].
    pub fn submit(&mut self, frame: &CapturedFrame) -> Result<()> {
        self.submit_texture(&frame.texture, frame.size, frame.captured_at)
    }

    /// Igual a [`Self::submit`], para uma textura BGRA qualquer do mesmo dispositivo.
    pub fn submit_texture(
        &mut self,
        texture: &ID3D11Texture2D,
        size: (u32, u32),
        captured_at: Ticks,
    ) -> Result<()> {
        self.stage_texture(texture, size, captured_at)?;
        self.encode_staged().map(|_| ())
    }

    /// Converte e guarda um quadro sem codificar. Um novo substitui o guardado.
    pub fn stage(&mut self, frame: &CapturedFrame) -> Result<()> {
        self.stage_texture(&frame.texture, frame.size, frame.captured_at)
    }

    pub fn has_staged(&self) -> bool {
        self.staged.is_some()
    }

    /// Codifica o quadro guardado, se houver. Só chame com [`Self::is_ready`].
    pub fn encode_staged(&mut self) -> Result<bool> {
        match self.staged.take() {
            Some((index, captured_at)) => self.encode_slot(index, captured_at).map(|()| true),
            None => Ok(false),
        }
    }

    /// Desde quando o encoder deve um resultado. `None` se não há nada dentro dele.
    pub fn waiting_since(&self) -> Option<Ticks> {
        self.in_flight.front().map(|(_, submitted)| *submitted)
    }

    fn stage_texture(
        &mut self,
        texture: &ID3D11Texture2D,
        size: (u32, u32),
        captured_at: Ticks,
    ) -> Result<()> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { texture.GetDesc(&mut desc) };
        let input = (desc.Width, desc.Height);
        if self.converter.as_ref().is_none_or(|(_, current)| *current != input) {
            let converter =
                Converter::new(&self.gpu, input, self.config.size, Direction::RgbToVideo)?;
            for slot in &mut self.ring {
                slot.view = Some(converter.output_view(&slot.texture)?);
            }
            self.converter = Some((converter, input));
        }
        // Reusar a vaga guardada impede que várias trocas alcancem uma em codificação.
        let index = match self.staged {
            Some((index, _)) => index,
            None => {
                let index = self.next_slot;
                self.next_slot = (index + 1) % RING;
                index
            }
        };
        let slot = &self.ring[index];
        let (converter, _) = self.converter.as_mut().context("conversor")?;
        let view = slot.view.as_ref().context("view do encoder")?;
        converter.convert(texture, 0, full_rect(size), view, even(letterbox(size, self.config.size)))?;
        self.staged = Some((index, captured_at));
        Ok(())
    }

    /// Reenvia a última imagem. Refina a qualidade e atende keyframes com a tela parada.
    pub fn resubmit(&mut self, now: Ticks) -> Result<bool> {
        match self.last_slot {
            Some(index) => self.encode_slot(index, now).map(|()| true),
            None => Ok(false),
        }
    }

    fn encode_slot(&mut self, index: usize, captured_at: Ticks) -> Result<()> {
        if std::mem::take(&mut self.force_keyframe) {
            mf::try_set(
                &self.codec,
                "ForceKeyFrame",
                &CODECAPI_AVEncVideoForceKeyFrame,
                VARIANT::from(1u32),
            );
        }
        let texture = &self.ring[index].texture;
        let buffer = match &self.mode {
            Mode::Hardware { events } => {
                let mut events = lock(events);
                events.needs_input = events.needs_input.saturating_sub(1);
                drop(events);
                let buffer = unsafe {
                    MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, texture, 0, false)
                }
                .context("MFCreateDXGISurfaceBuffer")?;
                // Alguns MFTs recusam buffers com comprimento zero.
                let length = self.config.size.0 * self.config.size.1 * 3 / 2;
                unsafe { buffer.SetCurrentLength(length) }.context("SetCurrentLength")?;
                buffer
            }
            Mode::Software { staging } => self.read_back(texture, staging)?,
        };
        let duration = TICKS_PER_SECOND / i64::from(self.config.fps);
        let sample = mf::sample_from(&buffer, captured_at, duration)?;
        unsafe { self.mft.ProcessInput(0, &sample, 0) }.context("ProcessInput (encoder)")?;
        self.in_flight.push_back((captured_at, now_ticks()));
        self.last_slot = Some(index);
        Ok(())
    }

    /// Única cópia GPU para CPU do projeto, exclusiva do encoder por software.
    fn read_back(&self, texture: &ID3D11Texture2D, staging: &ID3D11Texture2D) -> Result<IMFMediaBuffer> {
        let (width, height) = (self.config.size.0 as usize, self.config.size.1 as usize);
        let rows = height * 3 / 2;
        let buffer =
            unsafe { MFCreateMemoryBuffer((width * rows) as u32) }.context("MFCreateMemoryBuffer")?;
        let context = &self.gpu.context;
        unsafe {
            context.CopyResource(staging, texture);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut map)).context("Map NV12")?;
            let mut target = std::ptr::null_mut();
            let locked = buffer.Lock(&mut target, None, None);
            if locked.is_ok() {
                for row in 0..rows {
                    let source = map.pData.cast::<u8>().add(row * map.RowPitch as usize);
                    std::ptr::copy_nonoverlapping(source, target.add(row * width), width);
                }
            }
            context.Unmap(staging, 0);
            locked.context("Lock NV12")?;
            buffer.Unlock().context("Unlock NV12")?;
            buffer.SetCurrentLength((width * rows) as u32).context("SetCurrentLength")?;
        }
        Ok(buffer)
    }

    /// Retira um quadro codificado, se houver.
    pub fn poll(&mut self) -> Result<Option<EncoderOutput>> {
        let provided = match &self.mode {
            Mode::Hardware { events } => {
                let mut events = lock(events);
                if let Some(source) = events.failure.take() {
                    return Err(VideoError::Windows { context: "encoder", source });
                }
                if events.has_output == 0 {
                    return Ok(None);
                }
                events.has_output -= 1;
                None
            }
            Mode::Software { .. } => {
                let info = unsafe { self.mft.GetOutputStreamInfo(0) }.context("GetOutputStreamInfo")?;
                let buffer = unsafe { MFCreateMemoryBuffer(info.cbSize.max(1 << 20)) }
                    .context("MFCreateMemoryBuffer")?;
                Some(mf::sample_from(&buffer, 0, 0)?)
            }
        };
        match mf::process_output(&self.mft, provided) {
            Ok(Some(sample)) => self.finish(&sample).map(Some),
            Ok(None) => Ok(None),
            Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => Ok(None),
            Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                let media = unsafe { self.mft.GetOutputAvailableType(0, 0) }
                    .context("GetOutputAvailableType (encoder)")?;
                unsafe { self.mft.SetOutputType(0, &media, 0) }
                    .context("SetOutputType (mudança de formato)")?;
                Ok(None)
            }
            Err(source) => Err(VideoError::Windows { context: "ProcessOutput (encoder)", source }),
        }
    }

    fn finish(&mut self, sample: &IMFSample) -> Result<EncoderOutput> {
        let captured_at = unsafe { sample.GetSampleTime() }.context("GetSampleTime")?;
        let buffer = unsafe { sample.ConvertToContiguousBuffer() }.context("ConvertToContiguousBuffer")?;
        let submitted = self.in_flight.pop_front().map_or(captured_at, |(_, at)| at);
        if self.sequence_header.is_empty() {
            self.sequence_header = self.read_sequence_header();
        }
        let header = &self.sequence_header;
        let (data, keyframe) = mf::with_bytes(&buffer, |bytes| {
            let bytes = without_filler(bytes);
            let units = NalSummary::scan(bytes);
            let data: Arc<[u8]> = if units.idr && !units.sps && !header.is_empty() {
                // Todo IDR precisa ser decodificável sozinho por quem acabou de entrar.
                [header.as_slice(), bytes].concat().into()
            } else {
                bytes.into()
            };
            (data, units.idr)
        })?;
        Ok(EncoderOutput {
            frame: EncodedFrame { data, captured_at, keyframe },
            encode_time: now_ticks() - submitted,
        })
    }

    fn read_sequence_header(&self) -> Vec<u8> {
        unsafe {
            let Ok(media) = self.mft.GetOutputCurrentType(0) else { return Vec::new() };
            let Ok(size) = media.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER) else { return Vec::new() };
            let mut blob = vec![0; size as usize];
            match media.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut blob, None) {
                Ok(()) => blob,
                Err(_) => Vec::new(),
            }
        }
    }
}

impl Drop for H264Encoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            // Encerra a fila de eventos, o que libera a thread de `spawn_event_pump`.
            if let Ok(shutdown) = self.mft.cast::<IMFShutdown>() {
                let _ = shutdown.Shutdown();
            }
        }
    }
}

fn lock(events: &Mutex<EventState>) -> std::sync::MutexGuard<'_, EventState> {
    events.lock().unwrap_or_else(PoisonError::into_inner)
}

/// O NV12 tem croma 2x2, então as bordas do letterbox precisam ser pares.
fn even(r: RECT) -> RECT {
    RECT { left: r.left & !1, top: r.top & !1, right: (r.right + 1) & !1, bottom: (r.bottom + 1) & !1 }
}

fn set_bt709(media: &IMFMediaType) -> Result<()> {
    unsafe {
        (|| {
            media.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
            media.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
            media.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
            media.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)
        })()
        .context("BT.709")
    }
}

/// Encoders H.264 de hardware da mesma GPU, na ordem de preferência do Windows.
pub fn hardware_encoders(gpu: &Gpu) -> Result<Vec<(IMFActivate, String)>> {
    let input = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_NV12,
    };
    let output = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_H264,
    };
    let mut attributes = None;
    unsafe { MFCreateAttributes(&mut attributes, 1) }.context("MFCreateAttributes")?;
    let attributes: IMFAttributes = attributes.context("IMFAttributes")?;
    let luid = gpu.adapter_luid;
    let mut bytes = [0u8; 8];
    bytes[..4].copy_from_slice(&luid.LowPart.to_ne_bytes());
    bytes[4..].copy_from_slice(&luid.HighPart.to_ne_bytes());
    unsafe { attributes.SetBlob(&MFT_ENUM_ADAPTER_LUID, &bytes) }.context("ADAPTER_LUID")?;

    let (mut list, mut count) = (std::ptr::null_mut::<Option<IMFActivate>>(), 0);
    unsafe {
        MFTEnum2(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(&input),
            Some(&output),
            &attributes,
            &mut list,
            &mut count,
        )
    }
    .context("MFTEnum2")?;
    let mut found = Vec::new();
    if !list.is_null() {
        for index in 0..count as usize {
            // Cada entrada transfere uma referência para nós. O array é liberado depois.
            if let Some(activate) = unsafe { std::ptr::read(list.add(index)) } {
                let name = friendly_name(&activate);
                found.push((activate, name));
            }
        }
        unsafe { CoTaskMemFree(Some(list.cast())) };
    }
    Ok(found)
}

fn friendly_name(activate: &IMFActivate) -> String {
    let (mut text, mut length) = (PWSTR::null(), 0);
    unsafe {
        match activate.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut text, &mut length) {
            Ok(()) => {
                let name = text.to_string().unwrap_or_default();
                CoTaskMemFree(Some(text.0.cast()));
                name
            }
            Err(_) => "encoder de hardware".to_owned(),
        }
    }
}

struct SendGenerator(IMFMediaEventGenerator);
// MFTs assíncronos são free-threaded por contrato.
unsafe impl Send for SendGenerator {}

fn spawn_event_pump(generator: IMFMediaEventGenerator, events: Arc<Mutex<EventState>>, signal: Signal) {
    let generator = SendGenerator(generator);
    std::thread::Builder::new()
        .name("veyra-encoder-events".into())
        .spawn(move || {
            mf::init_thread();
            let generator = generator;
            loop {
                let next = unsafe { generator.0.GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0)) }
                    .and_then(|event| unsafe { Ok((event.GetType()?, event.GetStatus()?)) });
                let mut state = lock(&events);
                match next {
                    Ok((_, status)) if status.is_err() => state.failure = Some(status.into()),
                    Ok((kind, _)) if kind == METransformNeedInput.0 as u32 => state.needs_input += 1,
                    Ok((kind, _)) if kind == METransformHaveOutput.0 as u32 => state.has_output += 1,
                    Ok(_) => {}
                    Err(error) => {
                        if error.code() != MF_E_SHUTDOWN && error.code() != E_NOTIMPL {
                            state.failure = Some(error);
                        }
                        drop(state);
                        signal.set();
                        return;
                    }
                }
                drop(state);
                signal.set();
            }
        })
        .expect("criar a thread de eventos do encoder");
}

/// Remove NALs de preenchimento (tipo 12) do fim do quadro.
///
/// O encoder da AMD completa o CBR com eles. Além de gastar banda à toa, fazem o
/// decoder da Microsoft reter um quadro inteiro. O conteúdo é só 0xFF e um 0x80
/// final, então basta andar para trás, sem varrer o quadro.
fn without_filler(mut data: &[u8]) -> &[u8] {
    while let Some(body) = data.strip_suffix(&[0x80]) {
        let padding = body.iter().rev().take_while(|&&b| b == 0xff).count();
        let Some(rest) = body[..body.len() - padding].strip_suffix(&[0, 0, 1, 12]) else { break };
        data = rest.strip_suffix(&[0]).unwrap_or(rest);
    }
    data
}

#[derive(Debug, Default, PartialEq, Eq)]
struct NalSummary {
    idr: bool,
    sps: bool,
}

impl NalSummary {
    /// Procura start codes Annex B e para no primeiro slice.
    fn scan(data: &[u8]) -> Self {
        let mut found = Self::default();
        let mut i = 0;
        while i + 3 < data.len() {
            if data[i..i + 3] == [0, 0, 1] {
                match data[i + 3] & 0x1f {
                    5 => {
                        found.idr = true;
                        break;
                    }
                    1 => break,
                    7 => found.sps = true,
                    _ => {}
                }
                i += 4;
            } else {
                i += 1;
            }
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_only_trailing_filler() {
        let slice = [0, 0, 0, 1, 0x41, 7, 0xff, 0x80];
        let filler = [0, 0, 0, 1, 12, 0xff, 0xff, 0xff, 0x80];
        let empty_filler = [0, 0, 1, 12, 0x80];
        assert_eq!(without_filler(&[&slice[..], &filler, &empty_filler].concat()), slice);
        assert_eq!(without_filler(&slice), slice, "um slice que termina em FF 80 não é filler");
        assert!(without_filler(&[]).is_empty());
    }

    #[test]
    fn recognizes_keyframes_in_annex_b() {
        let idr = [0, 0, 0, 1, 0x67, 1, 0, 0, 0, 1, 0x68, 2, 0, 0, 1, 0x65, 3];
        assert_eq!(NalSummary::scan(&idr), NalSummary { idr: true, sps: true });
        let delta = [0, 0, 0, 1, 0x09, 0xf0, 0, 0, 0, 1, 0x41, 9, 9];
        assert_eq!(NalSummary::scan(&delta), NalSummary::default());
        assert_eq!(NalSummary::scan(&[]), NalSummary::default());
    }
}
