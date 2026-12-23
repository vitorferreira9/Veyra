//! Lado do anfitrião: recebe pedidos, aplica as regras e entrega participantes.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use iroh::endpoint::{Connection, Incoming, RecvStream, SendStream};
use tokio::sync::{Semaphore, mpsc, oneshot, watch};
use veyra_core::room::{Admission, DenyReason, PasswordCheck, Proof, Request, Trust, admit, clean_name};

use crate::internet::{Reachability, RoomKeys};
use crate::invite::{RoomInvite, unix_now};
use crate::limiter::AttemptLimiter;
use crate::protocol::{self, Answer, CloseCode, Hello, HostMessage, REPLY_TIMEOUT, within};
use crate::password::PasswordProof;
use crate::{Node, P2pError, Password, PeerId, Result};

/// Tempo para o anfitrião responder a um pedido.
pub(crate) const APPROVAL_TIMEOUT: Duration = Duration::from_secs(120);
/// Conexões que ainda não viraram participantes.
const MAX_PENDING: usize = 128;
/// Folga para quedas seguidas de um participante legítimo.
const ENTRIES: (usize, usize) = (12, 600);
/// Senhas erradas por minuto: por dispositivo e somando todos.
const WRONG_PASSWORDS: (usize, usize) = (5, 60);

/// O que o anfitrião pode mudar com a sala aberta. Quem já está dentro permanece.
#[derive(Debug, Clone)]
pub struct RoomSettings {
    pub name: String,
    /// Aparece na lista da rede local.
    pub visible: bool,
    /// `None`: sem limite de pessoas.
    pub capacity: Option<usize>,
    pub password: Option<Password>,
    /// Perguntar ao anfitrião sobre cada desconhecido. Só pode ser dispensado com senha.
    pub approval: bool,
}

#[derive(Debug, Clone)]
pub struct RoomConfig {
    pub settings: RoomSettings,
    pub invite_lifetime: Duration,
}

/// Regras em vigor. Guarda só a prova da senha.
struct Rules {
    name: String,
    visible: bool,
    capacity: Option<usize>,
    password: Option<PasswordProof>,
    approval: bool,
}

impl Rules {
    async fn new(settings: RoomSettings, host: PeerId, room: u128) -> Result<Self> {
        Ok(Self {
            name: clean_name(&settings.name),
            visible: settings.visible,
            capacity: settings.capacity,
            password: PasswordProof::of(settings.password, host, room).await?,
            approval: settings.approval,
        })
    }

    fn check(&self, offered: Option<&PasswordProof>) -> PasswordCheck {
        match (&self.password, offered) {
            (None, _) => PasswordCheck::NotSet,
            (Some(_), None) => PasswordCheck::Missing,
            (Some(expected), Some(offered)) if expected.matches(offered) => PasswordCheck::Correct,
            _ => PasswordCheck::Wrong,
        }
    }
}

pub enum HostEvent {
    /// Um desconhecido quer entrar. Descartar o pedido equivale a recusar.
    JoinRequested(JoinRequest),
    Admitted(Participant),
}

pub struct JoinRequest {
    pub peer: PeerId,
    pub name: String,
    pub has_invite: bool,
    reply: oneshot::Sender<bool>,
}

impl JoinRequest {
    pub fn answer(self, accept: bool) {
        // Só falha se quem pediu já desistiu.
        let _ = self.reply.send(accept);
    }
}

struct Shared {
    room: u128,
    invite_lifetime: Duration,
    trust: Box<dyn Fn(PeerId) -> Trust + Send + Sync>,
    state: Mutex<State>,
}

