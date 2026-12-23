//! Utilitários de Media Foundation comuns ao encoder e ao decoder.

use std::mem::ManuallyDrop;

use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::Variant::VARIANT;
use windows::core::GUID;

use crate::{Context, Gpu, Result};

/// Mantém COM e Media Foundation iniciados. Crie um por processo, antes do pipeline.
pub struct MediaRuntime(());

impl MediaRuntime {
    pub fn start() -> Result<Self> {
        init_thread();
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) }.context("MFStartup")?;
        Ok(Self(()))
    }
}

impl Drop for MediaRuntime {
    fn drop(&mut self) {
        let _ = unsafe { MFShutdown() };
    }
}

/// Entra no apartamento multithread. Repetir na mesma thread é inofensivo.
pub fn init_thread() {
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
}

pub fn device_manager(gpu: &Gpu) -> Result<IMFDXGIDeviceManager> {
    let (mut token, mut manager) = (0, None);
    unsafe { MFCreateDXGIDeviceManager(&mut token, &mut manager) }
        .context("MFCreateDXGIDeviceManager")?;
    let manager: IMFDXGIDeviceManager = manager.context("IMFDXGIDeviceManager")?;
    unsafe { manager.ResetDevice(&gpu.device, token) }.context("ResetDevice")?;
    Ok(manager)
}

pub fn pack(high: u32, low: u32) -> u64 {
    (u64::from(high) << 32) | u64::from(low)
}

pub fn unpack(value: u64) -> (u32, u32) {
    ((value >> 32) as u32, value as u32)
}

pub fn video_type(subtype: &GUID, size: (u32, u32), fps: u32) -> Result<IMFMediaType> {
    unsafe {
        let media = MFCreateMediaType().context("MFCreateMediaType")?;
        (|| {
            media.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            media.SetGUID(&MF_MT_SUBTYPE, subtype)?;
            media.SetUINT64(&MF_MT_FRAME_SIZE, pack(size.0, size.1))?;
            media.SetUINT64(&MF_MT_FRAME_RATE, pack(fps, 1))?;
            media.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
            media.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
        })()
        .context("tipo de mídia")?;
        Ok(media)
    }
}

/// Ajusta uma propriedade opcional do codec. Drivers variam, então falhar é só registrado.
pub fn try_set(codec: &ICodecAPI, name: &str, property: &GUID, value: VARIANT) -> bool {
    match unsafe { codec.SetValue(property, &value) } {
        Ok(()) => true,
        Err(error) => {
            tracing::debug!(name, %error, "propriedade recusada pelo codec");
            false
        }
    }
}

/// `ProcessOutput` cuidando das referências `ManuallyDrop` da binding.
pub fn process_output(
    mft: &IMFTransform,
    sample: Option<IMFSample>,
) -> windows::core::Result<Option<IMFSample>> {
    let mut buffers = [MFT_OUTPUT_DATA_BUFFER {
        pSample: ManuallyDrop::new(sample),
        ..Default::default()
    }];
    let mut status = 0;
    let result = unsafe { mft.ProcessOutput(0, &mut buffers, &mut status) };
    let [buffer] = &mut buffers;
    let (sample, events) = unsafe {
        (ManuallyDrop::take(&mut buffer.pSample), ManuallyDrop::take(&mut buffer.pEvents))
    };
    drop(events);
    result.map(|()| sample)
}

pub fn sample_from(buffer: &IMFMediaBuffer, time: i64, duration: i64) -> Result<IMFSample> {
    unsafe {
        let sample = MFCreateSample().context("MFCreateSample")?;
        sample.AddBuffer(buffer).context("AddBuffer")?;
        sample.SetSampleTime(time).context("SetSampleTime")?;
        sample.SetSampleDuration(duration).context("SetSampleDuration")?;
        Ok(sample)
    }
}

/// Entrega os bytes contíguos do buffer a `read`.
pub fn with_bytes<T>(buffer: &IMFMediaBuffer, read: impl FnOnce(&[u8]) -> T) -> Result<T> {
    let (mut data, mut length) = (std::ptr::null_mut(), 0);
    unsafe {
        buffer.Lock(&mut data, None, Some(&mut length)).context("IMFMediaBuffer::Lock")?;
        let value = read(std::slice::from_raw_parts(data, length as usize));
        buffer.Unlock().context("IMFMediaBuffer::Unlock")?;
        Ok(value)
    }
}
