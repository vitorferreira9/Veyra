//! Mantém o Veyra em dia pelas releases do GitHub.
//!
//! Baixa a versão nova em segundo plano e confere o SHA-256 que o GitHub calcula para o
//! arquivo. Instalar fecha o programa, então nunca acontece com uma sala aberta: a pessoa
//! escolhe a hora, ou a instalação roda quando ela fecha o Veyra.

use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use reqwest::Client;
use ring::digest::{Context, SHA256};
use semver::Version;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};
use veyra_storage::Store;

use crate::error::Result;
use crate::state::Desktop;

const LATEST: &str = "https://api.github.com/repos/vitorferreira9/Veyra/releases/latest";
const DOWNLOADS: &str = "https://github.com/vitorferreira9/Veyra/releases/download/";
/// Sem conta, o GitHub aceita 60 consultas por hora de cada endereço.
const INTERVAL: Duration = Duration::from_secs(60 * 60);
/// Deixa a abertura do programa e a entrada em uma sala passarem primeiro.
const FIRST_CHECK: Duration = Duration::from_secs(10);
const CONNECT_LIMIT: Duration = Duration::from_secs(20);
/// Tempo sem receber nada, não o tempo total: redes lentas podem demorar.
const READ_LIMIT: Duration = Duration::from_secs(30);
const MAX_ANSWER: usize = 1024 * 1024;
const MAX_INSTALLER: u64 = 200 * 1024 * 1024;
const AUTOMATIC: &str = "auto_update";

#[derive(Clone, Default, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Update {
    #[default]
    Idle,
    /// Esta cópia não veio do instalador, então não há o que atualizar.
    Unavailable,
    Checking,
    Current,
    Downloading { version: String, percent: u64 },
    /// Baixada e conferida.
    Ready { version: String },
    Failed { error: String },
}

struct Release {
    version: Version,
    url: String,
    /// SHA-256 em hexadecimal.
    digest: String,
    size: u64,
}

struct Installer {
    file: PathBuf,
    digest: String,
}

pub struct Updater {
    app: AppHandle,
    store: Arc<Store>,
    folder: PathBuf,
    state: Mutex<Update>,
    ready: Mutex<Option<Installer>>,
    /// Uma procura por vez.
    working: tokio::sync::Mutex<()>,
}

impl Updater {
    pub fn new(app: AppHandle, store: Arc<Store>, folder: PathBuf) -> Self {
        let state = if installed() { Update::Idle } else { Update::Unavailable };
        Self {
            app,
            store,
            folder,
            state: Mutex::new(state),
            ready: Mutex::default(),
            working: tokio::sync::Mutex::default(),
        }
    }

    pub fn state(&self) -> Update {
        lock(&self.state).clone()
    }

    pub fn automatic(&self) -> Result<bool> {
        Ok(self.store.setting(AUTOMATIC)?.is_none_or(|text| text != "false"))
    }

    pub fn set_automatic(&self, enabled: bool) -> Result<()> {
        Ok(self.store.set_setting(AUTOMATIC, if enabled { "true" } else { "false" })?)
    }

    /// Procura versões novas enquanto o programa estiver aberto.
    pub async fn follow(&self) {
        if !installed() {
            return;
        }
        tokio::time::sleep(FIRST_CHECK).await;
        loop {
            // Baixar com uma sala aberta tiraria banda da transmissão.
            if self.automatic().unwrap_or(true) && !self.in_room().await {
                self.check(false).await;
            }
            tokio::time::sleep(INTERVAL).await;
        }
    }

    async fn in_room(&self) -> bool {
        match self.app.try_state::<Arc<Desktop>>() {
            Some(desktop) => desktop.session.lock().await.is_some(),
            None => false,
        }
    }

    /// Procura e baixa. Uma falha só aparece para quem pediu a procura.
    pub async fn check(&self, asked: bool) {
        let Ok(_working) = self.working.try_lock() else { return };
        let previous = self.state();
        if matches!(previous, Update::Unavailable) {
            return;
        }
        if asked {
            self.show(Update::Checking);
        }
        let next = match self.fetch().await {
            Ok(Some(version)) => Update::Ready { version },
            Ok(None) if asked => Update::Current,
            Ok(None) => Update::Idle,
            Err(error) => {
                tracing::warn!(%error, "a procura por atualização falhou");
                match previous {
                    // O que já foi baixado continua valendo.
                    Update::Ready { .. } => previous,
                    _ if asked => Update::Failed { error: error.to_string() },
                    _ => Update::Idle,
                }
            }
        };
        self.show(next);
    }

