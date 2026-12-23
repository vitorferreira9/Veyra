//! Ponto de encontro na DHT pública do BitTorrent (BEP 5 e BEP 44).
//!
//! Não há servidor nosso. Um registro cifrado fica por até duas horas em cerca de
//! vinte computadores da DHT, escolhidos pela posição.

use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

use mainline::async_dht::AsyncDht;
use mainline::{DEFAULT_BOOTSTRAP_NODES, Dht, MutableItem};
use n0_future::StreamExt;
use serde::{Deserialize, Serialize};

use super::keys::{RoomKeys, Slot};
use crate::{Result, network};

const LOOKUP_TIMEOUT: Duration = Duration::from_secs(12);
/// A DHT recusa valores acima de 1000 bytes.
const MAX_VALUE: usize = 950;
const MAX_KNOCKS: usize = 8;
const WRITE_ATTEMPTS: usize = 3;

/// Como alcançar um dispositivo.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Whereabouts {
    #[serde(rename = "a")]
    pub addresses: Vec<SocketAddr>,
    /// O roteador muda de porta a cada destino, o que atrapalha a conexão direta.
    #[serde(rename = "h")]
    pub hard_nat: bool,
}

/// Aviso de que alguém está tentando entrar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Knock {
    #[serde(rename = "i")]
    pub id: u64,
    #[serde(rename = "w")]
    pub from: Whereabouts,
}

pub struct Rendezvous(AsyncDht);

impl Rendezvous {
    /// `known` são nós de sessões anteriores. Com eles, os endereços públicos de
    /// entrada da DHT deixam de ser um ponto único de falha.
    pub async fn start(known: Vec<String>, local: bool) -> Result<Self> {
        // Resolver nomes bloqueia.
        let dht = tokio::task::spawn_blocking(move || {
            let mut builder = Dht::builder();
            if local {
                builder.bootstrap(&known).bind_address(Ipv4Addr::LOCALHOST);
            } else {
                // `extra_bootstrap` não serve: descarta os endereços padrão.
                let entries = DEFAULT_BOOTSTRAP_NODES.iter().map(|n| n.to_string()).chain(known);
                builder.bootstrap(&entries.collect::<Vec<_>>());
            }
            builder.build()
        })
        .await
        .map_err(network)?
        .map_err(network)?
        .as_async();
        if !tokio::time::timeout(LOOKUP_TIMEOUT, dht.bootstrapped()).await.unwrap_or(false) {
            return Err(network("a rede de encontro (DHT) não respondeu"));
        }
        Ok(Self(dht))
    }

    pub async fn nodes(&self) -> Vec<String> {
        self.0.to_bootstrap().await
    }

    /// Primeira resposta válida. Rápido, mas pode não ser a versão mais nova.
    pub async fn find_host(&self, keys: &RoomKeys) -> Option<Whereabouts> {
        let public = keys.signer(Slot::Host).verifying_key().to_bytes();
        let search = async {
            let mut found = self.0.get_mutable(&public, None, None);
            while let Some(item) = found.next().await {
                if let Some(host) = keys.open(Slot::Host, item.value()) {
                    return Some(host);
                }
            }
            None
        };
        tokio::time::timeout(LOOKUP_TIMEOUT, search).await.ok().flatten()
    }

    pub async fn publish_host(&self, keys: &RoomKeys, host: &Whereabouts) -> Result<()> {
        let previous = self.latest(keys, Slot::Host).await.map(|item| item.seq());
        self.write(keys, Slot::Host, host, previous).await
    }

    pub async fn knocks(&self, keys: &RoomKeys) -> Vec<Knock> {
        self.inbox(keys).await.0
    }

    /// Deixa o aviso na caixa de entrada, preservando os dos outros.
    pub async fn knock(&self, keys: &RoomKeys, knock: &Knock) -> Result<()> {
        let mut result = Ok(());
        for _ in 0..WRITE_ATTEMPTS {
            let (mut knocks, sequence) = self.inbox(keys).await;
            if knocks.contains(knock) {
                return Ok(());
            }
            knocks.retain(|k| k.id != knock.id);
            knocks.push(knock.clone());
            while knocks.len() > MAX_KNOCKS || keys.seal(Slot::Inbox, &knocks).len() > MAX_VALUE {
                knocks.remove(0);
            }
            // Falha quando outra pessoa escreveu no meio. Basta reler e repetir.
            result = self.write(keys, Slot::Inbox, &knocks, sequence).await;
            if result.is_ok() {
                break;
            }
        }
        result
    }

    async fn inbox(&self, keys: &RoomKeys) -> (Vec<Knock>, Option<i64>) {
        match self.latest(keys, Slot::Inbox).await {
            Some(item) => (keys.open(Slot::Inbox, item.value()).unwrap_or_default(), Some(item.seq())),
            None => (Vec::new(), None),
        }
    }

    async fn latest(&self, keys: &RoomKeys, slot: Slot) -> Option<MutableItem> {
        let public = keys.signer(slot).verifying_key().to_bytes();
        let lookup = self.0.get_mutable_most_recent(&public, None);
        tokio::time::timeout(LOOKUP_TIMEOUT, lookup).await.ok().flatten()
    }

    async fn write(
        &self,
        keys: &RoomKeys,
        slot: Slot,
        value: &impl Serialize,
        previous: Option<i64>,
    ) -> Result<()> {
        let sequence = previous.map_or(1, |s| s.saturating_add(1));
        let item = MutableItem::new(keys.signer(slot), &keys.seal(slot, value), sequence, None);
        tokio::time::timeout(LOOKUP_TIMEOUT, self.0.put_mutable(item, previous))
            .await
            .map_err(|_| crate::P2pError::Timeout)?
            .map_err(network)?;
        Ok(())
    }
}
