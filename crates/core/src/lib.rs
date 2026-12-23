//! Domínio puro do Veyra. Nada aqui faz I/O ou depende do sistema operacional.

pub mod code;
pub mod congestion;
pub mod layers;
pub mod metrics;
pub mod mix;
pub mod pacing;
pub mod playout;
pub mod quality;
pub mod room;

use std::sync::Arc;

/// Instante em unidades de 100 ns do relógio monotônico do sistema (QPC no Windows).
///
/// É a mesma base usada pelo Windows Graphics Capture, o que permite medir
/// latência desde a composição do quadro sem conversões.
pub type Ticks = i64;

pub const TICKS_PER_SECOND: i64 = 10_000_000;
pub const TICKS_PER_MS: i64 = 10_000;

/// Um quadro H.264 completo (Annex B).
#[derive(Debug, Clone)]
pub struct EncodedFrame {
    pub data: Arc<[u8]>,
    pub captured_at: Ticks,
    pub keyframe: bool,
}

/// Um pacote Opus de [`playout::PACKET_FRAMES`] amostras por canal.
#[derive(Debug, Clone)]
pub struct SoundPacket {
    pub data: Arc<[u8]>,
    pub captured_at: Ticks,
}
