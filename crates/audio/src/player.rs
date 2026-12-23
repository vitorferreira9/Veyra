//! Toca os pacotes que chegam da rede, em uma thread própria.

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

use serde::Serialize;
use veyra_core::metrics::{Samples, Summary};
use veyra_core::playout::{PACKET_TICKS, Playout, to_ticks};
use veyra_core::{SoundPacket, TICKS_PER_SECOND, Ticks};
use veyra_platform::{Signal, Waiter, boost_current_thread, now_ticks};

use crate::{AudioError, Decoder, Output, Result};

/// Perdas em sequência que ainda vale a pena disfarçar.
const MAX_CONCEALED: usize = 5;
/// Pacotes à espera da thread. Passar disto é sinal de que ela parou.
const MAX_WAITING: usize = 64;
/// Sem som por este tempo, a placa é liberada.
const IDLE: Ticks = 3 * TICKS_PER_SECOND;
const RETRY: Ticks = TICKS_PER_SECOND;

/// Volume compartilhado, de 0 a 1. Pode mudar a qualquer momento.
#[derive(Debug, Clone)]
pub struct Volume(Arc<AtomicU32>);

impl Volume {
    pub fn new(value: f32) -> Self {
        let volume = Self(Arc::default());
        volume.set(value);
        volume
    }

    pub fn set(&self, value: f32) {
        let value = if value.is_finite() { value.clamp(0.0, 1.0) } else { 1.0 };
        self.0.store(value.to_bits(), Ordering::Relaxed);
    }

    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }
}

/// Medidas desde a última consulta.
#[derive(Debug, Clone, Default, Serialize)]
pub struct PlayerStats {
    pub packets: u64,
    /// Perdidos na rede e disfarçados.
    pub concealed: u64,
    /// Vezes em que a fila secou por atraso da rede.
    pub late: u64,
    /// Da captura na origem até a placa de som.
    pub latency_ms: Summary,
    pub buffer_ms: f64,
    /// Por que não há som, quando a placa falhou.
    pub error: Option<String>,
}

struct Window {
    stats: PlayerStats,
    latency: Samples,
}

struct Shared {
    waiting: Mutex<Vec<SoundPacket>>,
    window: Mutex<Window>,
    video_latency: AtomicI64,
    quit: AtomicBool,
    wake: Signal,
    volume: Volume,
}

pub struct Player {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

/// Entrada de pacotes, para a thread de rede.
#[derive(Clone)]
pub struct PlayerInput(Arc<Shared>);

impl PlayerInput {
    pub fn push(&self, packet: SoundPacket) {
        let mut waiting = lock(&self.0.waiting);
        if waiting.len() >= MAX_WAITING {
            waiting.clear();
        }
        waiting.push(packet);
        drop(waiting);
        self.0.wake.set();
    }
}

impl Player {
    pub fn start(volume: Volume) -> Result<Self> {
        let platform = |e| AudioError::Windows("preparar o som", e);
        let shared = Arc::new(Shared {
            waiting: Mutex::default(),
            window: Mutex::new(Window { stats: PlayerStats::default(), latency: Samples::new(256) }),
            video_latency: AtomicI64::new(0),
            quit: AtomicBool::new(false),
            wake: Signal::new().map_err(platform)?,
            volume,
        });
        let (decoder, waiter) = (Decoder::new()?, Waiter::new().map_err(platform)?);
        let ready = Signal::new().map_err(platform)?;
        let thread_shared = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("veyra-sound".into())
            .spawn(move || run(&thread_shared, decoder, &waiter, &ready))
            .expect("criar a thread de som");
        Ok(Self { shared, thread: Some(thread) })
    }

    pub fn input(&self) -> PlayerInput {
        PlayerInput(Arc::clone(&self.shared))
    }

    /// Atraso atual da imagem. O som espera por ela se estiver adiantado.
    pub fn set_video_latency(&self, latency: Ticks) {
        self.shared.video_latency.store(latency, Ordering::Relaxed);
    }

