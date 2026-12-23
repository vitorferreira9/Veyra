//! Aplicativo Veyra. A interface só apresenta: rede, captura e vídeo ficam nos crates.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod error;
mod profile;
mod session;
mod state;
mod updater;

use std::sync::Arc;
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager, WindowEvent};
use veyra_p2p::Node;
use veyra_session::Volume;
use veyra_video::{MediaRuntime, Stage, StageEvent};

use error::Result;
use profile::{DATA_VARIABLE, Profile};
use state::Desktop;
use updater::{Updater, updater};

/// Avisar os participantes leva milissegundos. Uma rede morta não pode prender a saída.
const SHUTDOWN_LIMIT: Duration = Duration::from_secs(3);

fn main() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "warn,mainline=error".into());
    tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).init();
    start_media();

    let mut builder = tauri::Builder::default();
    if std::env::var_os(DATA_VARIABLE).is_none() {
        // Duas cópias usariam a mesma identidade. A segunda só traz a primeira para a frente.
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }));
    }
    builder
        .setup(|app| Ok(start(app.handle())?))
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
                let app = window.app_handle().clone();
                tauri::async_runtime::spawn(async move {
                    let desktop = Arc::clone(&app.state::<Arc<Desktop>>());
                    let _ = tokio::time::timeout(SHUTDOWN_LIMIT, desktop.shut_down()).await;
                    updater(&app).install_on_exit();
                    app.exit(0);
                });
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::startup,
            commands::set_name,
            commands::create_room,
            commands::configure_room,
            commands::join_room,
            commands::leave_room,
            commands::list_sources,
            commands::share,
            commands::set_sound,
            commands::list_programs,
            commands::set_sound_choice,
            commands::set_volume,
            commands::check_update,
            commands::set_auto_update,
            commands::install_update,
            commands::stop_sharing,
            commands::answer_request,
            commands::remove_participant,
            commands::renew_invite,
            commands::list_devices,
            commands::set_trust,
            commands::place_video,
            commands::set_fullscreen,
        ])
        .run(tauri::generate_context!())
        .expect("iniciar o Veyra");
}

/// O Media Foundation usa COM multithread, e a thread principal pertence à janela, que
/// exige o outro modo. Por isso ele vive em uma thread própria até o programa terminar.
fn start_media() {
    let (ready, started) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let runtime = MediaRuntime::start();
        let running = runtime.is_ok();
        let _ = ready.send(runtime.as_ref().err().map(ToString::to_string));
        while running {
            std::thread::park();
        }
    });
    if let Some(error) = started.recv().expect("thread do Media Foundation") {
        panic!("Media Foundation do Windows: {error}");
    }
}

fn start(app: &AppHandle) -> Result<()> {
    let window = app.get_webview_window("main").ok_or("janela principal ausente")?;
    let events = app.clone();
    let stage = Stage::new(window.hwnd()?.0 as isize, move |event| {
        let name = match event {
            StageEvent::MouseMoved => "moved",
            StageEvent::DoubleClicked => "doubleClicked",
        };
        let _ = events.emit("video-mouse", name);
    });
    let profile = Profile::open()?;
    let internet = profile.internet()?;
    let volume = Volume::new(profile.volume()?);
    let node = tauri::async_runtime::block_on(Node::start(&profile.identity, true, Some(internet)))?;
    let (store, updates) = (Arc::clone(&profile.store), profile.folder.join("updates"));
    let updater = Arc::new(Updater::new(app.clone(), store, updates));
    app.manage(Arc::clone(&updater));
    tauri::async_runtime::spawn(async move { updater.follow().await });
    let desktop = Arc::new(Desktop::new(profile, node, stage, volume));
    app.manage(Arc::clone(&desktop));
    let handle = app.clone();
    tauri::async_runtime::spawn(async move { desktop.follow_lan(handle).await });
    Ok(())
}
