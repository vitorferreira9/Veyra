//! Quem é quem e como os dispositivos se acham.
//!
//! Cada dispositivo tem uma chave Ed25519, e toda conexão deste crate é
//! autenticada por ela (QUIC com TLS 1.3, do `iroh`). Aqui só trafega
//! sinalização: pedidos de entrada e as descrições SDP. O vídeo é de
//! `veyra-transport`; entre redes diferentes, ele usa o caminho aberto por `internet`.
//!
//! Relays e serviços de descoberta de terceiros ficam desligados.
#![cfg(windows)]

mod host;
mod identity;
mod internet;
mod invite;
mod join;
mod limiter;
mod node;
mod password;
mod protocol;

pub use host::{HostEvent, JoinRequest, Participant, RoomConfig, RoomHost, RoomSettings};
pub use identity::Identity;
pub use internet::{InternetConfig, Reachability};
pub use invite::RoomInvite;
pub use join::{EndReason, RoomLink, RoomTarget, Visitor, join};
pub use node::{LanEvent, LanRoom, Node};
pub use password::Password;
use veyra_core::code::CodeError;
use veyra_core::room::DenyReason;

/// Chave pública de um dispositivo.
pub type PeerId = iroh::EndpointId;

#[derive(Debug, thiserror::Error)]
pub enum P2pError {
    #[error(transparent)]
    Code(#[from] CodeError),
    #[error("convite expirado")]
    Expired,
    #[error("a senha precisa ter de 6 a 64 caracteres")]
    PasswordLength,
    #[error("{0}")]
    Denied(DenyReason),
    #[error("não foi possível alcançar o anfitrião: {0}")]
    Unreachable(String),
    #[error("sala não encontrada. Ela pode ter sido fechada ou o convite foi trocado")]
    RoomNotFound,
    #[error("as redes de vocês não permitiram uma conexão direta. Tente por outra rede")]
    NoDirectPath,
    #[error("conexão com o outro dispositivo perdida")]
    Lost,
    #[error("o outro dispositivo demorou demais para responder")]
    Timeout,
    #[error("mensagem inválida do outro dispositivo")]
    Protocol,
    #[error("rede: {0}")]
    Network(String),
    #[error("identidade local: {0}")]
    Identity(String),
}

pub type Result<T, E = P2pError> = std::result::Result<T, E>;

pub(crate) fn network(error: impl std::fmt::Display) -> P2pError {
    P2pError::Network(error.to_string())
}