struct State {
    token: u128,
    expires_at: u64,
    rules: Rules,
    entries: AttemptLimiter,
    wrong_passwords: AttemptLimiter,
    approved: HashSet<PeerId>,
    removed: HashSet<PeerId>,
    present: HashMap<PeerId, Connection>,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub struct RoomHost {
    node: Arc<Node>,
    shared: Arc<Shared>,
    accepting: tokio::task::JoinHandle<()>,
    serving: Option<tokio::task::JoinHandle<()>>,
    keys: watch::Sender<RoomKeys>,
    reachability: watch::Receiver<Reachability>,
}

impl RoomHost {
    /// Abre a sala. `trust` consulta o que o usuário já decidiu sobre cada dispositivo.
    pub async fn open(
        node: Arc<Node>,
        config: RoomConfig,
        trust: impl Fn(PeerId) -> Trust + Send + Sync + 'static,
        events: mpsc::Sender<HostEvent>,
    ) -> Result<Self> {
        let room = rand::random();
        let rules = Rules::new(config.settings, node.id(), room).await?;
        node.announce(rules.visible.then_some((room, &rules.name)))?;
        let (token, invite_lifetime) = (rand::random(), config.invite_lifetime);
        let keys = watch::Sender::new(RoomKeys::derive(&node.id(), room, token));
        let (status, reachability) = watch::channel(Reachability::LanOnly);
        let state = State {
            token,
            expires_at: unix_now() + invite_lifetime.as_secs(),
            rules,
            entries: AttemptLimiter::new(ENTRIES.0, ENTRIES.1),
            wrong_passwords: AttemptLimiter::new(WRONG_PASSWORDS.0, WRONG_PASSWORDS.1),
            approved: HashSet::new(),
            removed: HashSet::new(),
            present: HashMap::new(),
        };
        let shared =
            Arc::new(Shared { room, invite_lifetime, trust: Box::new(trust), state: Mutex::new(state) });
        let accepting = tokio::spawn(accept_loop(Arc::clone(&node), Arc::clone(&shared), events));
        let serving = node.internet.is_some().then(|| {
            let (node, keys) = (Arc::clone(&node), keys.subscribe());
            tokio::spawn(async move {
                if let Some(internet) = &node.internet {
                    internet.serve(keys, status).await;
                }
            })
        });
        Ok(Self { node, shared, accepting, serving, keys, reachability })
    }

    /// Troca as regras. Quem está na sala continua, mesmo acima do novo limite. Com outra
    /// senha, quem já tinha saído precisa dela para voltar.
    pub async fn configure(&self, settings: RoomSettings) -> Result<()> {
        let rules = Rules::new(settings, self.node.id(), self.shared.room).await?;
        self.node.announce(rules.visible.then_some((self.shared.room, &rules.name)))?;
        let mut state = self.shared.state();
        let State { rules: old, approved, present, .. } = &mut *state;
        let same = match (&old.password, &rules.password) {
            (Some(old), Some(new)) => old.matches(new),
            (old, new) => old.is_none() && new.is_none(),
        };
        if !same {
            approved.retain(|peer| present.contains_key(peer));
        }
        *old = rules;
        Ok(())
    }

    pub fn invite(&self) -> RoomInvite {
        let state = self.shared.state();
        RoomInvite {
            host: self.node.id(),
            room: self.shared.room,
            token: state.token,
            expires_at: state.expires_at,
            addresses: self.node.addresses(),
        }
    }

    /// Se a sala já pode ser alcançada de outras redes.
    pub fn reachability(&self) -> watch::Receiver<Reachability> {
        self.reachability.clone()
    }

    /// Invalida os convites já enviados. Quem está na sala continua nela.
    pub fn revoke_invites(&self) {
        let mut state = self.shared.state();
        state.token = rand::random();
        state.expires_at = unix_now() + self.shared.invite_lifetime.as_secs();
        self.keys.send_replace(RoomKeys::derive(&self.node.id(), self.shared.room, state.token));
    }

    /// Retira o participante. Para voltar, ele precisa de nova aprovação.
    pub fn remove(&self, peer: PeerId) {
        let mut state = self.shared.state();
        state.approved.remove(&peer);
        state.removed.insert(peer);
        if let Some(connection) = state.present.remove(&peer) {
            protocol::close(&connection, CloseCode::Removed);
        }
    }

