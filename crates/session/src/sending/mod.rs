//! Envio da tela para um ou mais participantes.

mod broadcast;
mod encoding;
mod member;
mod sound;

use serde::Serialize;
use veyra_core::layers::Layer;
use veyra_core::metrics::Summary;
use veyra_core::quality::{Profile, Resolution};
use veyra_platform::usage::Usage;
use veyra_transport::{ConnectedPeer, TransportStats};
use veyra_video::{EncoderPreference, Source};

pub use broadcast::{Broadcast, MemberHandle};
pub use sound::SoundState;

use crate::{Result, SessionError, Stop};

#[derive(Debug, Clone)]
pub struct SenderConfig {
    pub resolution: Resolution,
    pub fps: u32,
    pub profile: Profile,
    pub encoder: EncoderPreference,
    pub cursor: bool,
}

/// Medidas do último segundo para um participante.
#[derive(Debug, Clone, Serialize)]
pub struct SenderReport {
    pub source_size: (u32, u32),
    pub encoded_size: (u32, u32),
    pub layer: Layer,
    pub encoder: String,
    pub hardware: bool,
    pub gpu: String,
    /// Quadros que o Windows entregou por segundo.
    pub capture_fps: f64,
    pub sent_fps: f64,
    pub target_fps: u32,
    pub dropped: u64,
    pub encoded_mbps: f64,
    pub target_mbps: f64,
    /// Tempo dentro do encoder.
    pub encode_ms: Summary,
    /// Da composição na tela até o H.264 sair para a rede.
    pub capture_to_send_ms: Summary,
    pub sound: SoundState,
    pub usage: Usage,
    pub transport: TransportStats,
}

/// Compartilha com um único participante até `stop`, a fonte fechar ou a conexão terminar.
pub fn share(
    peer: ConnectedPeer,
    source: &Source,
    config: &SenderConfig,
    sound: bool,
    stop: &Stop,
    on_report: impl FnMut(SenderReport) + Send + 'static,
) -> Result<()> {
    let (done, finished) = std::sync::mpsc::channel();
    let (signal, source_done, source_signal) = (stop.signal.clone(), done.clone(), stop.signal.clone());
    let broadcast = Broadcast::start(None, move |error| {
        let _ = source_done.send(error.map_or(Ok(()), Err));
        source_signal.set();
    })?;
    broadcast.set_sound(sound);
    broadcast.share(source.clone(), config.clone());
    let _member = broadcast.add(peer, on_report, move |result| {
        let _ = done.send(result);
        signal.set();
    });
    let waiter = veyra_platform::Waiter::new().map_err(crate::platform)?;
    loop {
        match finished.try_recv() {
            Ok(result) => return result,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => return Err(SessionError::NetworkThread),
            Err(std::sync::mpsc::TryRecvError::Empty) if stop.is_requested() => return Ok(()),
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                waiter.wait(&[&stop.signal], None).map_err(crate::platform)?;
            }
        };
    }
}
