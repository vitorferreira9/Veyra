//! Quem recebe a transmissão: rede própria, medidas próprias, vídeo compartilhado.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use veyra_core::congestion::LossGuard;
use veyra_core::layers::{Layer, choose};
use veyra_core::metrics::Samples;
use veyra_core::quality::adapt;
use veyra_core::quality::Target;
use veyra_core::{EncodedFrame, TICKS_PER_SECOND, Ticks};
use veyra_platform::{Signal, now_ticks};
use veyra_transport::{ConnectedPeer, INITIAL_BITRATE, Link, PeerEvent, TransportStats};

use super::{SenderConfig, SenderReport};
use crate::{PathVerdict, PathWatch, Patience, Result, SessionError, ms};

/// Pausa entre sondagens enquanto a banda estimada não alcança o teto da qualidade.
const PROBE_INTERVAL: Ticks = 4 * TICKS_PER_SECOND;
/// Permanência mínima em uma versão antes de trocar outra vez.
const LAYER_DWELL: Ticks = 2 * TICKS_PER_SECOND;
/// Opus mais os cabeçalhos de 100 pacotes por segundo.
const SOUND_BANDWIDTH: u64 = veyra_audio::BITRATE as u64 + 40_000;
/// Cerca de um passo do relógio RTP de 90 kHz.
const TIMESTAMP_STEP: Ticks = 1_000;

#[derive(Default)]
struct Inbox {
    connected: bool,
    keyframe: bool,
    estimate: Option<u64>,
    stats: TransportStats,
    fresh_stats: bool,
    ended: bool,
    path: PathWatch,
    /// Por que nós encerramos, se não foi a rede.
    failure: Option<SessionError>,
}

type OnReport = Box<dyn FnMut(SenderReport) + Send>;

pub struct Member {
    pub layer: Layer,
    /// Troca em andamento: vale a partir do primeiro keyframe da outra versão.
    pub next_layer: Option<Layer>,
    pub connected: bool,
    /// O som ocupa parte da banda deste participante.
    pub sound: bool,
    pub stats: TransportStats,
    pub window: Window,
    pub on_report: OnReport,
    inbox: Arc<Mutex<Inbox>>,
    stop: Arc<AtomicBool>,
    link: Link,
    ceiling: u64,
    estimate: u64,
    guard: LossGuard,
    next_probe: Ticks,
    layer_since: Ticks,
    joined_at: Ticks,
    waiting_keyframe: bool,
    last_timestamp: Ticks,
}

pub struct Window {
    pub sent: u64,
    pub bytes: u64,
    pub dropped: u64,
    pub latency: Samples,
}

impl Member {
    pub fn start(
        peer: ConnectedPeer,
        stop: Arc<AtomicBool>,
        wake: Signal,
        on_report: OnReport,
        on_end: Box<dyn FnOnce(Result<()>) + Send>,
    ) -> Self {
        let link = peer.link();
        let inbox = Arc::new(Mutex::new(Inbox::default()));
        let shared = Arc::clone(&inbox);
        std::thread::Builder::new()
            .name("veyra-network".into())
            .spawn(move || {
                let result = peer.run(|event| {
                    on_event(&mut lock(&shared), event);
                    wake.set();
                });
                let failure = {
                    let mut inbox = lock(&shared);
                    inbox.ended = true;
                    inbox.failure.take()
                };
                wake.set();
                on_end(failure.map_or(result.map_err(Into::into), Err));
            })
            .expect("criar a thread de rede");
        let now = now_ticks();
        Self {
            layer: Layer::Main,
            next_layer: None,
            connected: false,
            sound: false,
            stats: TransportStats::default(),
            window: Window { sent: 0, bytes: 0, dropped: 0, latency: Samples::new(256) },
            on_report,
            inbox,
            stop,
            link,
            ceiling: 0,
            estimate: INITIAL_BITRATE,
            guard: LossGuard::default(),
            next_probe: now + PROBE_INTERVAL,
            layer_since: now,
            joined_at: now,
            waiting_keyframe: true,
            last_timestamp: 0,
        }
    }

    pub fn link(&self) -> Link {
        self.link.clone()
    }

    /// Define a banda que vale a pena procurar e a versão inicial.
    pub fn place(&mut self, ceiling: u32, layer: Layer) {
        // Margem para o estimador enxergar que há banda acima do teto.
        self.ceiling = u64::from(ceiling) * 5 / 4;
        self.link.set_desired_bitrate(self.ceiling);
        self.layer = layer;
        self.next_layer = None;
        self.layer_since = now_ticks();
        self.waiting_keyframe = true;
    }

