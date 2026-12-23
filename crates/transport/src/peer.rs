use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, TrySendError, sync_channel};
use std::time::{Duration, Instant};

use serde::Serialize;
use str0m::bwe::{Bitrate, BweKind};
use str0m::change::{SdpAnswer, SdpOffer, SdpPendingOffer};
use str0m::channel::ChannelId;
use str0m::format::Codec;
use str0m::media::{Direction, Frequency, KeyframeRequestKind, MediaData, MediaKind, MediaTime, Mid};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, Input, Output, Rtc};
use veyra_core::{EncodedFrame, SoundPacket, TICKS_PER_MS, TICKS_PER_SECOND, Ticks};
use veyra_platform::{Signal, Waiter, boost_current_thread, now_ticks};

use crate::clock::{ClockMessage, ClockSync, SOUND_CLOCK, VIDEO_CLOCK, from_rtp, to_rtp};
use crate::gate::KeyframeGate;
use crate::impairment::{Impaired, Impairment};
use crate::invite::{Invite, InviteError, Kind, unix_now};
use crate::socket::{SocketSet, is_local_network};
use crate::{Result, TransportError};

const INVITE_LIFETIME_SECS: u64 = 15 * 60;
/// Quadros e pacotes de som entre os encoders e a rede. Acima disto é melhor
/// descartar do que atrasar.
const COMMAND_QUEUE: usize = 16;
/// Pacotes de som à espera de um atrasado. O disfarce de perda custa menos que esperar.
const SOUND_REORDERING: usize = 2;
/// Os dois lados enviam algo pelo menos uma vez por segundo. Este silêncio é uma
/// queda. O ICE também a perceberia, mas só muito depois.
const SILENCE: Ticks = 2 * TICKS_PER_SECOND;
/// Ponto de partida do estimador. As primeiras sondas o elevam em menos de um segundo.
pub const INITIAL_BITRATE: u64 = 2_500_000;
/// H.264 High, nível 5.2: cobre até 4K60.
const H264_PROFILE: u32 = 0x64_0034;

