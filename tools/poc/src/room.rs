//! Salas pela linha de comando: hospedar, listar, entrar e gerir dispositivos.

use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::{Args, ValueEnum};
use n0_future::StreamExt;
use tokio::sync::mpsc;
use veyra_app::{HostedRoom, RoomEvent, WatchEvent, WatchOptions, watch_room};
use veyra_core::room::Trust;
use veyra_p2p::{
    Identity, InternetConfig, JoinRequest, LanEvent, LanRoom, Node, Password, PeerId, RoomConfig, RoomInvite,
    RoomSettings, RoomTarget, Visitor,
};
use veyra_session::{ReceiverConfig, Stop, Volume};
use veyra_storage::Store;
use veyra_video::Placement;

use crate::{Common, ReportLog, ShareArgs, print_receiver, print_sender, stop_after};

const INVITE_LIFETIME: Duration = Duration::from_secs(24 * 60 * 60);
const DHT_NODES: &str = "dht_nodes";
const SEARCH_TIME: Duration = Duration::from_secs(5);

#[derive(Args)]
pub struct ProfileArgs {
    /// Pasta com a identidade e o banco local [padrão: %LOCALAPPDATA%\Veyra]
    #[arg(long)]
    data: Option<PathBuf>,
    /// Nome mostrado aos outros. Fica salvo
    #[arg(long)]
    name: Option<String>,
}

struct LocalProfile {
    identity: Identity,
    store: Arc<Store>,
    name: String,
}

impl ProfileArgs {
    fn open(&self) -> Result<LocalProfile> {
        let folder = match &self.data {
            Some(folder) => folder.clone(),
            None => PathBuf::from(std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA")?).join("Veyra"),
        };
        std::fs::create_dir_all(&folder).with_context(|| format!("criar {}", folder.display()))?;
        let identity = Identity::load_or_create(&folder.join("identity.key"))?;
        let store = Store::open(&folder.join("veyra.db"))?;
        if let Some(name) = &self.name {
            store.set_setting("name", name)?;
        }
        let name = store.setting("name")?.unwrap_or_else(|| "Sem nome".into());
        Ok(LocalProfile { identity, store: Arc::new(store), name })
    }
}

impl LocalProfile {
    fn internet(&self, common: &Common) -> InternetConfig {
        let known = self.store.setting(DHT_NODES).ok().flatten().unwrap_or_default();
        InternetConfig {
            known_nodes: known.split_whitespace().map(str::to_owned).collect(),
            local_dht: false,
            skip_direct: common.test_only_internet,
        }
    }