    /// Lê as novidades da rede. `false` quando o participante deve sair da transmissão.
    pub fn update(&mut self, patience: Option<Patience>) -> bool {
        let mut inbox = lock(&self.inbox);
        if inbox.ended {
            return false;
        }
        if self.stop.load(Ordering::Acquire) {
            drop(inbox);
            self.link.close();
            return false;
        }
        match inbox.path.check(patience, self.joined_at) {
            Ok(PathVerdict::Keep) => {}
            verdict => {
                inbox.failure = verdict.err();
                drop(inbox);
                self.link.close();
                return false;
            }
        }
        self.connected = inbox.connected;
        self.waiting_keyframe |= std::mem::take(&mut inbox.keyframe);
        if let Some(bps) = inbox.estimate.take() {
            self.estimate = bps;
        }
        if std::mem::take(&mut inbox.fresh_stats) {
            self.stats = inbox.stats.clone();
            drop(inbox);
            if let Some(loss) = self.stats.loss_percent {
                self.guard.update(loss / 100.0, self.stats.sent_mbps * 1e6);
                self.probe(loss);
            }
        }
        true
    }

    /// Encerra por decisão da transmissão, com o motivo.
    pub fn end(&self, failure: Option<SessionError>) {
        lock(&self.inbox).failure = failure;
        self.link.close();
    }

    /// Procura banda nova. Sem isto, uma estimativa que caiu muito fica presa: o
    /// encoder envia pouco, e o estimador não vê evidência de que caberia mais.
    fn probe(&mut self, loss_percent: f64) {
        let now = now_ticks();
        if loss_percent > 1.0 || self.guard.restrains(self.estimate) {
            self.next_probe = now + PROBE_INTERVAL;
        } else if now >= self.next_probe && self.estimate < self.ceiling {
            // O estimador só sonda quando a meta aumenta, por isso ela desce antes.
            self.link.set_desired_bitrate(self.estimate);
            self.link.set_desired_bitrate(self.ceiling);
            self.next_probe = now + PROBE_INTERVAL;
        }
    }

    /// Banda que dá para usar, sem contar o que passa do teto.
    pub fn usable(&self) -> u64 {
        self.guard.limit(self.estimate).min(self.ceiling)
    }

    pub fn target(&self, size: (u32, u32), config: &SenderConfig) -> Target {
        let sound = if self.sound { SOUND_BANDWIDTH } else { 0 };
        adapt(self.guard.limit(self.estimate).saturating_sub(sound), size, config.fps, config.profile)
    }

    /// Versão de destino: a atual ou aquela para a qual está mudando.
    pub fn destination(&self) -> Layer {
        self.next_layer.unwrap_or(self.layer)
    }

    /// Reavalia a versão. `true` se começou uma troca.
    pub fn choose_layer(&mut self, best: u64, now: Ticks) -> bool {
        if self.next_layer.is_some() || now - self.layer_since < LAYER_DWELL {
            return false;
        }
        let layer = choose(self.layer, self.usable(), best);
        if layer == self.layer {
            return false;
        }
        self.next_layer = Some(layer);
        true
    }

    /// Precisa de um keyframe da versão de destino para começar ou continuar.
    pub fn needs_keyframe(&self) -> bool {
        self.connected && (self.waiting_keyframe || self.next_layer.is_some())
    }

    /// Envia se o quadro serve a este participante.
    pub fn send(&mut self, layer: Layer, frame: &EncodedFrame) {
        if !self.connected {
            return;
        }
        if frame.keyframe && self.next_layer == Some(layer) {
            self.layer = layer;
            self.next_layer = None;
            self.layer_since = now_ticks();
            self.waiting_keyframe = false;
        }
        if self.layer != layer {
            return;
        }
        if frame.keyframe {
            self.waiting_keyframe = false;
        }
        // As duas versões codificam a mesma captura, mas o tempo RTP não pode repetir.
        let captured_at = frame.captured_at.max(self.last_timestamp + TIMESTAMP_STEP);
        self.last_timestamp = captured_at;
        if self.link.send_video(EncodedFrame { captured_at, ..frame.clone() }) {
            self.window.sent += 1;
            self.window.bytes += frame.data.len() as u64;
            self.window.latency.push(ms(now_ticks() - frame.captured_at));
        } else {
            // O próximo delta dependeria do quadro descartado.
            self.window.dropped += 1;
            self.waiting_keyframe = true;
        }
    }
}

fn lock(inbox: &Mutex<Inbox>) -> MutexGuard<'_, Inbox> {
    inbox.lock().unwrap_or_else(PoisonError::into_inner)
}

fn on_event(inbox: &mut Inbox, event: PeerEvent) {
    inbox.path.on_event(&event);
    match event {
        PeerEvent::Connected => {
            inbox.connected = true;
            inbox.keyframe = true;
        }
        PeerEvent::Interrupted => tracing::warn!("conexão interrompida, tentando recuperar"),
        PeerEvent::Recovered | PeerEvent::KeyframeRequested => inbox.keyframe = true,
        PeerEvent::BandwidthEstimate(bps) => inbox.estimate = Some(bps),
        PeerEvent::Stats(stats) => {
            inbox.stats = stats;
            inbox.fresh_stats = true;
        }
        PeerEvent::Frame(_) | PeerEvent::Sound(_) => {}
    }
}
