//! Lado de quem entra em uma sala.

use std::net::SocketAddr;
use std::time::Duration;

use iroh::EndpointAddr;
use iroh::endpoint::{Connection, SendStream};

use crate::host::APPROVAL_TIMEOUT;
use crate::internet::TunnelPorts;
use crate::protocol::{self, Answer, CloseCode, Hello, HostMessage, REPLY_TIMEOUT, within};
use crate::password::PasswordProof;
use crate::{LanRoom, Node, P2pError, Password, Result, RoomInvite};

#[derive(Debug, Clone)]
pub enum RoomTarget {
    Invite(RoomInvite),
    /// Sala vista na rede local. O anfitrião sempre precisa aprovar.
    Lan(LanRoom),
}

impl RoomTarget {
    fn parts(&self) -> (EndpointAddr, u128, Option<u128>) {
        match self {
            Self::Invite(i) => (i.address(), i.room, Some(i.token)),
            Self::Lan(l) => (l.address.clone(), l.room, None),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    RoomEnded,
    Removed,
    /// Este mesmo dispositivo entrou de novo por outra janela.
    Replaced,
    /// Queda ou saída sem aviso. Vale a pena tentar de novo.
    Lost,
}

/// Vantagem do caminho comum, para não usar a internet entre vizinhos de rede.
const DIRECT_HEAD_START: Duration = Duration::from_millis(1200);

/// Lugar na sala. Descartar o valor avisa o anfitrião da saída.
pub struct RoomLink {
    pub room_name: String,
    /// Por onde o vídeo pode chegar ao anfitrião quando as redes são diferentes.
    pub tunnel: Option<SocketAddr>,
    connection: Connection,
    send: SendStream,
}

/// Como a pessoa se apresenta.
#[derive(Debug, Clone)]
pub struct Visitor {
    pub name: String,
    pub password: Option<Password>,
}

/// Pede entrada e espera a oferta de mídia. `on_waiting` avisa que o anfitrião está decidindo.
pub async fn join(
    node: &Node,
    target: &RoomTarget,
    visitor: &Visitor,
    mut on_waiting: impl FnMut(),
) -> Result<(RoomLink, String)> {
    let (address, room, token) = target.parts();
    let proof = PasswordProof::of(visitor.password.clone(), address.id, room).await?;
    let (connection, tunnel) = reach(node, target).await?;
    let (mut send, mut receive) = connection.open_bi().await.map_err(|_| P2pError::Lost)?;
    let hello = Hello {
        version: protocol::VERSION,
        room,
        token,
        name: visitor.name.clone(),
        password: proof,
        tunnel: tunnel.map(|t| t.id),
    };
    protocol::send(&mut send, &hello).await?;
    let mut limit = REPLY_TIMEOUT;
    loop {
        match within(limit, protocol::receive(&mut receive)).await? {
            HostMessage::Waiting => {
                limit = APPROVAL_TIMEOUT + REPLY_TIMEOUT;
                on_waiting();
            }
            HostMessage::Denied(reason) => {
                protocol::close(&connection, CloseCode::Left);
                return Err(P2pError::Denied(reason));
            }
            HostMessage::Offer { room_name, sdp } => {
                let room_name = veyra_core::room::clean_name(&room_name);
                return Ok((RoomLink { room_name, tunnel: tunnel.map(|t| t.media), connection, send }, sdp));
            }
        }
    }
}

/// Tenta a rede local e o IPv6 e, logo depois, o caminho pela internet. Vale o primeiro.
async fn reach(node: &Node, target: &RoomTarget) -> Result<(Connection, Option<TunnelPorts>)> {
    let (address, room, token) = target.parts();
    let host = address.id;
    let Some((internet, token)) = node.internet.as_ref().zip(token) else {
        return Ok((connect(node, address).await?, None));
    };
    let direct = async {
        if internet.config.skip_direct {
            return Err(P2pError::Timeout);
        }
        Ok((connect(node, address).await?, None))
    };
    let tunneled = async {
        if !internet.config.skip_direct {
            tokio::time::sleep(DIRECT_HEAD_START).await;
        }
        let tunnel = internet.reach(host, room, token).await?;
        let address = EndpointAddr::new(host).with_ip_addr(tunnel.signaling);
        Ok((connect(node, address).await?, Some(tunnel)))
    };
    tokio::pin!(direct, tunneled);
    tokio::select! {
        Ok(connected) = &mut direct => Ok(connected),
        // O erro da internet é o mais útil: diz se a sala sumiu ou se a rede impediu.
        result = &mut tunneled => match result {
            Err(error) => direct.await.map_err(|_| error),
            connected => connected,
        },
    }
}

async fn connect(node: &Node, address: EndpointAddr) -> Result<Connection> {
    within(REPLY_TIMEOUT, async {
        let connecting = node.endpoint.connect(address, protocol::ALPN);
        connecting.await.map_err(|error| P2pError::Unreachable(error.to_string()))
    })
    .await
}

impl RoomLink {
    pub async fn answer(&mut self, sdp: String) -> Result<()> {
        protocol::send(&mut self.send, &Answer { sdp }).await
    }

    /// Espera a sinalização terminar e diz por quê.
    pub async fn closed(&self) -> EndReason {
        match protocol::close_code(&self.connection.closed().await) {
            Some(CloseCode::RoomEnded) => EndReason::RoomEnded,
            Some(CloseCode::Removed) => EndReason::Removed,
            Some(CloseCode::Replaced) => EndReason::Replaced,
            Some(CloseCode::Left) | None => EndReason::Lost,
        }
    }
}

impl Drop for RoomLink {
    fn drop(&mut self) {
        protocol::close(&self.connection, CloseCode::Left);
    }
}
