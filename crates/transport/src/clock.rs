//! Sincronização de relógio pelo canal de controle, para medir latência entre máquinas.

use veyra_core::{TICKS_PER_SECOND, Ticks};

const PING: u8 = 1;
const PONG: u8 = 2;
const WINDOW: usize = 16;

#[derive(Debug, PartialEq, Eq)]
pub enum ClockMessage {
    Ping { sent: Ticks },
    Pong { sent: Ticks, remote: Ticks },
}

impl ClockMessage {
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Self::Ping { sent } => [&[PING][..], &sent.to_le_bytes()].concat(),
            Self::Pong { sent, remote } => {
                [&[PONG][..], &sent.to_le_bytes(), &remote.to_le_bytes()].concat()
            }
        }
    }

    /// Aceita apenas mensagens com o tamanho exato.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let ticks = |b: &[u8]| b.try_into().ok().map(Ticks::from_le_bytes);
        match (bytes.first()?, bytes.len()) {
            (&PING, 9) => Some(Self::Ping { sent: ticks(&bytes[1..9])? }),
            (&PONG, 17) => {
                Some(Self::Pong { sent: ticks(&bytes[1..9])?, remote: ticks(&bytes[9..17])? })
            }
            _ => None,
        }
    }
}

/// Estima `relógio remoto - relógio local` pela amostra de menor RTT recente.
#[derive(Debug, Default)]
pub struct ClockSync {
    samples: Vec<(Ticks, Ticks)>,
    next: usize,
}

impl ClockSync {
    pub fn on_pong(&mut self, sent: Ticks, remote: Ticks, now: Ticks) {
        let rtt = now.saturating_sub(sent);
        if !(0..=50_000_000).contains(&rtt) {
            return; // eco antigo ou forjado
        }
        let sample = (rtt, remote.saturating_sub(sent + rtt / 2));
        if self.samples.len() < WINDOW {
            self.samples.push(sample);
        } else {
            self.samples[self.next] = sample;
        }
        self.next = (self.next + 1) % WINDOW;
    }

    pub fn offset(&self) -> Option<Ticks> {
        self.samples.iter().min_by_key(|(rtt, _)| *rtt).map(|(_, offset)| *offset)
    }

    pub fn sample_count(&self) -> usize {
        self.samples.len()
    }
}

/// Relógios RTP, em Hz.
pub const VIDEO_CLOCK: i64 = 90_000;
pub const SOUND_CLOCK: i64 = 48_000;

/// Ticks de 100 ns para um relógio RTP.
pub fn to_rtp(ticks: Ticks, clock: i64) -> u64 {
    (i128::from(ticks) * i128::from(clock) / i128::from(TICKS_PER_SECOND)) as u64
}

/// Converte um timestamp RTP de 32 bits no relógio local, dado o deslocamento remoto.
pub fn from_rtp(rtp: u32, clock: i64, offset: Ticks, now: Ticks) -> Ticks {
    let age = (to_rtp(now + offset, clock) as u32).wrapping_sub(rtp) as i32;
    now - i64::from(age) * TICKS_PER_SECOND / clock
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_round_trip_and_reject_bad_sizes() {
        for m in [ClockMessage::Ping { sent: -5 }, ClockMessage::Pong { sent: 1, remote: i64::MAX }] {
            assert_eq!(ClockMessage::decode(&m.encode()), Some(m));
        }
        assert_eq!(ClockMessage::decode(&[]), None);
        assert_eq!(ClockMessage::decode(&[PING; 8]), None);
        assert_eq!(ClockMessage::decode(&[9; 17]), None);
    }

    #[test]
    fn best_rtt_wins() {
        let mut sync = ClockSync::default();
        sync.on_pong(0, 1_000_000 + 9_000, 10_000); // ida lenta
        sync.on_pong(0, 1_000_000 + 500, 1_000);
        assert_eq!(sync.offset(), Some(1_000_000));
    }

    #[test]
    fn rtp_time_survives_wraparound() {
        let offset = 123_456_789;
        for clock in [VIDEO_CLOCK, SOUND_CLOCK] {
            // Pouco antes de o contador de 32 bits dar a volta.
            let captured_remote: Ticks = (1i64 << 32) * TICKS_PER_SECOND / clock - 40_000;
            let now = captured_remote + 200_000 - offset;
            let local = from_rtp(to_rtp(captured_remote, clock) as u32, clock, offset, now);
            assert!((now - local - 200_000).abs() <= 500, "idade {}", now - local);
        }
    }
}
