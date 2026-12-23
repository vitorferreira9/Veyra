//! Toca baixo na placa real e confere a captura. Sem placa de som, os testes são pulados.

use std::f32::consts::TAU;
use std::sync::{Mutex, PoisonError};

use veyra_audio::{Output, Recorder, Scope};
use veyra_core::TICKS_PER_SECOND;
use veyra_platform::{Signal, Waiter, now_ticks};

/// Cerca de -54 dB: visível para o teste e quase inaudível.
const AMPLITUDE: f32 = 0.002;

struct Heard {
    peak: f32,
    /// Força do tom tocado, separada de outros sons do computador.
    tone: f32,
    /// Atraso do começo, em ms.
    delay: f64,
}

/// Toca um tom por um segundo e captura ao mesmo tempo.
fn play_and_capture(scope: Scope) -> Option<Heard> {
    // Os testes dividem o processo, e um ouviria o tom do outro.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    let (ready, arrived, waiter) =
        (Signal::new().unwrap(), Signal::new().unwrap(), Waiter::new().unwrap());
    let mut output = match Output::open(&ready) {
        Ok(output) => output,
        Err(error) => {
            eprintln!("sem placa de som, teste pulado: {error}");
            return None;
        }
    };
    let mut capture = Recorder::open(&scope, &arrived).unwrap();
    let start = now_ticks() + TICKS_PER_SECOND / 2;
    let (mut sine, mut cosine, mut count) = (0f32, 0f32, 0usize);
    let (mut phase, mut began, mut heard, mut peak) = (0usize, None, None, 0f32);
    while now_ticks() < start + TICKS_PER_SECOND {
        waiter.wait(&[&ready, &arrived], Some(now_ticks() + TICKS_PER_SECOND / 10)).unwrap();
        output
            .fill(|samples, reaches_ear| {
                if now_ticks() < start {
                    return samples.fill(0.0);
                }
                began.get_or_insert(reaches_ear);
                for frame in samples.chunks_exact_mut(2) {
                    frame.fill((phase as f32 * 1_000.0 * TAU / 48_000.0).sin() * AMPLITUDE);
                    phase += 1;
                }
            })
            .unwrap();
        capture
            .read(|block, at| {
                if let Some(i) = block.iter().position(|s| s.abs() > AMPLITUDE / 2.0) {
                    heard.get_or_insert(at + (i / 2) as i64 * TICKS_PER_SECOND / 48_000);
                }
                for frame in block.chunks_exact(2) {
                    let (s, c) = (count as f32 * 1_000.0 * TAU / 48_000.0).sin_cos();
                    (sine, cosine, count) = (sine + frame[0] * s, cosine + frame[0] * c, count + 1);
                }
                peak = block.iter().fold(peak, |p, s| p.max(s.abs()));
            })
            .unwrap();
    }
    let delay = heard.zip(began).map_or(f64::NAN, |(h, b)| (h - b) as f64 / 10_000.0);
    let tone = 2.0 * sine.hypot(cosine) / count.max(1) as f32;
    Some(Heard { peak, tone, delay })
}

#[test]
fn own_process_is_captured_when_asked_with_a_usable_clock() {
    let Some(Heard { peak, tone, delay }) = play_and_capture(Scope::Process(std::process::id())) else {
        return;
    };
    println!("pico {peak}, tom {tone}, captura {delay:.1} ms em relação ao previsto");
    assert!(tone > AMPLITUDE * 0.3, "tom {tone}");
    assert!((peak - AMPLITUDE).abs() < AMPLITUDE * 0.2, "pico {peak}");
    assert!(delay.abs() < 40.0, "{delay} ms");
}

/// Sem isto, quem transmite e assiste no mesmo aplicativo criaria eco.
#[test]
fn system_capture_leaves_out_this_program() {
    // Outro programa pode estar tocando a mesma nota. Um vazamento apareceria sempre.
    for _ in 0..4 {
        let Some(Heard { tone, .. }) = play_and_capture(Scope::System) else { return };
        println!("tom próprio na captura do sistema: {tone}");
        if tone < AMPLITUDE * 0.1 {
            return;
        }
    }
    panic!("o próprio som vazou");
}
