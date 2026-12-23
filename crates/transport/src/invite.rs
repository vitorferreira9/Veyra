//! Convite manual: a oferta ou resposta WebRTC em um texto que cabe em um chat.
//!
//! O convite carrega a impressão digital do certificado DTLS. Quem o recebe por
//! um canal confiável consegue detectar interceptação da mídia. Ele também
//! contém endereços de rede, então deve ser enviado só a quem vai participar.

use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use veyra_core::code::{self, CodeError};

const PREFIX: &str = "VEYRA1.";

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum InviteError {
    #[error(transparent)]
    Code(#[from] CodeError),
    #[error("convite expirado")]
    Expired,
    #[error("era esperado um código de {expected}")]
    WrongKind { expected: &'static str },
    #[error("a resposta pertence a outra sessão")]
    WrongSession,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    #[serde(rename = "o")]
    Offer,
    #[serde(rename = "a")]
    Answer,
}

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Self::Offer => "convite",
            Self::Answer => "resposta",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Invite {
    #[serde(rename = "k")]
    pub kind: Kind,
    /// 128 bits aleatórios. A resposta repete o valor do convite.
    #[serde(rename = "s")]
    pub session: u128,
    #[serde(rename = "e")]
    pub expires_at: u64,
    #[serde(rename = "d")]
    pub sdp: String,
}

impl Invite {
    pub fn encode(&self) -> String {
        code::encode(PREFIX, self)
    }

    pub fn decode(code: &str, expected: Kind) -> Result<Self, InviteError> {
        Self::decode_at(code, expected, unix_now())
    }

    fn decode_at(code: &str, expected: Kind, now: u64) -> Result<Self, InviteError> {
        let invite: Self = code::decode(PREFIX, code)?;
        if invite.kind != expected {
            return Err(InviteError::WrongKind { expected: expected.label() });
        }
        if invite.expires_at <= now {
            return Err(InviteError::Expired);
        }
        Ok(invite)
    }
}

pub fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Invite {
        Invite { kind: Kind::Offer, session: u128::MAX - 7, expires_at: 1_000, sdp: "v=0\r\n".repeat(50) }
    }

    #[test]
    fn accepts_only_the_expected_kind_before_expiry() {
        let code = sample().encode();
        assert_eq!(Invite::decode_at(&code, Kind::Offer, 1_000), Err(InviteError::Expired));
        assert_eq!(
            Invite::decode_at(&code, Kind::Answer, 0),
            Err(InviteError::WrongKind { expected: "resposta" })
        );
        assert_eq!(Invite::decode_at(&code, Kind::Offer, 999), Ok(sample()));
    }
}
