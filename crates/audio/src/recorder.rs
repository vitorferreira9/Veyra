//! O som que a sala ouve: uma captura só, ou a soma dos programas escolhidos.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

use veyra_core::mix::{Mixer, Track};
use veyra_core::playout::PACKET_TICKS;
use veyra_core::{TICKS_PER_MS, Ticks};
use veyra_platform::{Signal, now_ticks};

use crate::device::Com;
use crate::{AudioError, Capture, Context, Result, Scope, programs};

/// De quanto em quanto tempo procura programas abertos ou fechados.
const SEARCH: Duration = Duration::from_secs(1);
/// Quanto espera por um programa atrasado. O Windows entrega em até cerca de 20 ms.
const PATIENCE: Ticks = 30 * TICKS_PER_MS;

pub struct Recorder(Kind);

enum Kind {
    One(Capture),
    Many(Many),
}

impl Recorder {
    /// `signal` dispara quando há som para ler. Use e solte na mesma thread.
    pub fn open(scope: &Scope, signal: &Signal) -> Result<Self> {
        Ok(Self(match scope {
            Scope::Programs(ids) => Kind::Many(Many::open(ids.clone(), signal)?),
            other => Kind::One(Capture::open(other, signal)?),
        }))
    }

    /// Até quando pode dormir sem sinal. `None`: só o sinal importa.
    pub fn deadline(&self) -> Option<Ticks> {
        matches!(self.0, Kind::Many(_)).then(|| now_ticks() + PACKET_TICKS)
    }

    /// Entrega o som pendente em blocos de 10 ms com o instante da captura.
    pub fn read(&mut self, on_block: impl FnMut(&[f32], Ticks)) -> Result<()> {
        match &mut self.0 {
            Kind::One(capture) => capture.read(on_block),
            Kind::Many(many) => many.read(on_block),
        }
    }
}

struct Voice {
    process: u32,
    track: Track,
    /// `None` se o Windows recusou. Fica na lista para não insistir a cada busca.
    capture: Option<Capture>,
}

struct Many {
    signal: Signal,
    voices: Vec<Voice>,
    mixer: Mixer,
    found: Receiver<Vec<u32>>,
    /// Soltar encerra a busca.
    _searching: Sender<()>,
}

impl Many {
    fn open(ids: Vec<String>, signal: &Signal) -> Result<Self> {
        let (sender, found) = channel();
        let (searching, stop) = channel();
        let wake = signal.clone();
        // Ler o mixer leva milissegundos e atrasaria o som se fosse feito na mesma thread.
        std::thread::Builder::new()
            .name("veyra-programs".into())
            .spawn(move || search(&ids, &sender, &stop, &wake))
            .map_err(windows::core::Error::from)
            .context("iniciar a busca de programas")?;
        Ok(Self {
            signal: signal.clone(),
            voices: Vec::new(),
            mixer: Mixer::default(),
            found,
            _searching: searching,
        })
    }

    fn read(&mut self, on_block: impl FnMut(&[f32], Ticks)) -> Result<()> {
        if let Some(processes) = self.found.try_iter().last() {
            self.follow(&processes)?;
        }
        let Self { voices, mixer, .. } = self;
        for Voice { process, track, capture } in voices.iter_mut() {
            let Some(open) = capture else { continue };
            if let Err(error) = open.read(|block, at| mixer.add(track, block, at)) {
                // Um programa que fechou não derruba o som dos outros.
                tracing::info!(%error, process, "programa saiu do som");
                *capture = None;
            }
        }
        let live = voices.iter().filter(|v| v.capture.is_some()).map(|v| &v.track);
        mixer.read(live, now_ticks() - PATIENCE, on_block);
        Ok(())
    }

    fn follow(&mut self, processes: &[u32]) -> Result<()> {
        self.voices.retain(|v| processes.contains(&v.process));
        let mut refusal: Option<AudioError> = None;
        for &process in processes {
            if self.voices.iter().any(|v| v.process == process) {
                continue;
            }
            let capture = match Capture::open(&Scope::Process(process), &self.signal) {
                Ok(capture) => Some(capture),
                Err(error) => {
                    tracing::warn!(%error, process, "programa sem captura");
                    refusal = Some(error);
                    None
                }
            };
            self.voices.push(Voice { process, track: Track::default(), capture });
        }
        // Nenhum funciona: é o Windows que não permite, e a pessoa precisa saber.
        match refusal {
            Some(error) if self.voices.iter().all(|v| v.capture.is_none()) => Err(error),
            _ => Ok(()),
        }
    }
}

fn search(ids: &[String], found: &Sender<Vec<u32>>, stop: &Receiver<()>, wake: &Signal) {
    let _com = match Com::enter() {
        Ok(com) => com,
        Err(error) => return tracing::warn!(%error, "programas não encontrados"),
    };
    let mut last = Vec::new();
    loop {
        match programs::processes(ids) {
            Ok(now) if now != last => {
                last.clone_from(&now);
                if found.send(now).is_err() {
                    return;
                }
                wake.set();
            }
            Ok(_) => {}
            Err(error) => tracing::warn!(%error, "o mixer do Windows não respondeu"),
        }
        if stop.recv_timeout(SEARCH) != Err(RecvTimeoutError::Timeout) {
            return;
        }
    }
}
