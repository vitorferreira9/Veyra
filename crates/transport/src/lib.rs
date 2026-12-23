//! Sessão WebRTC ponto a ponto.
//!
//! Não existe servidor de mídia nem relay neste crate. Se os dois lados não
//! conseguirem um caminho direto, a conexão falha de forma explícita.
#![cfg(windows)]

mod clock;
mod gate;
mod impairment;
pub mod invite;
mod peer;
mod socket;

pub use impairment::Impairment;
pub use peer::{
    ConnectedPeer, HostPeer, INITIAL_BITRATE, Link, PathKind, PeerConfig, PeerEvent, ReceivedFrame, TransportStats, ViewerPeer,
};

#[derive(Debug, thiserror::Error)]
pub enum TransportError {
    #[error(transparent)]
    Invite(#[from] invite::InviteError),
    #[error("WebRTC: {0}")]
    Rtc(#[from] str0m::RtcError),
    #[error("ICE: {0}")]
    Ice(#[from] str0m::error::IceError),
    #[error("rede: {0}")]
    Io(#[from] std::io::Error),
    #[error("Windows: {0}")]
    Windows(#[from] windows::core::Error),
    #[error("descrição de sessão inválida")]
    InvalidSdp,
    #[error("nenhuma interface de rede utilizável")]
    NoInterface,
    #[error("o outro lado não aceita H.264")]
    NoCodec,
}

pub type Result<T, E = TransportError> = std::result::Result<T, E>;
