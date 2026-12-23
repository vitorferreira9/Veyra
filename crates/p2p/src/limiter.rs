//! Limite de tentativas por minuto.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::PeerId;

const WINDOW: Duration = Duration::from_secs(60);

pub struct AttemptLimiter {
    recent: HashMap<PeerId, Vec<Instant>>,
    per_peer: usize,
    /// Criar chaves novas é grátis, então também há um teto somando todos.
    total: usize,
}

impl AttemptLimiter {
    pub fn new(per_peer: usize, total: usize) -> Self {
        Self { recent: HashMap::new(), per_peer, total }
    }

    pub fn is_exhausted(&mut self, peer: PeerId, now: Instant) -> bool {
        self.recent.retain(|_, times| {
            times.retain(|t| now.duration_since(*t) < WINDOW);
            !times.is_empty()
        });
        let total: usize = self.recent.values().map(Vec::len).sum();
        self.recent.get(&peer).map_or(0, Vec::len) >= self.per_peer || total >= self.total
    }

    pub fn record(&mut self, peer: PeerId, now: Instant) {
        self.recent.entry(peer).or_default().push(now);
    }

    /// Uma tentativa negada não conta, senão insistir bloquearia para sempre.
    pub fn allow(&mut self, peer: PeerId, now: Instant) -> bool {
        let allowed = !self.is_exhausted(peer, now);
        if allowed {
            self.record(peer, now);
        }
        allowed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Identity;

    #[test]
    fn limits_one_peer_and_a_crowd_then_recovers() {
        let (mut limiter, now) = (AttemptLimiter::new(12, 60), Instant::now());
        let noisy = Identity::ephemeral().id();
        assert_eq!((0..50).filter(|_| limiter.allow(noisy, now)).count(), 12);
        let crowd = (0..100).filter(|_| limiter.allow(Identity::ephemeral().id(), now)).count();
        assert_eq!(crowd, 60 - 12);
        assert!(limiter.allow(noisy, now + WINDOW));
    }
}
