//! Convite de sala. Diz onde fica o anfitrião e prova que alguém o recebeu.

use std::net::SocketAddr;
use std::time::{SystemTime, UNIX_EPOCH};

use iroh::EndpointAddr;
use serde::{Deserialize, Serialize};
use veyra_core::code;

use crate::{P2pError, PeerId, Result};

const PREFIX: &str = "VEYRA2.";
const MAX_ADDRESSES: usize = 16;

/// Contém endereços de rede do anfitrião: envie só a quem vai participar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomInvite {
    /// Chave do anfitrião. Um impostor no mesmo endereço não consegue se passar por ele.
    #[serde(rename = "h")]
    pub host: PeerId,
    #[serde(rename = "r")]
    pub room: u128,
    /// Segredo que o anfitrião pode trocar para revogar os convites já enviados.
    #[serde(rename = "t")]
    pub token: u128,
    #[serde(rename = "e")]
    pub expires_at: u64,
    #[serde(rename = "a")]
    pub addresses: Vec<SocketAddr>,
}

impl RoomInvite {
    pub fn encode(&self) -> String {
        code::encode(PREFIX, self)
    }

    pub fn decode(text: &str) -> Result<Self> {
        let invite: Self = code::decode(PREFIX, text)?;
        if invite.addresses.len() > MAX_ADDRESSES {
            return Err(code::CodeError::Corrupted.into());
        }
        if invite.expires_at <= unix_now() {
            return Err(P2pError::Expired);
        }
        Ok(invite)
    }

    pub(crate) fn address(&self) -> EndpointAddr {
        self.addresses.iter().fold(EndpointAddr::new(self.host), |a, ip| a.with_ip_addr(*ip))
    }
}

pub(crate) fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Identity;

    #[test]
    fn round_trips_and_expires() {
        let mut invite = RoomInvite {
            host: Identity::ephemeral().id(),
            room: u128::MAX,
            token: 7,
            expires_at: unix_now() + 60,
            addresses: vec!["192.168.0.2:50000".parse().unwrap(), "[2804::1]:50001".parse().unwrap()],
        };
        assert_eq!(RoomInvite::decode(&invite.encode()).unwrap(), invite);
        invite.addresses = vec![invite.addresses[0]; MAX_ADDRESSES + 1];
        assert!(matches!(RoomInvite::decode(&invite.encode()), Err(P2pError::Code(_))));
        invite.addresses.clear();
        invite.expires_at = unix_now();
        assert!(matches!(RoomInvite::decode(&invite.encode()), Err(P2pError::Expired)));
    }
}
