//! Laços de sessão reutilizáveis. A CLI e o aplicativo desktop usam os mesmos.
#![cfg(windows)]

mod receiver;
mod sending;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use veyra_core::Ticks;
use veyra_platform::{Signal, now_ticks};
use veyra_transport::PeerEvent;

pub use veyra_audio::Volume;

pub use receiver::{ReceiverConfig, ReceiverReport, Viewer, WatchEnd, receive};
pub use sending::{Broadcast, MemberHandle, SenderConfig, SenderReport, SoundState, share};

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error(transparent)]
    Video(#[from] veyra_video::VideoError),
    #[error(transparent)]
    Transport(#[from] veyra_transport::TransportError),
    #[error("som: {0}")]
    Sound(#[from] veyra_audio::AudioError),
    #[error("Windows: {0}")]
    Platform(String),
    #[error("não foi possível abrir um caminho direto entre os dois computadores")]
    NoDirectPath,
    #[error("a transmissão falhou: {0}")]
    Broadcast(String),
    #[error("a thread de rede terminou de forma inesperada")]
    NetworkThread,
}

pub type Result<T, E = SessionError> = std::result::Result<T, E>;

/// Até quando insistir em uma conexão. Quem sabe reconectar usa prazos curtos.
#[derive(Debug, Clone, Copy)]
pub struct Patience {
    pub connect: Duration,
    pub interrupted: Duration,
}

/// Acompanha se o caminho existe, para aplicar a [`Patience`].
#[derive(Debug, Default)]
pub(crate) struct PathWatch {
    connected: bool,
    down_since: Option<Ticks>,
}

pub(crate) enum PathVerdict {
    Keep,
    Interrupted,
}

impl PathWatch {
    pub fn on_event(&mut self, event: &PeerEvent) {
        match event {
            PeerEvent::Connected => {
                self.connected = true;
                self.down_since = None;
            }
            PeerEvent::Recovered => self.down_since = None,
            PeerEvent::Interrupted => self.down_since = Some(now_ticks()),
            _ => {}
        }
    }

    pub fn check(&self, patience: Option<Patience>, started: Ticks) -> Result<PathVerdict> {
        let Some(patience) = patience else { return Ok(PathVerdict::Keep) };
        let over = |since: Ticks, limit: Duration| {
            now_ticks() - since > (limit.as_nanos() / 100) as Ticks
        };
        if !self.connected && over(started, patience.connect) {
            return Err(SessionError::NoDirectPath);
        }
        Ok(match self.down_since {
            Some(since) if over(since, patience.interrupted) => PathVerdict::Interrupted,
            _ => PathVerdict::Keep,
        })
    }
}

/// Pedido de encerramento que também acorda o laço da sessão.
#[derive(Clone)]
pub struct Stop {
    requested: Arc<AtomicBool>,
    pub(crate) signal: Signal,
}

impl Stop {
    pub fn new() -> Result<Self> {
        let signal = Signal::new().map_err(platform)?;
        Ok(Self { requested: Arc::default(), signal })
    }

    pub fn request(&self) {
        self.requested.store(true, Ordering::Release);
        self.signal.set();
    }

    pub fn is_requested(&self) -> bool {
        self.requested.load(Ordering::Acquire)
    }
}

pub(crate) fn platform(error: impl std::fmt::Display) -> SessionError {
    SessionError::Platform(error.to_string())
}

pub(crate) fn ms(ticks: i64) -> f64 {
    ticks as f64 / veyra_core::TICKS_PER_MS as f64
}
