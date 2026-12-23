//! `veyra-poc`: compartilha e assiste pela linha de comando, com métricas.

mod listen;
mod pattern;
mod room;
mod signaling;

use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand};
use veyra_core::quality::{Profile, Resolution};
use veyra_session::{
    ReceiverConfig, ReceiverReport, SenderConfig, SenderReport, Stop, Volume, receive, share,
};
use veyra_transport::{HostPeer, Impairment, PeerConfig, ViewerPeer};
use veyra_video::{EncoderPreference, Gpu, MediaRuntime, Placement, Source, encoder};

#[derive(Parser)]
#[command(about = "Prova de conceito do Veyra: tela P2P com H.264 e WebRTC")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Lista GPU, encoders, monitores e janelas
    Probe,
    /// Abre uma janela com movimento em cadência exata, para servir de fonte em testes
    Pattern(pattern::PatternArgs),
    /// Mede o atraso real do som entre a fonte e quem assiste
    Listen(listen::ListenArgs),
    /// Compartilha um monitor ou janela
    Host(HostArgs),
    /// Assiste a um compartilhamento
    View(ViewArgs),
    /// Abre uma sala e compartilha com quem for aceito
    Room(room::RoomArgs),
    /// Entra em uma sala por convite ou pela rede local
    Join(room::JoinArgs),
    /// Lista as salas visíveis na rede local
    Rooms(room::ProfileArgs),
    /// Mostra este dispositivo e os conhecidos, e muda a confiança
    Peers(room::PeersArgs),
}

#[derive(Args)]
struct Common {
    /// Teste de salas: ignora a rede local e usa só o caminho pela internet
    #[arg(long)]
    test_only_internet: bool,
    /// Encerra depois de N segundos
    #[arg(long)]
    duration: Option<u64>,
    /// Grava as métricas de cada segundo em JSON Lines
    #[arg(long)]
    report: Option<PathBuf>,
    /// Troca os códigos por arquivos nesta pasta, para testes automáticos
    #[arg(long)]
    exchange: Option<PathBuf>,
    /// Teste: perda de pacotes nos dois sentidos, em porcento
    #[arg(long, default_value_t = 0.0)]
    simulate_loss: f64,
    /// Volume de quem assiste, de 0 a 1
    #[arg(long, default_value_t = 1.0)]
    volume: f32,
    /// Teste: capacidade do enlace em cada sentido, em Mbps
    #[arg(long)]
    simulate_bandwidth: Option<f64>,
    /// Teste: queda total, como INÍCIO:DURAÇÃO em segundos
    #[arg(long, value_parser = parse_outage)]
    simulate_outage: Option<(Duration, Duration)>,
}

fn parse_outage(text: &str) -> Result<(Duration, Duration), String> {
    let seconds = |s: &str| s.parse().map(Duration::from_secs).map_err(|e| format!("{s}: {e}"));
    let (start, length) = text.split_once(':').ok_or("use INÍCIO:DURAÇÃO")?;
    Ok((seconds(start)?, seconds(length)?))
}

impl Common {
    fn peer(&self) -> PeerConfig {
        let impairment = Impairment {
            loss: self.simulate_loss / 100.0,
            bandwidth_bps: self.simulate_bandwidth.map(|mbps| (mbps * 1e6) as u64),
            outage: self.simulate_outage,
        };
        let active = impairment.loss > 0.0
            || impairment.bandwidth_bps.is_some()
            || impairment.outage.is_some();
        PeerConfig {
            tunnel: None,
            only_tunnel: self.test_only_internet,
            impairment: active.then_some(impairment),
        }
    }
}

#[derive(Args)]
struct ShareArgs {
    /// Índice do monitor mostrado por `probe`
    #[arg(long, default_value_t = 0)]
    monitor: usize,
    /// Compartilha a janela cujo título contém este texto
    #[arg(long)]
    window: Option<String>,
    /// 480p, 720p, 900p, 1080p, 1440p ou 4k
    #[arg(long, default_value = "1080p")]
    resolution: Resolution,
    #[arg(long, default_value_t = 60, value_parser = clap::value_parser!(u32).range(1..=60))]
    fps: u32,
    /// quality, balanced ou saver
    #[arg(long, default_value = "balanced")]
    profile: Profile,
    /// auto, hardware ou software
    #[arg(long, default_value = "auto")]
    encoder: EncoderPreference,
    #[arg(long)]
    no_cursor: bool,
    /// Não envia o som
    #[arg(long)]
    no_sound: bool,
}

impl ShareArgs {
    fn source(&self) -> Result<Source> {
        Ok(match &self.window {
            Some(title) => Source::window(title)?,
            None => Source::monitor(self.monitor)?,
        })
    }

    fn sender(&self) -> SenderConfig {
        SenderConfig {
            resolution: self.resolution,
            fps: self.fps,
            profile: self.profile,
            encoder: self.encoder,
            cursor: !self.no_cursor,
        }
    }
}

#[derive(Args)]
struct HostArgs {
    #[command(flatten)]
    share: ShareArgs,
    #[command(flatten)]
    common: Common,
}

#[derive(Args)]
struct ViewArgs {
    /// Grava um quadro decodificado em BMP para conferência
    #[arg(long)]
    snapshot: Option<PathBuf>,
    #[command(flatten)]
    common: Common,
}

fn main() -> Result<()> {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "warn,mainline=error,veyra_session=info,veyra_transport=info,veyra_video=info".into());
    tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).init();
    let _runtime = MediaRuntime::start()?;
    match Cli::parse().command {
        Command::Probe => probe(),
        Command::Pattern(args) => pattern::run(&args),
        Command::Listen(args) => listen::run(&args),
        Command::Host(args) => host(args),
        Command::View(args) => view(args),
        Command::Room(args) => runtime()?.block_on(room::host(args)),
        Command::Join(args) => runtime()?.block_on(room::join(args)),
        Command::Rooms(args) => runtime()?.block_on(room::list(args)),
        Command::Peers(args) => room::peers(args),
    }
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?)
}

