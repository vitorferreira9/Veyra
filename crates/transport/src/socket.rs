//! Um socket UDP por endereço local, todos ligados ao mesmo sinal de leitura.

use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::os::windows::io::AsRawSocket;

use socket2::{Domain, Protocol, Socket, Type};
use veyra_platform::Signal;
use windows::Win32::Networking::WinSock::{FD_READ, SOCKET, WSAEVENT, WSAEventSelect, WSAGetLastError};

use crate::{Result, TransportError};

/// Comporta um keyframe grande chegando em rajada.
const BUFFER_BYTES: usize = 2 << 20;

pub struct SocketSet {
    sockets: Vec<(SocketAddr, UdpSocket)>,
    pub readable: Signal,
}

impl SocketSet {
    pub fn empty() -> Result<Self> {
        Ok(Self { sockets: Vec::new(), readable: Signal::new()? })
    }

    /// Socket para falar com um túnel desta mesma máquina.
    pub fn add_loopback(&mut self) -> Result<()> {
        let socket = open(Ipv4Addr::LOCALHOST.into())?;
        self.sockets.push((socket.local_addr()?, socket));
        Ok(())
    }

    pub fn loopback(&self) -> Option<&(SocketAddr, UdpSocket)> {
        self.sockets.iter().find(|(local, _)| local.ip().is_loopback())
    }

    /// Abre sockets em cada endereço utilizável da máquina.
    pub fn bind() -> Result<Self> {
        let mut sockets = Vec::new();
        for interface in if_addrs::get_if_addrs()? {
            let ip = interface.ip();
            if !is_usable(ip) {
                continue;
            }
            match open(ip) {
                Ok(socket) => sockets.push((socket.local_addr()?, socket)),
                Err(error) => tracing::debug!(%error, "interface ignorada"),
            }
        }
        if sockets.is_empty() {
            return Err(TransportError::NoInterface);
        }
        Ok(Self { sockets, readable: Signal::new()? })
    }

    pub fn iter(&self) -> impl Iterator<Item = &(SocketAddr, UdpSocket)> {
        self.sockets.iter()
    }

    /// Passa a sinalizar `readable`. A partir daqui os sockets são não bloqueantes.
    pub fn start_signaling(&self) -> Result<()> {
        for (_, socket) in &self.sockets {
            let raw = SOCKET(socket.as_raw_socket() as usize);
            if unsafe { WSAEventSelect(raw, Some(WSAEVENT(self.readable.handle().0 as isize)), FD_READ as i32) } != 0 {
                let code = unsafe { WSAGetLastError() }.0;
                return Err(std::io::Error::from_raw_os_error(code).into());
            }
        }
        Ok(())
    }

    pub fn send(&self, source: SocketAddr, destination: SocketAddr, data: &[u8]) {
        let Some((_, socket)) = self.sockets.iter().find(|(local, _)| *local == source) else {
            return;
        };
        // UDP pode perder pacotes, e o WebRTC retransmite. Só registramos.
        if let Err(error) = socket.send_to(data, destination)
            && error.kind() != ErrorKind::WouldBlock
        {
            tracing::trace!(%error, "envio UDP falhou");
        }
    }

    /// Próximo datagrama do socket `index`, ou `None` quando ele esvaziar.
    pub fn receive(&self, index: usize, buffer: &mut [u8]) -> Option<(usize, SocketAddr, SocketAddr)> {
        let (local, socket) = self.sockets.get(index)?;
        loop {
            match socket.recv_from(buffer) {
                Ok((n, from)) => return Some((n, from, *local)),
                // O Windows relata aqui um ICMP "porta inalcançável" de um envio anterior.
                Err(e) if e.kind() == ErrorKind::ConnectionReset => {}
                Err(_) => return None,
            }
        }
    }

    pub fn len(&self) -> usize {
        self.sockets.len()
    }
}

fn open(ip: IpAddr) -> std::io::Result<UdpSocket> {
    let address = SocketAddr::new(ip, 0);
    let socket = Socket::new(Domain::for_address(address), Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_recv_buffer_size(BUFFER_BYTES)?;
    socket.set_send_buffer_size(BUFFER_BYTES)?;
    socket.bind(&address.into())?;
    Ok(socket.into())
}

fn is_usable(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => !v4.is_loopback() && !v4.is_link_local() && !v4.is_unspecified(),
        IpAddr::V6(v6) => {
            let teredo = v6.segments()[..2] == [0x2001, 0];
            !v6.is_loopback() && !v6.is_unicast_link_local() && !v6.is_unspecified() && !teredo
        }
    }
}

/// Endereços que só existem dentro de uma rede local.
pub fn is_local_network(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_private() || v4.is_loopback() || v4.is_link_local(),
        IpAddr::V6(v6) => v6.is_unique_local() || v6.is_loopback() || v6.is_unicast_link_local(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_addresses() {
        for ip in ["127.0.0.1", "169.254.1.1", "::1", "fe80::1", "2001:0:1::1"] {
            assert!(!is_usable(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["192.168.0.2", "100.64.0.1", "2804:14c::1"] {
            assert!(is_usable(ip.parse().unwrap()), "{ip}");
        }
        // 100.64/10 é CGNAT: não é a mesma rede local.
        assert!(!is_local_network("100.64.0.1".parse().unwrap()));
        assert!(is_local_network("192.168.0.2".parse().unwrap()));
    }
}
