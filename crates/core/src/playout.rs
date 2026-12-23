//! Fila entre a rede e a placa de som.
//!
//! Guarda só o necessário para cobrir a variação da rede. O tamanho se ajusta
//! tocando 0,5% mais rápido ou mais devagar, o que não se percebe. A mesma
//! correção absorve a diferença entre os relógios das duas placas de som.

use std::collections::VecDeque;

use crate::{TICKS_PER_SECOND, Ticks};

pub const SAMPLE_RATE: usize = 48_000;
pub const CHANNELS: usize = 2;
/// 10 ms por pacote: metade do atraso do valor mais comum, por poucos kbps a mais.
pub const PACKET_FRAMES: usize = SAMPLE_RATE / 100;
pub const PACKET_TICKS: Ticks = TICKS_PER_SECOND / 100;

const fn millis(ms: usize) -> usize {
    ms * SAMPLE_RATE / 1_000
}

/// Um pacote e meio: um a menos na fila, por diferença de relógio, não pode secá-la.
const MIN_MARGIN: usize = millis(15);
const MAX_MARGIN: usize = millis(150);
const MARGIN_STEP: usize = millis(10);
/// Tempo sem falhas até tentar uma margem menor.
const CALM: usize = 10 * SAMPLE_RATE;
/// Janela em que se mede a menor folga.
const WINDOW: usize = SAMPLE_RATE / 2;
const TOLERANCE: usize = millis(5);
/// Excesso grande demais para corrigir pela velocidade.
const JUMP: usize = millis(80);
const CAPACITY: usize = millis(500);
/// Quanto esperar pelo vídeo, no máximo.
const MAX_SYNC: usize = millis(200);
/// Lacuna maior que esta é silêncio na origem, e não perda.
const MAX_GAP: Ticks = TICKS_PER_SECOND / 5;
const CORRECTION: f64 = 0.005;
/// Entrada e saída suaves, para não estalar.
const FADE: usize = millis(3);

pub fn to_ticks(frames: usize) -> Ticks {
    (frames as i64) * TICKS_PER_SECOND / SAMPLE_RATE as i64
}

fn to_frames(ticks: Ticks) -> usize {
    (ticks.max(0) * SAMPLE_RATE as i64 / TICKS_PER_SECOND) as usize
}

type Frame = [f32; CHANNELS];

#[derive(Debug)]
pub struct Playout {
    queue: VecDeque<Frame>,
    /// Instante de captura logo depois da última amostra da fila.
    end: Ticks,
    /// Esperando a fila encher antes de tocar.
    filling: bool,
    margin: usize,
    calm: usize,
    lowest: usize,
    measured: usize,
    speed: f64,
    position: f64,
    fade_in: usize,
    late: u64,
}

impl Default for Playout {
    fn default() -> Self {
        Self {
            queue: VecDeque::with_capacity(CAPACITY),
            end: 0,
            filling: true,
            margin: MIN_MARGIN,
            calm: 0,
            lowest: usize::MAX,
            measured: 0,
            speed: 1.0,
            position: 0.0,
            fade_in: 0,
            late: 0,
        }
    }
}

impl Playout {
    /// Quantos pacotes faltam entre a fila e um que começa em `captured_at`.
    pub fn missing(&self, captured_at: Ticks) -> usize {
        let gap = captured_at - self.end;
        if self.end == 0 || gap > MAX_GAP {
            return 0;
        }
        ((gap + PACKET_TICKS / 2).max(0) / PACKET_TICKS) as usize
    }

    /// Acrescenta amostras estéreo intercaladas, capturadas a partir de `captured_at`.
    pub fn push(&mut self, samples: &[f32], captured_at: Ticks) {
        let frames = samples.as_chunks::<CHANNELS>().0;
        let continues = self.end != 0 && (captured_at - self.end).abs() < PACKET_TICKS;
        if self.filling && continues && self.queue.is_empty() {
            // A fila secou e o som seguia: o pacote chegou tarde, a margem era curta.
            self.late += 1;
            self.margin = (self.margin + MARGIN_STEP).min(MAX_MARGIN);
            self.calm = 0;
        } else if self.filling && !continues {
            // Sobra curta demais para tocar, de antes de um silêncio.
            self.queue.clear();
        }
        self.queue.extend(frames);
        self.end = captured_at + to_ticks(frames.len());
        if self.queue.len() > CAPACITY {
            self.queue.drain(..self.queue.len() - CAPACITY);
        }
    }

