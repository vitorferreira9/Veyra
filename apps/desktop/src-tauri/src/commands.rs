//! Fronteira com a interface. Cada comando só valida e repassa.

use std::num::NonZeroUsize;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State, WebviewWindow};
use tokio::sync::mpsc;
use veyra_app::{HostedRoom, WatchOptions};
use veyra_core::room::Trust;
use veyra_p2p::{Password, PeerId, RoomConfig, RoomInvite, RoomSettings, RoomTarget, Visitor};
use veyra_session::ReceiverConfig;
use veyra_transport::PeerConfig;
use veyra_video::{Bounds, Placement, Source, thumbnail};

use crate::error::{Error, Result};
use crate::profile::{Quality, SoundChoice};
use crate::session::{Hosting, Session, Watching};
use crate::state::{Desktop, NO_ROOM, Neighbor};
use crate::updater::{Update, updater};

const INVITE_LIFETIME: Duration = Duration::from_secs(24 * 60 * 60);
const THUMBNAIL: (u32, u32) = (320, 180);

type App<'a> = State<'a, Arc<Desktop>>;

#[derive(Serialize)]
pub struct Startup {
    name: String,
    quality: Quality,
    volume: f32,
    neighbors: Vec<Neighbor>,
    #[serde(rename = "soundChoice")]
    sound_choice: SoundChoice,
    version: String,
    update: Update,
    #[serde(rename = "autoUpdate")]
    auto_update: bool,
}

#[tauri::command]
pub fn startup(app: App, handle: AppHandle) -> Result<Startup> {
    let updater = updater(&handle);
    Ok(Startup {
        name: app.profile.name()?,
        quality: app.profile.quality()?,
        volume: app.volume.get(),
        neighbors: app.neighbors(),
        sound_choice: app.profile.sound_choice()?,
        version: handle.package_info().version.to_string(),
        update: updater.state(),
        auto_update: updater.automatic()?,
    })
}

#[tauri::command]
pub fn set_name(app: App, name: String) -> Result<String> {
    app.profile.set_name(&name)
}

/// Regras escolhidas pelo anfitrião. A senha não é guardada em disco.
#[derive(Deserialize)]
pub struct Rules {
    visible: bool,
    capacity: Option<NonZeroUsize>,
    password: Option<String>,
    approval: bool,
}

impl Rules {
    fn settings(self, name: String) -> Result<RoomSettings> {
        Ok(RoomSettings {
            name,
            visible: self.visible,
            capacity: self.capacity.map(NonZeroUsize::get),
            password: password(self.password)?,
            approval: self.approval,
        })
    }
}

fn password(text: Option<String>) -> Result<Option<Password>> {
    Ok(text.as_deref().map(Password::new).transpose()?)
}

#[derive(Serialize)]
pub struct Opened {
    name: String,
    invite: String,
}

#[tauri::command]
pub async fn create_room(app: App<'_>, handle: AppHandle, rules: Rules) -> Result<Opened> {
    let name = format!("Sala de {}", app.profile.name()?);
    let config = RoomConfig { settings: rules.settings(name.clone())?, invite_lifetime: INVITE_LIFETIME };
    let mut session = app.session.lock().await;
    if let Some(previous) = session.take() {
        previous.end().await;
    }
    let (sender, events) = mpsc::channel(64);
    let store = Arc::clone(&app.profile.store);
    let room = HostedRoom::open(Arc::clone(&app.node), config, PeerConfig::default(), store, sender).await?;
    let invite = room.invite().encode();
    *session = Some(Session::Hosting(Hosting::start(handle, room, events)));
    Ok(Opened { name, invite })
}

