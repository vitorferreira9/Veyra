//! Assistir a uma sala, voltando sozinho após quedas.

use std::sync::mpsc as sync;
use std::time::{Duration, Instant};

use tokio::sync::{mpsc, oneshot};
use veyra_p2p::{EndReason, Node, P2pError, RoomTarget, Visitor, join};
use veyra_session::{ReceiverConfig, ReceiverReport, SessionError, Stop, Viewer, WatchEnd};
use veyra_transport::{ConnectedPeer, PeerConfig, ViewerPeer};

use crate::{AppError, Result, StopOnDrop, VIEWER_PATIENCE, blocking};

/// Depois disto sem conseguir voltar, desiste.
const RECONNECT_WINDOW: Duration = Duration::from_secs(60);
const FIRST_RETRY: Duration = Duration::from_millis(250);
const MAX_RETRY: Duration = Duration::from_secs(4);
/// Só durante uma reconexão: intervalo para notar que a janela foi fechada.
const WINDOW_CHECK: Duration = Duration::from_millis(200);

#[derive(Clone)]
pub struct WatchOptions {
    pub visitor: Visitor,
    pub receiver: ReceiverConfig,
    pub peer: PeerConfig,
}

#[derive(Debug)]
pub enum WatchEvent {
    WaitingApproval,
    Joined { room: String },
    Reconnecting,
    Report(Box<ReceiverReport>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchResult {
    ByUser,
    RoomEnded,
    Removed,
    Replaced,
}

pub async fn watch_room(
    node: &Node,
    target: &RoomTarget,
    mut options: WatchOptions,
    stop: Stop,
    events: mpsc::Sender<WatchEvent>,
) -> Result<WatchResult> {
    options.receiver.patience = Some(VIEWER_PATIENCE);
    let _guard = StopOnDrop(stop.clone());
    let screen = Screen::spawn(options.receiver.clone(), stop.clone(), events.clone())?;
    let mut lost_at: Option<Instant> = None;
    let mut delay = FIRST_RETRY;
    while !stop.is_requested() {
        let attempt = connect(node, target, &options, &events).await;
        let (link, peer) = match attempt {
            Ok(connected) => connected,
            Err(error) => {
                let Some(since) = lost_at.filter(|_| is_temporary(&error)) else { return Err(error) };
                if since.elapsed() > RECONNECT_WINDOW {
                    return Err(AppError::ReconnectFailed);
                }
                tracing::debug!(%error, "nova tentativa em breve");
                tokio::time::sleep(delay).await;
                delay = (delay * 2).min(MAX_RETRY);
                continue;
            }
        };
        let _ = events.send(WatchEvent::Joined { room: link.room_name.clone() }).await;
        let started = Instant::now();
        let watching = screen.watch(peer);
        tokio::pin!(watching);
        let finished = tokio::select! {
            result = &mut watching => result,
            reason = link.closed() => {
                let result = match reason {
                    EndReason::RoomEnded => Some(WatchResult::RoomEnded),
                    EndReason::Removed => Some(WatchResult::Removed),
                    EndReason::Replaced => Some(WatchResult::Replaced),
                    // Só a sinalização caiu. O vídeo pode seguir por seu próprio caminho.
                    EndReason::Lost => None,
                };
                if let Some(result) = result {
                    return Ok(result); // `_guard` fecha a janela
                }
                watching.await
            }
        };
        match finished? {
            Ok(WatchEnd::ByUser) => break,
            Ok(WatchEnd::Disconnected) => {}
            // Já houve caminho antes: a rede pode ainda estar voltando.
            Err(SessionError::NoDirectPath) if lost_at.is_some() => {}
            Err(error) => return Err(error.into()),
        }
        // Quedas logo após entrar somam no mesmo prazo, para não repetir para sempre.
        if lost_at.is_none() || started.elapsed() > RECONNECT_WINDOW {
            lost_at = Some(Instant::now());
        }
        delay = FIRST_RETRY;
        let _ = events.send(WatchEvent::Reconnecting).await;
    }
    Ok(WatchResult::ByUser)
}

async fn connect(
    node: &Node,
    target: &RoomTarget,
    options: &WatchOptions,
    events: &mpsc::Sender<WatchEvent>,
) -> Result<(veyra_p2p::RoomLink, ConnectedPeer)> {
    let (mut link, offer) = join(node, target, &options.visitor, || {
        let _ = events.try_send(WatchEvent::WaitingApproval);
    })
    .await?;
    let config = PeerConfig { tunnel: link.tunnel, ..options.peer.clone() };
    let (viewer, answer) = blocking(move || ViewerPeer::answer(&config, &offer)).await??;
    link.answer(answer).await?;
    Ok((link, viewer.into_connected()))
}

fn is_temporary(error: &AppError) -> bool {
    matches!(
        error,
        AppError::P2p(P2pError::Unreachable(_) | P2pError::Lost
                | P2pError::Timeout
                | P2pError::Network(_)
                | P2pError::RoomNotFound
                | P2pError::NoDirectPath)
    )
}

type Job = (ConnectedPeer, oneshot::Sender<veyra_session::Result<WatchEnd>>);

/// Thread dona da janela. Ela abre na primeira conexão e sobrevive às quedas.
struct Screen(sync::Sender<Job>);

impl Screen {
    fn spawn(config: ReceiverConfig, stop: Stop, events: mpsc::Sender<WatchEvent>) -> Result<Self> {
        let (jobs, queue) = sync::channel();
        std::thread::Builder::new()
            .name("veyra-watch".into())
            .spawn(move || run_screen(config, stop, &events, &queue))
            .map_err(|_| AppError::Task)?;
        Ok(Self(jobs))
    }

    async fn watch(&self, peer: ConnectedPeer) -> Result<veyra_session::Result<WatchEnd>> {
        let (reply, result) = oneshot::channel();
        self.0.send((peer, reply)).map_err(|_| AppError::Task)?;
        result.await.map_err(|_| AppError::Task)
    }
}

fn run_screen(
    config: ReceiverConfig,
    stop: Stop,
    events: &mpsc::Sender<WatchEvent>,
    queue: &sync::Receiver<Job>,
) {
    let Ok((mut peer, mut reply)) = queue.recv() else { return };
    let mut viewer = match Viewer::open(config, stop.clone()) {
        Ok(viewer) => viewer,
        Err(error) => {
            let _ = reply.send(Err(error));
            return;
        }
    };
    loop {
        let result = viewer.watch(peer, |report| {
            let _ = events.try_send(WatchEvent::Report(Box::new(report.clone())));
        });
        let _ = reply.send(result);
        (peer, reply) = loop {
            match queue.recv_timeout(WINDOW_CHECK) {
                Ok(job) => break job,
                Err(sync::RecvTimeoutError::Disconnected) => return,
                Err(sync::RecvTimeoutError::Timeout) if viewer.is_closed() => stop.request(),
                Err(sync::RecvTimeoutError::Timeout) => {}
            }
        };
    }
}