    /// Preenche `out`. `reaches_ear` é quando a primeira amostra será ouvida, e
    /// `video_latency`, o atraso da imagem, para o som nunca sair antes dela.
    ///
    /// Devolve o atraso do som, ou `None` se saiu silêncio.
    pub fn pull(&mut self, out: &mut [f32], reaches_ear: Ticks, video_latency: Ticks) -> Option<Ticks> {
        let out = out.as_chunks_mut::<CHANNELS>().0;
        // Uma amostra extra para a interpolação.
        let needed = (out.len() as f64 * self.speed + self.position).ceil() as usize + 1;
        if self.filling {
            if self.queue.len() < needed + self.margin {
                out.fill([0.0; CHANNELS]);
                return None;
            }
            self.filling = false;
            self.fade_in = 0;
            self.restart_window();
        }
        let latency = reaches_ear - (self.end - to_ticks(self.queue.len()));
        if self.queue.len() < needed {
            self.finish(out);
            return Some(latency);
        }
        self.resample(out);
        self.adjust(out.len(), latency, video_latency);
        Some(latency)
    }

    pub fn is_idle(&self) -> bool {
        self.filling && self.queue.is_empty()
    }

    /// Som na fila, em amostras por canal.
    pub fn level(&self) -> usize {
        self.queue.len()
    }

    /// Quantas vezes a fila secou por atraso da rede.
    pub fn late(&self) -> u64 {
        self.late
    }

    /// A fila secou. Toca o resto diminuindo até o silêncio.
    fn finish(&mut self, out: &mut [Frame]) {
        let rest = self.queue.len().min(out.len());
        for (i, frame) in out.iter_mut().enumerate() {
            let sample = self.queue.pop_front().unwrap_or_default();
            let gain = (rest.saturating_sub(i) as f32 / FADE as f32).min(1.0);
            *frame = sample.map(|s| s * gain);
        }
        self.queue.clear();
        self.position = 0.0;
        self.speed = 1.0;
        self.filling = true;
    }

    fn resample(&mut self, out: &mut [Frame]) {
        for frame in out.iter_mut() {
            let mix = self.position as f32;
            let (a, b) = (self.queue[0], self.queue[1]);
            let gain = (self.fade_in as f32 / FADE as f32).min(1.0);
            self.fade_in = (self.fade_in + 1).min(FADE);
            *frame = std::array::from_fn(|c| (a[c] + (b[c] - a[c]) * mix) * gain);
            self.position += self.speed;
            while self.position >= 1.0 {
                self.position -= 1.0;
                self.queue.pop_front();
            }
        }
    }

    fn adjust(&mut self, played: usize, latency: Ticks, video_latency: Ticks) {
        self.lowest = self.lowest.min(self.queue.len());
        self.measured += played;
        self.calm += played;
        if self.calm >= CALM {
            self.calm = 0;
            self.margin = (self.margin - MARGIN_STEP / 2).max(MIN_MARGIN);
        }
        if self.measured < WINDOW {
            return;
        }
        let early = to_frames(video_latency - latency);
        let sync = if early > 0 { (self.lowest + early).min(MAX_SYNC) } else { 0 };
        let wanted = self.margin.max(sync);
        let speed = if self.lowest > wanted + JUMP {
            self.skip(self.lowest - wanted);
            1.0
        } else if self.lowest > wanted + TOLERANCE {
            1.0 + CORRECTION
        } else if self.lowest + TOLERANCE < wanted {
            1.0 - CORRECTION
        } else {
            self.position = 0.0;
            1.0
        };
        self.speed = speed;
        self.restart_window();
    }

    /// Pula som acumulado, misturando as duas pontas.
    fn skip(&mut self, frames: usize) {
        let frames = frames.min(self.queue.len().saturating_sub(FADE));
        for i in 0..FADE.min(self.queue.len() - frames) {
            let mix = i as f32 / FADE as f32;
            let (old, new) = (self.queue[i], self.queue[i + frames]);
            self.queue[i + frames] = std::array::from_fn(|c| old[c] + (new[c] - old[c]) * mix);
        }
        self.queue.drain(..frames);
    }

