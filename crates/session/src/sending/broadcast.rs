//! Uma captura e no máximo dois encoders para a sala inteira.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use veyra_audio::Scope;
use veyra_core::layers::{Layer, reduced_bounds};
use veyra_core::quality::{Target, fit_within, max_bitrate};
use veyra_core::{TICKS_PER_MS, TICKS_PER_SECOND, Ticks};
use veyra_platform::usage::UsageMeter;
use veyra_platform::{RealtimeGuard, Signal, Waiter, boost_current_thread, now_ticks};
use veyra_transport::{ConnectedPeer, INITIAL_BITRATE};
use veyra_video::{Capturer, Gpu, Source};

use super::encoding::Encoding;
use super::member::Member;
use super::sound::{Sound, SoundState};
use super::{SenderConfig, SenderReport};
use crate::{Patience, Result, SessionError, platform};

/// Criar um encoder custa dezenas de milissegundos, então o reduzido espera um pouco antes de sair.
const REDUCED_LINGER: Ticks = 10 * TICKS_PER_SECOND;
const IDLE_CHECK: Ticks = TICKS_PER_SECOND;

type OnEnded = Box<dyn Fn(Option<SessionError>) + Send>;

struct Share {
    source: Source,
    config: SenderConfig,
}

#[derive(Default)]
struct Wanted {
    share: Option<Arc<Share>>,
    /// Distingue um pedido novo do que já está em andamento.
    revision: u64,
}

#[derive(Default)]
struct WantedSound {
    enabled: bool,
    /// Com um monitor, só estes programas. `None`: o computador todo.
    programs: Option<Vec<String>>,
}

impl WantedSound {
    fn scope(&self, source: &Source) -> Option<Scope> {
        let screen = || self.programs.clone().map_or(Scope::System, Scope::Programs);
        self.enabled.then(|| source.process().map_or_else(screen, Scope::Process))
    }
}

struct Shared {
    joining: Mutex<Vec<Member>>,
    wanted: Mutex<Wanted>,
    sound: Mutex<WantedSound>,
    quit: AtomicBool,
    wake: Signal,
}

/// Transmissão para uma sala. A tela pode começar, mudar e parar com todos conectados.
/// Só captura enquanto houver participantes.
pub struct Broadcast(Arc<Shared>);

/// Descartar o valor retira o participante.
pub struct MemberHandle {
    stop: Arc<AtomicBool>,
    wake: Signal,
}

impl Drop for MemberHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.wake.set();
    }
}

impl Broadcast {
    /// `on_ended` avisa que a tela parou sem ninguém pedir: a janela fechou ou houve
    /// uma falha. Roda na thread da transmissão.
    pub fn start(
        patience: Option<Patience>,
        on_ended: impl Fn(Option<SessionError>) + Send + 'static,
    ) -> Result<Self> {
        let shared = Arc::new(Shared {
            joining: Mutex::default(),
            wanted: Mutex::default(),
            sound: Mutex::default(),
            quit: AtomicBool::new(false),
            wake: Signal::new().map_err(platform)?,
        });
        let waiter = Waiter::new().map_err(platform)?;
        let thread_shared = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("veyra-broadcast".into())
            .spawn(move || run(&thread_shared, &waiter, patience, Box::new(on_ended)))
            .map_err(platform)?;
        Ok(Self(shared))
    }

    /// Mostra `source`, no lugar da anterior se houver.
    pub fn share(&self, source: Source, config: SenderConfig) {
        self.want(Some(Arc::new(Share { source, config })));
    }

    /// Envia também o som: o da janela compartilhada ou, com um monitor, o do computador
    /// ou de [`Self::set_programs`]. Começa desligado e pode mudar a qualquer momento.
    pub fn set_sound(&self, enabled: bool) {
        self.0.sound.lock().unwrap_or_else(PoisonError::into_inner).enabled = enabled;
        self.0.wake.set();
    }

    /// Com um monitor compartilhado, limita o som a estes programas do mixer, pelo
    /// [`veyra_audio::Program::id`]. `None` volta ao computador todo.
    pub fn set_programs(&self, programs: Option<Vec<String>>) {
        self.0.sound.lock().unwrap_or_else(PoisonError::into_inner).programs = programs;
        self.0.wake.set();
    }