    pub fn take_stats(&self) -> PlayerStats {
        let mut window = lock(&self.shared.window);
        let latency_ms = window.latency.summary();
        window.latency.clear();
        let stats = std::mem::take(&mut window.stats);
        // A falha vale até a placa voltar.
        window.stats.error.clone_from(&stats.error);
        PlayerStats { latency_ms, ..stats }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.shared.quit.store(true, Ordering::Release);
        self.shared.wake.set();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

fn run(shared: &Shared, mut decoder: Decoder, waiter: &Waiter, ready: &Signal) {
    boost_current_thread();
    let mut playout = Playout::default();
    let mut output: Option<Output> = None;
    let mut last_packet = 0;
    let mut retry_at = 0;
    let mut gain = shared.volume.get();
    while !shared.quit.load(Ordering::Acquire) {
        let packets = std::mem::take(&mut *lock(&shared.waiting));
        if !packets.is_empty() {
            last_packet = now_ticks();
        }
        for packet in packets {
            receive(shared, &mut playout, &mut decoder, &packet);
        }
        let now = now_ticks();
        if output.is_none() && !playout.is_idle() && now >= retry_at {
            match Output::open(ready) {
                Ok(opened) => {
                    output = Some(opened);
                    lock(&shared.window).stats.error = None;
                }
                Err(error) => {
                    fail(shared, &error);
                    playout = Playout::default();
                    retry_at = now + RETRY;
                }
            }
        }
        if output.is_some() && now - last_packet > IDLE {
            output = None;
            playout = Playout::default();
        }
        if let Some(opened) = &mut output {
            let video = shared.video_latency.load(Ordering::Relaxed);
            let result = opened.fill(|samples, reaches_ear| {
                let latency = playout.pull(samples, reaches_ear, video);
                gain = apply_volume(samples, gain, shared.volume.get());
                let mut window = lock(&shared.window);
                if let Some(latency) = latency {
                    window.latency.push(latency as f64 / veyra_core::TICKS_PER_MS as f64);
                }
                window.stats.buffer_ms =
                    to_ticks(playout.level()) as f64 / veyra_core::TICKS_PER_MS as f64;
            });
            if let Err(error) = result {
                // A placa sumiu ou mudou de formato. Abre de novo em seguida.
                fail(shared, &error);
                output = None;
                retry_at = now + RETRY;
            }
        }
        // O prazo cobre uma placa que parou de avisar.
        let deadline = output.is_some().then(|| now_ticks() + 20 * PACKET_TICKS);
        if waiter.wait(&[&shared.wake, ready], deadline).is_err() {
            return;
        }
    }
}

fn receive(shared: &Shared, playout: &mut Playout, decoder: &mut Decoder, packet: &SoundPacket) {
    let missing = playout.missing(packet.captured_at);
    let late = playout.late();
    let concealed = if missing <= MAX_CONCEALED { missing } else { 0 };
    for i in (1..=concealed).rev() {
        if let Ok(pcm) = decoder.conceal() {
            playout.push(&pcm, packet.captured_at - i as Ticks * PACKET_TICKS);
        }
    }
    match decoder.decode(&packet.data) {
        Ok(pcm) => playout.push(&pcm, packet.captured_at),
        Err(error) => tracing::debug!(%error, "pacote de som recusado"),
    }
    let mut window = lock(&shared.window);
    window.stats.packets += 1;
    window.stats.concealed += concealed as u64;
    window.stats.late += playout.late() - late;
}

fn fail(shared: &Shared, error: &AudioError) {
    tracing::warn!(%error, "sem saída de som, nova tentativa em breve");
    lock(&shared.window).stats.error = Some(error.to_string());
}

/// Muda o volume aos poucos, para não estalar. A curva quadrática acompanha o ouvido.
fn apply_volume(samples: &mut [f32], from: f32, to: f32) -> f32 {
    let step = (to - from) / samples.len().max(1) as f32;
    let mut volume = from;
    for sample in samples {
        volume += step;
        *sample *= volume * volume;
    }
    to
}
