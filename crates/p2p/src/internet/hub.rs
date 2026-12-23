//! Um socket UDP por dispositivo e os túneis diretos que passam por ele.
//!
//! Os dois lados enviam pacotes um ao outro ao mesmo tempo. Cada roteador entende
//! o próprio envio como permissão para a resposta, e o caminho direto se abre.
//! Nada é configurado no roteador.
//!
//! Um túnel leva a sinalização (QUIC) e o vídeo (WebRTC), que já são cifrados e
//! autenticados. O primeiro byte de cada pacote diz de quem ele é.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio::net::UdpSocket;
use tokio::sync::watch;
use tokio::task::AbortHandle;

use super::keys::{PunchKey, TAG};
use super::observe::{self, Observations};
use super::wire::{self, Wire};

const CONTROL: u8 = 0;
const SIGNALING: u8 = 1;
const MEDIA: u8 = 2;

const HEADER: usize = 1 + 1 + 8 + 8;
const PUNCH_INTERVAL: Duration = Duration::from_millis(250);
/// Por quanto tempo o anfitrião insiste depois de um aviso.
const HOST_PUNCH_TIME: Duration = Duration::from_secs(25);
/// Também impede que os roteadores esqueçam o caminho.
const KEEPALIVE: Duration = Duration::from_secs(3);
/// Silêncio depois do qual um túnel deixa de ser reaproveitado.
const FRESH: Duration = Duration::from_secs(8);
const EXPIRY: Duration = Duration::from_secs(40);
const OBSERVE_INTERVAL: Duration = Duration::from_secs(20);
/// Só quem tem o convite abre um túnel. É uma proteção de recursos, não o tamanho da sala.
const MAX_TUNNELS: usize = 1024;
/// Aberturas simultâneas. Quem não couber agora bate de novo em segundos.
const MAX_PUNCHES: usize = 64;
const MAX_TARGETS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Kind {
    /// Do participante, em busca do anfitrião.
    Guest = 1,
    /// Do anfitrião, só para abrir o próprio roteador.
    HostPunch = 2,
    /// Do anfitrião, em resposta a [`Kind::Guest`]. Prova que os dois sentidos funcionam.
    HostReply = 3,
}

pub struct Hub {
    v4: Wire,
    v6: Option<Wire>,
    /// Endpoint QUIC deste dispositivo.
    signaling: SocketAddr,
    state: Mutex<State>,
    /// Muda quando um túnel abre.
    opened: watch::Sender<u64>,
}

#[derive(Default)]
struct State {
    /// Chave da sala aberta aqui, se houver.
    accepting: Option<PunchKey>,
    tunnels: HashMap<u64, Tunnel>,
    /// Endereços que provaram pertencer a um túnel.
    sources: HashMap<SocketAddr, u64>,
    punches: HashMap<u64, Punch>,
    observations: Observations,
    observers: Vec<SocketAddr>,
    transaction: [u8; 8],
    observed_at: Option<Instant>,
    counter: u64,
}

struct Tunnel {
    key: PunchKey,
    is_host: bool,
    remote: SocketAddr,
    /// Maior contador recebido. Um pacote copiado por terceiros não passa.
    counter: u64,
    heard: Instant,
    pinged: Instant,
    ports: Arc<Ports>,
    pumps: [AbortHandle; 2],
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        self.pumps.iter().for_each(AbortHandle::abort);
    }
}

/// Pontas locais do túnel. Para o QUIC e o WebRTC, elas são o outro dispositivo.
struct Ports {
    signaling: UdpSocket,
    media: UdpSocket,
    /// Socket do WebRTC, conhecido quando ele envia o primeiro pacote.
    media_app: Mutex<Option<SocketAddr>>,
}

struct Punch {
    key: PunchKey,
    is_host: bool,
    targets: Vec<SocketAddr>,
    until: Instant,
}

/// Endereços locais de um túnel aberto.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TunnelPorts {
    pub id: u64,
    pub signaling: SocketAddr,
    pub media: SocketAddr,
}

/// Encerra as tarefas do [`Hub`] quando descartado.
pub struct HubTasks(Arc<Hub>, Vec<AbortHandle>);

