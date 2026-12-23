//! Som do computador ou de um programa: captura, Opus e reprodução.
#![cfg(windows)]

mod capture;
mod device;
mod opus;
mod output;
mod player;
mod programs;
mod recorder;

pub use capture::{Capture, Scope};
pub use opus::{BITRATE, Decoder, ENCODER_DELAY, Encoder};
pub use output::Output;
pub use player::{Player, PlayerInput, PlayerStats, Volume};
pub use programs::{Program, programs};
pub use recorder::Recorder;

#[derive(Debug, thiserror::Error)]
pub enum AudioError {
    #[error("{0}: {1}")]
    Windows(&'static str, windows::core::Error),
    #[error("Opus, código {0}")]
    Opus(i32),
    #[error("o Windows não respondeu ao pedido de som")]
    Timeout,
}

pub type Result<T, E = AudioError> = std::result::Result<T, E>;

trait Context<T> {
    fn context(self, what: &'static str) -> Result<T>;
}

impl<T> Context<T> for windows::core::Result<T> {
    fn context(self, what: &'static str) -> Result<T> {
        self.map_err(|e| AudioError::Windows(what, e))
    }
}
