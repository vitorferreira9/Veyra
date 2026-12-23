//! Hospedar uma sala: aceita participantes e os liga à transmissão.

use std::sync::Arc;

use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::{JoinHandle, JoinSet};
use veyra_core::room::Trust;
use veyra_p2p::{HostEvent, JoinRequest, Node, Participant, PeerId, Reachability, RoomConfig, RoomHost, RoomInvite, RoomSettings};
use veyra_session::{Broadcast, SenderConfig, SenderReport};
use veyra_storage::Store;
use veyra_transport::{HostPeer, PeerConfig};
use veyra_video::Source;

use crate::{AppError, HOST_PATIENCE, Result, blocking};

pub enum RoomEvent {
    JoinRequested(JoinRequest),
    Joined { peer: PeerId, name: String },
    Left { peer: PeerId, name: String, error: Option<AppError> },
    /// A tela parou sem o anfitrião pedir: a janela fechou ou houve uma falha.
    ShareEnded { error: Option<AppError> },
    /// Métricas do envio para um participante, uma vez por segundo.
    Report { peer: PeerId, report: Box<SenderReport> },
}

pub struct HostedRoom {
    room: RoomHost,
    broadcast: Arc<Broadcast>,
    serving: JoinHandle<()>,
}

impl HostedRoom {
    pub async fn open(
        node: Arc<Node>,
        config: RoomConfig,
        peer: PeerConfig,
        store: Arc<Store>,
        events: mpsc::Sender<RoomEvent>,
    ) -> Result<Self> {
        let (sender, visitors) = mpsc::channel(16);
        let trust_store = Arc::clone(&store);
        let trust = move |peer: PeerId| {
            trust_store.trust(&peer.to_string()).unwrap_or_else(|error| {
                // Sem saber se houve bloqueio, o anfitrião decide.
                tracing::warn!(%error, "confiança não consultada");
                Trust::Unknown
            })
        };
        let ended = events.clone();
        let broadcast = Arc::new(Broadcast::start(Some(HOST_PATIENCE), move |error| {
            let _ = ended.blocking_send(RoomEvent::ShareEnded { error: error.map(Into::into) });
        })?);
        let room = RoomHost::open(node, config, trust, sender).await?;
        let serving = tokio::spawn(serve(visitors, Arc::clone(&broadcast), peer, store, events));
        Ok(Self { room, broadcast, serving })
    }

    /// Mostra uma tela ou janela a todos, no lugar da anterior se houver.
    pub fn share(&self, source: Source, config: SenderConfig) {
        self.broadcast.share(source, config);
    }

    /// Liga ou desliga o som da tela compartilhada.
    pub fn set_sound(&self, enabled: bool) {
        self.broadcast.set_sound(enabled);
    }

    /// Com um monitor compartilhado, quais programas do mixer são ouvidos. `None`: todos.
    pub fn set_programs(&self, programs: Option<Vec<String>>) {
        self.broadcast.set_programs(programs);
    }

    pub fn stop_sharing(&self) {
        self.broadcast.stop_sharing();
    }

    pub fn invite(&self) -> RoomInvite {
        self.room.invite()
    }

    /// Se a sala já pode ser alcançada de outras redes.
    pub fn reachability(&self) -> watch::Receiver<Reachability> {
        self.room.reachability()
    }

    /// Muda nome, senha, limite e visibilidade sem tirar ninguém.
    pub async fn configure(&self, settings: RoomSettings) -> Result<()> {
        Ok(self.room.configure(settings).await?)
    }

    pub fn revoke_invites(&self) {
        self.room.revoke_invites();
    }

    pub fn remove(&self, peer: PeerId) {
        self.room.remove(peer);
    }

    /// Avisa os participantes e espera os envios terminarem.
    ///
    /// Continue lendo os eventos enquanto espera: as saídas são entregues por eles.
    pub async fn close(self) {
        self.broadcast.stop_sharing();
        self.room.close();
        // Sem o anfitrião, a fila de visitantes acaba e `serve` termina.
        drop(self.room);
        let _ = self.serving.await;
    }
}

async fn serve(
    mut visitors: mpsc::Receiver<HostEvent>,
    broadcast: Arc<Broadcast>,
    peer: PeerConfig,
    store: Arc<Store>,
    events: mpsc::Sender<RoomEvent>,
) {
    let mut sessions = JoinSet::new();
    while let Some(event) = visitors.recv().await {
        while sessions.try_join_next().is_some() {}
        match event {
            HostEvent::JoinRequested(request) => {
                remember(&store, request.peer, &request.name);
                if events.send(RoomEvent::JoinRequested(request)).await.is_err() {
                    break;
                }
            }
            HostEvent::Admitted(participant) => {
                remember(&store, participant.peer, &participant.name);
                sessions.spawn(attend(participant, Arc::clone(&broadcast), peer.clone(), events.clone()));
            }
        }
    }
    sessions.join_all().await;
}

fn remember(store: &Store, peer: PeerId, name: &str) {
    if let Err(error) = store.remember(&peer.to_string(), name) {
        tracing::warn!(%error, "contato não registrado");
    }
}

async fn attend(
    participant: Participant,
    broadcast: Arc<Broadcast>,
    config: PeerConfig,
    events: mpsc::Sender<RoomEvent>,
) {
    let (peer, name) = (participant.peer, participant.name.clone());
    let error = stream(participant, &broadcast, config, &events).await.err();
    // A interface pode já ter fechado.
    let _ = events.send(RoomEvent::Left { peer, name, error }).await;
}

async fn stream(
    mut participant: Participant,
    broadcast: &Broadcast,
    mut config: PeerConfig,
    events: &mpsc::Sender<RoomEvent>,
) -> Result<()> {
    config.tunnel = participant.tunnel;
    let (host, offer) = blocking(move || HostPeer::offer(&config)).await??;
    let answer = participant.negotiate(offer).await?;
    let connected = host.accept_sdp(&answer)?;
    let (peer, name) = (participant.peer, participant.name.clone());
    let _ = events.send(RoomEvent::Joined { peer, name }).await;

    let (done, mut finished) = oneshot::channel();
    let reports = events.clone();
    let member = broadcast.add(
        connected,
        move |report| {
            // Interface ocupada perde uma medida, nunca atrasa o vídeo.
            let _ = reports.try_send(RoomEvent::Report { peer, report: Box::new(report) });
        },
        move |result| {
            let _ = done.send(result);
        },
    );
    let result = tokio::select! {
        result = &mut finished => result,
        () = participant.closed() => {
            drop(member);
            finished.await
        }
    };
    Ok(result.map_err(|_| AppError::Task)??)
}