/// Muda as regras da sala aberta. Quem está nela continua.
#[tauri::command]
pub async fn configure_room(app: App<'_>, rules: Rules) -> Result<()> {
    let settings = rules.settings(format!("Sala de {}", app.profile.name()?))?;
    match &*app.session.lock().await {
        Some(Session::Hosting(hosting)) => Ok(hosting.room.configure(settings).await?),
        _ => Err(NO_ROOM.into()),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Destination {
    Invite(String),
    Neighbor(String),
}

#[tauri::command]
pub async fn join_room(
    app: App<'_>,
    handle: AppHandle,
    destination: Destination,
    password: Option<String>,
) -> Result<()> {
    let visitor = Visitor { name: app.profile.name()?, password: self::password(password)? };
    let target = match destination {
        Destination::Invite(code) => RoomTarget::Invite(RoomInvite::decode(&code)?),
        Destination::Neighbor(id) => {
            RoomTarget::Lan(app.lan_room(peer(&id)?).ok_or("Esta sala não está mais na rede.")?)
        }
    };
    let options = WatchOptions {
        visitor,
        receiver: ReceiverConfig {
            title: "Veyra".into(),
            window_size: (1280, 720),
            placement: Placement::Embedded(app.stage.clone()),
            volume: app.volume.clone(),
            snapshot: None,
            patience: None,
        },
        peer: PeerConfig::default(),
    };
    let mut session = app.session.lock().await;
    if let Some(previous) = session.take() {
        previous.end().await;
    }
    let watching = Watching::start(handle, Arc::clone(&app.node), target, options)?;
    *session = Some(Session::Watching(watching));
    Ok(())
}

#[tauri::command]
pub async fn leave_room(app: App<'_>) -> Result<()> {
    app.leave().await;
    Ok(())
}

#[derive(Serialize)]
pub struct SourceItem {
    id: usize,
    kind: &'static str,
    name: String,
    width: u32,
    height: u32,
    thumbnail: Option<String>,
}

#[tauri::command]
pub async fn list_sources(app: App<'_>) -> Result<Vec<SourceItem>> {
    let (sources, items) = tokio::task::spawn_blocking(|| {
        let monitors = Source::monitors().into_iter().map(|s| ("monitor", s));
        let windows = Source::windows().into_iter().map(|s| ("window", s));
        let mut sources = Vec::new();
        let mut items = Vec::new();
        for (id, (kind, source)) in monitors.chain(windows).enumerate() {
            let name = match kind {
                "monitor" => format!("Tela {}", id + 1),
                _ => source.name.clone(),
            };
            let image = thumbnail(&source, THUMBNAIL)
                .map(|bmp| format!("data:image/bmp;base64,{}", BASE64_STANDARD.encode(bmp)));
            let (width, height) = source.size;
            items.push(SourceItem { id, kind, name, width, height, thumbnail: image });
            sources.push(source);
        }
        (sources, items)
    })
    .await
    .map_err(|e| e.to_string())?;
    app.set_sources(sources);
    Ok(items)
}

#[tauri::command]
pub async fn share(app: App<'_>, source: usize, quality: Quality) -> Result<()> {
    let source = app.source(source).ok_or("Esta tela ou janela não está mais disponível.")?;
    app.profile.set_quality(quality)?;
    let programs = app.profile.sound_choice()?.programs();
    app.hosting(|hosting| {
        hosting.room.set_programs(programs);
        hosting.room.set_sound(quality.sound);
        hosting.room.share(source, quality.sender());
    })
    .await
}

/// Liga ou desliga o som durante a transmissão, e guarda a escolha.
#[tauri::command]
pub async fn set_sound(app: App<'_>, enabled: bool) -> Result<()> {
    app.hosting(|hosting| hosting.room.set_sound(enabled)).await?;
    let mut quality = app.profile.quality()?;
    quality.sound = enabled;
    app.profile.set_quality(quality)
}

#[derive(Serialize)]
pub struct ProgramItem {
    id: String,
    name: String,
    playing: bool,
}

/// Programas no mixer de volume do Windows.
#[tauri::command]
pub async fn list_programs() -> Result<Vec<ProgramItem>> {
    let programs = tokio::task::spawn_blocking(veyra_audio::programs).await.map_err(|e| e.to_string())??;
    let item = |p: veyra_audio::Program| ProgramItem { id: p.id, name: p.name, playing: p.playing };
    Ok(programs.into_iter().map(item).collect())
}

/// Guarda quais programas são ouvidos com uma tela compartilhada. Vale já na sala aberta.
#[tauri::command]
pub async fn set_sound_choice(app: App<'_>, choice: SoundChoice) -> Result<()> {
    app.profile.set_sound_choice(&choice)?;
    if let Some(Session::Hosting(hosting)) = &*app.session.lock().await {
        hosting.room.set_programs(choice.programs());
    }
    Ok(())
}

#[tauri::command]
pub async fn check_update(handle: AppHandle) -> Result<()> {
    updater(&handle).check(true).await;
    Ok(())
}

#[tauri::command]
pub fn set_auto_update(handle: AppHandle, enabled: bool) -> Result<()> {
    updater(&handle).set_automatic(enabled)
}

/// Fecha o programa, instala e abre de novo.
#[tauri::command]
pub async fn install_update(app: App<'_>, handle: AppHandle) -> Result<()> {
    if app.session.lock().await.is_some() {
        return Err("Saia da sala antes de atualizar.".into());
    }
    updater(&handle).install(true)?;
    app.shut_down().await;
    handle.exit(0);
    Ok(())
}

#[tauri::command]
pub fn set_volume(app: App, volume: f32) -> Result<()> {
    app.volume.set(volume);
    app.profile.set_volume(app.volume.get())
}

#[tauri::command]
pub async fn stop_sharing(app: App<'_>) -> Result<()> {
    app.hosting(|hosting| hosting.room.stop_sharing()).await
}

/// Quem é aceito uma vez entra sozinho nas próximas, até ser removido em Dispositivos.
#[tauri::command]
pub async fn answer_request(app: App<'_>, id: u64, accept: bool, remember: bool) -> Result<()> {
    let request = app.hosting(|hosting| hosting.take_request(id)).await?;
    let Some(request) = request else { return Ok(()) };
    if remember {
        let trust = if accept { Trust::Trusted } else { Trust::Blocked };
        app.profile.store.set_trust(&request.peer.to_string(), trust)?;
    }
    request.answer(accept);
    Ok(())
}

#[tauri::command]
pub async fn remove_participant(app: App<'_>, id: String) -> Result<()> {
    let peer = peer(&id)?;
    app.hosting(|hosting| hosting.remove(peer)).await
}

/// Invalida os convites já enviados e devolve um novo.
#[tauri::command]
pub async fn renew_invite(app: App<'_>) -> Result<String> {
    app.hosting(|hosting| {
        hosting.room.revoke_invites();
        hosting.room.invite().encode()
    })
    .await
}

#[derive(Serialize)]
pub struct Device {
    id: String,
    name: String,
    trust: &'static str,
    #[serde(rename = "lastSeen")]
    last_seen: i64,
}

#[tauri::command]
pub fn list_devices(app: App) -> Result<Vec<Device>> {
    let devices = app.profile.store.peers()?.into_iter().map(|peer| Device {
        id: peer.id,
        name: peer.name,
        trust: match peer.trust {
            Trust::Unknown => "ask",
            Trust::Trusted => "trusted",
            Trust::Blocked => "blocked",
        },
        last_seen: peer.last_seen,
    });
    Ok(devices.collect())
}

#[tauri::command]
pub fn set_trust(app: App, id: String, trust: String) -> Result<()> {
    let trust = match trust.as_str() {
        "ask" => Trust::Unknown,
        "trusted" => Trust::Trusted,
        "blocked" => Trust::Blocked,
        _ => return Err("Confiança desconhecida.".into()),
    };
    app.profile.store.set_trust(&peer(&id)?.to_string(), trust)?;
    Ok(())
}

#[derive(Deserialize)]
pub struct Area {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

/// Onde o vídeo aparece, em pixels físicos. `None` o esconde.
#[tauri::command]
pub fn place_video(app: App, area: Option<Area>) {
    app.stage.set_bounds(area.map(|a| Bounds {
        x: a.x.round() as i32,
        y: a.y.round() as i32,
        width: a.width.round() as i32,
        height: a.height.round() as i32,
    }));
}

#[tauri::command]
pub fn set_fullscreen(window: WebviewWindow, fullscreen: bool) -> Result<()> {
    Ok(window.set_fullscreen(fullscreen)?)
}

fn peer(id: &str) -> Result<PeerId> {
    id.parse().map_err(|_| Error::from("Dispositivo inválido."))
}