    pub fn stop_sharing(&self) {
        self.want(None);
    }

    fn want(&self, share: Option<Arc<Share>>) {
        let mut wanted = self.0.wanted.lock().unwrap_or_else(PoisonError::into_inner);
        wanted.share = share;
        wanted.revision += 1;
        drop(wanted);
        self.0.wake.set();
    }

    /// Começa a enviar para `peer`. `on_end` roda uma vez, na thread de rede dele.
    pub fn add(
        &self,
        peer: ConnectedPeer,
        on_report: impl FnMut(SenderReport) + Send + 'static,
        on_end: impl FnOnce(Result<()>) + Send + 'static,
    ) -> MemberHandle {
        let stop = Arc::new(AtomicBool::new(false));
        let wake = self.0.wake.clone();
        let member =
            Member::start(peer, Arc::clone(&stop), wake.clone(), Box::new(on_report), Box::new(on_end));
        self.0.joining.lock().unwrap_or_else(PoisonError::into_inner).push(member);
        wake.set();
        MemberHandle { stop, wake }
    }
}

impl Drop for Broadcast {
    fn drop(&mut self) {
        self.0.quit.store(true, Ordering::Release);
        self.0.wake.set();
    }
}

fn run(shared: &Shared, waiter: &Waiter, patience: Option<Patience>, on_ended: OnEnded) {
    boost_current_thread();
    let mut members: Vec<Member> = Vec::new();
    let mut share: Option<Arc<Share>> = None;
    let mut revision = 0;
    let mut engine: Option<Engine> = None;
    loop {
        let arrivals = std::mem::take(&mut *shared.joining.lock().unwrap_or_else(PoisonError::into_inner));
        if shared.quit.load(Ordering::Acquire) {
            members.iter().chain(&arrivals).for_each(|m| m.end(None));
            return;
        }
        {
            let wanted = shared.wanted.lock().unwrap_or_else(PoisonError::into_inner);
            if wanted.revision != revision {
                revision = wanted.revision;
                share = wanted.share.clone();
                engine = None;
            }
        }
        members.retain_mut(|m| m.update(patience));
        let deadline = match step(&mut engine, &mut members, arrivals, shared, share.as_deref()) {
            Ok(Step::Wait(deadline)) => deadline,
            ended => {
                let error = ended.err();
                if let Some(error) = &error {
                    tracing::error!(%error, "a transmissão falhou");
                }
                share = None;
                engine = None;
                on_ended(error);
                Some(now_ticks() + IDLE_CHECK)
            }
        };
        if let Err(error) = waiter.wait(&[&shared.wake], deadline) {
            tracing::error!(%error, "a espera do Windows falhou");
            members.iter().for_each(|m| m.end(Some(platform(&error))));
            return;
        }
    }
}

enum Step {
    /// `None` dorme até algo mudar.
    Wait(Option<Ticks>),
    SourceClosed,
}

fn step(
    engine: &mut Option<Engine>,
    members: &mut Vec<Member>,
    arrivals: Vec<Member>,
    shared: &Shared,
    share: Option<&Share>,
) -> Result<Step> {
    let mut first = members.len();
    members.extend(arrivals);
    // O Windows nem sempre avisa que a janela fechou, e sem espectadores não há captura.
    if share.is_some_and(|share| !share.source.exists()) {
        return Ok(Step::SourceClosed);
    }
    let Some(share) = share.filter(|_| !members.is_empty()) else {
        // Sem vídeo, ainda é preciso notar quem caiu e se a janela escolhida fechou.
        let watching = share.is_some() || !members.is_empty();
        *engine = None;
        return Ok(Step::Wait(watching.then(|| now_ticks() + IDLE_CHECK)));
    };
    let running = match engine {
        Some(engine) => engine,
        None => {
            // Uma tela nova recomeça para todos.
            first = 0;
            engine.insert(Engine::start(&share.source, &share.config, shared.wake.clone())?)
        }
    };
    for index in first..members.len() {
        running.place(&mut members[index], index > 0);
    }
    if running.capturer.is_closed() {
        return Ok(Step::SourceClosed);
    }
    let scope = shared.sound.lock().unwrap_or_else(PoisonError::into_inner).scope(&share.source);
    running.update_sound(scope, members);
    running.advance(members).map(|deadline| Step::Wait(Some(deadline)))
}

