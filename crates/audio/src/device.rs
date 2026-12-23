//! Abertura dos dispositivos de som. Todos usam 48 kHz, estéreo, `f32`.

use std::mem::ManuallyDrop;
use std::sync::mpsc::{SyncSender, sync_channel};
use std::time::Duration;

use veyra_core::playout::{CHANNELS, SAMPLE_RATE};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
};
use windows::Win32::System::Com::{BLOB, COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Variant::VT_BLOB;
use windows::core::{Interface, PCWSTR, Ref, implement};

use crate::{AudioError, Context, Result};

const ACTIVATION_TIMEOUT: Duration = Duration::from_secs(5);
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;

/// COM multithread na thread atual, exigido por tudo neste módulo.
pub struct Com(());

impl Com {
    pub fn enter() -> Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok().context("CoInitializeEx")?;
        Ok(Self(()))
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

pub fn format() -> WAVEFORMATEX {
    let block = (CHANNELS * size_of::<f32>()) as u16;
    WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
        nChannels: CHANNELS as u16,
        nSamplesPerSec: SAMPLE_RATE as u32,
        nAvgBytesPerSec: SAMPLE_RATE as u32 * u32::from(block),
        nBlockAlign: block,
        wBitsPerSample: 32,
        cbSize: 0,
    }
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Completed(SyncSender<()>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Completed_Impl {
    fn ActivateCompleted(
        &self,
        _: Ref<'_, IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        let _ = self.0.try_send(());
        Ok(())
    }
}

pub fn activate(path: PCWSTR, params: Option<&AUDIOCLIENT_ACTIVATION_PARAMS>) -> Result<IAudioClient> {
    // `ManuallyDrop` porque PROPVARIANT tentaria liberar o blob, que é só emprestado.
    let variant = params.map(|params| {
        ManuallyDrop::new(PROPVARIANT {
            Anonymous: PROPVARIANT_0 {
                Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                    vt: VT_BLOB,
                    wReserved1: 0,
                    wReserved2: 0,
                    wReserved3: 0,
                    Anonymous: PROPVARIANT_0_0_0 {
                        blob: BLOB {
                            cbSize: size_of_val(params) as u32,
                            pBlobData: std::ptr::from_ref(params).cast_mut().cast(),
                        },
                    },
                }),
            },
        })
    });
    let (sender, done) = sync_channel(1);
    let handler: IActivateAudioInterfaceCompletionHandler = Completed(sender).into();
    let variant = variant.as_ref().map(|v| std::ptr::from_ref::<PROPVARIANT>(v));
    let operation = unsafe { ActivateAudioInterfaceAsync(path, &IAudioClient::IID, variant, &handler) }
        .context("ActivateAudioInterfaceAsync")?;
    done.recv_timeout(ACTIVATION_TIMEOUT).map_err(|_| AudioError::Timeout)?;
    let (mut status, mut client) = (windows::core::HRESULT(0), None);
    unsafe { operation.GetActivateResult(&mut status, &mut client) }.context("GetActivateResult")?;
    status.ok().context("abrir o som")?;
    client
        .ok_or(AudioError::Timeout)
        .and_then(|c: windows::core::IUnknown| c.cast().context("IAudioClient"))
}
