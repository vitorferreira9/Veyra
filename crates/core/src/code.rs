//! Códigos de texto que cabem em um chat: `PREFIXO.` + base64url(deflate(JSON)).

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Serialize;
use serde::de::DeserializeOwned;

/// Limites checados antes de alocar ou interpretar qualquer coisa.
const MAX_CODE_LEN: usize = 8 * 1024;
const MAX_JSON_LEN: usize = 32 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CodeError {
    #[error("isto não é um convite do Veyra")]
    NotAnInvite,
    #[error("convite corrompido ou incompleto")]
    Corrupted,
}

pub fn encode(prefix: &str, value: &impl Serialize) -> String {
    let json = serde_json::to_vec(value).expect("os convites sempre serializam");
    let packed = miniz_oxide::deflate::compress_to_vec(&json, 9);
    format!("{prefix}{}", URL_SAFE_NO_PAD.encode(packed))
}

pub fn decode<T: DeserializeOwned>(prefix: &str, code: &str) -> Result<T, CodeError> {
    if code.len() > MAX_CODE_LEN {
        return Err(CodeError::Corrupted);
    }
    // Mensageiros quebram linhas longas, por isso os espaços são ignorados.
    let compact: String = code.split_whitespace().collect();
    let body = compact.strip_prefix(prefix).ok_or(CodeError::NotAnInvite)?;
    let packed = URL_SAFE_NO_PAD.decode(body).map_err(|_| CodeError::Corrupted)?;
    let json = miniz_oxide::inflate::decompress_to_vec_with_limit(&packed, MAX_JSON_LEN)
        .map_err(|_| CodeError::Corrupted)?;
    serde_json::from_slice(&json).map_err(|_| CodeError::Corrupted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_even_when_wrapped_by_a_chat() {
        let code = encode("T1.", &vec![7u8; 90]);
        let (a, b) = code.split_at(8);
        assert_eq!(decode::<Vec<u8>>("T1.", &format!(" {a}\r\n{b}\n")), Ok(vec![7; 90]));
    }

    #[test]
    fn rejects_garbage_and_truncation() {
        let code = encode("T1.", &(0..200u8).collect::<Vec<_>>());
        assert_eq!(decode::<Vec<u8>>("T1.", "olá"), Err(CodeError::NotAnInvite));
        assert_eq!(decode::<Vec<u8>>("T1.", &code[..code.len() - 9]), Err(CodeError::Corrupted));
    }

    #[test]
    fn refuses_a_decompression_bomb() {
        let packed = miniz_oxide::deflate::compress_to_vec(&vec![b' '; 4 << 20], 9);
        let code = format!("T1.{}", URL_SAFE_NO_PAD.encode(packed));
        assert!(code.len() < MAX_CODE_LEN, "o teste precisa passar do limite de texto");
        assert_eq!(decode::<Vec<u8>>("T1.", &code), Err(CodeError::Corrupted));
    }
}
