//! Som da tela compartilhada: uma captura e um encoder para a sala inteira.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

use serde::Serialize;
use veyra_audio::{AudioError, ENCODER_DELAY, Encoder, Recorder, Scope};
use veyra_core::SoundPacket;
use veyra_platform::{Signal, Waiter, boost_current_thread};
use veyra_transport::Link;

use crate::{Result, SessionError, platform};

/// Silêncio digital que ainda é enviado, para o som terminar sem corte. São 200 ms.
const SILENT_TAIL: u32 = 20;
/// Abaixo de -100 dB ninguém ouve.
const SILENCE: f32 = 1e-5;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub enum SoundState {
    #[default]
    Off,
    On,
    /// O Windows não permitiu capturar. O vídeo continua.
    Failed,
}

struct Shared {
    listeners: Mutex<Vec<Link>>,
    stop: AtomicBool,
    failed: AtomicBool,
    signal: Signal,
}

/// Captura enquanto existir.
pub struct Sound {
    pub scope: Scope,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Sound {
    pub fn start(scope: Scope) -> Result<Self> {
        let shared = Arc::new(Shared {
            listeners: Mutex::default(),
            stop: AtomicBool::new(false),
            failed: AtomicBool::new(false),
            signal: Signal::new().map_err(platform)?,
        });
        let waiter = Waiter::new().map_err(platform)?;
        let thread_scope = scope.clone();
        let thread_shared = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("veyra-sound".into())
            .spawn(move || {
                if let Err(error) = run(&thread_scope, &thread_shared, &waiter) {
                    tracing::warn!(%error, "o som não pôde ser capturado");
                    thread_shared.failed.store(true, Ordering::Release);
                }
            })
            .map_err(platform)?;
        Ok(Self { scope, shared, thread: Some(thread) })
    }

    pub fn set_listeners(&self, listeners: Vec<Link>) {
        *self.shared.listeners.lock().unwrap_or_else(PoisonError::into_inner) = listeners;
    }

    pub fn state(&self) -> SoundState {
        if self.shared.failed.load(Ordering::Acquire) { SoundState::Failed } else { SoundState::On }
    }
}

impl Drop for Sound {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        self.shared.signal.set();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(scope: &Scope, shared: &Shared, waiter: &Waiter) -> Result<()> {
    boost_current_thread();
    let mut encoder = Encoder::new()?;
    let mut recorder = Recorder::open(scope, &shared.signal)?;
    let mut silent = 0;
    while !shared.stop.load(Ordering::Acquire) {
        waiter.wait(&[&shared.signal], recorder.deadline()).map_err(platform)?;
        let mut failure: Option<AudioError> = None;
        recorder.read(|block, captured_at| {
            silent = if block.iter().all(|s| s.abs() < SILENCE) { silent + 1 } else { 0 };
            if silent > SILENT_TAIL {
                return;
            }
            match encoder.encode(block) {
                Ok(data) => {
                    let captured_at = captured_at - ENCODER_DELAY;
                    let listeners = shared.listeners.lock().unwrap_or_else(PoisonError::into_inner);
                    for link in listeners.iter() {
                        link.send_sound(SoundPacket { data: Arc::clone(&data), captured_at });
                    }
                }
                Err(error) => failure = Some(error),
            }
        })?;
        if let Some(error) = failure {
            return Err(SessionError::Sound(error));
        }
    }
    Ok(())
}
