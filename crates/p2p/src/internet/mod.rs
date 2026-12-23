//! Salas entre redes diferentes, sem servidor e sem configurar o roteador.
//!
//! Os dois dispositivos deixam seus endereços, cifrados com uma chave do convite,
//! na DHT pública do BitTorrent. Depois abrem um caminho direto entre si.

mod hub;
mod keys;
mod observe;
mod rendezvous;
#[cfg(test)]
mod simulation;
#[cfg(test)]
mod tests;
mod wire;

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::{OnceCell, watch};

pub use hub::TunnelPorts;
use hub::{Hub, HubTasks};
pub use keys::RoomKeys;
use rendezvous::{Knock, Rendezvous, Whereabouts};
use wire::Wire;

use crate::{P2pError, Result, network};

/// Prazo total de quem entra. Gravar e ler na DHT leva alguns segundos.
const REACH_TIMEOUT: Duration = Duration::from_secs(50);
const OBSERVE_TIMEOUT: Duration = Duration::from_millis(1500);
const KNOCK_CHECK: Duration = Duration::from_secs(5);
/// Registros da DHT somem em cerca de duas horas.
const REPUBLISH: Duration = Duration::from_secs(30 * 60);
/// Pausa entre leituras da caixa de entrada logo após abrir a sala ou alguém bater.
const ACTIVE_PAUSE: Duration = Duration::from_secs(2);
const ACTIVE_PERIOD: Duration = Duration::from_secs(10 * 60);
/// Pausa depois disso, para não ocupar a rede de encontro à toa.
const QUIET_PAUSE: Duration = Duration::from_secs(12);
const RETRY_PAUSE: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Default)]
pub struct InternetConfig {
    /// Nós da DHT guardados de sessões anteriores ([`crate::Node::dht_nodes`]).
    pub known_nodes: Vec<String>,
    /// Só para testes: usa uma DHT desta máquina, formada por `known_nodes`.
    pub local_dht: bool,
    /// Só para testes: ignora a rede local ao entrar.
    pub skip_direct: bool,
}

/// Situação da sala na internet, para a interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reachability {
    /// Só quem está na mesma rede encontra a sala.
    LanOnly,
    Connecting,
    Ready,
    /// Funciona com a maioria, mas este roteador dificulta conexões diretas.
    Limited,
    /// Sem acesso à rede de encontro. Novas tentativas continuam.
    Offline,
}

pub struct Internet {
    pub config: InternetConfig,
    hub: Arc<Hub>,
    _tasks: HubTasks,
    rendezvous: OnceCell<Rendezvous>,
    /// Túnel já aberto para cada convite, reaproveitado nas reconexões.
    guests: Mutex<HashMap<(crate::PeerId, u128, u128), u64>>,
}

impl Internet {
    pub fn start(signaling: SocketAddr, config: InternetConfig) -> Result<Self> {
        // Sem IPv6 na máquina, seguimos só com IPv4.
        Ok(Self::with_wires(Wire::v4().map_err(network)?, Wire::v6().ok(), signaling, config))
    }

    fn with_wires(v4: Wire, v6: Option<Wire>, signaling: SocketAddr, config: InternetConfig) -> Self {
        let (hub, tasks) = Hub::start(v4, v6, signaling);
        Self { config, hub, _tasks: tasks, rendezvous: OnceCell::new(), guests: Mutex::default() }
    }

    /// Entra na DHT na primeira vez que ela é necessária.
    async fn rendezvous(&self) -> Result<&Rendezvous> {
        self.rendezvous
            .get_or_try_init(|| async {
                let InternetConfig { known_nodes, local_dht, .. } = self.config.clone();
                let rendezvous = Rendezvous::start(known_nodes, local_dht).await?;
                let nodes = rendezvous.nodes().await;
                self.hub.set_observers(nodes.iter().filter_map(|n| n.parse().ok()).collect());
                Ok(rendezvous)
            })
            .await
    }

    pub async fn dht_nodes(&self) -> Vec<String> {
        match self.rendezvous.get() {
            Some(rendezvous) => rendezvous.nodes().await,
            None => Vec::new(),
        }
    }

    pub fn tunnel(&self, id: u64) -> Option<TunnelPorts> {
        self.hub.tunnel(id)
    }