struct Engine {
    config: SenderConfig,
    source_size: (u32, u32),
    gpu: Gpu,
    capturer: Capturer,
    sound: Option<Sound>,
    main: Encoding,
    reduced: Option<Encoding>,
    reduced_used_at: Ticks,
    signal: Signal,
    window_started: Ticks,
    window_arrived: u64,
    usage: UsageMeter,
    _realtime: RealtimeGuard,
}

impl Engine {
    fn start(source: &Source, config: &SenderConfig, signal: Signal) -> Result<Self> {
        let realtime = RealtimeGuard::acquire();
        let gpu = Gpu::for_monitor(Some(source.hmonitor()))?;
        let size = fit_within(source.size, config.resolution.bounds());
        let main = Encoding::new(&gpu, size, INITIAL_BITRATE as u32, config, signal.clone())?;
        let capturer = Capturer::start(&gpu, source, config.cursor, signal.clone())?;
        Ok(Self {
            config: config.clone(),
            source_size: source.size,
            gpu,
            capturer,
            sound: None,
            main,
            reduced: None,
            reduced_used_at: 0,
            signal,
            window_started: now_ticks(),
            window_arrived: 0,
            usage: UsageMeter::default(),
            _realtime: realtime,
        })
    }

    /// Com a sala já ativa, quem chega começa pela versão reduzida: a banda dele
    /// ainda é desconhecida e não pode derrubar a qualidade dos outros.
    fn place(&self, member: &mut Member, room_active: bool) {
        let ceiling = max_bitrate(self.main.size, self.config.fps, self.config.profile);
        member.place(ceiling, if room_active { Layer::Reduced } else { Layer::Main });
    }

    fn update_sound(&mut self, scope: Option<Scope>, members: &mut [Member]) {
        if self.sound.as_ref().map(|s| &s.scope) != scope.as_ref() {
            self.sound = None;
        }
        if let Some(scope) = scope.filter(|_| self.sound.is_none()) {
            match Sound::start(scope) {
                Ok(sound) => self.sound = Some(sound),
                Err(error) => tracing::warn!(%error, "som desligado"),
            }
        }
        let active = self.sound.as_ref().is_some_and(|s| s.state() == SoundState::On);
        members.iter_mut().for_each(|m| m.sound = active);
        if let Some(sound) = &self.sound {
            sound.set_listeners(members.iter().filter(|m| m.connected).map(Member::link).collect());
        }
    }

    /// Faz o trabalho pendente e devolve até quando pode dormir.
    fn advance(&mut self, members: &mut [Member]) -> Result<Ticks> {
        let now = now_ticks();
        self.assign_layers(members, now)?;
        self.forward(members)?;

        let mut encodings: Vec<&mut Encoding> = [Some(&mut self.main), self.reduced.as_mut()]
            .into_iter()
            .zip([Layer::Main, Layer::Reduced])
            .filter(|(_, layer)| members.iter().any(|m| m.connected && uses(m, *layer)))
            .filter_map(|(encoding, _)| encoding)
            .collect();
        if encodings.iter().any(|e| e.wants_frame(now))
            && let Some(frame) = self.capturer.take()
        {
            // Todas guardam a imagem: se a tela parar agora, ninguém fica na anterior.
            for encoding in &mut encodings {
                encoding.stage(&frame)?;
            }
        }
        for encoding in &mut encodings {
            encoding.encode_next(&self.gpu, now)?;
        }
        let frame_waiting = self.capturer.has_frame();
        let work = encodings.iter().map(|e| e.deadline(frame_waiting)).min();

        let report_at = self.window_started + TICKS_PER_SECOND;
        if now >= report_at {
            self.report(members, now);
        }
        let report_at = self.window_started + TICKS_PER_SECOND;
        // O piso evita girar em falso caso ainda não exista imagem para reenviar.
        Ok(work.unwrap_or(report_at).max(now_ticks() + TICKS_PER_MS / 2).min(report_at))
    }

