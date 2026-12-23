//! Fonte sintética: blocos em movimento desenhados pela GPU em cadência exata.
//!
//! Separa "o pipeline perdeu quadros" de "a fonte não produziu quadros".

use std::io::Write;
use std::path::PathBuf;

use anyhow::Result;
use clap::Args;
use veyra_audio::Output;
use veyra_core::playout::SAMPLE_RATE;
use veyra_core::{TICKS_PER_SECOND, Ticks};
use veyra_core::pacing::FramePacer;
use veyra_platform::{Signal, Waiter, boost_current_thread, now_ticks};
use veyra_video::{Gpu, Placement, Presenter, convert::{Rect, full_rect}};

const SIZE: (u32, u32) = (1920, 1080);
const BLOCKS: i32 = 240;
/// Cerca de -46 dB: o teste mede sem incomodar quem está no computador.
pub const BEEP_LEVEL: f32 = 0.005;
pub const BEEP_LENGTH: Ticks = 6 * TICKS_PER_SECOND / 10;

#[derive(Args)]
pub struct PatternArgs {
    #[arg(long, default_value = "veyra-pattern")]
    title: String,
    #[arg(long, default_value_t = 60)]
    fps: u32,
    #[arg(long, default_value_t = 60)]
    duration: i64,
    /// Grava quantas imagens foram apresentadas a cada segundo
    #[arg(long)]
    report: PathBuf,
    /// Toca um tom quase inaudível no começo de cada segundo, para medir o som
    #[arg(long)]
    beep: bool,
    /// Entre os tons, silêncio total em vez de um som mais fraco
    #[arg(long, requires = "beep")]
    beep_silence: bool,
}

pub fn run(args: &PatternArgs) -> Result<()> {
    boost_current_thread();
    if args.beep {
        let quiet = if args.beep_silence { 0.0 } else { BEEP_LEVEL / 5.0 };
        std::thread::spawn(move || {
            if let Err(error) = beep(quiet) {
                eprintln!("tom: {error}");
            }
        });
    }
    let signal = Signal::new()?;
    let mut window = Presenter::open(&Gpu::for_monitor(None)?, &args.title, SIZE, Placement::Borderless, signal.clone())?;
    let mut report = std::fs::File::create(&args.report)?;
    let (waiter, mut pacer) = (Waiter::new()?, FramePacer::new(args.fps));
    let end = now_ticks() + args.duration * TICKS_PER_SECOND;
    let (mut frame, mut count, mut second) = (0i32, 0u32, now_ticks());
    while now_ticks() < end && !window.is_closed() {
        waiter.wait(&[&signal], Some(pacer.next_due()))?;
        let now = now_ticks();
        if !pacer.is_due(now) {
            continue;
        }
        pacer.advance(now);
        window.present_rects(&blocks(frame))?;
        (frame, count) = (frame.wrapping_add(1), count + 1);
        if now - second >= TICKS_PER_SECOND {
            writeln!(report, "fonte: {count} quadros apresentados no segundo")?;
            (count, second) = (0, now);
        }
    }
    Ok(())
}

fn beep(quiet: f32) -> Result<()> {
    boost_current_thread();
    let (ready, waiter) = (Signal::new()?, Waiter::new()?);
    let mut output = Output::open(&ready)?;
    let audible = (BEEP_LENGTH * SAMPLE_RATE as i64 / TICKS_PER_SECOND) as usize;
    let mut position = 0usize;
    loop {
        waiter.wait(&[&ready], None)?;
        output.fill(|samples, _| {
            for frame in samples.chunks_exact_mut(2) {
                let time = position % SAMPLE_RATE;
                let wave = (time as f32 * 1_000.0 * std::f32::consts::TAU / SAMPLE_RATE as f32).sin();
                frame.fill(wave * if time < audible { BEEP_LEVEL } else { quiet });
                position += 1;
            }
        })?;
    }
}

fn blocks(frame: i32) -> Vec<(Rect, [f32; 4])> {
    let (width, height) = (SIZE.0 as i32, SIZE.1 as i32);
    let mut rects = Vec::with_capacity(BLOCKS as usize + 1);
    let mut background = full_rect(SIZE);
    background.right = width;
    rects.push((background, [0.10, 0.11, 0.13, 1.0]));
    for i in 0..BLOCKS {
        // Constantes primas espalham posições, tamanhos e velocidades sem aleatoriedade.
        let (w, h) = (24 + i * 7 % 90, 16 + i * 13 % 70);
        let speed = 2 + i % 9;
        let mut rect = background;
        rect.left = (i * 137 + frame * speed).rem_euclid(width - w);
        rect.top = (i * 71 + frame * (i % 5)).rem_euclid(height - h);
        rect.right = rect.left + w;
        rect.bottom = rect.top + h;
        let shade = |k: i32| ((i * k) % 100) as f32 / 100.0;
        rects.push((rect, [shade(17), shade(37), shade(59), 1.0]));
    }
    rects
}
