//! Captura do que o computador ou um programa está tocando.
//!
//! O Windows copia o som antes do volume da placa. Funciona com o computador
//! mudo e não usa o microfone. O instante informado fica cerca de 16 ms depois
//! de o som sair da placa, um atraso constante do próprio Windows.

use veyra_core::Ticks;
use veyra_core::playout::{CHANNELS, PACKET_FRAMES, PACKET_TICKS, to_ticks};
use veyra_platform::{Signal, now_ticks};
use windows::Win32::Media::Audio::*;

use crate::device::{Com, activate, format};
use crate::{Context, Result};

/// Diferença entre o relógio da captura e o do sistema que indica um salto.
const JUMP: Ticks = 3 * PACKET_TICKS;
/// Um instante de captura mais distante que isto do presente não é confiável.
const PLAUSIBLE: Ticks = veyra_core::TICKS_PER_SECOND;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    /// Tudo o que o computador toca, menos este programa. Sem isso haveria eco.
    System,
    /// Um programa e os processos que ele abriu.
    Process(u32),
    /// Só os programas do mixer com estes nomes, os que abrirem depois inclusive.
    /// Veja [`crate::Recorder`].
    Programs(Vec<String>),
}

pub struct Capture {
    client: IAudioClient,
    service: IAudioCaptureClient,
    blocks: Blocks,
    _com: Com,
}

impl Capture {
    /// `signal` dispara quando há som para ler. Use e solte na mesma thread.
    pub(crate) fn open(scope: &Scope, signal: &Signal) -> Result<Self> {
        let com = Com::enter()?;
        let (process, mode) = match scope {
            Scope::System => {
                (std::process::id(), PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE)
            }
            Scope::Process(id) => (*id, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE),
            Scope::Programs(_) => unreachable!("cada programa tem a própria captura"),
        };
        let params = AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                    TargetProcessId: process,
                    ProcessLoopbackMode: mode,
                },
            },
        };
        let client = activate(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, Some(&params))?;
        let flags = AUDCLNT_STREAMFLAGS_LOOPBACK
            | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        unsafe {
            client
                .Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 20 * veyra_core::TICKS_PER_MS, 0, &format(), None)
                .context("preparar a captura de som")?;
            client.SetEventHandle(signal.handle()).context("SetEventHandle")?;
            let service = client.GetService().context("IAudioCaptureClient")?;
            client.Start().context("iniciar a captura de som")?;
            Ok(Self { client, service, blocks: Blocks::default(), _com: com })
        }
    }

    /// Entrega o som pendente em blocos de 10 ms com o instante da captura.
    pub fn read(&mut self, mut on_block: impl FnMut(&[f32], Ticks)) -> Result<()> {
        loop {
            let (mut data, mut frames, mut flags, mut at) = (std::ptr::null_mut(), 0, 0, 0);
            unsafe {
                if self.service.GetNextPacketSize().context("GetNextPacketSize")? == 0 {
                    return Ok(());
                }
                self.service
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut at))
                    .context("ler o som")?;
            }
            let samples = frames as usize * CHANNELS;
            let now = now_ticks();
            let arrived = now - to_ticks(frames as usize);
            let trusted = flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 == 0
                && (now - at as Ticks).abs() < PLAUSIBLE;
            let at = if trusted { at as Ticks } else { arrived };
            if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                self.blocks.push(&vec![0.0; samples], at, &mut on_block);
            } else {
                // O buffer é do Windows até ReleaseBuffer e está no formato pedido.
                let pcm = unsafe { std::slice::from_raw_parts(data.cast::<f32>(), samples) };
                self.blocks.push(pcm, at, &mut on_block);
            }
            unsafe { self.service.ReleaseBuffer(frames) }.context("ReleaseBuffer")?;
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}

/// Reparte o som em pacotes iguais, com tempos regulares.
#[derive(Default)]
struct Blocks {
    pending: Vec<f32>,
    /// Instante da primeira amostra de `pending`.
    start: Ticks,
}

impl Blocks {
    fn push(&mut self, pcm: &[f32], at: Ticks, on_block: &mut impl FnMut(&[f32], Ticks)) {
        let expected = self.start + to_ticks(self.pending.len() / CHANNELS);
        let error = at - expected;
        if error.abs() > JUMP {
            self.pending.clear();
            self.start = at;
        } else {
            // Acompanha a diferença entre os relógios sem repassar o tremor.
            self.start += error / 64;
        }
        self.pending.extend_from_slice(pcm);
        let size = PACKET_FRAMES * CHANNELS;
        let whole = self.pending.len() / size * size;
        for block in self.pending[..whole].chunks_exact(size) {
            on_block(block, self.start);
            self.start += PACKET_TICKS;
        }
        self.pending.drain(..whole);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_are_regular_even_when_the_clock_trembles() {
        let mut blocks = Blocks::default();
        let mut times = Vec::new();
        let base = 1_000_000_000;
        for i in 0..200i64 {
            let tremble = if i % 2 == 0 { 8_000 } else { -8_000 };
            // 441 amostras não dividem o pacote de 480.
            let at = base + to_ticks(441 * i as usize) + tremble;
            blocks.push(&[0.1; 441 * CHANNELS], at, &mut |b, t| {
                assert_eq!(b.len(), PACKET_FRAMES * CHANNELS);
                times.push(t);
            });
        }
        assert_eq!(times.len(), 200 * 441 / PACKET_FRAMES);
        for pair in times.windows(2) {
            assert!((pair[1] - pair[0] - PACKET_TICKS).abs() < 1_000, "{}", pair[1] - pair[0]);
        }
    }

    #[test]
    fn a_real_gap_moves_the_time() {
        let mut blocks = Blocks::default();
        let mut times = Vec::new();
        let packet = [0.1; PACKET_FRAMES * CHANNELS];
        blocks.push(&packet, 1_000_000_000, &mut |_, t| times.push(t));
        blocks.push(&packet, 1_050_000_000, &mut |_, t| times.push(t));
        assert_eq!(times, [1_000_000_000, 1_050_000_000]);
    }
}