    /// Devolve a versão que ficou pronta. `None`: esta já é a mais nova.
    async fn fetch(&self) -> Result<Option<String>> {
        let client = client(&self.app.package_info().version)?;
        let latest = latest(&client).await?;
        let Some(release) = latest.filter(|r| r.version > self.app.package_info().version) else {
            *lock(&self.ready) = None;
            self.clear(None);
            return Ok(None);
        };
        let version = release.version.to_string();
        let file = self.folder.join(format!("Veyra-{version}-x64-setup.exe"));
        self.clear(Some(&file));
        if !matches(&file, &release.digest) {
            self.download(&client, &release, &file).await?;
        }
        *lock(&self.ready) = Some(Installer { file, digest: release.digest });
        Ok(Some(version))
    }

    async fn download(&self, client: &Client, release: &Release, file: &Path) -> Result<()> {
        std::fs::create_dir_all(&self.folder)?;
        let partial = file.with_extension("part");
        let mut response = client.get(&release.url).send().await?.error_for_status()?;
        let mut output = std::fs::File::create(&partial)?;
        let (mut hash, mut received, mut shown) = (Context::new(&SHA256), 0, None);
        while let Some(bytes) = response.chunk().await? {
            received += bytes.len() as u64;
            if received > release.size {
                return Err("O arquivo baixado é maior que o publicado.".into());
            }
            hash.update(&bytes);
            output.write_all(&bytes)?;
            let percent = received * 100 / release.size.max(1);
            if shown != Some(percent) {
                shown = Some(percent);
                self.show(Update::Downloading { version: release.version.to_string(), percent });
            }
        }
        output.sync_all()?;
        drop(output);
        if hex(hash.finish().as_ref()) != release.digest {
            let _ = std::fs::remove_file(&partial);
            return Err("O arquivo baixado não confere com o publicado.".into());
        }
        Ok(std::fs::rename(partial, file)?)
    }

