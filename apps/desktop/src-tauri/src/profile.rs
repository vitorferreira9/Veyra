//! Identidade, banco local e preferências deste dispositivo.

use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use veyra_core::quality::{Profile as BitrateProfile, Resolution};
use veyra_p2p::{Identity, InternetConfig, Node};
use veyra_session::SenderConfig;
use veyra_storage::Store;
use veyra_video::EncoderPreference;

use crate::error::Result;

/// Pasta alternativa, para rodar duas cópias na mesma máquina em testes.
pub const DATA_VARIABLE: &str = "VEYRA_DATA";

const NAME: &str = "name";
const QUALITY: &str = "quality";
const PROGRAMS: &str = "sound_programs";
const VOLUME: &str = "volume";
const DHT_NODES: &str = "dht_nodes";

pub struct Profile {
    pub identity: Identity,
    pub store: Arc<Store>,
    pub folder: PathBuf,
}

/// O que se ouve ao compartilhar uma tela inteira.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SoundChoice {
    /// Só os programas abaixo. `false`: o computador todo.
    limited: bool,
    /// Guardados mesmo com `limited` desligado, para a escolha não se perder.
    programs: Vec<ChosenProgram>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChosenProgram {
    id: String,
    /// Para mostrar o programa enquanto ele está fechado.
    name: String,
}

impl SoundChoice {
    pub fn programs(self) -> Option<Vec<String>> {
        self.limited.then(|| self.programs.into_iter().map(|p| p.id).collect())
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Quality {
    resolution: Resolution,
    fps: u32,
    profile: BitrateProfile,
    cursor: bool,
    /// Ausente nas preferências salvas por versões sem som.
    #[serde(default = "enabled")]
    pub sound: bool,
}

fn enabled() -> bool {
    true
}

impl Default for Quality {
    fn default() -> Self {
        Self {
            resolution: Resolution::P1080,
            fps: 60,
            profile: BitrateProfile::Balanced,
            cursor: true,
            sound: true,
        }
    }
}

impl Quality {
    pub fn sender(self) -> SenderConfig {
        SenderConfig {
            resolution: self.resolution,
            fps: self.fps.clamp(1, 60),
            profile: self.profile,
            encoder: EncoderPreference::Auto,
            cursor: self.cursor,
        }
    }
}

impl Profile {
    pub fn open() -> Result<Self> {
        let folder = match std::env::var_os(DATA_VARIABLE) {
            Some(folder) => PathBuf::from(folder),
            None => PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA ausente")?)
                .join("Veyra"),
        };
        std::fs::create_dir_all(&folder)?;
        Ok(Self {
            identity: Identity::load_or_create(&folder.join("identity.key"))?,
            store: Arc::new(Store::open(&folder.join("veyra.db"))?),
            folder,
        })
    }

    /// Começa com o nome do usuário do Windows, para não perguntar nada na primeira vez.
    pub fn name(&self) -> Result<String> {
        let system = || std::env::var("USERNAME").unwrap_or_else(|_| "Meu computador".into());
        Ok(self.store.setting(NAME)?.unwrap_or_else(system))
    }

    pub fn set_name(&self, name: &str) -> Result<String> {
        let name = veyra_core::room::clean_name(name);
        self.store.set_setting(NAME, &name)?;
        Ok(name)
    }

    pub fn quality(&self) -> Result<Quality> {
        let saved = self.store.setting(QUALITY)?;
        // Um formato antigo ou inválido volta ao padrão.
        Ok(saved.and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default())
    }

    pub fn set_quality(&self, quality: Quality) -> Result<()> {
        let text = serde_json::to_string(&quality).map_err(|e| e.to_string())?;
        Ok(self.store.set_setting(QUALITY, &text)?)
    }

    pub fn sound_choice(&self) -> Result<SoundChoice> {
        let saved = self.store.setting(PROGRAMS)?;
        Ok(saved.and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default())
    }

    pub fn set_sound_choice(&self, choice: &SoundChoice) -> Result<()> {
        let text = serde_json::to_string(choice).map_err(|e| e.to_string())?;
        Ok(self.store.set_setting(PROGRAMS, &text)?)
    }

    /// De 0 a 1.
    pub fn volume(&self) -> Result<f32> {
        let saved = self.store.setting(VOLUME)?;
        Ok(saved.and_then(|text| text.parse().ok()).unwrap_or(1.0))
    }

    pub fn set_volume(&self, volume: f32) -> Result<()> {
        Ok(self.store.set_setting(VOLUME, &volume.to_string())?)
    }

    pub fn internet(&self) -> Result<InternetConfig> {
        let known = self.store.setting(DHT_NODES)?.unwrap_or_default();
        Ok(InternetConfig {
            known_nodes: known.split_whitespace().map(str::to_owned).collect(),
            ..InternetConfig::default()
        })
    }

    /// Guarda por onde entrar na rede de encontro da próxima vez.
    pub async fn remember_nodes(&self, node: &Node) {
        let nodes = node.dht_nodes().await;
        if !nodes.is_empty()
            && let Err(error) = self.store.set_setting(DHT_NODES, &nodes.join(" "))
        {
            tracing::warn!(%error, "nós da DHT não foram guardados");
        }
    }
}
