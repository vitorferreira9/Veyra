//! Soma o som de vários programas em um só, no mesmo relógio.

use crate::playout::{CHANNELS, PACKET_FRAMES, PACKET_TICKS, SAMPLE_RATE};
use crate::{TICKS_PER_SECOND, Ticks};

/// Diferença entre o relógio de um programa e a posição dele que indica um salto: 5 ms.
/// Abaixo disso é tremor, e mover a posição causaria estalos.
const SLIP: i64 = SAMPLE_RATE as i64 / 200;

/// Posição de um programa na soma, em quadros desde o começo.
#[derive(Debug, Default)]
pub struct Track {
    next: Option<i64>,
}

#[derive(Debug, Default)]
pub struct Mixer {
    /// Instante do quadro zero.
    origin: Option<Ticks>,
    /// Quadros já entregues.
    delivered: i64,
    sum: Vec<f32>,
}

impl Mixer {
    /// Soma `samples`, capturadas a partir de `at`. O que chega depois de entregue é descartado.
    pub fn add(&mut self, track: &mut Track, samples: &[f32], at: Ticks) {
        let origin = *self.origin.get_or_insert(at);
        let measured = to_frames(at - origin);
        let start = track.next.filter(|next| (next - measured).abs() <= SLIP).unwrap_or(measured);
        track.next = Some(start + (samples.len() / CHANNELS) as i64);
        let late = (self.delivered - start).max(0) as usize * CHANNELS;
        let Some(samples) = samples.get(late..).filter(|s| !s.is_empty()) else { return };
        let first = (start - self.delivered).max(0) as usize * CHANNELS;
        if self.sum.len() < first + samples.len() {
            self.sum.resize(first + samples.len(), 0.0);
        }
        for (sum, sample) in self.sum[first..].iter_mut().zip(samples) {
            *sum += sample;
        }
    }

    /// Entrega os pacotes que todos os programas já preencheram e os que terminam antes de
    /// `deadline`, mesmo incompletos: um programa parado não segura os outros.
    pub fn read<'a>(
        &mut self,
        tracks: impl Iterator<Item = &'a Track>,
        deadline: Ticks,
        mut on_block: impl FnMut(&[f32], Ticks),
    ) {
        let Some(origin) = self.origin else { return };
        let filled = tracks.map(|t| t.next.unwrap_or(0)).min().unwrap_or(0);
        let limit = filled.max(to_frames(deadline - origin));
        let size = PACKET_FRAMES * CHANNELS;
        let mut used = 0;
        while self.delivered + PACKET_FRAMES as i64 <= limit {
            if self.sum.len() < used + size {
                self.sum.resize(used + size, 0.0);
            }
            let block = &mut self.sum[used..used + size];
            // Programas altos juntos passam do limite, e o Opus distorceria mais que o corte.
            block.iter_mut().for_each(|s| *s = s.clamp(-1.0, 1.0));
            on_block(block, origin + self.delivered / PACKET_FRAMES as i64 * PACKET_TICKS);
            self.delivered += PACKET_FRAMES as i64;
            used += size;
        }
        self.sum.drain(..used);
    }
}

fn to_frames(ticks: Ticks) -> i64 {
    (ticks * SAMPLE_RATE as i64 + TICKS_PER_SECOND / 2).div_euclid(TICKS_PER_SECOND)
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: Ticks = 5_000_000_000;

    fn packet(value: f32) -> Vec<f32> {
        vec![value; PACKET_FRAMES * CHANNELS]
    }

    #[test]
    fn programs_are_summed_at_the_same_instant() {
        let (mut mixer, mut a, mut b) = (Mixer::default(), Track::default(), Track::default());
        let mut heard = Vec::new();
        for i in 0..50 {
            // O relógio de um deles treme 0,2 ms, e isso não pode abrir buracos.
            let tremble = if i % 2 == 0 { 2_000 } else { -2_000 };
            mixer.add(&mut a, &packet(0.25), START + i * PACKET_TICKS);
            mixer.add(&mut b, &packet(0.5), START + i * PACKET_TICKS + tremble);
            mixer.read([&a, &b].into_iter(), START, |block, at| {
                heard.push((at, block[block.len() / 2], block[block.len() - 1]));
            });
        }
        assert!(heard.len() >= 48, "{}", heard.len());
        for (i, (at, middle, last)) in heard.iter().enumerate() {
            assert_eq!(*at, START + i as i64 * PACKET_TICKS);
            assert_eq!((*middle, *last), (0.75, 0.75), "pacote {i}");
        }
    }

    #[test]
    fn a_stopped_program_does_not_hold_the_others() {
        let (mut mixer, mut a, stopped) = (Mixer::default(), Track::default(), Track::default());
        mixer.add(&mut a, &packet(0.5), START);
        let mut heard = 0;
        mixer.read([&a, &stopped].into_iter(), START, |_, _| heard += 1);
        assert_eq!(heard, 0);
        mixer.read([&a, &stopped].into_iter(), START + PACKET_TICKS, |block, _| {
            assert_eq!(block[0], 0.5);
            heard += 1;
        });
        assert_eq!(heard, 1);
    }

    #[test]
    fn late_sound_is_dropped_and_loud_sums_are_limited() {
        let (mut mixer, mut a, mut late) = (Mixer::default(), Track::default(), Track::default());
        mixer.add(&mut a, &packet(0.9), START);
        mixer.read([&a].into_iter(), START, |_, _| {});
        // Metade deste pacote já foi entregue.
        mixer.add(&mut late, &packet(0.9), START + PACKET_TICKS / 2);
        mixer.add(&mut a, &packet(0.9), START + PACKET_TICKS);
        let mut heard = Vec::new();
        mixer.read([&a].into_iter(), START, |block, _| heard.extend_from_slice(block));
        assert_eq!(heard.len(), PACKET_FRAMES * CHANNELS);
        assert_eq!((heard[0], heard[heard.len() - 1]), (1.0, 0.9));
    }
}
