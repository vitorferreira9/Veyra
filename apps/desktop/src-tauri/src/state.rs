//! Estado do aplicativo, criado uma vez e entregue aos comandos pelo Tauri.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use n0_future::StreamExt;
use serde::Serialize;
use tauri::{AppHandle, Emitter};
use veyra_p2p::{LanEvent, LanRoom, Node, PeerId};
use veyra_session::Volume;
use veyra_video::{Source, Stage};

use crate::error::Result;
use crate::profile::Profile;
use crate::session::{Hosting, Session};

pub const NO_ROOM: &str = "Nenhuma sala aberta neste computador.";

pub struct Desktop {
    pub profile: Profile,
    pub node: Arc<Node>,
    pub stage: Stage,
    /// Do som de quem assiste. Vale já para a sala atual.
    pub volume: Volume,
    pub session: tokio::sync::Mutex<Option<Session>>,
    /// Última lista mostrada. A interface escolhe pela posição.
    sources: Mutex<Vec<Source>>,
    lan: Mutex<Vec<LanRoom>>,
}

/// Sala aberta na mesma rede.
#[derive(Clone, Serialize)]
pub struct Neighbor {
    id: String,
    name: String,
}

impl Desktop {
    pub fn new(profile: Profile, node: Node, stage: Stage, volume: Volume) -> Self {
        Self {
            profile,
            node: Arc::new(node),
            stage,
            volume,
            session: tokio::sync::Mutex::default(),
            sources: Mutex::default(),
            lan: Mutex::default(),
        }
    }

    pub fn set_sources(&self, sources: Vec<Source>) {
        *lock(&self.sources) = sources;
    }

    pub fn source(&self, id: usize) -> Option<Source> {
        lock(&self.sources).get(id).cloned()
    }

    pub fn neighbors(&self) -> Vec<Neighbor> {
        let lan = lock(&self.lan);
        lan.iter().map(|r| Neighbor { id: r.host.to_string(), name: r.name.clone() }).collect()
    }

    pub fn lan_room(&self, host: PeerId) -> Option<LanRoom> {
        lock(&self.lan).iter().find(|r| r.host == host).cloned()
    }

    pub async fn hosting<T>(&self, work: impl FnOnce(&Hosting) -> T) -> Result<T> {
        match &*self.session.lock().await {
            Some(Session::Hosting(hosting)) => Ok(work(hosting)),
            _ => Err(NO_ROOM.into()),
        }
    }

    pub async fn leave(&self) {
        let session = self.session.lock().await.take();
        if let Some(session) = session {
            session.end().await;
        }
    }

    /// Encerra tudo antes de o programa fechar.
    pub async fn shut_down(&self) {
        self.leave().await;
        self.profile.remember_nodes(&self.node).await;
        self.node.close().await;
    }

    /// Acompanha as salas da rede local enquanto o programa estiver aberto.
    pub async fn follow_lan(&self, app: AppHandle) {
        let mut events = self.node.lan_rooms().await;
        while let Some(event) = events.next().await {
            {
                let mut lan = lock(&self.lan);
                let host = match &event {
                    LanEvent::Found(room) => room.host,
                    LanEvent::Gone(host) => *host,
                };
                lan.retain(|r| r.host != host);
                if let LanEvent::Found(room) = event
                    && host != self.node.id()
                {
                    lan.push(room);
                }
            }
            let _ = app.emit("neighbors", self.neighbors());
        }
    }
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}
