//! Saída de som. Segue o dispositivo padrão do Windows quando ele muda.

use veyra_core::playout::{CHANNELS, SAMPLE_RATE, to_ticks};
use veyra_core::{TICKS_PER_MS, TICKS_PER_SECOND, Ticks};
use veyra_platform::{Signal, now_ticks};
use windows::Win32::Media::Audio::*;
use windows::core::w;

use crate::device::{Com, activate, format};
use crate::{Context, Result};

/// `DEVINTERFACE_AUDIO_RENDER`: um dispositivo virtual que é sempre o padrão atual.
const DEFAULT_OUTPUT: windows::core::PCWSTR = w!("{E6327CAD-DCEC-4949-AE8A-991E976A79D2}");

pub struct Output {
    client: IAudioClient,
    service: IAudioRenderClient,
    clock: IAudioClock,
    /// Unidades por segundo do relógio da placa.
    frequency: u64,
    /// Amostras por canal já entregues.
    written: usize,
    /// Quanto manter na placa: dois ciclos dela.
    depth: u32,
    _com: Com,
}

impl Output {
    /// `signal` dispara quando a placa quer mais som. Use e solte na mesma thread.
    pub fn open(signal: &Signal) -> Result<Self> {
        let com = Com::enter()?;
        let client = activate(DEFAULT_OUTPUT, None)?;
        let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        unsafe {
            client
                .Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 20 * TICKS_PER_MS, 0, &format(), None)
                .context("preparar a saída de som")?;
            client.SetEventHandle(signal.handle()).context("SetEventHandle")?;
            let mut period = 0;
            client.GetDevicePeriod(Some(&mut period), None).context("GetDevicePeriod")?;
            let size = client.GetBufferSize().context("GetBufferSize")?;
            let cycle = (period * SAMPLE_RATE as i64 / TICKS_PER_SECOND) as u32;
            let clock: IAudioClock = client.GetService().context("IAudioClock")?;
            let output = Self {
                service: client.GetService().context("IAudioRenderClient")?,
                frequency: clock.GetFrequency().context("GetFrequency")?.max(1),
                clock,
                written: 0,
                depth: (2 * cycle).clamp(1, size),
                client,
                _com: com,
            };
            output.client.Start().context("iniciar a saída de som")?;
            Ok(output)
        }
    }

    /// Pede som a `fill` até a placa ter o bastante. O segundo argumento é quando a
    /// primeira amostra será ouvida.
    pub fn fill(&mut self, fill: impl FnOnce(&mut [f32], Ticks)) -> Result<()> {
        unsafe {
            let queued = self.client.GetCurrentPadding().context("GetCurrentPadding")?;
            let frames = self.depth.saturating_sub(queued);
            if frames == 0 {
                return Ok(());
            }
            let reaches_ear = self.reaches_ear(queued);
            let data = self.service.GetBuffer(frames).context("escrever o som")?;
            let samples =
                std::slice::from_raw_parts_mut(data.cast::<f32>(), frames as usize * CHANNELS);
            fill(samples, reaches_ear);
            self.written += frames as usize;
            self.service.ReleaseBuffer(frames, 0).context("ReleaseBuffer")
        }
    }
}

impl Output {
    /// Pelo relógio da placa. A latência que o Windows declara costuma ser zero.
    fn reaches_ear(&self, queued: u32) -> Ticks {
        let (mut position, mut at) = (0, 0);
        let read = unsafe { self.clock.GetPosition(&mut position, Some(&mut at)) };
        let now = now_ticks();
        if read.is_err() || position == 0 || (now - at as Ticks).abs() > TICKS_PER_SECOND {
            return now + to_ticks(queued as usize);
        }
        let played = i128::from(position) * i128::from(TICKS_PER_SECOND) / i128::from(self.frequency);
        at as Ticks + to_ticks(self.written) - played as Ticks
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}