#[derive(Debug, Clone, Default)]
pub struct PeerConfig {
    /// Ponta local de um caminho direto já aberto até o outro dispositivo.
    /// Só é usada quando a rede local e o IPv6 não funcionam.
    pub tunnel: Option<SocketAddr>,
    /// Só para testes: ignora os outros caminhos.
    pub only_tunnel: bool,
    /// Defeitos simulados no envio e na chegada, só para testes.
    pub impairment: Option<Impairment>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum PathKind {
    DirectLan,
    DirectInternet,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct TransportStats {
    pub rtt_ms: Option<f64>,
    pub jitter_ms: Option<f64>,
    pub loss_percent: Option<f64>,
    pub sent_mbps: f64,
    pub received_mbps: f64,
    pub estimate_mbps: Option<f64>,
    pub nacks: u64,
    pub keyframe_requests: u64,
    pub path: Option<PathKind>,
}

#[derive(Debug)]
pub struct ReceivedFrame {
    pub data: Arc<[u8]>,
    pub keyframe: bool,
    pub received_at: Ticks,
    /// Instante da captura no relógio local. `None` até os relógios sincronizarem.
    pub captured_at: Option<Ticks>,
}

#[derive(Debug)]
pub enum PeerEvent {
    Connected,
    /// Nada chega há [`SILENCE`]. O ICE continua tentando enquanto a sessão existir.
    Interrupted,
    Recovered,
    KeyframeRequested,
    BandwidthEstimate(u64),
    Frame(ReceivedFrame),
    /// Só depois de os relógios sincronizarem. O instante já é o local.
    Sound(SoundPacket),
    Stats(TransportStats),
}

enum Command {
    Video(EncodedFrame),
    Sound(SoundPacket),
    RequestKeyframe,
    DesiredBitrate(u64),
    Close,
}

/// Lado da aplicação: envia comandos para a thread de rede sem nunca bloquear.
#[derive(Clone)]
pub struct Link {
    commands: SyncSender<Command>,
    wake: Signal,
}

impl Link {
    /// `false` quando a rede não acompanha e o quadro foi descartado.
    pub fn send_video(&self, frame: EncodedFrame) -> bool {
        self.send(Command::Video(frame))
    }

    /// `false` quando a rede não acompanha e o pacote foi descartado.
    pub fn send_sound(&self, packet: SoundPacket) -> bool {
        self.send(Command::Sound(packet))
    }

    pub fn request_keyframe(&self) {
        self.send(Command::RequestKeyframe);
    }

    /// Bitrate que a aplicação gostaria de usar. O estimador sonda até perto dele.
    pub fn set_desired_bitrate(&self, bps: u64) {
        self.send(Command::DesiredBitrate(bps));
    }

    pub fn close(&self) {
        // Encerrar não pode ser descartado. A thread de rede sempre esvazia a fila.
        let _ = self.commands.send(Command::Close);
        self.wake.set();
    }

    fn send(&self, command: Command) -> bool {
        let sent = !matches!(self.commands.try_send(command), Err(TrySendError::Full(_)));
        self.wake.set();
        sent
    }
}

struct Peer {
    rtc: Rtc,
    sockets: SocketSet,
    tunnel: Option<SocketAddr>,
    commands: Receiver<Command>,
    link: Link,
    video: Option<Mid>,
    sound: Option<Mid>,
    control: Option<ChannelId>,
    is_host: bool,
    impaired: Option<Impaired>,
    impaired_arrival: Option<Impaired>,
}

/// Quem compartilha. Cria o convite e espera a resposta.
pub struct HostPeer {
    peer: Peer,
    pending: SdpPendingOffer,
    session: u128,
}

/// Quem assiste. Recebe o convite e devolve a resposta.
pub struct ViewerPeer(Peer);

impl HostPeer {
    /// Cria a oferta SDP. Quem chama a entrega por um canal autenticado.
    pub fn offer(config: &PeerConfig) -> Result<(Self, String)> {
        let mut peer = Peer::new(config, true)?;
        let mut api = peer.rtc.sdp_api();
        peer.video = Some(api.add_media(MediaKind::Video, Direction::SendOnly, None, None, None));
        peer.sound = Some(api.add_media(MediaKind::Audio, Direction::SendOnly, None, None, None));
        peer.control = Some(api.add_channel("control".into()));
        let (offer, pending) = api.apply().expect("a oferta tem mídia e canal");
        Ok((Self { peer, pending, session: rand::random() }, offer.to_sdp_string()))
    }

    /// Oferta embrulhada em um convite de texto, para troca manual.
    pub fn create(config: &PeerConfig) -> Result<(Self, String)> {
        let (host, sdp) = Self::offer(config)?;
        let expires_at = unix_now() + INVITE_LIFETIME_SECS;
        let invite = Invite { kind: Kind::Offer, session: host.session, expires_at, sdp };
        Ok((host, invite.encode()))
    }

    /// Autoriza o participante que gerou `code`.
    pub fn accept(self, code: &str) -> Result<ConnectedPeer> {
        let answer = Invite::decode(code, Kind::Answer)?;
        if answer.session != self.session {
            return Err(InviteError::WrongSession.into());
        }
        self.accept_sdp(&answer.sdp)
    }

    pub fn accept_sdp(self, answer: &str) -> Result<ConnectedPeer> {
        let Self { mut peer, pending, .. } = self;
        let sdp = SdpAnswer::from_sdp_string(answer).map_err(|_| TransportError::InvalidSdp)?;
        peer.rtc.sdp_api().accept_answer(pending, sdp)?;
        peer.add_tunnel()?;
        Ok(ConnectedPeer(peer))
    }
}

impl ViewerPeer {
    pub fn join(config: &PeerConfig, code: &str) -> Result<(Self, String)> {
        let invite = Invite::decode(code, Kind::Offer)?;
        let (viewer, sdp) = Self::answer(config, &invite.sdp)?;
        let reply = Invite {
            kind: Kind::Answer,
            session: invite.session,
            expires_at: invite.expires_at,
            sdp,
        };
        Ok((viewer, reply.encode()))
    }

    /// Responde a uma oferta SDP recebida por um canal autenticado.
    pub fn answer(config: &PeerConfig, offer: &str) -> Result<(Self, String)> {
        let offer = SdpOffer::from_sdp_string(offer).map_err(|_| TransportError::InvalidSdp)?;
        let mut peer = Peer::new(config, false)?;
        let answer = peer.rtc.sdp_api().accept_offer(offer)?;
        peer.add_tunnel()?;
        Ok((Self(peer), answer.to_sdp_string()))
    }

    pub fn into_connected(self) -> ConnectedPeer {
        ConnectedPeer(self.0)
    }
}

/// Sessão negociada, pronta para rodar em uma thread de rede.
pub struct ConnectedPeer(Peer);

impl ConnectedPeer {
    pub fn link(&self) -> Link {
        self.0.link.clone()
    }

    /// Bloqueia até a sessão terminar. `on_event` roda na thread de rede e não deve demorar.
    pub fn run(self, on_event: impl FnMut(PeerEvent)) -> Result<()> {
        boost_current_thread();
        Runner::new(self.0, on_event)?.run()
    }
}

impl Peer {
    fn new(config: &PeerConfig, is_host: bool) -> Result<Self> {
        let mut builder = Rtc::builder()
            .clear_codecs()
            .set_stats_interval(Some(Duration::from_secs(1)))
            // Cobre cerca de 1 s de retransmissão a 25 Mbps.
            .set_send_buffer_video(3_000)
            .set_reordering_size_audio(SOUND_REORDERING);
        if is_host {
            builder = builder.enable_bwe(Some(Bitrate::bps(INITIAL_BITRATE)));
        }
        builder.codec_config().add_h264(96.into(), Some(97.into()), true, H264_PROFILE);
        builder.codec_config().enable_opus(true, false);
        let mut rtc = builder.build(Instant::now());

        let mut sockets = if config.only_tunnel { SocketSet::empty()? } else { SocketSet::bind()? };
        for (local, _) in sockets.iter() {
            rtc.add_local_candidate(Candidate::host(*local, Protocol::Udp)?);
        }
        if config.tunnel.is_some() {
            sockets.add_loopback()?;
        }
        let impair = || config.impairment.map(|i| Impaired::new(i, Instant::now()));
        let (impaired, impaired_arrival) = (impair(), impair());
        let (sender, commands) = sync_channel(COMMAND_QUEUE);
        let link = Link { commands: sender, wake: Signal::new()? };
        Ok(Self { rtc, sockets, tunnel: config.tunnel, commands, link, video: None, sound: None, control: None, is_host, impaired, impaired_arrival })
    }

    /// Endereços do túnel só valem nesta máquina. Por isso entram depois que a
    /// descrição SDP foi gerada, e nunca são enviados.
    fn add_tunnel(&mut self) -> Result<()> {
        let Some((remote, (local, _))) = self.tunnel.zip(self.sockets.loopback()) else {
            return Ok(());
        };
        // O tipo `relayed` só dá a menor prioridade do ICE. Nenhum relay participa.
        self.rtc.add_local_candidate(Candidate::relayed(*local, *local, Protocol::Udp)?);
        self.rtc.add_remote_candidate(Candidate::relayed(remote, remote, Protocol::Udp)?);
        Ok(())
    }
}

struct Runner<F> {
    peer: Peer,
    on_event: F,
    waiter: Waiter,
    clock: ClockSync,
    next_ping: Ticks,
    control_open: bool,
    connected: bool,
    last_received: Ticks,
    interrupted: bool,
    gate: KeyframeGate,
    stats: TransportStats,
    totals: Option<(Instant, u64, u64)>,
}

impl<F: FnMut(PeerEvent)> Runner<F> {
    fn new(peer: Peer, on_event: F) -> Result<Self> {
        Ok(Self {
            peer,
            on_event,
            waiter: Waiter::new()?,
            clock: ClockSync::default(),
            next_ping: 0,
            control_open: false,
            connected: false,
            last_received: 0,
            interrupted: false,
            gate: KeyframeGate::default(),
            stats: TransportStats::default(),
            totals: None,
        })
    }

    fn run(mut self) -> Result<()> {
        self.peer.sockets.start_signaling()?;
        let mut buffer = vec![0u8; 2048];
        while self.peer.rtc.is_alive() {
            if !self.apply_commands()? {
                self.flush()?;
                self.peer.rtc.disconnect();
                break;
            }
            self.maintain()?;
            let deadline = self.flush()?;
            let signals = [&self.peer.sockets.readable, &self.peer.link.wake];
            self.waiter.wait(&signals, Some(deadline))?;
            self.read_sockets(&mut buffer)?;
            self.detect_silence();
            self.peer.rtc.handle_input(Input::Timeout(Instant::now()))?;
        }
        Ok(())
    }

    fn detect_silence(&mut self) {
        let silent = self.connected && now_ticks() - self.last_received > SILENCE;
        if silent != self.interrupted {
            self.interrupted = silent;
            (self.on_event)(if silent { PeerEvent::Interrupted } else { PeerEvent::Recovered });
        }
    }

    /// Devolve `false` quando a aplicação pediu para encerrar.
    fn apply_commands(&mut self) -> Result<bool> {
        loop {
            match self.peer.commands.try_recv() {
                Ok(Command::Video(frame)) => {
                    self.write_video(frame)?;
                    self.flush()?;
                }
                Ok(Command::Sound(packet)) => {
                    self.write_sound(packet)?;
                    self.flush()?;
                }
                Ok(Command::RequestKeyframe) => self.gate.close(),
                Ok(Command::DesiredBitrate(bps)) => {
                    self.peer.rtc.bwe().set_bitrate(Bitrate::bps(0), Bitrate::bps(bps));
                }
                Ok(Command::Close) => return Ok(false),
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => return Ok(true),
            }
        }
    }

    fn write_video(&mut self, frame: EncodedFrame) -> Result<()> {
        let Some(mid) = self.peer.video.filter(|_| self.connected) else { return Ok(()) };
        let Some(writer) = self.peer.rtc.writer(mid) else { return Ok(()) };
        let pt = writer
            .payload_params()
            .find(|p| p.spec().codec == Codec::H264)
            .map(|p| p.pt())
            .ok_or(TransportError::NoCodec)?;
        let time = MediaTime::from_90khz(to_rtp(frame.captured_at, VIDEO_CLOCK));
        writer.write(pt, Instant::now(), time, frame.data)?;
        Ok(())
    }

    fn write_sound(&mut self, packet: SoundPacket) -> Result<()> {
        let Some(mid) = self.peer.sound.filter(|_| self.connected) else { return Ok(()) };
        let Some(writer) = self.peer.rtc.writer(mid) else { return Ok(()) };
        let opus = writer.payload_params().find(|p| p.spec().codec == Codec::Opus).map(|p| p.pt());
        // Sem Opus do outro lado, o vídeo segue sem som.
        let Some(pt) = opus else { return Ok(()) };
        let time = MediaTime::new(to_rtp(packet.captured_at, SOUND_CLOCK), Frequency::FORTY_EIGHT_KHZ);
        writer.write(pt, Instant::now(), time, packet.data)?;
        Ok(())
    }

    /// Tarefas periódicas de quem assiste: relógio e pedidos de keyframe.
    fn maintain(&mut self) -> Result<()> {
        if self.peer.is_host || !self.connected {
            return Ok(());
        }
        let now = now_ticks();
        if self.control_open && now >= self.next_ping {
            // Converge rápido no início e depois só acompanha a deriva.
            let quick = self.clock.sample_count() < 8;
            self.next_ping = now + if quick { 100 * TICKS_PER_MS } else { TICKS_PER_SECOND };
            self.send_control(&ClockMessage::Ping { sent: now })?;
        }
        if let Some(mid) = self.peer.video
            && self.gate.should_request(now)
            && let Some(mut writer) = self.peer.rtc.writer(mid)
            && writer.is_request_keyframe_possible(KeyframeRequestKind::Pli)
        {
            writer.request_keyframe(None, KeyframeRequestKind::Pli)?;
            self.stats.keyframe_requests += 1;
        }
        Ok(())
    }

    fn send_control(&mut self, message: &ClockMessage) -> Result<()> {
        if let Some(mut channel) = self.peer.control.and_then(|id| self.peer.rtc.channel(id)) {
            channel.write(true, &message.encode())?;
        }
        Ok(())
    }

    /// Envia tudo o que está pronto e devolve o próximo prazo do str0m.
    fn flush(&mut self) -> Result<Ticks> {
        loop {
            match self.peer.rtc.poll_output()? {
                Output::Transmit(t) => {
                    let impaired = self.peer.impaired.as_mut();
                    if !impaired.is_some_and(|i| i.drops(t.contents.len(), Instant::now())) {
                        self.peer.sockets.send(t.source, t.destination, &t.contents);
                    }
                }
                Output::Event(event) => self.handle(event)?,
                Output::Timeout(at) => {
                    let wait = at.saturating_duration_since(Instant::now()).as_nanos() / 100;
                    let limit = 100 * TICKS_PER_MS;
                    return Ok(now_ticks() + (wait as i64).min(limit));
                }
            }
        }
    }

    fn read_sockets(&mut self, buffer: &mut [u8]) -> Result<()> {
        for index in 0..self.peer.sockets.len() {
            while let Some((n, source, destination)) = self.peer.sockets.receive(index, buffer) {
                if self.peer.impaired_arrival.as_mut().is_some_and(|i| i.drops(n, Instant::now())) {
                    continue;
                }
                let Ok(contents) = buffer[..n].try_into() else { continue };
                let packet = Receive { proto: Protocol::Udp, source, destination, contents };
                let input = Input::Receive(Instant::now(), packet);
                // Descarta tráfego de estranhos.
                if self.peer.rtc.accepts(&input) {
                    self.last_received = now_ticks();
                    self.peer.rtc.handle_input(input)?;
                    self.flush()?;
                }
            }
        }
        Ok(())
    }

    fn handle(&mut self, event: Event) -> Result<()> {
        match event {
            Event::Connected => {
                self.connected = true;
                (self.on_event)(PeerEvent::Connected);
            }
            Event::MediaAdded(added) if added.kind == MediaKind::Video => {
                self.peer.video = Some(added.mid);
            }
            Event::MediaAdded(added) if added.kind == MediaKind::Audio => {
                self.peer.sound = Some(added.mid);
            }
            Event::ChannelOpen(id, label) if label == "control" => {
                self.peer.control = Some(id);
                self.control_open = true;
            }
            Event::ChannelData(message) if Some(message.id) == self.peer.control => {
                self.on_control(&message.data)?;
            }
            Event::KeyframeRequest(_) => (self.on_event)(PeerEvent::KeyframeRequested),
            Event::EgressBitrateEstimate(BweKind::Twcc { estimate, .. }) => {
                (self.on_event)(PeerEvent::BandwidthEstimate(estimate.as_u64()));
            }
            Event::MediaData(data) if Some(data.mid) == self.peer.sound => self.on_sound(data),
            Event::MediaData(data) => self.on_media(data),
            // As medidas mostradas são do vídeo.
            Event::MediaIngressStats(s) if Some(s.mid) == self.peer.video => {
                self.stats.jitter_ms = Some(f64::from(s.jitter) / 90.0);
                self.stats.nacks = s.nacks;
            }
            Event::MediaEgressStats(s) if Some(s.mid) == self.peer.video => {
                self.stats.jitter_ms = s.remote.as_ref().map(|r| f64::from(r.jitter) / 90.0);
                self.stats.nacks = s.nacks;
                self.stats.keyframe_requests = s.plis + s.firs;
            }
            Event::PeerStats(s) => self.on_peer_stats(&s),
            _ => {}
        }
        Ok(())
    }

    fn on_control(&mut self, bytes: &[u8]) -> Result<()> {
        match ClockMessage::decode(bytes) {
            Some(ClockMessage::Ping { sent }) if self.peer.is_host => {
                self.send_control(&ClockMessage::Pong { sent, remote: now_ticks() })
            }
            Some(ClockMessage::Pong { sent, remote }) if !self.peer.is_host => {
                self.clock.on_pong(sent, remote, now_ticks());
                Ok(())
            }
            _ => {
                tracing::debug!(len = bytes.len(), "mensagem de controle inválida ignorada");
                Ok(())
            }
        }
    }

    fn on_sound(&mut self, data: MediaData) {
        let Some(offset) = self.clock.offset() else { return };
        let captured_at = from_rtp(data.time.numer() as u32, SOUND_CLOCK, offset, now_ticks());
        (self.on_event)(PeerEvent::Sound(SoundPacket { data: data.data, captured_at }));
    }

    fn on_media(&mut self, data: MediaData) {
        let keyframe = data.is_keyframe();
        if !self.gate.admit(keyframe, data.contiguous) {
            return;
        }
        let now = now_ticks();
        let captured_at =
            self.clock.offset().map(|offset| from_rtp(data.time.numer() as u32, VIDEO_CLOCK, offset, now));
        let frame = ReceivedFrame { data: data.data, keyframe, received_at: now, captured_at };
        (self.on_event)(PeerEvent::Frame(frame));
    }

    fn on_peer_stats(&mut self, s: &str0m::stats::PeerStats) {
        if let Some((at, sent, received)) = self.totals {
            let seconds = s.timestamp.duration_since(at).as_secs_f64().max(0.001);
            let mbps = |new: u64, old: u64| new.saturating_sub(old) as f64 * 8.0 / seconds / 1e6;
            self.stats.sent_mbps = mbps(s.peer_bytes_tx, sent);
            self.stats.received_mbps = mbps(s.peer_bytes_rx, received);
        }
        self.totals = Some((s.timestamp, s.peer_bytes_tx, s.peer_bytes_rx));
        let pair = s.selected_candidate_pair.as_ref();
        self.stats.rtt_ms = pair
            .and_then(|p| p.current_round_trip_time)
            .or(s.rtt)
            .map(|rtt| rtt.as_secs_f64() * 1e3);
        let loss = if self.peer.is_host { s.egress_loss_fraction } else { s.ingress_loss_fraction };
        self.stats.loss_percent = loss.map(|l| f64::from(l) * 100.0);
        self.stats.estimate_mbps = s.bwe_tx.map(|b| b.as_f64() / 1e6);
        self.stats.path = pair.map(|p| match self.peer.tunnel != Some(p.remote.addr) && is_local_network(p.remote.addr.ip()) {
            true => PathKind::DirectLan,
            false => PathKind::DirectInternet,
        });
        (self.on_event)(PeerEvent::Stats(self.stats.clone()));
    }
}
