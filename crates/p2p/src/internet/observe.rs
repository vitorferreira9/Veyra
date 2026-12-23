//! Endereço público visto de fora, sem STUN: todo nó da DHT responde a um `ping`
//! dizendo de onde ele veio (campo `ip`, BEP 42).

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};

pub fn ping(transaction: &[u8; 8]) -> Vec<u8> {
    let id: [u8; 20] = rand::random();
    // `ro` (BEP 43) avisa que não somos um nó e que ninguém deve nos guardar.
    [b"d1:ad2:id20:".as_slice(), &id, b"e1:q4:ping2:roi1e1:t8:", transaction, b"1:y1:qe"].concat()
}

/// Lê a resposta. As chaves de um dicionário bencode são ordenadas, então `ip` vem primeiro.
pub fn parse(packet: &[u8], transaction: &[u8; 8]) -> Option<SocketAddrV4> {
    let rest = packet.strip_prefix(b"d2:ip6:")?;
    let (address, rest) = rest.split_first_chunk::<6>()?;
    let expected = [b"1:t8:".as_slice(), transaction].concat();
    rest.windows(expected.len()).any(|w| w == expected).then(|| {
        let [a, b, c, d, high, low] = *address;
        SocketAddrV4::new(Ipv4Addr::new(a, b, c, d), u16::from_be_bytes([high, low]))
    })
}

/// O que os nós viram.
#[derive(Debug, Default)]
pub struct Observations {
    seen: Vec<(SocketAddr, SocketAddrV4)>,
}

impl Observations {
    pub fn add(&mut self, node: SocketAddr, address: SocketAddrV4) {
        self.seen.retain(|(n, _)| *n != node);
        self.seen.push((node, address));
        // Só as recentes: o endereço muda quando a rede muda.
        if self.seen.len() > 8 {
            self.seen.remove(0);
        }
    }

    pub fn count(&self) -> usize {
        self.seen.len()
    }

    /// Endereço mais citado. Exige dois nós, para um só não conseguir mentir.
    pub fn public(&self) -> Option<SocketAddrV4> {
        let votes = |a: SocketAddrV4| self.seen.iter().filter(|(_, b)| *b == a).count();
        self.seen.iter().map(|(_, a)| *a).max_by_key(|a| votes(*a)).filter(|a| votes(*a) >= 2)
    }

    /// Cada destino vê uma porta diferente.
    pub fn is_hard_nat(&self) -> bool {
        self.seen.len() >= 3 && self.public().is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(transaction: &[u8; 8]) -> Vec<u8> {
        [b"d2:ip6:".as_slice(), &[203, 0, 113, 7, 0x1f, 0x90], b"1:rd2:id20:", &[9; 20], b"e1:t8:", transaction, b"1:y1:re"].concat()
    }

    #[test]
    fn reads_the_observed_address_and_rejects_the_rest() {
        let packet = reply(b"12345678");
        assert_eq!(parse(&packet, b"12345678"), Some("203.0.113.7:8080".parse().unwrap()));
        assert_eq!(parse(&packet, b"87654321"), None);
        for end in 0..packet.len() - 8 {
            let _ = parse(&packet[..end], b"12345678");
        }
    }

    #[test]
    fn one_node_cannot_lie_and_changing_ports_are_noticed() {
        let node = |i: u8| SocketAddr::from(([10, 0, 0, i], 1));
        let (real, fake) = ("203.0.113.7:80".parse().unwrap(), "198.51.100.1:9".parse().unwrap());
        let mut seen = Observations::default();
        seen.add(node(1), fake);
        seen.add(node(1), fake);
        assert_eq!(seen.public(), None);
        seen.add(node(2), real);
        seen.add(node(3), real);
        assert_eq!(seen.public(), Some(real));
        assert!(!seen.is_hard_nat());

        let mut hard = Observations::default();
        (1..=3).for_each(|i| hard.add(node(i), SocketAddrV4::new([203, 0, 113, 7].into(), 100 + u16::from(i))));
        assert!(hard.is_hard_nat());
    }
}
