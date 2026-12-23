//! Pipeline de vídeo do Windows.
//!
//! Captura, conversão, encoder, decoder e janela compartilham um [`Gpu`]. No
//! caminho por hardware o quadro nunca passa pela memória da CPU: só o H.264
//! comprimido sai da GPU.
#![cfg(windows)]

pub mod capture;
pub mod convert;
pub mod decoder;
pub mod encoder;
pub mod gpu;
mod mf;
pub mod presenter;
pub mod snapshot;
pub mod source;
pub mod stage;
mod thumbnail;

pub use capture::{CapturedFrame, Capturer};
pub use decoder::{DecodedFrame, H264Decoder};
pub use encoder::{EncoderConfig, EncoderPreference, H264Encoder};
pub use gpu::Gpu;
pub use mf::MediaRuntime;
pub use presenter::{Placement, Presenter};
pub use source::Source;
pub use stage::{Bounds, Stage, StageEvent};
pub use thumbnail::thumbnail;

#[derive(Debug, thiserror::Error)]
pub enum VideoError {
    #[error("{context}: {source}")]
    Windows { context: &'static str, source: windows::core::Error },
    #[error("nenhum encoder H.264 compatível foi encontrado")]
    NoEncoder,
    #[error("a captura de tela não é suportada nesta versão do Windows")]
    CaptureUnsupported,
    #[error("fonte de captura não encontrada: {0}")]
    SourceNotFound(String),
    #[error("o Windows devolveu um objeto vazio em: {0}")]
    Missing(&'static str),
}

pub type Result<T, E = VideoError> = std::result::Result<T, E>;

/// Anexa o contexto da operação a um erro do Windows.
pub(crate) trait Context<T> {
    fn context(self, context: &'static str) -> Result<T>;
}

impl<T> Context<T> for windows::core::Result<T> {
    fn context(self, context: &'static str) -> Result<T> {
        self.map_err(|source| VideoError::Windows { context, source })
    }
}

impl<T> Context<T> for Option<T> {
    fn context(self, context: &'static str) -> Result<T> {
        self.ok_or(VideoError::Missing(context))
    }
}
