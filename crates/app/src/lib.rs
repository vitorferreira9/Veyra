//! Casos de uso do Veyra. A CLI e o aplicativo desktop chamam os mesmos.
#![cfg(windows)]

mod hosting;
mod watching;

use std::time::Duration;

pub use hosting::{HostedRoom, RoomEvent};
use veyra_session::Patience;
pub use watching::{WatchEvent, WatchOptions, WatchResult, watch_room};

/// O espectador desiste primeiro e pede entrada de novo pela sinalização, que
/// acompanha mudanças de rede. O anfitrião espera um pouco mais.
const VIEWER_PATIENCE: Patience =
    Patience { connect: Duration::from_secs(15), interrupted: Duration::from_secs(3) };
const HOST_PATIENCE: Patience =
    Patience { connect: Duration::from_secs(20), interrupted: Duration::from_secs(15) };

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error(transparent)]
    P2p(#[from] veyra_p2p::P2pError),
    #[error(transparent)]
    Session(#[from] veyra_session::SessionError),
    #[error(transparent)]
    Transport(#[from] veyra_transport::TransportError),
    #[error(transparent)]
    Storage(#[from] veyra_storage::StorageError),
    #[error("uma tarefa interna terminou de forma inesperada")]
    Task,
    #[error("não foi possível reconectar à sala")]
    ReconnectFailed,
}

pub type Result<T, E = AppError> = std::result::Result<T, E>;

/// Encerra a sessão de mídia mesmo se a tarefa que a acompanha for cancelada.
struct StopOnDrop(veyra_session::Stop);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.request();
    }
}

/// Operações curtas que bloqueiam: abrir sockets, preparar o WebRTC.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(work).await.map_err(|_| AppError::Task)
}
