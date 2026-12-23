use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use serde::Serialize;
use veyra_audio::{Player, PlayerInput, PlayerStats, Volume};
use veyra_core::metrics::{Samples, Summary};
use veyra_core::{TICKS_PER_MS, TICKS_PER_SECOND, Ticks};
use veyra_platform::usage::{Usage, UsageMeter};
use veyra_platform::{RealtimeGuard, Waiter, boost_current_thread, now_ticks};
use veyra_transport::{ConnectedPeer, Link, PeerEvent, ReceivedFrame, TransportStats};
use veyra_video::{Gpu, H264Decoder, Placement, Presenter, snapshot};

use crate::{PathVerdict, PathWatch, Patience, Result, SessionError, Stop, ms, platform};

/// Quadros à espera do decoder. Passar disto significa que ele não acompanha.
const MAX_QUEUE: usize = 8;

#[derive(Debug, Clone)]
pub struct ReceiverConfig {
    pub title: String,
    pub window_size: (u32, u32),
    pub placement: Placement,
    pub volume: Volume,
    /// Grava um quadro decodificado em BMP depois de alguns segundos.
    pub snapshot: Option<PathBuf>,
    /// `None` espera indefinidamente.
    pub patience: Option<Patience>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchEnd {
    /// A janela foi fechada ou `stop` foi pedido.
    ByUser,
    Disconnected,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReceiverReport {
    pub size: (u32, u32),
    pub received_fps: f64,
    pub decoded_fps: f64,
    pub presented_fps: f64,
    /// Decodificados e não exibidos porque já havia outro mais novo.
    pub skipped: u64,
    pub overflows: u64,
    pub decode_errors: u64,
    /// Da composição na origem até o quadro completo chegar aqui.
    pub arrival_ms: Summary,
    /// Decodificação e desenho, do lado da CPU.
    pub decode_present_ms: Summary,
    /// Intervalo entre imagens exibidas.
    pub present_interval_ms: Summary,
    /// Da composição na tela de origem até o Present local.
    pub end_to_end_ms: Summary,
    pub sound: PlayerStats,
    pub usage: Usage,
    pub transport: TransportStats,
}

#[derive(Default)]
struct Inbox {
    frames: VecDeque<ReceivedFrame>,
    received: u64,
    overflows: u64,
    waiting_keyframe: bool,
    stats: TransportStats,
    ended: bool,
    path: PathWatch,
}

/// Assiste até `stop`, a janela fechar ou a conexão terminar.
pub fn receive(
    peer: ConnectedPeer,
    config: &ReceiverConfig,
    stop: &Stop,
    on_report: impl FnMut(&ReceiverReport),
) -> Result<()> {
    Viewer::open(config.clone(), stop.clone())?.watch(peer, on_report).map(|_| ())
}

fn lock(inbox: &Mutex<Inbox>) -> std::sync::MutexGuard<'_, Inbox> {
    inbox.lock().unwrap_or_else(PoisonError::into_inner)
}

fn on_event(inbox: &mut Inbox, event: PeerEvent, link: &Link, sound: &PlayerInput, stop: &Stop) {
    inbox.path.on_event(&event);
    match event {
        PeerEvent::Frame(frame) => {
            inbox.received += 1;
            if inbox.waiting_keyframe && !frame.keyframe {
                return;
            }
            inbox.waiting_keyframe = false;
            if inbox.frames.len() >= MAX_QUEUE {
                // Recomeçar de um keyframe limita a latência. Enfileirar só a aumentaria.
                inbox.frames.clear();
                inbox.overflows += 1;
                inbox.waiting_keyframe = !frame.keyframe;
                link.request_keyframe();
                if inbox.waiting_keyframe {
                    return;
                }
            }
            inbox.frames.push_back(frame);
            stop.signal.set();
        }
        PeerEvent::Sound(packet) => sound.push(packet),
        PeerEvent::Stats(stats) => inbox.stats = stats,
        PeerEvent::Interrupted => tracing::warn!("conexão interrompida, tentando recuperar"),
        PeerEvent::Connected => tracing::info!("conectado"),
        PeerEvent::Recovered => tracing::info!("conexão recuperada"),
        PeerEvent::KeyframeRequested | PeerEvent::BandwidthEstimate(_) => {}
    }
}

/// Janela de vídeo. Continua aberta enquanto a conexão é refeita.
pub struct Viewer {
    config: ReceiverConfig,
    stop: Stop,
    gpu: Gpu,
    decoder: H264Decoder,
    presenter: Presenter,
    player: Player,
    size: (u32, u32),
    last_present: Option<Ticks>,
    decoded_total: u64,
    window: Window,
}

struct Window {
    started: Ticks,
    decoded: u64,
    presented: u64,
    skipped: u64,
    errors: u64,
    arrival: Samples,
    work: Samples,
    interval: Samples,
    latency: Samples,
    usage: UsageMeter,
}

impl Viewer {
    pub fn open(config: ReceiverConfig, stop: Stop) -> Result<Self> {
        let gpu = Gpu::for_monitor(None)?;
        let presenter =
            Presenter::open(&gpu, &config.title, config.window_size, config.placement.clone(), stop.signal.clone())?;
        let player = Player::start(config.volume.clone())?;
        Ok(Self {
            config,
            stop,
            decoder: H264Decoder::new(&gpu)?,
            gpu,
            presenter,
            player,
            size: (0, 0),
            last_present: None,
            decoded_total: 0,
            window: Window {
                started: now_ticks(),
                decoded: 0,
                presented: 0,
                skipped: 0,
                errors: 0,
                arrival: Samples::new(256),
                work: Samples::new(256),
                interval: Samples::new(256),
                latency: Samples::new(256),
                usage: UsageMeter::default(),
            },
        })
    }