    fn restart_window(&mut self) {
        self.lowest = usize::MAX;
        self.measured = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: Ticks = TICKS_PER_SECOND;

    /// Toca `seconds` de uma origem contínua. `delay` diz quando cada pacote chega.
    struct Bench {
        playout: Playout,
        sent: i64,
        now: Ticks,
        latencies: Vec<Ticks>,
        silent: usize,
    }

    impl Bench {
        fn new() -> Self {
            Self { playout: Playout::default(), sent: 0, now: START, latencies: vec![], silent: 0 }
        }

        fn run(&mut self, seconds: i64, video: Ticks, drift: f64, delay: impl Fn(i64) -> Ticks) {
            let end = self.now + seconds * TICKS_PER_SECOND;
            let mut out = [0.0; PACKET_FRAMES * CHANNELS];
            while self.now < end {
                loop {
                    let captured = START + (self.sent as f64 * PACKET_TICKS as f64 * drift) as Ticks;
                    if captured + PACKET_TICKS + delay(self.sent) > self.now {
                        break;
                    }
                    self.playout.push(&[0.5; PACKET_FRAMES * CHANNELS], captured);
                    self.sent += 1;
                }
                match self.playout.pull(&mut out, self.now, video) {
                    Some(latency) => self.latencies.push(latency),
                    None => self.silent += 1,
                }
                self.now += PACKET_TICKS;
            }
        }

        fn last_ms(&self) -> i64 {
            self.latencies.last().unwrap() / 10_000
        }
    }

    #[test]
    fn steady_network_keeps_the_delay_short_without_gaps() {
        let mut bench = Bench::new();
        bench.run(20, 0, 1.0, |_| 20_000);
        assert_eq!(bench.playout.late(), 0);
        assert!(bench.last_ms() <= 40, "{} ms", bench.last_ms());
        assert!(bench.silent <= 5, "{}", bench.silent);
    }

    #[test]
    fn jitter_grows_the_margin_and_then_the_sound_stops_breaking() {
        let mut bench = Bench::new();
        // Um pacote em cada 50 atrasa 60 ms e segura os seguintes.
        let bursty = |i: i64| 20_000 + (600_000 - (i % 50) * PACKET_TICKS).max(0);
        bench.run(20, 0, 1.0, bursty);
        let before = bench.playout.late();
        assert!(before > 0);
        bench.run(5, 0, 1.0, bursty);
        assert!(bench.playout.late() - before <= 1, "{}", bench.playout.late() - before);
        assert!(bench.last_ms() < 150, "{} ms", bench.last_ms());
    }

    #[test]
    fn accumulated_delay_is_drained() {
        let mut bench = Bench::new();
        // A rede para por 300 ms e entrega tudo de uma vez.
        bench.run(20, 0, 1.0, |i| if (100..130).contains(&i) { (130 - i) * PACKET_TICKS } else { 0 });
        let worst = bench.latencies.iter().max().unwrap() / 10_000;
        assert!(worst > 200, "{worst}");
        assert!(bench.last_ms() < 60, "{} ms", bench.last_ms());
    }

    #[test]
    fn clock_drift_does_not_accumulate() {
        for drift in [0.9998, 1.0002] {
            let mut bench = Bench::new();
            bench.run(300, 0, drift, |_| 0);
            assert!(bench.last_ms() < 50, "{} ms", bench.last_ms());
            assert!(bench.playout.late() <= 1, "{}", bench.playout.late());
        }
    }

    #[test]
    fn sound_waits_for_a_slower_picture() {
        let mut bench = Bench::new();
        bench.run(40, 1_000_000, 1.0, |_| 0);
        assert!((90..=115).contains(&bench.last_ms()), "{} ms", bench.last_ms());
    }

    #[test]
    fn silence_at_the_source_is_not_a_network_failure() {
        let mut playout = Playout::default();
        let mut out = [0.0; PACKET_FRAMES * CHANNELS];
        let packet = [0.5; PACKET_FRAMES * CHANNELS];
        (0..5).for_each(|i| playout.push(&packet, START + i * PACKET_TICKS));
        while playout.pull(&mut out, START, 0).is_some() {}
        let resumed = START + 10 * TICKS_PER_SECOND;
        assert_eq!(playout.missing(resumed), 0);
        playout.push(&packet, resumed);
        assert_eq!(playout.late(), 0);
    }

    #[test]
    fn counts_lost_packets() {
        let mut playout = Playout::default();
        playout.push(&[0.0; PACKET_FRAMES * CHANNELS], START);
        assert_eq!(playout.missing(START + PACKET_TICKS), 0);
        assert_eq!(playout.missing(START + 3 * PACKET_TICKS + 900), 2);
    }
}
