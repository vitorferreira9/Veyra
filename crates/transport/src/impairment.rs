//! Rede ruim simulada no envio, para testes. Desligada por padrão.

use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, Default)]
pub struct Impairment {
    /// Fração de pacotes perdidos ao acaso, de 0 a 1.
    pub loss: f64,
    /// Capacidade do enlace. O excedente ocupa uma fila curta e depois é perdido.
    pub bandwidth_bps: Option<u64>,
    /// Interrupção total: (início, duração) desde a criação da sessão.
    pub outage: Option<(Duration, Duration)>,
}

/// Fila de um roteador doméstico com pouco buffer.
const QUEUE_SECONDS: f64 = 0.1;

#[derive(Debug)]
pub struct Impaired {
    config: Impairment,
    started: Instant,
    backlog_bits: f64,
    updated: Instant,
}

impl Impaired {
    pub fn new(config: Impairment, now: Instant) -> Self {
        Self { config, started: now, backlog_bits: 0.0, updated: now }
    }

    /// Diz se o pacote deve ser descartado.
    pub fn drops(&mut self, bytes: usize, now: Instant) -> bool {
        if let Some((start, length)) = self.config.outage {
            let elapsed = now - self.started;
            if elapsed >= start && elapsed < start + length {
                return true;
            }
        }
        if self.config.loss > 0.0 && rand::random::<f64>() < self.config.loss {
            return true;
        }
        let Some(rate) = self.config.bandwidth_bps.map(|b| b as f64) else { return false };
        let drained = (now - self.updated).as_secs_f64() * rate;
        self.backlog_bits = (self.backlog_bits - drained).max(0.0);
        self.updated = now;
        let bits = bytes as f64 * 8.0;
        if self.backlog_bits + bits > rate * QUEUE_SECONDS {
            return true;
        }
        self.backlog_bits += bits;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_bandwidth_and_outage() {
        let start = Instant::now();
        let limited = Impairment { bandwidth_bps: Some(1_000_000), ..Default::default() };
        let mut link = Impaired::new(limited, start);
        // Oferece 2 Mbps por 10 s em pacotes de 1250 bytes.
        let passed = (0..2_000)
            .filter(|i| !link.drops(1_250, start + Duration::from_millis(i * 5)))
            .count();
        assert!((1_000..=1_020).contains(&passed), "passaram {passed}");

        let second = Duration::from_secs(1);
        let outage = Impairment { outage: Some((second, second)), ..Default::default() };
        let mut link = Impaired::new(outage, start);
        assert!(!link.drops(100, start));
        assert!(link.drops(100, start + second));
        assert!(!link.drops(100, start + 2 * second));
    }
}
