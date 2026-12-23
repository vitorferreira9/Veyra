//! Mede uma transmissão para muitas pessoas em um só PC. Quem assiste recebe e conta os
//! quadros, sem decodificar: a decodificação conjunta trava algumas placas (docs/PERFORMANCE.md).
//!
//! `cargo run --release -p veyra-session --example crowd -- <título da janela> <pessoas> <segundos>`

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::Duration;

use veyra_core::quality::{Profile, Resolution};
use veyra_session::{Broadcast, SenderConfig};
use veyra_transport::{HostPeer, PeerConfig, PeerEvent, ViewerPeer};
use veyra_video::{EncoderPreference, MediaRuntime, Source};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [title, people, seconds] = args.as_slice() else { return Err("uso: crowd TÍTULO PESSOAS SEGUNDOS".into()) };
    let _runtime = MediaRuntime::start()?;
    let broadcast = Broadcast::start(None, |error| println!("a tela parou: {error:?}"))?;
    let config = SenderConfig {
        resolution: Resolution::P1080,
        fps: 60,
        profile: Profile::Balanced,
        encoder: EncoderPreference::Auto,
        cursor: true,
    };
    broadcast.share(Source::window(title)?, config);
    let mut members = Vec::new();
    let mut counters = Vec::new();
    for _ in 0..people.parse::<usize>()? {
        let (host, offer) = HostPeer::offer(&PeerConfig::default())?;
        let (viewer, answer) = ViewerPeer::answer(&PeerConfig::default(), &offer)?;
        let (frames, bytes) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));
        counters.push((Arc::clone(&frames), Arc::clone(&bytes)));
        std::thread::spawn(move || {
            let result = viewer.into_connected().run(|event| {
                if let PeerEvent::Frame(frame) = event {
                    frames.fetch_add(1, Relaxed);
                    bytes.fetch_add(frame.data.len() as u32, Relaxed);
                }
            });
            println!("recepção encerrada: {result:?}");
        });
        members.push(broadcast.add(host.accept_sdp(&answer)?, |_| {}, |result| println!("envio encerrado: {result:?}")));
    }
    for second in 1..=seconds.parse::<u32>()? {
        std::thread::sleep(Duration::from_secs(1));
        let frames: Vec<u32> = counters.iter().map(|(f, _)| f.swap(0, Relaxed)).collect();
        let bytes: u64 = counters.iter().map(|(_, b)| u64::from(b.swap(0, Relaxed))).sum();
        let (min, max) = (frames.iter().min().unwrap_or(&0), frames.iter().max().unwrap_or(&0));
        println!("{second:>3} s  FPS mín {min} máx {max}  envio total {:.0} Mbps", bytes as f64 * 8.0 / 1e6);
    }
    drop(members);
    Ok(())
}