    /// Encerra a sala e avisa todos. O `Node` continua utilizável.
    pub fn close(&self) {
        self.accepting.abort();
        if let (Some(serving), Some(internet)) = (&self.serving, &self.node.internet) {
            serving.abort();
            internet.stop_serving();
        }
        if let Err(error) = self.node.announce(None) {
            tracing::warn!(%error, "o anúncio da sala não foi retirado");
        }
        for (_, connection) in self.shared.state().present.drain() {
            protocol::close(&connection, CloseCode::RoomEnded);
        }
    }
}

impl Drop for RoomHost {
    fn drop(&mut self) {
        self.close();
    }
}

async fn accept_loop(node: Arc<Node>, shared: Arc<Shared>, events: mpsc::Sender<HostEvent>) {
    let pending = Arc::new(Semaphore::new(MAX_PENDING));
    // Os atendimentos morrem junto com este laço.
    let mut tasks = tokio::task::JoinSet::new();
    while let Some(incoming) = node.endpoint.accept().await {
        while tasks.try_join_next().is_some() {}
        let Ok(permit) = Arc::clone(&pending).try_acquire_owned() else {
            incoming.refuse();
            continue;
        };
        let (shared, events) = (Arc::clone(&shared), events.clone());
        let node = Arc::clone(&node);
        tasks.spawn(async move {
            if let Err(error) = receive_visitor(&node, incoming, shared, events).await {
                tracing::debug!(%error, "pedido de entrada encerrado");
            }
            drop(permit);
        });
    }
}

async fn receive_visitor(
    node: &Node,
    incoming: Incoming,
    shared: Arc<Shared>,
    events: mpsc::Sender<HostEvent>,
) -> Result<()> {
    let (connection, mut send, receive, hello) = within(REPLY_TIMEOUT, async {
        let connection = incoming.await.map_err(|_| P2pError::Lost)?;
        let (send, mut receive) = connection.accept_bi().await.map_err(|_| P2pError::Lost)?;
        let hello: Hello = protocol::receive(&mut receive).await?;
        Ok((connection, send, receive, hello))
    })
    .await?;
    let peer = connection.remote_id();
    let name = clean_name(&hello.name);

    let decision = match evaluate(&shared, peer, &hello) {
        Admission::Admit => Ok(()),
        Admission::Deny(reason) => Err(reason),
        Admission::AskHost => {
            protocol::send(&mut send, &HostMessage::Waiting).await?;
            let has_invite = hello.token.is_some();
            ask_host(&connection, &events, peer, name.clone(), has_invite).await?
        }
    };
    let decision = decision.and_then(|()| enter(&shared, peer, &connection));
    if let Err(reason) = decision {
        protocol::send(&mut send, &HostMessage::Denied(reason)).await?;
        let _ = send.finish();
        // Fechar já perderia a mensagem. Quem pediu fecha ao recebê-la.
        let _ = tokio::time::timeout(Duration::from_secs(3), connection.closed()).await;
        return Ok(());
    }
    let tunnel = hello.tunnel.zip(node.internet.as_ref()).and_then(|(id, i)| i.tunnel(id));
    let participant = Participant { peer, name, tunnel: tunnel.map(|t| t.media), connection, send, receive, shared };
    events.send(HostEvent::Admitted(participant)).await.map_err(|_| P2pError::Lost)
}

fn evaluate(shared: &Shared, peer: PeerId, hello: &Hello) -> Admission {
    if hello.version != protocol::VERSION {
        return Admission::Deny(DenyReason::IncompatibleVersion);
    }
    let trust = (shared.trust)(peer);
    let now = Instant::now();
    let mut state = shared.state();
    let approved_before = hello.room == shared.room && state.approved.contains(&peer);
    // Uma queda do anfitrião traz todos de volta ao mesmo tempo. Eles não disputam vagas.
    if !approved_before && !state.entries.allow(peer, now) {
        return Admission::Deny(DenyReason::TooManyAttempts);
    }
    let proof = match hello.token {
        _ if hello.room != shared.room => Proof::Invalid,
        None => Proof::Missing,
        Some(token) if token == state.token && unix_now() < state.expires_at => Proof::Valid,
        Some(_) => Proof::Invalid,
    };
    let password = state.rules.check(hello.password.as_ref());
    let admission = admit(Request {
        trust,
        proof,
        password,
        approval: state.rules.approval,
        approved_before,
        removed: state.removed.contains(&peer),
        room_visible: state.rules.visible,
        room_full: is_full(&state, peer),
    });
    if approved_before || !matches!(password, PasswordCheck::Wrong | PasswordCheck::Correct) {
        return admission;
    }
    // Esgotado o limite, nem a senha certa entra. Senão ainda valeria a pena tentar todas.
    if state.wrong_passwords.is_exhausted(peer, now) {
        return Admission::Deny(DenyReason::TooManyAttempts);
    }
    if admission == Admission::Deny(DenyReason::WrongPassword) {
        state.wrong_passwords.record(peer, now);
    }
    admission
}

/// Quem está voltando ocupa o próprio lugar, por isso não conta.
fn is_full(state: &State, peer: PeerId) -> bool {
    let others = state.present.keys().filter(|p| **p != peer).count();
    state.rules.capacity.is_some_and(|capacity| others >= capacity)
}

async fn ask_host(
    connection: &Connection,
    events: &mpsc::Sender<HostEvent>,
    peer: PeerId,
    name: String,
    has_invite: bool,
) -> Result<Result<(), DenyReason>> {
    let (reply, answer) = oneshot::channel();
    let request = JoinRequest { peer, name, has_invite, reply };
    events.send(HostEvent::JoinRequested(request)).await.map_err(|_| P2pError::Lost)?;
    tokio::select! {
        answer = answer => Ok(if answer.unwrap_or(false) { Ok(()) } else { Err(DenyReason::Rejected) }),
        () = tokio::time::sleep(APPROVAL_TIMEOUT) => Ok(Err(DenyReason::Rejected)),
        _ = connection.closed() => Err(P2pError::Lost),
    }
}

/// Ocupa o lugar na sala. Confere a lotação de novo, pois a aprovação pode ter demorado.
fn enter(shared: &Shared, peer: PeerId, connection: &Connection) -> Result<(), DenyReason> {
    let mut state = shared.state();
    if is_full(&state, peer) {
        return Err(DenyReason::Full);
    }
    state.removed.remove(&peer);
    state.approved.insert(peer);
    if let Some(old) = state.present.insert(peer, connection.clone()) {
        protocol::close(&old, CloseCode::Replaced);
    }
    Ok(())
}

/// Dispositivo aceito. Descartar o valor o retira da sala, mas ele pode voltar.
pub struct Participant {
    pub peer: PeerId,
    pub name: String,
    /// Por onde o vídeo pode chegar a ele quando as redes são diferentes.
    pub tunnel: Option<SocketAddr>,
    connection: Connection,
    send: SendStream,
    receive: RecvStream,
    shared: Arc<Shared>,
}

impl Participant {
    /// Entrega a oferta de mídia e devolve a resposta.
    pub async fn negotiate(&mut self, sdp: String) -> Result<String> {
        let room_name = self.shared.state().rules.name.clone();
        within(REPLY_TIMEOUT, async {
            protocol::send(&mut self.send, &HostMessage::Offer { room_name, sdp }).await?;
            Ok(protocol::receive::<Answer>(&mut self.receive).await?.sdp)
        })
        .await
    }

    /// Resolve quando o participante sai, cai, é retirado ou volta por outra conexão.
    pub fn closed(&self) -> impl Future<Output = ()> + Send + 'static {
        let connection = self.connection.clone();
        async move {
            connection.closed().await;
        }
    }
}

impl Drop for Participant {
    fn drop(&mut self) {
        let mut state = self.shared.state();
        let id = self.connection.stable_id();
        // Se ele já voltou por outra conexão, o lugar pertence à nova.
        if state.present.get(&self.peer).is_some_and(|c| c.stable_id() == id) {
            state.present.remove(&self.peer);
        }
        protocol::close(&self.connection, CloseCode::Left);
    }
}