    async fn whereabouts(&self) -> Whereabouts {
        if self.hub.observation_count() < 3 {
            self.hub.observe().await;
            let waiting = async {
                while self.hub.observation_count() < 3 {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            };
            let _ = tokio::time::timeout(OBSERVE_TIMEOUT, waiting).await;
        }
        Whereabouts { addresses: self.hub.addresses(), hard_nat: self.hub.is_hard_nat() }
    }

    /// Mantém a sala alcançável até ser cancelada. `keys` muda quando os convites são revogados.
    pub async fn serve(&self, mut keys: watch::Receiver<RoomKeys>, status: watch::Sender<Reachability>) {
        status.send_replace(Reachability::Connecting);
        let mut served = HashSet::new();
        let mut published: Option<(Whereabouts, Instant)> = None;
        let mut active_since = Instant::now();
        loop {
            let current = keys.borrow_and_update().clone();
            self.hub.accept(Some(current.punch.clone()));
            let round = async {
                let rendezvous = self.rendezvous().await?;
                let here = self.whereabouts().await;
                if published.as_ref().is_none_or(|(old, at)| *old != here || at.elapsed() > REPUBLISH) {
                    rendezvous.publish_host(&current, &here).await?;
                    published = Some((here.clone(), Instant::now()));
                }
                status.send_if_modified(|s| {
                    let new = if here.hard_nat { Reachability::Limited } else { Reachability::Ready };
                    std::mem::replace(s, new) != new
                });
                for knock in rendezvous.knocks(&current).await {
                    if served.insert(knock.id) {
                        active_since = Instant::now();
                        self.hub.punch(knock.id, current.punch.clone(), true, &knock.from.addresses);
                    }
                }
                Ok::<_, P2pError>(())
            };
            let pause = match round.await {
                Ok(()) if active_since.elapsed() < ACTIVE_PERIOD => ACTIVE_PAUSE,
                Ok(()) => QUIET_PAUSE,
                Err(error) => {
                    tracing::warn!(%error, "a sala ainda não está acessível pela internet");
                    status.send_replace(Reachability::Offline);
                    RETRY_PAUSE
                }
            };
            tokio::select! {
                () = tokio::time::sleep(pause) => {}
                changed = keys.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    published = None;
                    active_since = Instant::now();
                }
            }
        }
    }

    pub fn stop_serving(&self) {
        self.hub.accept(None);
    }

    /// Abre um caminho direto até o anfitrião do convite.
    pub async fn reach(&self, host: crate::PeerId, room: u128, token: u128) -> Result<TunnelPorts> {
        let invite = (host, room, token);
        let known = self.guests.lock().unwrap_or_else(PoisonError::into_inner).get(&invite).copied();
        if let Some(tunnel) = known.and_then(|id| self.hub.tunnel(id)) {
            return Ok(tunnel);
        }
        let keys = RoomKeys::derive(&host, room, token);
        let id = rand::random();
        // Para de insistir em qualquer saída, inclusive cancelamento.
        let _punching = StopPunching(&self.hub, id);
        let mut found: Option<Whereabouts> = None;
        let searching = async {
            let rendezvous = self.rendezvous().await?;
            loop {
                let (here, host) = tokio::join!(self.whereabouts(), rendezvous.find_host(&keys));
                if let Some(host) = host.or_else(|| found.clone()) {
                    self.hub.punch(id, keys.punch.clone(), false, &host.addresses);
                    found = Some(host);
                    if let Err(error) = rendezvous.knock(&keys, &Knock { id, from: here }).await {
                        tracing::debug!(%error, "o aviso ao anfitrião será repetido");
                    }
                }
                tokio::time::sleep(KNOCK_CHECK).await;
            }
        };
        let result = tokio::select! {
            tunnel = self.hub.wait_tunnel(id) => Ok(tunnel),
            result = tokio::time::timeout(REACH_TIMEOUT, searching) => match result {
                Ok(error) => error,
                Err(_) => Err(P2pError::Timeout),
            },
        };
        match result {
            Ok(tunnel) => {
                self.guests.lock().unwrap_or_else(PoisonError::into_inner).insert(invite, id);
                Ok(tunnel)
            }
            Err(P2pError::Timeout) if found.is_none() => Err(P2pError::RoomNotFound),
            Err(P2pError::Timeout) => Err(P2pError::NoDirectPath),
            Err(error) => Err(error),
        }
    }
}

struct StopPunching<'a>(&'a Hub, u64);

impl Drop for StopPunching<'_> {
    fn drop(&mut self) {
        self.0.stop_punching(self.1);
    }
}
