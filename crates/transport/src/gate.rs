//! Impede que quadros indecifráveis cheguem ao decoder depois de uma perda.

use veyra_core::Ticks;

/// Intervalo mínimo entre pedidos de keyframe, para não causar uma tempestade de IDRs.
const REQUEST_INTERVAL: Ticks = 2_500_000;

#[derive(Debug)]
pub struct KeyframeGate {
    waiting: bool,
    last_request: Option<Ticks>,
}

impl Default for KeyframeGate {
    fn default() -> Self {
        Self { waiting: true, last_request: None }
    }
}

impl KeyframeGate {
    /// Diz se o quadro pode ser decodificado.
    pub fn admit(&mut self, keyframe: bool, contiguous: bool) -> bool {
        if keyframe {
            self.waiting = false;
        } else if !contiguous {
            self.waiting = true;
        }
        !self.waiting
    }

    pub fn close(&mut self) {
        self.waiting = true;
    }

    /// `true` quando é hora de pedir (ou repetir o pedido de) um keyframe.
    pub fn should_request(&mut self, now: Ticks) -> bool {
        let due = self.last_request.is_none_or(|at| now - at >= REQUEST_INTERVAL);
        if self.waiting && due {
            self.last_request = Some(now);
        }
        self.waiting && due
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_until_keyframe_after_loss() {
        let mut gate = KeyframeGate::default();
        assert!(!gate.admit(false, true), "começa fechado");
        assert!(gate.admit(true, true));
        assert!(gate.admit(false, true));
        assert!(!gate.admit(false, false));
        assert!(!gate.admit(false, true), "delta depois da perda depende do quadro perdido");
        assert!(gate.admit(true, false), "keyframe recupera mesmo com lacuna");
    }

    #[test]
    fn requests_are_rate_limited_and_repeated() {
        let mut gate = KeyframeGate::default();
        assert!(gate.should_request(0));
        assert!(!gate.should_request(REQUEST_INTERVAL - 1));
        assert!(gate.should_request(REQUEST_INTERVAL));
        gate.admit(true, true);
        assert!(!gate.should_request(10 * REQUEST_INTERVAL));
    }
}
