//! Erros viram texto na fronteira com a interface.

use serde::{Serialize, Serializer};

#[derive(Debug)]
pub struct Error(String);

pub type Result<T, E = Error> = std::result::Result<T, E>;

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for Error {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl From<String> for Error {
    fn from(text: String) -> Self {
        Self(text)
    }
}

impl From<&str> for Error {
    fn from(text: &str) -> Self {
        Self(text.into())
    }
}

macro_rules! from_error {
    ($($source:ty),+) => {
        $(impl From<$source> for Error {
            fn from(error: $source) -> Self {
                Self(error.to_string())
            }
        })+
    };
}

from_error!(
    std::io::Error,
    reqwest::Error,
    tauri::Error,
    veyra_app::AppError,
    veyra_audio::AudioError,
    veyra_p2p::P2pError,
    veyra_session::SessionError,
    veyra_storage::StorageError
);

impl std::error::Error for Error {}
