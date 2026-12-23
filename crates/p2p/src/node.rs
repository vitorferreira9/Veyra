//! Presença deste dispositivo na rede.

use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

use iroh::endpoint::{QuicTransportConfig, RelayMode, presets};
use iroh::{Endpoint, EndpointAddr};
use iroh_mdns_address_lookup::{DiscoveryEvent, MdnsAddressLookup};
use n0_future::{Stream, StreamExt};
use veyra_core::room::clean_name;

use crate::internet::{Internet, InternetConfig};
use crate::{Identity, PeerId, Result, network, protocol};

/// Nome próprio, para não misturar com outros programas que usam iroh.
const SERVICE: &str = "veyra";
const ANNOUNCEMENT: &str = "veyra1";
/// Uma queda é percebida em até este tempo.
const IDLE_TIMEOUT: Duration = Duration::from_secs(12);

pub struct Node {
    pub(crate) endpoint: Endpoint,
    mdns: MdnsAddressLookup,
    /// `None` limita este dispositivo à rede local.
    pub(crate) internet: Option<Internet>,
}

/// Sala anunciada na rede local. O nome vem da rede e não é confiável.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanRoom {
    pub host: PeerId,
    pub room: u128,
    pub name: String,
    pub(crate) address: EndpointAddr,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LanEvent {
    Found(LanRoom),
    Gone(PeerId),
}

impl Node {
    /// `announce` permite que outros dispositivos da rede local vejam este.
    pub async fn start(identity: &Identity, announce: bool, internet: Option<InternetConfig>) -> Result<Self> {
        let transport = QuicTransportConfig::builder()
            .max_idle_timeout(Some(IDLE_TIMEOUT.try_into().map_err(network)?))
            .build();
        // `Minimal` não configura nenhum servidor do fornecedor.
        let endpoint = Endpoint::builder(presets::Minimal)
            .relay_mode(RelayMode::Disabled)
            .secret_key(identity.0.clone())
            .alpns(vec![protocol::ALPN.to_vec()])
            .transport_config(transport)
            .bind()
            .await
            .map_err(network)?;
        let mdns = MdnsAddressLookup::builder()
            .service_name(SERVICE)
            .advertise(announce)
            .build(endpoint.id())
            .map_err(network)?;
        endpoint.address_lookup().map_err(network)?.add(mdns.clone());
        let mut node = Self { endpoint, mdns, internet: None };
        if let Some((config, signaling)) = internet.zip(node.local_signaling()) {
            node.internet = Some(Internet::start(signaling, config)?);
        }
        Ok(node)
    }

    /// Endpoint QUIC visto desta máquina.
    pub(crate) fn local_signaling(&self) -> Option<SocketAddr> {
        let bound = self.endpoint.bound_sockets().into_iter().find(SocketAddr::is_ipv4)?;
        Some((Ipv4Addr::LOCALHOST, bound.port()).into())
    }

    /// Nós da DHT em uso. Guardá-los acelera a próxima sessão.
    pub async fn dht_nodes(&self) -> Vec<String> {
        match &self.internet {
            Some(internet) => internet.dht_nodes().await,
            None => Vec::new(),
        }
    }

    pub fn id(&self) -> PeerId {
        self.endpoint.id()
    }

    pub(crate) fn addresses(&self) -> Vec<SocketAddr> {
        self.endpoint.addr().ip_addrs().copied().collect()
    }

    pub(crate) fn announce(&self, room: Option<(u128, &str)>) -> Result<()> {
        let data = room.map(|(id, name)| format!("{ANNOUNCEMENT};{id:032x};{name}").parse());
        self.endpoint.set_user_data_for_address_lookup(data.transpose().map_err(network)?);
        Ok(())
    }

    /// Salas visíveis na rede local, conforme aparecem e somem.
    pub async fn lan_rooms(&self) -> impl Stream<Item = LanEvent> + Unpin + use<> {
        self.mdns.subscribe().await.filter_map(|event| match event {
            DiscoveryEvent::Discovered { endpoint_info, .. } => {
                let host = endpoint_info.endpoint_id;
                let announced = endpoint_info.user_data().and_then(|d| parse_announcement(d.as_ref()));
                // O dispositivo continua na rede, mas fechou ou escondeu a sala.
                let Some((room, name)) = announced else { return Some(LanEvent::Gone(host)) };
                let address = endpoint_info.into_endpoint_addr();
                Some(LanEvent::Found(LanRoom { host, room, name, address }))
            }
            DiscoveryEvent::Expired { endpoint_id } => Some(LanEvent::Gone(endpoint_id)),
            _ => None,
        })
    }

    /// Avisa os participantes conectados e espera os avisos saírem.
    pub async fn close(&self) {
        self.endpoint.close().await;
    }
}

fn parse_announcement(data: &str) -> Option<(u128, String)> {
    let mut parts = data.splitn(3, ';');
    if parts.next()? != ANNOUNCEMENT {
        return None;
    }
    let room = u128::from_str_radix(parts.next()?, 16).ok()?;
    Some((room, clean_name(parts.next()?)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn announcements_from_strangers_are_validated() {
        assert_eq!(parse_announcement("veyra1;0a;Sala; do Zé"), Some((10, "Sala; do Zé".into())));
        for bad in ["", "veyra1", "veyra1;zz;x", "veyra9;0a;x", "veyra1;0a"] {
            assert_eq!(parse_announcement(bad), None, "{bad}");
        }
    }
}
