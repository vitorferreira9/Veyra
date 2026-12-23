//! Mede o som que cada programa toca de verdade, pela mesma captura que a sala usa.
//!
//! Ouvindo ao mesmo tempo a fonte (`pattern --beep`) e o espectador, a diferença entre os
//! começos do tom é o atraso real. Cada captura do Windows tem um desvio próprio, de até
//! 10 ms, então várias rodam juntas e vale a média.

use std::ops::Range;

use anyhow::Result;
use clap::Args;
use veyra_audio::{Recorder, Scope};
use veyra_core::playout::{CHANNELS, PACKET_TICKS, to_ticks};
use veyra_core::{TICKS_PER_MS, TICKS_PER_SECOND, Ticks};
use veyra_platform::{Signal, Waiter, boost_current_thread, now_ticks};

use crate::pattern::{BEEP_LENGTH, BEEP_LEVEL};

/// Capturas simultâneas de cada programa.
const CAPTURES: usize = 4;

#[derive(Args)]
pub struct ListenArgs {
    /// Número do processo de origem, tocando `pattern --beep`
    #[arg(long)]
    source: u32,
    /// Número do processo de quem assiste
    #[arg(long)]
    viewer: u32,
    #[arg(long, default_value_t = 20)]
    duration: i64,
}

/// O que uma captura ouviu.
#[derive(Default)]
struct Track {
    onsets: Vec<Ticks>,
    /// Já houve uma pausa, então o próximo tom será ouvido desde o começo.
    ready: bool,
    last_loud: Ticks,
    /// Blocos de 10 ms mudos dentro de um tom.
    holes: u32,
    peak: f32,
}

impl Track {
    fn hear(&mut self, block: &[f32], at: Ticks) {
        if self.last_loud == 0 {
            self.last_loud = at;
        }
        self.peak = block.iter().fold(self.peak, |p, s| p.max(s.abs()));
        let in_tone = self.onsets.last().is_some_and(|start| at - start < BEEP_LENGTH - 2 * PACKET_TICKS);
        match block.iter().position(|s| s.abs() > BEEP_LEVEL / 2.0) {
            Some(first) => {
                if self.ready && !in_tone {
                    self.onsets.push(at + to_ticks(first / CHANNELS));
                    self.ready = false;
                }
                self.last_loud = at;
            }
            None if in_tone => self.holes += 1,
            None => self.ready |= at - self.last_loud > TICKS_PER_SECOND / 10,
        }
    }
}

fn open(process: u32, signal: &Signal) -> Result<Vec<(Recorder, Track)>> {
    (0..CAPTURES)
        .map(|_| Ok((Recorder::open(&Scope::Process(process), signal)?, Track::default())))
        .collect()
}

pub fn run(args: &ListenArgs) -> Result<()> {
    boost_current_thread();
    let (signal, waiter) = (Signal::new()?, Waiter::new()?);
    let mut sources = open(args.source, &signal)?;
    let mut viewers = open(args.viewer, &signal)?;
    let end = now_ticks() + args.duration * TICKS_PER_SECOND;
    while now_ticks() < end {
        waiter.wait(&[&signal], Some(now_ticks() + TICKS_PER_SECOND / 10))?;
        for (capture, track) in sources.iter_mut().chain(&mut viewers) {
            capture.read(|block, at| track.hear(block, at))?;
        }
    }
    let average = |onsets: Vec<Ticks>| onsets.iter().sum::<Ticks>() / onsets.len().max(1) as Ticks;
    let near = |tracks: &[(Recorder, Track)], start: Ticks, range: Range<Ticks>| {
        let found = tracks.iter().filter_map(|(_, t)| {
            t.onsets.iter().copied().find(|onset| range.contains(&(onset - start)))
        });
        found.collect::<Vec<_>>()
    };
    let mut delays = Vec::new();
    for &start in &sources[0].1.onsets {
        let sent = near(&sources, start, -2 * PACKET_TICKS..2 * PACKET_TICKS);
        let heard = near(&viewers, start, -2 * PACKET_TICKS..TICKS_PER_SECOND / 2);
        if sent.len() == CAPTURES && heard.len() == CAPTURES {
            delays.push((average(heard) - average(sent)) as f64 / TICKS_PER_MS as f64);
        }
    }
    let (source, viewer) = (&sources[0].1, &viewers[0].1);
    println!(
        "origem: {} tons, pico {:.4}, {} blocos mudos | espectador: {} tons, pico {:.4}, {} blocos mudos",
        source.onsets.len(), source.peak, source.holes, viewer.onsets.len(), viewer.peak, viewer.holes
    );
    if delays.is_empty() {
        println!("atraso real do som: nenhum tom isolado no espectador");
        return Ok(());
    }
    let in_order = delays.iter().map(|d| format!("{d:.0}")).collect::<Vec<_>>().join(" ");
    delays.sort_by(f64::total_cmp);
    println!("atraso real do som: p50 {:.1} ms | em ordem: {in_order}", delays[delays.len() / 2]);
    Ok(())
}
