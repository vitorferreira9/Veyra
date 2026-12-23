//! Primitivas do Windows usadas pelos laços de tempo real.
#![cfg(windows)]

mod realtime;
pub mod usage;
mod wait;

use std::sync::OnceLock;

use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

pub use realtime::RealtimeGuard;
pub use wait::{Signal, Waiter, Wake, boost_current_thread};

/// Agora, em unidades de 100 ns do QPC. Mesma base do `SystemRelativeTime` da captura.
pub fn now_ticks() -> i64 {
    static FREQUENCY: OnceLock<i64> = OnceLock::new();
    // As duas funções não falham desde o Windows XP, segundo a documentação.
    let frequency = *FREQUENCY.get_or_init(|| {
        let mut value = 0;
        let _ = unsafe { QueryPerformanceFrequency(&mut value) };
        value.max(1)
    });
    let mut counter = 0;
    let _ = unsafe { QueryPerformanceCounter(&mut counter) };
    (i128::from(counter) * 10_000_000 / i128::from(frequency)) as i64
}
