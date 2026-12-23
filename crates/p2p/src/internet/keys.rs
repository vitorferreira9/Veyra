//! Chaves derivadas do convite. A DHT é pública: tudo o que vai para lá é cifrado.

use iroh::EndpointId;
use mainline::SigningKey;
use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::{hkdf, hmac};
use serde::Serialize;
use serde::de::DeserializeOwned;

/// Etiqueta dos pacotes que abrem o caminho: HMAC-SHA256.
pub const TAG: usize = 32;

/// Quem tem o convite chega às mesmas chaves. Para os outros, os registros são
/// bytes aleatórios em posições aleatórias da DHT.
#[derive(Clone)]
pub struct RoomKeys {
    seal: [u8; 32],
    host_slot: [u8; 32],
    inbox_slot: [u8; 32],
    pub punch: PunchKey,
}

#[derive(Clone)]
pub struct PunchKey(hmac::Key);

/// Posição na DHT.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    /// Onde está o anfitrião.
    Host,
    /// Quem quer entrar.
    Inbox,
}

impl Slot {
    fn label(self) -> &'static [u8] {
        match self {
            Self::Host => b"host",
            Self::Inbox => b"inbox",
        }
    }
}

impl RoomKeys {
    pub fn derive(host: &EndpointId, room: u128, token: u128) -> Self {
        let secret = [token.to_le_bytes(), room.to_le_bytes()].concat();
        let root = hkdf::Salt::new(hkdf::HKDF_SHA256, b"veyra/internet/1").extract(&secret);
        let key = |label: &[u8]| {
            let mut out = [0; 32];
            root.expand(&[label, host.as_bytes()], hkdf::HKDF_SHA256)
                .and_then(|okm| okm.fill(&mut out))
                .expect("32 bytes cabem no HKDF");
            out
        };
        Self {
            seal: key(b"seal"),
            host_slot: key(b"host"),
            inbox_slot: key(b"inbox"),
            punch: PunchKey(hmac::Key::new(hmac::HMAC_SHA256, &key(b"punch"))),
        }
    }

    pub fn signer(&self, slot: Slot) -> SigningKey {
        SigningKey::from_bytes(match slot {
            Slot::Host => &self.host_slot,
            Slot::Inbox => &self.inbox_slot,
        })
    }

    pub fn seal(&self, slot: Slot, value: &impl Serialize) -> Vec<u8> {
        let nonce: [u8; NONCE_LEN] = rand::random();
        let mut data = serde_json::to_vec(value).expect("registro serializável");
        self.cipher()
            .seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(slot.label()), &mut data)
            .expect("registro pequeno");
        [nonce.as_slice(), &data].concat()
    }

    /// `None` para qualquer coisa que não tenha saído de [`Self::seal`].
    pub fn open<T: DeserializeOwned>(&self, slot: Slot, sealed: &[u8]) -> Option<T> {
        let (nonce, data) = sealed.split_at_checked(NONCE_LEN)?;
        let nonce = Nonce::try_assume_unique_for_key(nonce).ok()?;
        let mut data = data.to_vec();
        let plain = self.cipher().open_in_place(nonce, Aad::from(slot.label()), &mut data).ok()?;
        serde_json::from_slice(plain).ok()
    }

    fn cipher(&self) -> LessSafeKey {
        LessSafeKey::new(UnboundKey::new(&CHACHA20_POLY1305, &self.seal).expect("chave de 32 bytes"))
    }
}

impl PunchKey {
    pub fn tag(&self, data: &[u8]) -> [u8; TAG] {
        hmac::sign(&self.0, data).as_ref().try_into().expect("HMAC tem 32 bytes")
    }

    pub fn verify(&self, data: &[u8], tag: &[u8]) -> bool {
        hmac::verify(&self.0, data, tag).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Identity;

    #[test]
    fn only_the_same_invite_opens_a_record() {
        let host = Identity::ephemeral().id();
        let keys = RoomKeys::derive(&host, 1, 2);
        let sealed = keys.seal(Slot::Host, &"203.0.113.7:4000");
        let same = RoomKeys::derive(&host, 1, 2);
        assert_eq!(same.open::<String>(Slot::Host, &sealed).unwrap(), "203.0.113.7:4000");
        assert!(!sealed.windows(5).any(|w| w == b"203.0"), "endereço em claro");

        assert!(same.open::<String>(Slot::Inbox, &sealed).is_none(), "posição trocada");
        for other in [RoomKeys::derive(&host, 1, 3), RoomKeys::derive(&host, 2, 2)] {
            assert!(other.open::<String>(Slot::Host, &sealed).is_none());
            assert_ne!(other.host_slot, keys.host_slot);
            assert!(!other.punch.verify(b"x", &keys.punch.tag(b"x")));
        }
        for end in 0..sealed.len() {
            assert!(keys.open::<String>(Slot::Host, &sealed[..end]).is_none());
        }
    }
}
