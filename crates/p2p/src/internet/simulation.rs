//! Internet de mentira para testes: cada dispositivo fica atrás de um roteador
//! próprio, e só passa o que um roteador doméstico deixaria passar.

use std::collections::{HashMap, HashSet};
use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::{Arc, Mutex};

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

type Datagram = (Vec<u8>, SocketAddr);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Nat {
    /// O comum: mesma porta para todos, mas só entra resposta de quem já foi contatado.
    PortRestricted,
    /// Uma porta diferente para cada destino.
    Symmetric,
}

#[derive(Clone, Default)]
pub struct Internet(Arc<Mutex<HashMap<Ipv4Addr, Router>>>);

struct Router {
    kind: Nat,
    /// Porta pública por destino. No NAT comum, a chave é sempre a mesma.
    ports: HashMap<Option<SocketAddr>, u16>,
    contacted: HashSet<(u16, SocketAddr)>,
    inside: UnboundedSender<Datagram>,
}

impl Router {
    fn outgoing(&mut self, to: SocketAddr) -> u16 {
        let next = 40_000 + self.ports.len() as u16;
        let key = (self.kind == Nat::Symmetric).then_some(to);
        let port = *self.ports.entry(key).or_insert(next);
        self.contacted.insert((port, to));
        port
    }
}

pub struct Port {
    /// Endereço na rede local.
    pub address: SocketAddr,
    public: Ipv4Addr,
    internet: Internet,
    arrivals: tokio::sync::Mutex<UnboundedReceiver<Datagram>>,
}

impl Internet {
    /// Um dispositivo atrás de um roteador novo. Todos usam o mesmo endereço local.
    pub fn device(&self, public: Ipv4Addr, kind: Nat) -> Port {
        let (inside, arrivals) = unbounded_channel();
        let router = Router { kind, ports: HashMap::new(), contacted: HashSet::new(), inside };
        self.0.lock().unwrap().insert(public, router);
        Port {
            address: "192.168.0.10:5000".parse().unwrap(),
            public,
            internet: self.clone(),
            arrivals: arrivals.into(),
        }
    }
}

impl Port {
    pub fn send(&self, to: SocketAddr, data: &[u8]) {
        let mut routers = self.internet.0.lock().unwrap();
        let router = routers.get_mut(&self.public).unwrap();
        let from = SocketAddrV4::new(self.public, router.outgoing(to));
        // Nós da DHT são os únicos destinos fora da simulação. Respondem ao `ping`.
        if let Some(at) = data.windows(5).position(|w| w == b"1:t8:") {
            let transaction = &data[at + 5..at + 13];
            let (ip, port) = (from.ip().octets(), from.port().to_be_bytes());
            let reply =
                [b"d2:ip6:".as_slice(), &ip, &port, b"1:rde1:t8:", transaction, b"1:y1:re"].concat();
            let _ = router.inside.send((reply, to));
            return;
        }
        let SocketAddr::V4(to) = to else { return };
        if let Some(target) = routers.get(to.ip())
            && target.contacted.contains(&(to.port(), from.into()))
        {
            let _ = target.inside.send((data.to_vec(), from.into()));
        }
    }

    pub async fn receive(&self, buffer: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        let (data, from) =
            self.arrivals.lock().await.recv().await.ok_or(io::ErrorKind::NotConnected)?;
        buffer[..data.len()].copy_from_slice(&data);
        Ok((data.len(), from))
    }
}
