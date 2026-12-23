use std::time::Duration;

use mainline::Testnet;
use tokio::sync::mpsc;
use veyra_core::room::Trust;

use super::simulation::{self, Nat};
use super::*;
use crate::{HostEvent, Identity, Node, RoomConfig, RoomHost, RoomInvite, RoomSettings, RoomTarget, Visitor, join};

async fn node(net: &simulation::Internet, last: u8, nat: Nat, dht: &Testnet) -> Arc<Node> {
    let mut node = Node::start(&Identity::ephemeral(), false, None).await.unwrap();
    let wire = Wire::Simulated(net.device([203, 0, 113, last].into(), nat));
    let config = InternetConfig {
        known_nodes: dht.bootstrap.clone(),
        local_dht: true,
        skip_direct: true,
    };
    node.internet = Some(Internet::with_wires(wire, None, node.local_signaling().unwrap(), config));
    Arc::new(node)
}

/// Anfitrião e participante em casas diferentes, com roteadores comuns. O túnel leva
/// a sinalização e também o que o WebRTC enviaria.
#[tokio::test(flavor = "multi_thread")]
async fn a_room_works_between_two_home_routers() {
    let dht = Testnet::builder(10).build().unwrap();
    let net = simulation::Internet::default();
    let (sender, mut events) = mpsc::channel(8);
    let config = RoomConfig {
        settings: RoomSettings {
            name: "Sala".into(),
            visible: false,
            capacity: None,
            password: None,
            approval: true,
        },
        invite_lifetime: Duration::from_secs(60),
    };
    let host = node(&net, 1, Nat::PortRestricted, &dht).await;
    let room = RoomHost::open(host, config, |_| Trust::Trusted, sender).await.unwrap();
    let mut reachability = room.reachability();
    let ready = reachability.wait_for(|r| *r == Reachability::Ready);
    tokio::time::timeout(Duration::from_secs(20), ready).await.expect("sala publicada").unwrap();

    let guest = node(&net, 2, Nat::PortRestricted, &dht).await;
    let target = RoomTarget::Invite(RoomInvite::decode(&room.invite().encode()).unwrap());
    let hosting = async {
        loop {
            if let Some(HostEvent::Admitted(mut participant)) = events.recv().await {
                participant.negotiate("oferta".into()).await.unwrap();
                break participant;
            }
        }
    };
    let joining = async {
        let (mut link, offer) = join(&guest, &target, &Visitor { name: "Ana".into(), password: None }, || {}).await.unwrap();
        assert_eq!(offer, "oferta");
        link.answer("resposta".into()).await.unwrap();
        link
    };
    let (participant, link) =
        tokio::time::timeout(Duration::from_secs(40), async { tokio::join!(hosting, joining) })
            .await
            .expect("entrada pela internet");

    let (a, b) = (wire::loopback().unwrap(), wire::loopback().unwrap());
    let (to_guest, to_host) = (participant.tunnel.unwrap(), link.tunnel.unwrap());
    let mut buffer = [0; 1500];
    // O primeiro pacote de cada lado ensina ao túnel onde está o WebRTC.
    let echo = async {
        loop {
            a.send_to(b"video", to_guest).await.unwrap();
            b.send_to(b"retorno", to_host).await.unwrap();
            let wait = tokio::time::timeout(Duration::from_millis(200), wire::receive(&b, &mut buffer));
            if let Ok(Ok((n, from))) = wait.await {
                break (buffer[..n].to_vec(), from);
            }
        }
    };
    let (data, from) = tokio::time::timeout(Duration::from_secs(5), echo).await.unwrap();
    assert_eq!((data.as_slice(), from), (b"video".as_slice(), to_host));

    // Uma reconexão reaproveita o caminho aberto, sem passar pela DHT.
    let RoomTarget::Invite(invite) = &target else { unreachable!() };
    let internet = guest.internet.as_ref().unwrap();
    let again = internet.reach(invite.host, invite.room, invite.token);
    let again = tokio::time::timeout(Duration::from_millis(100), again).await.unwrap().unwrap();
    assert_eq!(again.media, to_host);
}

async fn hub(net: &simulation::Internet, last: u8, nat: Nat) -> (Arc<Hub>, HubTasks) {
    let wire = Wire::Simulated(net.device([203, 0, 113, last].into(), nat));
    let (hub, tasks) = Hub::start(wire, None, "127.0.0.1:9".parse().unwrap());
    hub.set_observers((1..=5).map(|i| SocketAddr::from(([198, 51, 100, i], 6881))).collect());
    hub.observe().await;
    while hub.observation_count() < 5 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    (hub, tasks)
}

/// Os dois lados se procuram por `patience`.
async fn opens(guest: Nat, host: Nat, same_invite: bool, patience: Duration) -> bool {
    let net = simulation::Internet::default();
    let ((guest, _g), (host, _h)) = tokio::join!(hub(&net, 1, guest), hub(&net, 2, host));
    let id = Identity::ephemeral().id();
    let keys = RoomKeys::derive(&id, 1, 1).punch;
    let guest_keys = if same_invite { keys.clone() } else { RoomKeys::derive(&id, 1, 2).punch };
    host.accept(Some(keys.clone()));
    guest.punch(7, guest_keys, false, &host.addresses());
    host.punch(7, keys, true, &guest.addresses());
    let both = async { tokio::join!(guest.wait_tunnel(7), host.wait_tunnel(7)) };
    tokio::time::timeout(patience, both).await.is_ok()
}

#[tokio::test]
async fn paths_open_only_where_routers_and_invites_allow() {
    use Nat::{PortRestricted as Common, Symmetric as Hard};
    let (long, short) = (Duration::from_secs(5), Duration::from_secs(2));
    let (common, hard, mixed, stranger) = tokio::join!(
        opens(Common, Common, true, long),
        opens(Hard, Hard, true, short),
        opens(Hard, Common, true, short),
        opens(Common, Common, false, short),
    );
    assert!(common, "dois roteadores comuns");
    // Limites reais, sem relay. O aplicativo precisa avisar em vez de fingir.
    assert!(!hard, "dois roteadores difíceis");
    assert!(!mixed, "difícil com comum restrito por porta");
    assert!(!stranger, "chave de outro convite");
}

#[tokio::test]
async fn hard_routers_are_recognized() {
    let net = simulation::Internet::default();
    assert!(hub(&net, 1, Nat::Symmetric).await.0.is_hard_nat());
    let (common, _tasks) = hub(&net, 2, Nat::PortRestricted).await;
    assert!(!common.is_hard_nat());
    assert_eq!(common.addresses()[0], "203.0.113.2:40000".parse().unwrap());
}
