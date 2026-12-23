//! Decide quando o próximo quadro pode ser codificado.

use crate::{TICKS_PER_SECOND, Ticks};

/// Limita a cadência sem acumular atraso: um atraso longo reinicia a grade em
/// vez de gerar uma rajada de quadros para "compensar".
#[derive(Debug, Clone)]
pub struct FramePacer {
    interval: Ticks,
    next_due: Ticks,
}

/// Fontes de "60 FPS" entregam 60,1 ou 60,5. Com a grade exata, cada quadro chegaria um
/// pouco antes da vez e esperaria até um intervalo inteiro. A folga elimina essa espera.
const SLACK_PERCENT: i64 = 3;

fn interval(fps: u32) -> Ticks {
    TICKS_PER_SECOND * 100 / (i64::from(fps.max(1)) * (100 + SLACK_PERCENT))
}

impl FramePacer {
    pub fn new(fps: u32) -> Self {
        Self { interval: interval(fps), next_due: 0 }
    }

    pub fn set_fps(&mut self, fps: u32) {
        self.interval = interval(fps);
    }

    pub fn interval(&self) -> Ticks {
        self.interval
    }

    pub fn next_due(&self) -> Ticks {
        self.next_due
    }

    pub fn is_due(&self, now: Ticks) -> bool {
        now >= self.next_due
    }

    /// Registra que um quadro foi emitido em `now`.
    pub fn advance(&mut self, now: Ticks) {
        self.next_due = if now - self.next_due > self.interval {
            now + self.interval
        } else {
            self.next_due + self.interval
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Simula uma fonte em `source_hz` durante 10 s e conta os quadros emitidos.
    fn emitted(source_hz: i64, fps: u32) -> i64 {
        let mut pacer = FramePacer::new(fps);
        let start = TICKS_PER_SECOND;
        let mut count = 0;
        let mut pending = false;
        let mut arrival = 0;
        // Passo de 0,1 ms, como o laço real faria ao acordar por timer.
        for step in 0..100_000 {
            let now = start + step * 1_000;
            if now >= start + arrival * TICKS_PER_SECOND / source_hz {
                pending = true;
                arrival += 1;
            }
            if pending && pacer.is_due(now) {
                pacer.advance(now);
                pending = false;
                count += 1;
            }
        }
        count
    }

    #[test]
    fn keeps_target_rate_for_common_refresh_rates() {
        for hz in [60, 75, 120, 144, 180] {
            let frames = emitted(hz, 60);
            assert!((595..=619).contains(&frames), "{hz} Hz gerou {frames} quadros em 10 s");
        }
    }

    #[test]
    fn never_exceeds_a_slower_source() {
        assert!((299..=301).contains(&emitted(30, 60)));
    }

    #[test]
    fn long_stall_does_not_cause_a_burst() {
        let mut pacer = FramePacer::new(60);
        pacer.advance(TICKS_PER_SECOND);
        let after_stall = 5 * TICKS_PER_SECOND;
        assert!(pacer.is_due(after_stall));
        pacer.advance(after_stall);
        assert!(!pacer.is_due(after_stall + 1));
    }

    /// Quanto o quadro espera pela vez, no fim de 5 s, com uma fonte em `source_mhz`.
    fn settled_wait(source_mhz: i64) -> i64 {
        let mut pacer = FramePacer::new(60);
        let (period, phase) = (TICKS_PER_SECOND * 1000 / source_mhz, 90_000);
        pacer.advance(1_000_000);
        let mut wait = 0;
        for i in 0..300 {
            let arrival = 1_000_000 + phase + i * period;
            let sent = arrival.max(pacer.next_due());
            wait = sent - arrival;
            pacer.advance(sent);
        }
        wait
    }

    #[test]
    fn frames_do_not_wait_when_the_source_matches_the_target() {
        for source in [59_940, 60_000, 60_500, 61_000] {
            assert_eq!(settled_wait(source), 0, "{source}");
        }
    }
}
