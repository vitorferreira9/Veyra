//! Chave privada do dispositivo, cifrada pelo Windows para a conta atual (DPAPI).

use std::io::{ErrorKind, Write};
use std::path::Path;

use iroh::SecretKey;
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows::core::w;

use crate::{P2pError, PeerId, Result};

pub struct Identity(pub(crate) SecretKey);

impl Identity {
    /// Identidade que some ao fechar o programa.
    pub fn ephemeral() -> Self {
        Self(SecretKey::generate())
    }

    /// Lê a chave de `path` ou cria uma na primeira execução.
    ///
    /// Um arquivo ilegível é erro: trocar a chave em silêncio faria os contatos
    /// deixarem de reconhecer este dispositivo.
    pub fn load_or_create(path: &Path) -> Result<Self> {
        match std::fs::read(path) {
            Ok(sealed) => {
                let bytes: [u8; 32] = unseal(&sealed)?
                    .try_into()
                    .map_err(|_| P2pError::Identity("arquivo de chave corrompido".into()))?;
                Ok(Self(SecretKey::from_bytes(&bytes)))
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {
                let identity = Self::ephemeral();
                let sealed = seal(&identity.0.to_bytes())?;
                // `create_new` impede que duas instâncias sobrescrevam a chave uma da outra.
                let mut file = std::fs::File::create_new(path).map_err(failed)?;
                file.write_all(&sealed).and_then(|()| file.sync_all()).map_err(failed)?;
                Ok(identity)
            }
            Err(error) => Err(failed(error)),
        }
    }

    pub fn id(&self) -> PeerId {
        self.0.public()
    }
}

fn failed(error: impl std::fmt::Display) -> P2pError {
    P2pError::Identity(error.to_string())
}

fn seal(plain: &[u8]) -> Result<Vec<u8>> {
    let (input, mut output) = (blob(plain), CRYPT_INTEGER_BLOB::default());
    unsafe {
        CryptProtectData(&input, w!("Veyra"), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)
    }
    .map_err(failed)?;
    Ok(take(output))
}

fn unseal(sealed: &[u8]) -> Result<Vec<u8>> {
    let (input, mut output) = (blob(sealed), CRYPT_INTEGER_BLOB::default());
    unsafe {
        CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)
    }
    .map_err(failed)?;
    Ok(take(output))
}

/// O DPAPI só lê a entrada, apesar do ponteiro mutável na assinatura.
fn blob(bytes: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB { cbData: bytes.len() as u32, pbData: bytes.as_ptr().cast_mut() }
}

/// Copia e apaga a memória devolvida pelo Windows.
fn take(output: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    unsafe {
        let bytes = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let copy = bytes.to_vec();
        bytes.fill(0);
        LocalFree(Some(HLOCAL(output.pbData.cast())));
        copy
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_is_stable_encrypted_and_never_silently_replaced() {
        let path = std::env::temp_dir().join(format!("veyra-key-{}", std::process::id()));
        let created = Identity::load_or_create(&path).unwrap();
        assert_eq!(Identity::load_or_create(&path).unwrap().id(), created.id());
        let stored = std::fs::read(&path).unwrap();
        assert!(!stored.windows(32).any(|w| w == created.0.to_bytes()), "chave em texto claro");
        std::fs::write(&path, b"lixo").unwrap();
        assert!(Identity::load_or_create(&path).is_err());
        std::fs::remove_file(&path).unwrap();
    }
}
