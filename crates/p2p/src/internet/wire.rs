//! Socket UDP que atravessa a internet. Nos testes, pode ser ligado a um NAT simulado.

use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket as StdSocket};

use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::UdpSocket;

/// Comporta um keyframe grande chegando em rajada.
const BUFFER_BYTES: usize = 2 << 20;

pub enum Wire {
    Udp(UdpSocket),
    #[cfg(test)]
    Simulated(super::simulation::Port),
}

impl Wire {
    pub fn v4() -> io::Result<Self> {
        Ok(Self::Udp(open((Ipv4Addr::UNSPECIFIED, 0).into())?))
    }

    pub fn v6() -> io::Result<Self> {
        Ok(Self::Udp(open((Ipv6Addr::UNSPECIFIED, 0).into())?))
    }

    pub fn port(&self) -> u16 {
        match self {
            Self::Udp(socket) => socket.local_addr().map_or(0, |a| a.port()),
            #[cfg(test)]
            Self::Simulated(port) => port.address.port(),
        }
    }

    /// Endereço deste socket na rede local, ou o global em IPv6.
    pub fn local(&self) -> Option<SocketAddr> {
        match self {
            Self::Udp(socket) => {
                let v6 = socket.local_addr().ok()?.is_ipv6();
                // Conectar um socket UDP não envia nada: só pergunta a rota ao sistema.
                let (any, far): (SocketAddr, SocketAddr) = if v6 {
                    ((Ipv6Addr::UNSPECIFIED, 0).into(), "[2001:4860::1]:9".parse().ok()?)
                } else {
                    ((Ipv4Addr::UNSPECIFIED, 0).into(), "192.0.2.1:9".parse().ok()?)
                };
                let probe = StdSocket::bind(any).ok()?;
                probe.connect(far).ok()?;
                Some(SocketAddr::new(probe.local_addr().ok()?.ip(), self.port()))
            }
            #[cfg(test)]
            Self::Simulated(port) => Some(port.address),
        }
    }

    /// UDP pode perder pacotes, e quem usa este socket já conta com isso.
    pub async fn send(&self, to: SocketAddr, data: &[u8]) {
        match self {
            Self::Udp(socket) => {
                if let Err(error) = socket.send_to(data, to).await {
                    tracing::trace!(%error, "envio UDP falhou");
                }
            }
            #[cfg(test)]
            Self::Simulated(port) => port.send(to, data),
        }
    }

    pub async fn receive(&self, buffer: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        match self {
            Self::Udp(socket) => receive(socket, buffer).await,
            #[cfg(test)]
            Self::Simulated(port) => port.receive(buffer).await,
        }
    }
}

/// O Windows relata aqui o ICMP "porta inalcançável" de envios anteriores. Não é erro do socket.
pub async fn receive(socket: &UdpSocket, buffer: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
    loop {
        match socket.recv_from(buffer).await {
            Err(e) if e.kind() == io::ErrorKind::ConnectionReset => {}
            other => return other,
        }
    }
}

/// Socket visível só nesta máquina.
pub fn loopback() -> io::Result<UdpSocket> {
    open((Ipv4Addr::LOCALHOST, 0).into())
}

fn open(address: SocketAddr) -> io::Result<UdpSocket> {
    let socket = Socket::new(Domain::for_address(address), Type::DGRAM, Some(Protocol::UDP))?;
    if address.is_ipv6() {
        socket.set_only_v6(true)?;
    }
    socket.set_recv_buffer_size(BUFFER_BYTES)?;
    socket.set_send_buffer_size(BUFFER_BYTES)?;
    socket.set_nonblocking(true)?;
    socket.bind(&address.into())?;
    UdpSocket::from_std(socket.into())
}
