//! Salas de ponta a ponta com conexões QUIC reais nesta máquina.

use std::sync::Arc;
use std::time::Duration;

use n0_future::StreamExt;
use tokio::sync::mpsc;
use veyra_core::room::{DenyReason, Trust};
use veyra_p2p::*;

struct Room {
    host: RoomHost,
    events: mpsc::Receiver<HostEvent>,
}

async fn node(announce: bool) -> Arc<Node> {
    Arc::new(Node::start(&Identity::ephemeral(), announce, None).await.unwrap())
}

fn settings() -> RoomSettings {
    RoomSettings { name: "Sala".into(), visible: false, capacity: None, password: None, approval: true }
}

async fn room(settings: RoomSettings, trust: impl Fn(PeerId) -> Trust + Send + Sync + 'static) -> Room {
    let (sender, events) = mpsc::channel(8);
    let node = node(settings.visible).await;
    let config = RoomConfig { settings, invite_lifetime: Duration::from_secs(60) };
    Room { host: RoomHost::open(node, config, trust, sender).await.unwrap(), events }
}

fn visitor(password: Option<&str>) -> Visitor {
    Visitor { name: "Ana\u{202E}".into(), password: password.map(|p| Password::new(p).unwrap()) }
}

impl Room {
    fn target(&self) -> RoomTarget {
        RoomTarget::Invite(RoomInvite::decode(&self.host.invite().encode()).unwrap())
    }

    async fn request(&mut self) -> JoinRequest {
        match self.events.recv().await.unwrap() {
            HostEvent::JoinRequested(request) => request,
            HostEvent::Admitted(_) => panic!("entrou sem aprovação"),
        }
    }

    /// Completa a negociação de quem foi aceito sem perguntar.
    async fn admitted(&mut self) -> Participant {
        match self.events.recv().await.unwrap() {
            HostEvent::Admitted(mut participant) => {
                assert_eq!(participant.negotiate("oferta".into()).await.unwrap(), "resposta");
                participant
            }
            HostEvent::JoinRequested(_) => panic!("pediu aprovação de novo"),
        }
    }
}

/// Entra e responde à oferta, como o aplicativo faz.
async fn enter(node: Arc<Node>, target: RoomTarget) -> Result<RoomLink> {
    enter_with(node, target, None).await
}

async fn enter_with(node: Arc<Node>, target: RoomTarget, password: Option<&'static str>) -> Result<RoomLink> {
    let (mut link, offer) = join(&node, &target, &visitor(password), || {}).await?;
    assert_eq!((offer.as_str(), link.room_name.as_str()), ("oferta", "Sala"));
    link.answer("resposta".into()).await?;
    Ok(link)
}

async fn ended(link: &RoomLink) -> EndReason {
    tokio::time::timeout(Duration::from_secs(3), link.closed()).await.expect("aviso de encerramento")
}

async fn denied(node: &Arc<Node>, target: RoomTarget) -> DenyReason {
    denied_with(node, target, None).await
}

