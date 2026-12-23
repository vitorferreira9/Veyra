//! Agregadores de métricas com memória limitada.

use serde::Serialize;

#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct Summary {
    pub count: usize,
    pub mean: f64,
    pub p50: f64,
    pub p95: f64,
    pub p99: f64,
    pub max: f64,
}

/// Guarda as últimas `capacity` amostras em um anel.
#[derive(Debug, Clone)]
pub struct Samples {
    values: Vec<f64>,
    capacity: usize,
    next: usize,
}

impl Samples {
    pub fn new(capacity: usize) -> Self {
        let capacity = capacity.max(1);
        Self { values: Vec::with_capacity(capacity), capacity, next: 0 }
    }

    pub fn push(&mut self, value: f64) {
        if self.values.len() < self.capacity {
            self.values.push(value);
        } else {
            self.values[self.next] = value;
        }
        self.next = (self.next + 1) % self.capacity;
    }

    pub fn clear(&mut self) {
        self.values.clear();
        self.next = 0;
    }

    pub fn summary(&self) -> Summary {
        if self.values.is_empty() {
            return Summary::default();
        }
        let mut sorted = self.values.clone();
        sorted.sort_by(f64::total_cmp);
        let at = |q: f64| sorted[((sorted.len() - 1) as f64 * q).round() as usize];
        Summary {
            count: sorted.len(),
            mean: sorted.iter().sum::<f64>() / sorted.len() as f64,
            p50: at(0.50),
            p95: at(0.95),
            p99: at(0.99),
            max: sorted[sorted.len() - 1],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summarizes_percentiles() {
        let mut samples = Samples::new(1000);
        (1..=100).for_each(|v| samples.push(f64::from(v)));
        let s = samples.summary();
        assert_eq!((s.count, s.max), (100, 100.0));
        assert!((s.p50 - 50.5).abs() <= 0.5 && (s.p95 - 95.0).abs() <= 1.0);
    }

    #[test]
    fn memory_is_bounded_and_keeps_newest() {
        let mut samples = Samples::new(4);
        (0..10).for_each(|v| samples.push(f64::from(v)));
        let s = samples.summary();
        assert_eq!((s.count, s.max, s.mean), (4, 9.0, 7.5));
    }

    #[test]
    fn empty_is_zero() {
        assert_eq!(Samples::new(8).summary().count, 0);
    }
}