impl Drop for HubTasks {
    fn drop(&mut self) {
        self.1.iter().for_each(AbortHandle::abort);
        self.0.state().tunnels.clear();
    }
}

impl Hub {
    pub fn start(v4: Wire, v6: Option<Wire>, signaling: SocketAddr) -> (Arc<Self>, HubTasks) {
        let state = State { transaction: rand::random(), ..State::default() };
        let hub = Arc::new(Self {
            v4,
            v6,
            signaling,
            state: Mutex::new(state),
            opened: watch::Sender::new(0),
        });
        let mut tasks = vec![tokio::spawn(Arc::clone(&hub).receive(false)).abort_handle()];
        if hub.v6.is_some() {
            tasks.push(tokio::spawn(Arc::clone(&hub).receive(true)).abort_handle());
        }
        tasks.push(tokio::spawn(Arc::clone(&hub).maintain()).abort_handle());
        (Arc::clone(&hub), HubTasks(hub, tasks))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Aceita quem provar conhecer a chave, no lugar da anterior. Túneis abertos continuam.
    pub fn accept(&self, key: Option<PunchKey>) {
        self.state().accepting = key;
    }

    pub fn set_observers(&self, nodes: Vec<SocketAddr>) {
        self.state().observers = nodes;
    }

    /// Pergunta a alguns nós da DHT de onde nossos pacotes chegam.
    pub async fn observe(&self) {
        let (nodes, packet) = {
            let mut state = self.state();
            state.observed_at = Some(Instant::now());
            // Rodízio: um nó que saiu do ar não prende a consulta.
            let count = state.observers.len().min(5);
            state.observers.rotate_left(count);
            (state.observers[..count].to_vec(), observe::ping(&state.transaction))
        };
        for node in nodes {
            self.v4.send(node, &packet).await;
        }
    }

    pub fn observation_count(&self) -> usize {
        self.state().observations.count()
    }

    pub fn is_hard_nat(&self) -> bool {
        self.state().observations.is_hard_nat()
    }

    /// Onde este dispositivo pode ser alcançado: internet, IPv6 e rede local.
    pub fn addresses(&self) -> Vec<SocketAddr> {
        let public = self.state().observations.public().map(SocketAddr::V4);
        let v6 = self.v6.as_ref().and_then(Wire::local);
        public.into_iter().chain(v6).chain(self.v4.local()).filter(|a| is_target(*a)).collect()
    }

    pub fn punch(&self, id: u64, key: PunchKey, is_host: bool, targets: &[SocketAddr]) {
        let targets: Vec<_> =
            targets.iter().copied().filter(|a| is_target(*a)).take(MAX_TARGETS).collect();
        let mut state = self.state();
        if is_host && (state.tunnels.contains_key(&id) || state.punches.len() >= MAX_PUNCHES) {
            return;
        }
        let until = Instant::now() + if is_host { HOST_PUNCH_TIME } else { Duration::from_secs(3600) };
        state.punches.insert(id, Punch { key, is_host, targets, until });
    }

    pub fn stop_punching(&self, id: u64) {
        self.state().punches.remove(&id);
    }

    /// Túnel aberto e com sinal recente.
    pub fn tunnel(&self, id: u64) -> Option<TunnelPorts> {
        let state = self.state();
        let tunnel = state.tunnels.get(&id).filter(|t| t.heard.elapsed() < FRESH)?;
        Some(TunnelPorts {
            id,
            signaling: tunnel.ports.signaling.local_addr().ok()?,
            media: tunnel.ports.media.local_addr().ok()?,
        })
    }

    pub async fn wait_tunnel(&self, id: u64) -> TunnelPorts {
        let mut opened = self.opened.subscribe();
        loop {
            if let Some(tunnel) = self.tunnel(id) {
                return tunnel;
            }
            // O emissor pertence a este `Hub`, então ele existe enquanto esperamos.
            let _ = opened.changed().await;
        }
    }

    async fn send(&self, to: SocketAddr, data: &[u8]) {
        match (to.is_ipv6(), &self.v6) {
            (false, _) => self.v4.send(to, data).await,
            (true, Some(v6)) => v6.send(to, data).await,
            (true, None) => {}
        }
    }

    async fn receive(self: Arc<Self>, v6: bool) {
        let wire = if v6 { self.v6.as_ref().expect("socket IPv6") } else { &self.v4 };
        let mut buffer = vec![0; 2048];
        loop {
            match wire.receive(&mut buffer).await {
                Ok((n, from)) => self.on_packet(&buffer[..n], from).await,
                Err(error) => {
                    tracing::warn!(%error, "leitura UDP falhou");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        }
    }

    async fn on_packet(self: &Arc<Self>, packet: &[u8], from: SocketAddr) {
        match packet {
            [CONTROL, ..] => {
                if let Some(reply) = self.on_control(packet, from) {
                    self.send(from, &reply).await;
                }
            }
            [channel @ (SIGNALING | MEDIA), payload @ ..] => {
                let ports = {
                    let state = self.state();
                    let tunnel = state.sources.get(&from).and_then(|id| state.tunnels.get(id));
                    tunnel.map(|t| Arc::clone(&t.ports))
                };
                let Some(ports) = ports else { return };
                let (socket, app) = if *channel == SIGNALING {
                    (&ports.signaling, Some(self.signaling))
                } else {
                    (&ports.media, *ports.media_app.lock().unwrap_or_else(PoisonError::into_inner))
                };
                if let Some(app) = app {
                    let _ = socket.send_to(payload, app).await;
                }
            }
            _ => {
                let mut state = self.state();
                if let Some(address) = observe::parse(packet, &state.transaction)
                    && state.observers.contains(&from)
                {
                    state.observations.add(from, address);
                }
            }
        }
    }

    /// Trata um pacote de abertura e devolve a resposta, se houver.
    fn on_control(self: &Arc<Self>, packet: &[u8], from: SocketAddr) -> Option<Vec<u8>> {
        let (body, tag) = packet.split_at_checked(HEADER)?;
        let id = u64::from_le_bytes(body[2..10].try_into().ok()?);
        let counter = u64::from_le_bytes(body[10..18].try_into().ok()?);
        let from_guest = body[1] == Kind::Guest as u8;
        let mut state = self.state();
        let key = match (state.tunnels.get(&id), state.punches.get(&id)) {
            (Some(t), _) if t.is_host == from_guest => t.key.clone(),
            (None, Some(p)) if p.is_host == from_guest => p.key.clone(),
            (None, None) if from_guest => state.accepting.clone()?,
            _ => return None,
        };
        if !key.verify(body, tag) || state.tunnels.get(&id).is_some_and(|t| counter <= t.counter) {
            return None;
        }
        if body[1] == Kind::HostPunch as u8 {
            // O anfitrião nos alcança por aqui. Falta saber se o alcançamos também.
            if let Some(punch) = state.punches.get_mut(&id)
                && !punch.targets.contains(&from)
                && punch.targets.len() < 2 * MAX_TARGETS
            {
                punch.targets.push(from);
            }
            return Some(state.message(Kind::Guest, id, &key));
        }
        if !from_guest && body[1] != Kind::HostReply as u8 {
            return None;
        }
        state.sources.insert(from, id);
        let now = Instant::now();
        if let Some(tunnel) = state.tunnels.get_mut(&id) {
            // Trocar de rede muda o endereço do outro lado. O túnel o acompanha.
            tunnel.remote = from;
            tunnel.counter = counter;
            tunnel.heard = now;
        } else {
            if state.tunnels.len() >= MAX_TUNNELS {
                return None;
            }
            let ports = match (wire::loopback(), wire::loopback()) {
                (Ok(signaling), Ok(media)) => {
                    Arc::new(Ports { signaling, media, media_app: Mutex::new(None) })
                }
                _ => return None,
            };
            let pump = |channel| tokio::spawn(Arc::clone(self).pump(id, Arc::clone(&ports), channel)).abort_handle();
            let pumps = [pump(SIGNALING), pump(MEDIA)];
            let tunnel = Tunnel {
                key: key.clone(),
                is_host: from_guest,
                remote: from,
                counter,
                heard: now,
                pinged: now,
                ports,
                pumps,
            };
            state.tunnels.insert(id, tunnel);
            state.punches.remove(&id);
            self.opened.send_modify(|n| *n += 1);
            tracing::info!("caminho direto aberto");
        }
        from_guest.then(|| state.message(Kind::HostReply, id, &key))
    }

    /// Leva ao outro dispositivo o que o QUIC ou o WebRTC envia à ponta local.
    async fn pump(self: Arc<Self>, id: u64, ports: Arc<Ports>, channel: u8) {
        let socket = if channel == SIGNALING { &ports.signaling } else { &ports.media };
        let mut buffer = vec![0; 2048];
        buffer[0] = channel;
        loop {
            let Ok((n, from)) = wire::receive(socket, &mut buffer[1..]).await else { return };
            if channel == MEDIA {
                *ports.media_app.lock().unwrap_or_else(PoisonError::into_inner) = Some(from);
            } else if from.port() != self.signaling.port() {
                continue;
            }
            let Some(remote) = self.state().tunnels.get(&id).map(|t| t.remote) else { return };
            self.send(remote, &buffer[..=n]).await;
        }
    }

    async fn maintain(self: Arc<Self>) {
        loop {
            let (packets, busy, observe) = self.due();
            for (to, packet) in packets {
                self.send(to, &packet).await;
            }
            if observe {
                self.observe().await;
            }
            tokio::time::sleep(if busy { PUNCH_INTERVAL } else { Duration::from_secs(1) }).await;
        }
    }

    fn due(&self) -> (Vec<(SocketAddr, Vec<u8>)>, bool, bool) {
        let now = Instant::now();
        let mut state = self.state();
        state.punches.retain(|_, p| p.until > now);
        state.tunnels.retain(|_, t| now - t.heard < EXPIRY);
        let alive: HashSet<u64> = state.tunnels.keys().copied().collect();
        state.sources.retain(|_, id| alive.contains(id));

        let mut due = Vec::new();
        for (id, punch) in &state.punches {
            let kind = if punch.is_host { Kind::HostPunch } else { Kind::Guest };
            due.extend(punch.targets.iter().map(|to| (*to, kind, *id, punch.key.clone())));
        }
        for (id, tunnel) in state.tunnels.iter_mut().filter(|(_, t)| !t.is_host) {
            if now - tunnel.pinged >= KEEPALIVE {
                tunnel.pinged = now;
                due.push((tunnel.remote, Kind::Guest, *id, tunnel.key.clone()));
            }
        }
        let busy = !state.punches.is_empty();
        let packets = due.into_iter().map(|(to, kind, id, key)| (to, state.message(kind, id, &key))).collect();
        let observe = !state.observers.is_empty()
            && state.observed_at.is_none_or(|at| now - at >= OBSERVE_INTERVAL);
        (packets, busy, observe)
    }
}

impl State {
    fn message(&mut self, kind: Kind, id: u64, key: &PunchKey) -> Vec<u8> {
        // Baseado no relógio para continuar crescendo depois de reabrir o programa.
        let clock = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
        self.counter = clock.max(self.counter + 1);
        let mut packet = Vec::with_capacity(HEADER + TAG);
        packet.extend([CONTROL, kind as u8]);
        packet.extend(id.to_le_bytes());
        packet.extend(self.counter.to_le_bytes());
        packet.extend(key.tag(&packet));
        packet
    }
}

/// Endereços vindos da DHT não podem nos fazer enviar pacotes a esta máquina ou a grupos.
fn is_target(address: SocketAddr) -> bool {
    let ip = address.ip();
    let special = match ip {
        std::net::IpAddr::V4(v4) => v4.is_broadcast() || v4.is_link_local() || v4.octets()[0] == 0,
        std::net::IpAddr::V6(v6) => v6.is_unicast_link_local() || v6.to_ipv4_mapped().is_some(),
    };
    address.port() != 0 && !special && !ip.is_loopback() && !ip.is_multicast() && !ip.is_unspecified()
}