    pub fn is_closed(&self) -> bool {
        self.presenter.is_closed()
    }

    /// Mostra o vídeo de `peer` até a janela fechar, `stop` ou a conexão terminar.
    pub fn watch(
        &mut self,
        peer: ConnectedPeer,
        mut on_report: impl FnMut(&ReceiverReport),
    ) -> Result<WatchEnd> {
        let _realtime = RealtimeGuard::acquire();
        // Uma conexão nova começa por um keyframe, sem estado da anterior.
        self.decoder = H264Decoder::new(&self.gpu)?;
        self.last_present = None;
        let link = peer.link();
        let inbox = Arc::new(Mutex::new(Inbox::default()));
        let network = {
            let (inbox, stop, link) = (Arc::clone(&inbox), self.stop.clone(), link.clone());
            let sound = self.player.input();
            std::thread::Builder::new()
                .name("veyra-network".into())
                .spawn(move || {
                    let result = peer.run(|event| on_event(&mut lock(&inbox), event, &link, &sound, &stop));
                    lock(&inbox).ended = true;
                    stop.signal.set();
                    result
                })
                .expect("criar a thread de rede")
        };
        let result = self.run(&inbox, &link, &mut on_report);
        link.close();
        let network = network.join().map_err(|_| SessionError::NetworkThread)?;
        let end = result?;
        network?;
        self.presenter.set_has_video(false);
        if end == WatchEnd::Disconnected {
            self.presenter.set_title(&format!("{} | sem conexão", self.config.title));
        }
        Ok(end)
    }

    fn run(
        &mut self,
        inbox: &Mutex<Inbox>,
        link: &Link,
        on_report: &mut impl FnMut(&ReceiverReport),
    ) -> Result<WatchEnd> {
        boost_current_thread();
        let waiter = Waiter::new().map_err(platform)?;
        let started = now_ticks();
        while !self.stop.is_requested() && !self.presenter.is_closed() {
            loop {
                let (frame, newest) = {
                    let mut inbox = lock(inbox);
                    let frame = inbox.frames.pop_front();
                    (frame, inbox.frames.is_empty())
                };
                let Some(frame) = frame else { break };
                self.show(&frame, newest, link)?;
            }
            if now_ticks() - self.window.started >= TICKS_PER_SECOND {
                let (received, overflows, stats) = {
                    let mut inbox = lock(inbox);
                    (
                        std::mem::take(&mut inbox.received),
                        std::mem::take(&mut inbox.overflows),
                        inbox.stats.clone(),
                    )
                };
                let report = self.report(received, overflows, stats);
                self.presenter.set_title(&title(&self.config.title, &report));
                if report.received_fps == 0.0 {
                    // Tela parada ainda envia alguns quadros por segundo. Zero é fim da transmissão.
                    self.presenter.set_has_video(false);
                }
                on_report(&report);
            }
            {
                let inbox = lock(inbox);
                let verdict = inbox.path.check(self.config.patience, started)?;
                if inbox.ended || matches!(verdict, PathVerdict::Interrupted) {
                    return Ok(WatchEnd::Disconnected);
                }
            }
            let deadline = self.window.started + TICKS_PER_SECOND;
            waiter.wait(&[&self.stop.signal], Some(deadline)).map_err(platform)?;
        }
        Ok(WatchEnd::ByUser)
    }

