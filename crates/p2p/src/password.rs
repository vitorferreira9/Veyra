//! Senha de sala. Ela nunca é enviada: quem entra prova que a conhece.
//!
//! A prova é lenta de calcular e só vale para um anfitrião e uma sala. Alguém que se
//! passe por outra sala na rede local não consegue reaproveitá-la na verdadeira.

use std::num::NonZeroU32;

use ring::pbkdf2;
use serde::{Deserialize, Serialize};

use crate::{P2pError, PeerId, Result};

/// Recomendação da OWASP para PBKDF2 com SHA-256.
const ROUNDS: NonZeroU32 = NonZeroU32::new(600_000).unwrap();
const LENGTH: std::ops::RangeInclusive<usize> = 6..=64;

#[derive(Clone, PartialEq, Eq)]
pub struct Password(String);

impl std::fmt::Debug for Password {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Password(…)")
    }
}

impl Password {
    /// Espaços nas pontas são ignorados: costumam vir de copiar e colar.
    pub fn new(text: &str) -> Result<Self> {
        let text = text.trim();
        if LENGTH.contains(&text.chars().count()) {
            Ok(Self(text.into()))
        } else {
            Err(P2pError::PasswordLength)
        }
    }

    /// Leva uma fração de segundo, então não rode em uma tarefa assíncrona.
    fn prove(&self, host: PeerId, room: u128) -> PasswordProof {
        let salt = [b"veyra/password/1".as_slice(), host.as_bytes(), &room.to_le_bytes()].concat();
        let mut proof = [0; 32];
        pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256, ROUNDS, &salt, self.0.as_bytes(), &mut proof);
        PasswordProof(proof)
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct PasswordProof([u8; 32]);

impl std::fmt::Debug for PasswordProof {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PasswordProof(…)")
    }
}

impl PasswordProof {
    pub async fn of(password: Option<Password>, host: PeerId, room: u128) -> Result<Option<Self>> {
        let Some(password) = password else { return Ok(None) };
        let proving = tokio::task::spawn_blocking(move || password.prove(host, room));
        proving.await.map(Some).map_err(crate::network)
    }

    /// Compara em tempo constante.
    pub fn matches(&self, other: &Self) -> bool {
        self.0.iter().zip(&other.0).fold(0, |diff, (a, b)| diff | (a ^ b)) == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Identity;

    #[test]
    fn a_proof_only_fits_its_own_room_and_host() {
        let (host, impostor) = (Identity::ephemeral().id(), Identity::ephemeral().id());
        let password = Password::new("  tomate azul ").unwrap();
        let proof = password.prove(host, 1);
        assert!(proof.matches(&Password::new("tomate azul").unwrap().prove(host, 1)));
        assert!(!proof.matches(&Password::new("tomate azum").unwrap().prove(host, 1)));
        assert!(!proof.matches(&password.prove(host, 2)));
        assert!(!proof.matches(&password.prove(impostor, 1)));
    }

    #[test]
    fn length_is_checked_and_nothing_is_printed() {
        assert!(Password::new("  12345  ").is_err());
        assert!(Password::new(&"é".repeat(65)).is_err());
        assert!(!format!("{:?}", Password::new("segredo").unwrap()).contains("segredo"));
    }
}