    fn assign_layers(&mut self, members: &mut [Member], now: Ticks) -> Result<()> {
        let best = members.iter().filter(|m| m.connected).map(Member::usable).max().unwrap_or(0);
        for member in members.iter_mut().filter(|m| m.connected) {
            if member.choose_layer(best, now) {
                tracing::info!(layer = ?member.destination(), "participante mudando de versão");
            }
        }
        if members.iter().any(|m| uses(m, Layer::Reduced)) {
            self.reduced_used_at = now;
            if self.reduced.is_none() {
                let size = fit_within(self.main.size, reduced_bounds(self.main.size));
                let bitrate = INITIAL_BITRATE as u32;
                self.reduced =
                    Some(Encoding::new(&self.gpu, size, bitrate, &self.config, self.signal.clone())?);
            }
        } else if now - self.reduced_used_at > REDUCED_LINGER {
            self.reduced = None;
        }
        for (encoding, layer) in
            [(Some(&mut self.main), Layer::Main), (self.reduced.as_mut(), Layer::Reduced)]
        {
            let Some(encoding) = encoding else { continue };
            let receivers = || members.iter().filter(|m| m.connected && m.destination() == layer);
            if receivers().any(Member::needs_keyframe) {
                encoding.request_keyframe();
            }
            // Todos nesta versão recebem os mesmos quadros, então vale a menor meta.
            let lowest = receivers()
                .map(|m| m.target(encoding.size, &self.config))
                .reduce(|a, b| Target { bitrate: a.bitrate.min(b.bitrate), fps: a.fps.min(b.fps) });
            if let Some(target) = lowest {
                encoding.retarget(target);
            }
        }
        Ok(())
    }

    fn forward(&mut self, members: &mut [Member]) -> Result<()> {
        for (encoding, layer) in
            [(Some(&mut self.main), Layer::Main), (self.reduced.as_mut(), Layer::Reduced)]
        {
            let Some(encoding) = encoding else { continue };
            while let Some(frame) = encoding.poll()? {
                members.iter_mut().for_each(|m| m.send(layer, &frame));
            }
        }
        Ok(())
    }

    fn report(&mut self, members: &mut [Member], now: Ticks) {
        let seconds = (now - self.window_started) as f64 / TICKS_PER_SECOND as f64;
        let (arrived, _) = self.capturer.counters();
        let usage = self.usage.sample();
        for member in members {
            let encoding = match member.layer {
                Layer::Reduced => self.reduced.as_ref().unwrap_or(&self.main),
                Layer::Main => &self.main,
            };
            let window = &mut member.window;
            let report = SenderReport {
                source_size: self.source_size,
                encoded_size: encoding.size,
                layer: member.layer,
                encoder: encoding.encoder.name().to_owned(),
                hardware: encoding.encoder.is_hardware(),
                gpu: self.gpu.adapter_name.clone(),
                capture_fps: (arrived - self.window_arrived) as f64 / seconds,
                sent_fps: window.sent as f64 / seconds,
                target_fps: encoding.target.fps,
                dropped: window.dropped,
                encoded_mbps: window.bytes as f64 * 8.0 / seconds / 1e6,
                target_mbps: f64::from(encoding.target.bitrate) / 1e6,
                encode_ms: encoding.encode_time.summary(),
                capture_to_send_ms: window.latency.summary(),
                sound: self.sound.as_ref().map_or(SoundState::Off, Sound::state),
                usage: usage.clone(),
                transport: member.stats.clone(),
            };
            (window.sent, window.bytes, window.dropped) = (0, 0, 0);
            window.latency.clear();
            (member.on_report)(report);
        }
        self.main.encode_time.clear();
        if let Some(reduced) = &mut self.reduced {
            reduced.encode_time.clear();
        }
        self.window_started = now;
        self.window_arrived = arrived;
    }
}

/// Durante uma troca o participante depende das duas versões.
fn uses(member: &Member, layer: Layer) -> bool {
    member.layer == layer || member.next_layer == Some(layer)
}