    /// Todo quadro precisa ser decodificado, mas só o mais novo vai para a tela.
    fn show(&mut self, frame: &ReceivedFrame, newest: bool, link: &Link) -> Result<()> {
        let started = now_ticks();
        let time = frame.captured_at.unwrap_or(frame.received_at);
        if let Some(captured_at) = frame.captured_at {
            self.window.arrival.push(ms(frame.received_at - captured_at));
        }
        let Self { decoder, presenter, window, size, last_present, decoded_total, .. } = self;
        let snapshot = self.config.snapshot.as_deref().filter(|_| *decoded_total == 240);
        let gpu = &self.gpu;
        let result = decoder.decode(&frame.data, time, |image| {
            window.decoded += 1;
            *decoded_total += 1;
            *size = image.size;
            if !newest {
                window.skipped += 1;
                return Ok(());
            }
            presenter.present(&image)?;
            presenter.set_has_video(true);
            let now = now_ticks();
            window.presented += 1;
            if frame.captured_at.is_some() {
                // O tempo vem da imagem que saiu, não do pacote que entrou: se o
                // decoder retiver quadros, a retenção aparece aqui.
                window.latency.push(ms(now - image.captured_at));
            }
            if let Some(previous) = last_present.replace(now) {
                window.interval.push(ms(now - previous));
            }
            if let Some(path) = snapshot {
                let pixels = snapshot::read_bgra(gpu, &image)?;
                if let Err(error) = snapshot::write_bmp(path, image.size, &pixels) {
                    tracing::warn!(%error, "não foi possível gravar o quadro");
                }
            }
            Ok(())
        });
        if let Err(error) = result {
            tracing::warn!(%error, "falha ao decodificar, pedindo keyframe");
            window.errors += 1;
            link.request_keyframe();
        }
        self.window.work.push(ms(now_ticks() - started));
        Ok(())
    }

    fn report(&mut self, received: u64, overflows: u64, transport: TransportStats) -> ReceiverReport {
        let now = now_ticks();
        let window = &mut self.window;
        let seconds = (now - window.started) as f64 / TICKS_PER_SECOND as f64;
        let end_to_end_ms = window.latency.summary();
        self.player.set_video_latency((end_to_end_ms.p50 * TICKS_PER_MS as f64) as Ticks);
        let report = ReceiverReport {
            size: self.size,
            received_fps: received as f64 / seconds,
            decoded_fps: window.decoded as f64 / seconds,
            presented_fps: window.presented as f64 / seconds,
            skipped: window.skipped,
            overflows,
            decode_errors: window.errors,
            arrival_ms: window.arrival.summary(),
            decode_present_ms: window.work.summary(),
            present_interval_ms: window.interval.summary(),
            end_to_end_ms,
            sound: self.player.take_stats(),
            usage: window.usage.sample(),
            transport,
        };
        window.started = now;
        (window.decoded, window.presented, window.skipped, window.errors) = (0, 0, 0, 0);
        window.arrival.clear();
        window.work.clear();
        window.interval.clear();
        window.latency.clear();
        report
    }
}

fn title(base: &str, r: &ReceiverReport) -> String {
    format!(
        "{base} | {}x{} | {:.0} FPS | {:.1} Mbps | {:.0} ms",
        r.size.0, r.size.1, r.presented_fps, r.transport.received_mbps, r.end_to_end_ms.p50
    )
}
