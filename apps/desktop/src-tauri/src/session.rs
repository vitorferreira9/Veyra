//! A sala em que este dispositivo está, como anfitrião ou espectador.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use veyra_app::{AppError, HostedRoom, RoomEvent, WatchEvent, WatchOptions, WatchResult, watch_room};
use veyra_core::room::DenyReason;
use veyra_p2p::{JoinRequest, Node, P2pError, PeerId, Reachability, RoomTarget};
use veyra_session::{SoundState, Stop};
use veyra_transport::{PathKind, TransportStats};

use crate::error::Result;

const CHANNEL: &str = "room";

/// O que a interface precisa saber, na ordem em que acontece.
#[derive(Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Notice {
    Reachability { state: &'static str },
    Requested { id: u64, peer: String, name: String, has_invite: bool },
    Joined { peer: String, name: String },
    Left { peer: String },
    ShareEnded { error: Option<String> },
    Sending { peer: String, fps: f64, sound_failed: bool, stats: LinkStats },
    WaitingApproval,
    Entered { room: String },
    Reconnecting,
    Watching {
        width: u32,
        height: u32,
        fps: f64,
        latency_ms: Option<f64>,
        /// O som chega, mas este computador não consegue tocar.
        sound_failed: bool,
        stats: LinkStats,
    },
    /// Fim para o espectador. `error` só existe quando algo falhou.
    Ended { reason: &'static str, error: Option<String> },
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkStats {
    mbps: f64,
    rtt_ms: Option<f64>,
    loss_percent: Option<f64>,
    path: Option<&'static str>,
}

impl LinkStats {
    fn new(stats: &TransportStats, mbps: f64) -> Self {
        Self {
            mbps,
            rtt_ms: stats.rtt_ms,
            loss_percent: stats.loss_percent,
            path: stats.path.map(|path| match path {
                PathKind::DirectLan => "lan",
                PathKind::DirectInternet => "internet",
            }),
        }
    }
}

fn notify(app: &AppHandle, notice: Notice) {
    if let Err(error) = app.emit(CHANNEL, notice) {
        tracing::warn!(%error, "a interface não recebeu um aviso");
    }
}

type Requests = Arc<Mutex<HashMap<u64, JoinRequest>>>;

pub struct Hosting {
    pub room: HostedRoom,
    requests: Requests,
    pump: JoinHandle<()>,
    status: JoinHandle<()>,
}

pub struct Watching {
    stop: Stop,
    task: JoinHandle<()>,
}

pub enum Session {
    Hosting(Hosting),
    Watching(Watching),
}

impl Session {
    pub async fn end(self) {
        match self {
            Self::Hosting(hosting) => {
                hosting.status.abort();
                hosting.room.close().await;
                hosting.pump.abort();
            }
            Self::Watching(watching) => {
                watching.stop.request();
                // A espera por aprovação ou conexão não olha para `stop`.
                watching.task.abort();
                let _ = watching.task.await;
            }
        }
    }
}

impl Hosting {
    pub fn start(app: AppHandle, room: HostedRoom, mut events: mpsc::Receiver<RoomEvent>) -> Self {
        let requests = Requests::default();
        let mut reachability = room.reachability();
        let status = tokio::spawn({
            let app = app.clone();
            async move {
                loop {
                    let state = match *reachability.borrow_and_update() {
                        Reachability::LanOnly => "lanOnly",
                        Reachability::Connecting => "connecting",
                        Reachability::Ready => "ready",
                        Reachability::Limited => "limited",
                        Reachability::Offline => "offline",
                    };
                    notify(&app, Notice::Reachability { state });
                    if reachability.changed().await.is_err() {
                        return;
                    }
                }
            }
        });
        let pump = tokio::spawn({
            let requests = Arc::clone(&requests);
            async move {
                let mut next_id = 0;
                while let Some(event) = events.recv().await {
                    let notice = match event {
                        RoomEvent::JoinRequested(request) => {
                            next_id += 1;
                            let notice = Notice::Requested {
                                id: next_id,
                                peer: request.peer.to_string(),
                                name: request.name.clone(),
                                has_invite: request.has_invite,
                            };
                            lock(&requests).insert(next_id, request);
                            notice
                        }
                        RoomEvent::Joined { peer, name } => {
                            Notice::Joined { peer: peer.to_string(), name }
                        }
                        RoomEvent::Left { peer, error, .. } => {
                            if let Some(error) = error {
                                tracing::info!(%error, "participante saiu");
                            }
                            Notice::Left { peer: peer.to_string() }
                        }
                        RoomEvent::ShareEnded { error } => {
                            Notice::ShareEnded { error: error.map(|e| e.to_string()) }
                        }
                        RoomEvent::Report { peer, report } => Notice::Sending {
                            peer: peer.to_string(),
                            fps: report.sent_fps,
                            sound_failed: report.sound == SoundState::Failed,
                            stats: LinkStats::new(&report.transport, report.transport.sent_mbps),
                        },
                    };
                    notify(&app, notice);
                }
            }
        });
        Self { room, requests, pump, status }
    }

    /// Retira um pedido da espera. `None` se a pessoa já desistiu ou foi respondida.
    pub fn take_request(&self, id: u64) -> Option<JoinRequest> {
        lock(&self.requests).remove(&id)
    }

    pub fn remove(&self, peer: PeerId) {
        self.room.remove(peer);
    }
}

fn lock(requests: &Requests) -> std::sync::MutexGuard<'_, HashMap<u64, JoinRequest>> {
    requests.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Watching {
    pub fn start(app: AppHandle, node: Arc<Node>, target: RoomTarget, options: WatchOptions) -> Result<Self> {
        let stop = Stop::new()?;
        let (sender, mut events) = mpsc::channel(32);
        let task = tokio::spawn({
            let stop = stop.clone();
            async move {
                let watching = watch_room(&node, &target, options, stop, sender);
                tokio::pin!(watching);
                let result = loop {
                    tokio::select! {
                        result = &mut watching => break result,
                        Some(event) = events.recv() => notify(&app, watch_notice(event)),
                    }
                };
                let (reason, error) = match result {
                    Ok(WatchResult::ByUser) => ("byUser", None),
                    Ok(WatchResult::RoomEnded) => ("roomEnded", None),
                    Ok(WatchResult::Removed) => ("removed", None),
                    Ok(WatchResult::Replaced) => ("replaced", None),
                    // A interface pede a senha e tenta de novo.
                    Err(AppError::P2p(P2pError::Denied(DenyReason::PasswordRequired))) => ("passwordRequired", None),
                    Err(AppError::P2p(P2pError::Denied(DenyReason::WrongPassword))) => ("wrongPassword", None),
                    Err(error) => ("failed", Some(error.to_string())),
                };
                notify(&app, Notice::Ended { reason, error });
            }
        });
        Ok(Self { stop, task })
    }
}

fn watch_notice(event: WatchEvent) -> Notice {
    match event {
        WatchEvent::WaitingApproval => Notice::WaitingApproval,
        WatchEvent::Joined { room } => Notice::Entered { room },
        WatchEvent::Reconnecting => Notice::Reconnecting,
        WatchEvent::Report(report) => Notice::Watching {
            width: report.size.0,
            height: report.size.1,
            fps: report.presented_fps,
            latency_ms: (report.presented_fps > 0.0).then_some(report.end_to_end_ms.p50),
            sound_failed: report.sound.error.is_some(),
            stats: LinkStats::new(&report.transport, report.transport.received_mbps),
        },
    }
}