    /// Apaga instaladores antigos.
    fn clear(&self, keep: Option<&Path>) {
        for entry in std::fs::read_dir(&self.folder).into_iter().flatten().flatten() {
            if Some(entry.path().as_path()) != keep {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    /// Abre o instalador. Quem chama encerra o programa em seguida.
    pub fn install(&self, reopen: bool) -> Result<()> {
        let ready = lock(&self.ready);
        let installer = ready.as_ref().ok_or("Nenhuma atualização pronta.")?;
        // O arquivo pode ter mudado desde o download.
        if !matches(&installer.file, &installer.digest) {
            return Err("O instalador foi alterado. Procure a atualização de novo.".into());
        }
        // /P mostra só o progresso, /S nada, e /R abre o programa no fim.
        let options: &[&str] = if reopen { &["/P", "/UPDATE", "/R"] } else { &["/S", "/UPDATE"] };
        let exe = std::env::current_exe()?;
        let folder = exe.parent().ok_or("Pasta do programa não encontrada.")?;
        // Atualiza a cópia aberta. O NSIS exige /D por último e sem aspas, mesmo com espaços.
        let target = format!("/D={}", folder.display());
        Command::new(&installer.file).args(options).raw_arg(target).spawn()?;
        Ok(())
    }

    /// Instala o que estiver pronto quando a pessoa fecha o programa.
    pub fn install_on_exit(&self) {
        if matches!(self.state(), Update::Ready { .. })
            && self.automatic().unwrap_or(false)
            && let Err(error) = self.install(false)
        {
            tracing::warn!(%error, "a atualização não foi instalada");
        }
    }

    fn show(&self, state: Update) {
        *lock(&self.state) = state.clone();
        let _ = self.app.emit("update", state);
    }
}

/// O instalador deixa o desinstalador ao lado do programa.
fn installed() -> bool {
    !cfg!(debug_assertions)
        && std::env::current_exe().is_ok_and(|exe| exe.with_file_name("uninstall.exe").is_file())
}

fn client(version: &Version) -> Result<Client> {
    // O reqwest usa o provedor do processo. Se outro módulo já escolheu, vale o dele.
    // O aviso é sobre a falta de algoritmos pós-quânticos; o iroh já usa o mesmo provedor.
    #[expect(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let _ = provider.install_default();
    Ok(Client::builder()
        .user_agent(format!("Veyra/{version}"))
        .https_only(true)
        .connect_timeout(CONNECT_LIMIT)
        .read_timeout(READ_LIMIT)
        .build()?)
}

#[derive(Deserialize)]
struct Published {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    size: u64,
    digest: Option<String>,
}

async fn latest(client: &Client) -> Result<Option<Release>> {
    let request = client.get(LATEST).header("Accept", "application/vnd.github+json");
    let mut response = request.send().await?.error_for_status()?;
    let mut answer = Vec::new();
    while let Some(bytes) = response.chunk().await? {
        answer.extend_from_slice(&bytes);
        if answer.len() > MAX_ANSWER {
            return Err("Resposta grande demais do GitHub.".into());
        }
    }
    let published = serde_json::from_slice(&answer).map_err(|_| "Resposta inesperada do GitHub.")?;
    Ok(release(published))
}

/// `None` enquanto o instalador ainda não foi anexado à release.
fn release(published: Published) -> Option<Release> {
    let version = Version::parse(published.tag_name.strip_prefix('v')?).ok()?;
    let name = format!("Veyra-{version}-x64-setup.exe");
    let asset = published.assets.into_iter().find(|a| a.name == name)?;
    let digest = asset.digest?.strip_prefix("sha256:")?.to_lowercase();
    let valid = digest.len() == 64
        && digest.bytes().all(|b| b.is_ascii_hexdigit())
        && asset.browser_download_url.starts_with(DOWNLOADS)
        && (1..=MAX_INSTALLER).contains(&asset.size);
    valid.then_some(Release { version, url: asset.browser_download_url, digest, size: asset.size })
}

fn matches(file: &Path, digest: &str) -> bool {
    let read = || -> std::io::Result<String> {
        let (mut input, mut hash) = (std::fs::File::open(file)?, Context::new(&SHA256));
        let mut buffer = vec![0; 64 * 1024];
        loop {
            match input.read(&mut buffer)? {
                0 => return Ok(hex(hash.finish().as_ref())),
                length => hash.update(&buffer[..length]),
            }
        }
    };
    read().is_ok_and(|found| found == digest)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn lock<T>(value: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn updater(app: &AppHandle) -> Arc<Updater> {
    Arc::clone(&app.state::<Arc<Updater>>())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn published(tag: &str, name: &str, url: &str, digest: Option<String>) -> Published {
        let asset = Asset { name: name.into(), browser_download_url: url.into(), size: 9, digest };
        Published { tag_name: tag.into(), assets: vec![asset] }
    }

    #[test]
    fn only_a_complete_release_from_the_project_is_accepted() {
        let name = "Veyra-1.10.0-x64-setup.exe";
        let url = format!("{DOWNLOADS}v1.10.0/{name}");
        let digest = Some(format!("sha256:{}", "AB".repeat(32)));
        let found = release(published("v1.10.0", name, &url, digest.clone())).unwrap();
        assert!(found.version > Version::new(1, 9, 3));
        assert_eq!(found.digest, "ab".repeat(32));

        assert!(release(published("v1.10.0", name, &url, None)).is_none());
        assert!(release(published("v1.10.0", name, &url, Some("sha256:12".into()))).is_none());
        assert!(release(published("v1.11.0", name, &url, digest.clone())).is_none());
        assert!(release(published("nightly", name, &url, digest.clone())).is_none());
        assert!(release(published("v1.10.0", name, "https://example.com/a.exe", digest)).is_none());
    }

    #[test]
    fn a_changed_file_is_noticed() {
        let file = std::env::temp_dir().join(format!("veyra-update-{}", std::process::id()));
        std::fs::write(&file, b"abc").unwrap();
        let digest = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(matches(&file, digest));
        std::fs::write(&file, b"abd").unwrap();
        assert!(!matches(&file, digest));
        std::fs::remove_file(&file).unwrap();
        assert!(!matches(&file, digest));
    }
}
