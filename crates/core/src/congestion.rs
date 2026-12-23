//! Freio por perda, aplicado por cima do estimador de banda.
//!
//! O estimador do WebRTC sonda o enlace e pode subir de novo enquanto uma fila
//! ainda transborda. Com perda alta confirmada, este teto vale mais que a sonda.

/// Perda comum em Wi-Fi não indica congestionamento e o NACK a resolve.
const HIGH_LOSS: f64 = 0.10;
const LOW_LOSS: f64 = 0.02;
/// Volta rápida enquanto ainda há folga conhecida.
const RECOVERY: f64 = 1.15;
/// Perto do ponto em que a rede transbordou, sobe devagar: insistir ali trava o vídeo.
const CAUTIOUS_STEP: f64 = 0.02;
/// Cada transbordo no mesmo limite divide o passo, até este fator.
const MAX_CAUTION: u32 = 4;
/// Passar disto sem perda mostra que a rede melhorou, e a cautela volta ao início.
const IMPROVED: f64 = 1.3;
const KNOWN_ROOM: f64 = 0.9;

#[derive(Debug, Clone, Default)]
pub struct LossGuard {
    cap: Option<f64>,
    /// Taxa entregue na última vez em que a rede transbordou.
    capacity: f64,
    /// Transbordos seguidos sem sinal de melhora da rede.
    overflows: u32,
    overflowing: bool,
}

impl LossGuard {
    /// Atualiza com as medidas do último segundo. `sent_bps` é o que saiu de fato.
    pub fn update(&mut self, loss: f64, sent_bps: f64) {
        if loss >= HIGH_LOSS && sent_bps > 0.0 {
            // O que passou é a melhor medida da capacidade. A folga esvazia a fila.
            self.capacity = sent_bps * (1.0 - loss.min(1.0));
            if !std::mem::replace(&mut self.overflowing, true) {
                self.overflows = (self.overflows + 1).min(MAX_CAUTION);
            }
            let safe = self.capacity * 0.85;
            self.cap = Some(self.cap.map_or(safe, |cap| cap.min(safe)));
        } else if loss <= LOW_LOSS {
            self.overflowing = false;
            if self.cap.is_some_and(|cap| cap > self.capacity * IMPROVED) {
                self.overflows = 1;
            }
            let step = 1.0 + CAUTIOUS_STEP / f64::from(self.overflows.max(1));
            let room = self.capacity * KNOWN_ROOM;
            self.cap = self
                .cap
                .map(|cap| if cap < room { (cap * RECOVERY).min(room) } else { cap * step })
                .filter(|&cap| cap < 1e9);
        }
    }

    /// O teto está abaixo da estimativa. Sondar acima dele só provocaria perda.
    pub fn restrains(&self, estimate_bps: u64) -> bool {
        self.limit(estimate_bps) < estimate_bps
    }

    pub fn limit(&self, estimate_bps: u64) -> u64 {
        self.cap.map_or(estimate_bps, |cap| estimate_bps.min(cap as u64))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_below_delivered_rate_and_recovers_gradually() {
        let mut guard = LossGuard::default();
        assert_eq!(guard.limit(10_000_000), 10_000_000);
        guard.update(0.40, 6_600_000.0);
        let capped = guard.limit(10_000_000);
        assert!((3_300_000..3_400_000).contains(&capped), "{capped}");
        guard.update(0.05, 3_000_000.0);
        assert_eq!(guard.limit(10_000_000), capped, "perda moderada mantém o teto");
        (0..5).for_each(|_| guard.update(0.0, 3_000_000.0));
        let recovering = guard.limit(10_000_000);
        assert!(recovering > capped && recovering < 10_000_000);
        (0..60).for_each(|_| guard.update(0.0, 3_000_000.0));
        assert_eq!(guard.limit(10_000_000), 10_000_000);
    }

    #[test]
    fn does_not_overshoot_a_known_capacity_soon() {
        let mut guard = LossGuard::default();
        guard.update(0.5, 6_000_000.0);
        (0..5).for_each(|_| guard.update(0.0, 2_500_000.0));
        assert!(guard.limit(10_000_000) < 3_000_000);
        assert!(guard.restrains(10_000_000) && !guard.restrains(1_000_000));
        // A estimativa pode estar velha: o teto nunca some de uma vez.
        (0..25).for_each(|_| guard.update(0.0, 3_000_000.0));
        assert!(guard.limit(10_000_000) < 5_000_000);
    }

    #[test]
    fn retries_a_repeated_limit_less_often() {
        let mut guard = LossGuard::default();
        let mut seconds_until = |limit: u64| {
            guard.update(0.2, 3_500_000.0);
            (1..).find(|_| {
                guard.update(0.0, 2_500_000.0);
                guard.limit(10_000_000) > limit
            })
        };
        let first = seconds_until(3_000_000).unwrap();
        let second = seconds_until(3_000_000).unwrap();
        assert!(second > first * 3 / 2, "{first} {second}");
    }

    #[test]
    fn ordinary_wifi_loss_does_not_throttle() {
        let mut guard = LossGuard::default();
        guard.update(0.04, 8_000_000.0);
        assert_eq!(guard.limit(20_000_000), 20_000_000);
    }
}
