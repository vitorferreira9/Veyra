//! Mensagens de sinalização: tamanho (u32 LE) seguido de JSON.

use std::time::Duration;

use iroh::endpoint::{Connection, ConnectionError, RecvStream, SendStream, VarInt};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use veyra_core::room::DenyReason;

use crate::password::PasswordProof;
use crate::{P2pError, Result};

pub const ALPN: &[u8] = b"veyra/room/2";
pub const VERSION: u32 = 3;
/// Um SDP com muitos candidatos tem poucos KB.
const MAX_MESSAGE: usize = 32 * 1024;
/// Prazo para respostas que não dependem de uma pessoa.
pub const REPLY_TIMEOUT: Duration = Duration::from_secs(15);

/// Primeira mensagem de quem quer entrar.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hello {
    pub version: u32,
    pub room: u128,
    pub token: Option<u128>,
    pub name: String,
    pub password: Option<PasswordProof>,
    /// Caminho direto aberto por esta pessoa. O vídeo também passará por ele.
    pub tunnel: Option<u64>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum HostMessage {
    /// O anfitrião está decidindo.
    Waiting,
    Denied(DenyReason),
    Offer { room_name: String, sdp: String },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub sdp: String,
}

/// Motivo levado no encerramento da conexão QUIC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum CloseCode {
    Left = 0,
    RoomEnded = 1,
    Removed = 2,
    Replaced = 3,
}

pub fn close(connection: &Connection, code: CloseCode) {
    connection.close(VarInt::from_u32(code as u32), b"");
}

pub fn close_code(error: &ConnectionError) -> Option<CloseCode> {
    let ConnectionError::ApplicationClosed(reason) = error else { return None };
    [CloseCode::Left, CloseCode::RoomEnded, CloseCode::Removed, CloseCode::Replaced]
        .into_iter()
        .find(|code| VarInt::from_u32(*code as u32) == reason.error_code)
}

pub async fn send(stream: &mut SendStream, message: &impl Serialize) -> Result<()> {
    let json = serde_json::to_vec(message).map_err(|_| P2pError::Protocol)?;
    if json.len() > MAX_MESSAGE {
        return Err(P2pError::Protocol);
    }
    let mut frame = Vec::with_capacity(4 + json.len());
    frame.extend_from_slice(&(json.len() as u32).to_le_bytes());
    frame.extend_from_slice(&json);
    stream.write_all(&frame).await.map_err(|_| P2pError::Lost)
}

pub async fn receive<T: DeserializeOwned>(stream: &mut RecvStream) -> Result<T> {
    let mut length = [0; 4];
    stream.read_exact(&mut length).await.map_err(|_| P2pError::Lost)?;
    let length = u32::from_le_bytes(length) as usize;
    if length > MAX_MESSAGE {
        return Err(P2pError::Protocol);
    }
    let mut json = vec![0; length];
    stream.read_exact(&mut json).await.map_err(|_| P2pError::Lost)?;
    serde_json::from_slice(&json).map_err(|_| P2pError::Protocol)
}

pub async fn within<T>(limit: Duration, work: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(limit, work).await.map_err(|_| P2pError::Timeout)?
}