async fn denied_with(node: &Arc<Node>, target: RoomTarget, password: Option<&str>) -> DenyReason {
    match join(node, &target, &visitor(password), || {}).await {
        Err(P2pError::Denied(reason)) => reason,
        Err(error) => panic!("{error}"),
        Ok(_) => panic!("entrou"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn stranger_needs_approval_then_returns_freely_until_removed() {
    let mut room = room(settings(), |_| Trust::Unknown).await;
    let ana = node(false).await;
    let task = tokio::spawn(enter(Arc::clone(&ana), room.target()));
    let request = room.request().await;
    assert_eq!((request.peer, request.name.as_str(), request.has_invite), (ana.id(), "Ana", true));
    request.answer(true);
    let first = room.admitted().await;
    let link = task.await.unwrap().unwrap();

    // Volta por outra conexão, mesmo com o convite revogado. A antiga é encerrada.
    let old_invite = room.target();
    room.host.revoke_invites();
    let task = tokio::spawn(enter(Arc::clone(&ana), old_invite.clone()));
    let second = room.admitted().await;
    let link2 = task.await.unwrap().unwrap();
    assert_eq!(ended(&link).await, EndReason::Replaced);
    first.closed().await;
    drop(first);

    // O mesmo convite revogado não serve para outra pessoa.
    assert_eq!(denied(&node(false).await, old_invite.clone()).await, DenyReason::InvalidInvite);

    room.host.remove(ana.id());
    assert_eq!(ended(&link2).await, EndReason::Removed);
    drop(second);
    assert_eq!(denied(&ana, old_invite).await, DenyReason::InvalidInvite);
}

#[tokio::test(flavor = "multi_thread")]
async fn rejected_blocked_full_and_ended() {
    let blocked = node(false).await;
    let trusted = node(false).await;
    let (b, t) = (blocked.id(), trusted.id());
    let mut room = room(RoomSettings { capacity: Some(1), ..settings() }, move |peer| match peer {
        p if p == b => Trust::Blocked,
        p if p == t => Trust::Trusted,
        _ => Trust::Unknown,
    })
    .await;
    assert_eq!(denied(&blocked, room.target()).await, DenyReason::Rejected);

    let (target, bob) = (room.target(), node(false).await);
    let (reason, ()) = tokio::join!(denied(&bob, target), async { room.request().await.answer(false) });
    assert_eq!(reason, DenyReason::Rejected);

    let task = tokio::spawn(enter(Arc::clone(&trusted), room.target()));
    let participant = room.admitted().await;
    let link = task.await.unwrap().unwrap();
    assert_eq!(denied(&bob, room.target()).await, DenyReason::Full);

    room.host.close();
    assert_eq!(ended(&link).await, EndReason::RoomEnded);
    participant.closed().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_impostor_at_the_right_address_is_refused() {
    let (real, impostor) = (room(RoomSettings { capacity: Some(1), ..settings() }, |_| Trust::Trusted).await, room(RoomSettings { capacity: Some(1), ..settings() }, |_| Trust::Trusted).await);
    let mut invite = real.host.invite();
    invite.addresses = impostor.host.invite().addresses;
    let result = join(&*node(false).await, &RoomTarget::Invite(invite), &visitor(None), || {}).await;
    assert!(matches!(result, Err(P2pError::Unreachable(_) | P2pError::Timeout)));
}

#[tokio::test(flavor = "multi_thread")]
async fn lan_room_is_listed_but_always_asks() {
    let viewer = node(false).await;
    let mut events = viewer.lan_rooms().await;
    let mut room = room(RoomSettings { visible: true, ..settings() }, |_| Trust::Trusted).await;
    let host = room.host.invite().host;
    let find = async {
        loop {
            // Outras salas reais podem existir nesta rede.
            if let Some(LanEvent::Found(found)) = events.next().await
                && found.host == host
            {
                return found;
            }
        }
    };
    let found = tokio::time::timeout(Duration::from_secs(10), find).await.expect("anúncio mDNS");
    assert_eq!(found.name, "Sala");
    let task = tokio::spawn(enter(Arc::clone(&viewer), RoomTarget::Lan(found)));
    let request = room.request().await;
    assert!(!request.has_invite);
    request.answer(true);
    let _participant = room.admitted().await;
    task.await.unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn password_opens_the_room_until_someone_is_removed() {
    let private = |password| RoomSettings {
        password: Some(Password::new(password).unwrap()),
        approval: false,
        ..settings()
    };
    let mut room = room(private("tomate azul"), |_| Trust::Unknown).await;
    let (ana, bob) = (node(false).await, node(false).await);
    assert_eq!(denied(&ana, room.target()).await, DenyReason::PasswordRequired);
    assert_eq!(denied_with(&ana, room.target(), Some("tomate roxo")).await, DenyReason::WrongPassword);

    let task = tokio::spawn(enter_with(Arc::clone(&ana), room.target(), Some("tomate azul")));
    let inside = room.admitted().await;
    let link = task.await.unwrap().unwrap();

    // Trocar a senha não derruba quem já entrou, mas a antiga deixa de abrir.
    room.host.configure(private("senha nova")).await.unwrap();
    assert_eq!(denied_with(&bob, room.target(), Some("tomate azul")).await, DenyReason::WrongPassword);
    assert!(tokio::time::timeout(Duration::from_millis(200), link.closed()).await.is_err());

    // Quem saiu antes da troca precisa da senha nova.
    drop(link);
    inside.closed().await;
    drop(inside);
    room.host.configure(private("mais nova")).await.unwrap();
    assert_eq!(denied(&ana, room.target()).await, DenyReason::PasswordRequired);
    let task = tokio::spawn(enter_with(Arc::clone(&ana), room.target(), Some("mais nova")));
    let _inside = room.admitted().await;
    let link = task.await.unwrap().unwrap();
    room.host.configure(private("senha nova")).await.unwrap();

    // Quem foi removido conhece a senha, e mesmo assim depende do anfitrião.
    room.host.remove(ana.id());
    assert_eq!(ended(&link).await, EndReason::Removed);
    let (reason, ()) = tokio::join!(denied_with(&ana, room.target(), Some("senha nova")), async {
        room.request().await.answer(false)
    });
    assert_eq!(reason, DenyReason::Rejected);

    // Depois de errar demais, nem a senha certa entra naquele minuto.
    for _ in 0..4 {
        assert_eq!(denied_with(&bob, room.target(), Some("outra errada")).await, DenyReason::WrongPassword);
    }
    assert_eq!(denied_with(&bob, room.target(), Some("senha nova")).await, DenyReason::TooManyAttempts);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_room_without_a_limit_takes_a_crowd_and_a_new_limit_keeps_it() {
    const CROWD: usize = 40;
    let mut room = room(settings(), |_| Trust::Trusted).await;
    let mut guests = Vec::new();
    for _ in 0..CROWD {
        guests.push(node(false).await);
    }
    let started = std::time::Instant::now();
    let mut tasks = tokio::task::JoinSet::new();
    // `guests` mantém os dispositivos ligados: descartar um derruba a conexão dele.
    for guest in &guests {
        tasks.spawn(enter(Arc::clone(guest), room.target()));
    }
    let mut inside = Vec::new();
    while inside.len() < CROWD {
        inside.push(room.admitted().await);
    }
    let links = tasks.join_all().await;
    println!("{CROWD} entradas em {:?}", started.elapsed());
    assert!(links.iter().all(Result::is_ok));

    room.host.configure(RoomSettings { capacity: Some(2), ..settings() }).await.unwrap();
    assert_eq!(denied(&node(false).await, room.target()).await, DenyReason::Full);
    let first = links[0].as_ref().unwrap();
    assert!(tokio::time::timeout(Duration::from_millis(200), first.closed()).await.is_err());
}