    async fn remember_nodes(&self, node: &Node) {
        let nodes = node.dht_nodes().await;
        if !nodes.is_empty()
            && let Err(error) = self.store.set_setting(DHT_NODES, &nodes.join(" "))
        {
            eprintln!("Nós da DHT não foram guardados: {error}");
        }
    }
}

#[derive(Args)]
pub struct RoomArgs {
    /// Nome da sala
    #[arg(default_value = "Sala")]
    room: String,
    /// Mostra a sala na rede local. Entrar sem convite ainda exige aprovação
    #[arg(long)]
    visible: bool,
    /// Máximo de pessoas [padrão: sem limite]
    #[arg(long)]
    capacity: Option<NonZeroUsize>,
    /// Senha pedida a quem entra, de 6 a 64 caracteres
    #[arg(long, value_parser = Password::new)]
    password: Option<Password>,
    /// Quem souber a senha entra sem aprovação
    #[arg(long, requires = "password")]
    no_approval: bool,
    /// Com um monitor, só o som destes programas, como `chrome.exe,discord.exe`. Veja `probe`
    #[arg(long, value_delimiter = ',')]
    programs: Option<Vec<String>>,
    /// Só para testes automáticos: aceita qualquer pedido sem perguntar
    #[arg(long)]
    test_accept_all: bool,
    #[command(flatten)]
    profile: ProfileArgs,
    #[command(flatten)]
    share: ShareArgs,
    #[command(flatten)]
    common: Common,
}

#[derive(Args)]
pub struct JoinArgs {
    /// Código VEYRA2 recebido do anfitrião
    #[arg(required_unless_present = "lan")]
    invite: Option<String>,
    /// Entra na sala da rede local cujo nome contém este texto
    #[arg(long, conflicts_with = "invite")]
    lan: Option<String>,
    /// Senha da sala, se houver
    #[arg(long, value_parser = Password::new)]
    password: Option<Password>,
    #[command(flatten)]
    profile: ProfileArgs,
    #[command(flatten)]
    common: Common,
}

#[derive(Args)]
pub struct PeersArgs {
    /// Muda a decisão sobre um dispositivo
    #[arg(long, requires = "set")]
    peer: Option<PeerId>,
    #[arg(long, requires = "peer")]
    set: Option<TrustArg>,
    #[command(flatten)]
    profile: ProfileArgs,
}

#[derive(Clone, Copy, ValueEnum)]
enum TrustArg {
    Perguntar,
    Confiar,
    Bloquear,
}

pub async fn host(args: RoomArgs) -> Result<()> {
    let profile = args.profile.open()?;
    let (source, quality) = (args.share.source()?, args.share.sender());
    let sound = !args.share.no_sound;
    let node = Arc::new(Node::start(&profile.identity, args.visible, Some(profile.internet(&args.common))).await?);
    let config = RoomConfig {
        settings: RoomSettings {
            name: args.room,
            visible: args.visible,
            capacity: args.capacity.map(NonZeroUsize::get),
            password: args.password,
            approval: !args.no_approval,
        },
        invite_lifetime: INVITE_LIFETIME,
    };
    let stop = stop_after(args.common.duration)?;
    let peer = args.common.peer();
    let mut log = ReportLog::open(args.common.report)?;
    let (sender, mut events) = mpsc::channel(64);
    let room = HostedRoom::open(Arc::clone(&node), config, peer, Arc::clone(&profile.store), sender).await?;
    room.set_programs(args.programs);
    room.set_sound(sound);
    room.share(source, quality);
    println!("Dispositivo: {} ({})", profile.name, node.id().fmt_short());
    println!("Convite, só para quem vai participar (vale 24 horas):\n\n{}\n", room.invite().encode());
    println!("Comandos: revogar, remover <nome>, sair");

    let mut reachability = room.reachability();
    let mut lines = read_lines();
    let mut requests: Vec<JoinRequest> = Vec::new();
    let mut present: HashMap<PeerId, String> = HashMap::new();
    let mut check = tokio::time::interval(Duration::from_millis(250));
    while !stop.is_requested() {
        tokio::select! {
            _ = check.tick() => {}
            _ = tokio::signal::ctrl_c() => break,
            Some(line) = lines.recv() => {
                if !command(line.trim(), &room, &mut requests, &present, &profile.store)? {
                    break;
                }
            }
            Ok(()) = reachability.changed() => {
                println!("Internet: {:?}", *reachability.borrow_and_update());
            }
            Some(event) = events.recv() => match event {
                RoomEvent::JoinRequested(request) if args.test_accept_all => request.answer(true),
                RoomEvent::JoinRequested(request) => {
                    requests.push(request);
                    if requests.len() == 1 {
                        prompt(&requests[0]);
                    }
                }
                RoomEvent::Joined { peer, name } => {
                    println!("+ {name} entrou ({})", peer.fmt_short());
                    present.insert(peer, name);
                }
                RoomEvent::Left { peer, name, error } => {
                    let reason = error.map(|e| format!(": {e}")).unwrap_or_default();
                    println!("- {name} saiu{reason}");
                    present.remove(&peer);
                }
                RoomEvent::ShareEnded { error } => {
                    println!("A tela parou de ser compartilhada.");
                    error.map_or(Ok(()), Err)?;
                }
                RoomEvent::Report { peer, report } => {
                    print!("[{}] ", peer.fmt_short());
                    print_sender(&report);
                    log.write(&serde_json::json!({ "peer": peer, "report": report }));
                }
            },
        }
    }
    let farewell = async {
        while let Some(event) = events.recv().await {
            if let RoomEvent::Left { name, .. } = event {
                println!("- {name} saiu");
            }
        }
    };
    tokio::join!(room.close(), farewell);
    profile.remember_nodes(&node).await;
    node.close().await;
    println!("Sala encerrada.");
    Ok(())
}

fn prompt(request: &JoinRequest) {
    let origin = if request.has_invite { "com convite" } else { "pela rede local, sem convite" };
    println!(
        "\n{} quer entrar {origin}. Dispositivo {}.\n[s] só desta vez  [c] confiar sempre  [n] recusar  [b] bloquear",
        request.name,
        request.peer.fmt_short()
    );
}

/// Devolve `false` para encerrar a sala.
fn command(
    line: &str,
    room: &HostedRoom,
    requests: &mut Vec<JoinRequest>,
    present: &HashMap<PeerId, String>,
    store: &Store,
) -> Result<bool> {
    match line {
        "sair" => return Ok(false),
        "revogar" => {
            room.revoke_invites();
            println!("Convites anteriores revogados. Novo convite:\n\n{}\n", room.invite().encode());
        }
        "s" | "c" | "n" | "b" if !requests.is_empty() => {
            let request = requests.remove(0);
            match line {
                "c" => store.set_trust(&request.peer.to_string(), Trust::Trusted)?,
                "b" => store.set_trust(&request.peer.to_string(), Trust::Blocked)?,
                _ => true,
            };
            request.answer(matches!(line, "s" | "c"));
            if let Some(next) = requests.first() {
                prompt(next);
            }
        }
        _ => match line.strip_prefix("remover ") {
            Some(name) => match present.iter().find(|(_, n)| n.as_str() == name.trim()) {
                Some((peer, _)) => room.remove(*peer),
                None => println!("Ninguém com esse nome na sala."),
            },
            None => println!("Comando desconhecido."),
        },
    }
    Ok(true)
}

/// Ler o terminal bloqueia, por isso usa uma thread que termina com o processo.
fn read_lines() -> mpsc::Receiver<String> {
    let (sender, lines) = mpsc::channel(8);
    std::thread::spawn(move || {
        for line in std::io::stdin().lines().map_while(Result::ok) {
            if sender.blocking_send(line).is_err() {
                break;
            }
        }
    });
    lines
}

pub async fn join(args: JoinArgs) -> Result<()> {
    let profile = args.profile.open()?;
    let node = Node::start(&profile.identity, false, Some(profile.internet(&args.common))).await?;
    let target = match (&args.invite, &args.lan) {
        (Some(code), _) => RoomTarget::Invite(RoomInvite::decode(code)?),
        (None, Some(text)) => RoomTarget::Lan(find_room(&node, text).await?),
        (None, None) => bail!("informe um convite ou --lan"),
    };
    let options = WatchOptions {
        visitor: Visitor { name: profile.name.clone(), password: args.password.clone() },
        receiver: ReceiverConfig {
            title: "Veyra".into(),
            window_size: (1280, 720),
            placement: Placement::Window,
            volume: Volume::new(args.common.volume),
            snapshot: None,
            patience: None,
        },
        peer: args.common.peer(),
    };
    let stop: Stop = stop_after(args.common.duration)?;
    let mut log = ReportLog::open(args.common.report)?;
    let (sender, mut events) = mpsc::channel(64);
    let watching = watch_room(&node, &target, options, stop, sender);
    tokio::pin!(watching);
    let result = loop {
        tokio::select! {
            result = &mut watching => break result,
            _ = tokio::signal::ctrl_c() => break Ok(veyra_app::WatchResult::ByUser),
            Some(event) = events.recv() => match event {
                WatchEvent::WaitingApproval => println!("Aguardando o anfitrião aceitar..."),
                WatchEvent::Joined { room } => println!("Na sala {room}."),
                WatchEvent::Reconnecting => println!("Conexão perdida, reconectando..."),
                WatchEvent::Report(report) => {
                    print_receiver(&report);
                    log.write(&report);
                }
            },
        }
    };
    profile.remember_nodes(&node).await;
    node.close().await;
    println!("Fim: {:?}", result?);
    Ok(())
}

async fn find_room(node: &Node, text: &str) -> Result<LanRoom> {
    let mut events = node.lan_rooms().await;
    let search = async {
        while let Some(event) = events.next().await {
            if let LanEvent::Found(room) = event
                && room.name.contains(text)
            {
                return Some(room);
            }
        }
        None
    };
    tokio::time::timeout(SEARCH_TIME, search).await.ok().flatten().context("sala não encontrada na rede local")
}

pub async fn list(args: ProfileArgs) -> Result<()> {
    let profile = args.open()?;
    let node = Node::start(&profile.identity, false, None).await?;
    let mut events = node.lan_rooms().await;
    let mut rooms = HashMap::new();
    let _ = tokio::time::timeout(SEARCH_TIME, async {
        while let Some(event) = events.next().await {
            match event {
                LanEvent::Found(room) => rooms.insert(room.host, room),
                LanEvent::Gone(host) => rooms.remove(&host),
            };
        }
    })
    .await;
    for room in rooms.values() {
        println!("{}  (anfitrião {})", room.name, room.host.fmt_short());
    }
    if rooms.is_empty() {
        println!("Nenhuma sala visível na rede local.");
    }
    node.close().await;
    Ok(())
}

pub fn peers(args: PeersArgs) -> Result<()> {
    let profile = args.profile.open()?;
    if let (Some(peer), Some(set)) = (args.peer, args.set) {
        let trust = match set {
            TrustArg::Perguntar => Trust::Unknown,
            TrustArg::Confiar => Trust::Trusted,
            TrustArg::Bloquear => Trust::Blocked,
        };
        if !profile.store.set_trust(&peer.to_string(), trust)? {
            bail!("dispositivo desconhecido");
        }
    }
    println!("Este dispositivo: {}  {}", profile.identity.id(), profile.name);
    for peer in profile.store.peers()? {
        let trust = match peer.trust {
            Trust::Unknown => "perguntar",
            Trust::Trusted => "confiável",
            Trust::Blocked => "bloqueado",
        };
        println!("{}  {:<9}  {}", peer.id, trust, peer.name);
    }
    Ok(())
}
