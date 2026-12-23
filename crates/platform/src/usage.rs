//! CPU e memória do próprio processo.

use serde::Serialize;
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

use crate::now_ticks;

#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct Usage {
    /// Percentual da máquina inteira (100 = todos os núcleos lógicos ocupados).
    pub cpu_percent: f64,
    pub working_set_mb: f64,
}

pub struct UsageMeter {
    last_cpu: i64,
    last_time: i64,
    cores: f64,
}

impl Default for UsageMeter {
    fn default() -> Self {
        let cores = std::thread::available_parallelism().map_or(1, usize::from) as f64;
        Self { last_cpu: process_cpu_ticks(), last_time: now_ticks(), cores }
    }
}

impl UsageMeter {
    /// Uso desde a chamada anterior.
    pub fn sample(&mut self) -> Usage {
        let (cpu, time) = (process_cpu_ticks(), now_ticks());
        let elapsed = (time - self.last_time).max(1) as f64;
        let cpu_percent = (cpu - self.last_cpu) as f64 / elapsed / self.cores * 100.0;
        (self.last_cpu, self.last_time) = (cpu, time);
        Usage { cpu_percent, working_set_mb: working_set_bytes() as f64 / 1_048_576.0 }
    }
}

fn process_cpu_ticks() -> i64 {
    let mut times = [FILETIME::default(); 4];
    let [creation, exit, kernel, user] = &mut times;
    if unsafe { GetProcessTimes(GetCurrentProcess(), creation, exit, kernel, user) }.is_err() {
        return 0;
    }
    let ticks = |t: &FILETIME| (i64::from(t.dwHighDateTime) << 32) | i64::from(t.dwLowDateTime);
    ticks(&times[2]) + ticks(&times[3])
}

fn working_set_bytes() -> usize {
    let mut counters = PROCESS_MEMORY_COUNTERS::default();
    let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    match unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) } {
        Ok(()) => counters.WorkingSetSize,
        Err(_) => 0,
    }
}