fn probe() -> Result<()> {
    println!("Monitores:");
    for (index, monitor) in Source::monitors().iter().enumerate() {
        let gpu = Gpu::for_monitor(Some(monitor.hmonitor()))?;
        let (w, h) = monitor.size;
        let primary = if monitor.primary { " (principal)" } else { "" };
        println!("  [{index}] {} {w}x{h}{primary}, GPU: {}", monitor.name, gpu.adapter_name);
        let encoders = encoder::hardware_encoders(&gpu)?;
        for (_, name) in &encoders {
            println!("      encoder H.264: {name}");
        }
        if encoders.is_empty() {
            println!("      sem encoder H.264 de hardware, será usado software");
        }
    }
    println!("Janelas:");
    for window in Source::windows() {
        println!("  {}x{}  {}", window.size.0, window.size.1, window.name);
    }
    println!("Programas no mixer de volume:");
    for program in veyra_audio::programs()? {
        println!("  {} ({}){}", program.name, program.id, if program.playing { ", tocando" } else { "" });
    }
    Ok(())
}

fn host(args: HostArgs) -> Result<()> {
    let source = args.share.source()?;
    let (peer, code) = HostPeer::create(&args.common.peer())?;
    let answer = signaling::offer(&code, args.common.exchange.as_deref())?;
    let peer = peer.accept(&answer)?;
    let config = args.share.sender();
    let stop = stop_after(args.common.duration)?;
    let mut log = ReportLog::open(args.common.report)?;
    share(peer, &source, &config, !args.share.no_sound, &stop, move |r| {
        print_sender(&r);
        log.write(&r);
    })?;
    Ok(())
}

fn view(args: ViewArgs) -> Result<()> {
    let code = signaling::read_offer(args.common.exchange.as_deref())?;
    let (peer, answer) = ViewerPeer::join(&args.common.peer(), &code)?;
    signaling::send_answer(&answer, args.common.exchange.as_deref())?;
    let config = ReceiverConfig {
        title: "Veyra".into(),
        window_size: (1280, 720),
        placement: Placement::Window,
        volume: Volume::new(args.common.volume),
        snapshot: args.snapshot,
        patience: None,
    };
    let stop = stop_after(args.common.duration)?;
    let mut log = ReportLog::open(args.common.report)?;
    receive(peer.into_connected(), &config, &stop, |r| {
        print_receiver(r);
        log.write(r);
    })?;
    Ok(())
}

fn stop_after(seconds: Option<u64>) -> Result<Stop> {
    let stop = Stop::new()?;
    if let Some(seconds) = seconds {
        let stop = stop.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(seconds));
            stop.request();
        });
    }
    Ok(stop)
}

struct ReportLog(Option<std::fs::File>);

impl ReportLog {
    fn open(path: Option<PathBuf>) -> Result<Self> {
        let file = path
            .map(|p| std::fs::File::create(&p).with_context(|| format!("criar {}", p.display())))
            .transpose()?;
        Ok(Self(file))
    }

    fn write(&mut self, report: &impl serde::Serialize) {
        if let Some(file) = &mut self.0
            && let Err(error) = serde_json::to_string(report)
                .map_err(std::io::Error::from)
                .and_then(|line| writeln!(file, "{line}"))
        {
            eprintln!("relatório: {error}");
            self.0 = None;
        }
    }
}

fn optional(value: Option<f64>) -> String {
    value.map_or_else(|| "-".into(), |v| format!("{v:.1}"))
}

fn print_sender(r: &SenderReport) {
    println!(
        "{}p | captura {:>3.0} | envio {:>2.0}/{} FPS | {:>5.1}/{:.1} Mbps (est. {}) | encode {:.1} ms | \
         até a rede p50 {:.1} p95 {:.1} ms | RTT {} | perda {}% | descartes {} | CPU {:.1}% | {:.0} MB",
        r.encoded_size.1,
        r.capture_fps,
        r.sent_fps,
        r.target_fps,
        r.encoded_mbps,
        r.target_mbps,
        optional(r.transport.estimate_mbps),
        r.encode_ms.p50,
        r.capture_to_send_ms.p50,
        r.capture_to_send_ms.p95,
        optional(r.transport.rtt_ms),
        optional(r.transport.loss_percent),
        r.dropped,
        r.usage.cpu_percent,
        r.usage.working_set_mb,
    );
}

fn print_receiver(r: &ReceiverReport) {
    println!(
        "{}x{} | recebe {:>2.0} exibe {:>2.0} FPS | {:>5.1} Mbps | chegada p50 {:.1} | tela a tela p50 {:.1} p95 {:.1} ms | \
         intervalo p95 {:.1} ms | som p50 {:.1} ms, {} pacotes, {} perdidos, {} atrasos | jitter {} | perda {}% | erros {} | CPU {:.1}% | {:.0} MB",
        r.size.0,
        r.size.1,
        r.received_fps,
        r.presented_fps,
        r.transport.received_mbps,
        r.arrival_ms.p50,
        r.end_to_end_ms.p50,
        r.end_to_end_ms.p95,
        r.present_interval_ms.p95,
        r.sound.latency_ms.p50,
        r.sound.packets,
        r.sound.concealed,
        r.sound.late,
        optional(r.transport.jitter_ms),
        optional(r.transport.loss_percent),
        r.decode_errors,
        r.usage.cpu_percent,
        r.usage.working_set_mb,
    );
}
