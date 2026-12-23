use std::sync::Arc;

use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_FAILED};
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateEventW, CreateWaitableTimerExW, GetCurrentThread,
    INFINITE, SetEvent, SetThreadPriority, SetWaitableTimer, THREAD_PRIORITY_HIGHEST,
    TIMER_ALL_ACCESS, WaitForMultipleObjects,
};
use windows::core::{Error, PCWSTR, Result};

use crate::now_ticks;

struct OwnedHandle(HANDLE);

// Handles de evento do kernel podem ser usados de qualquer thread.
unsafe impl Send for OwnedHandle {}
unsafe impl Sync for OwnedHandle {}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Evento auto-reset clonável, usado para acordar um laço em outra thread.
#[derive(Clone)]
pub struct Signal(Arc<OwnedHandle>);

impl Signal {
    pub fn new() -> Result<Self> {
        let handle = unsafe { CreateEventW(None, false, false, PCWSTR::null())? };
        Ok(Self(Arc::new(OwnedHandle(handle))))
    }

    pub fn set(&self) {
        let _ = unsafe { SetEvent(self.0.0) };
    }

    pub fn handle(&self) -> HANDLE {
        self.0.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wake {
    Signaled,
    TimedOut,
}

/// Espera por sinais ou por um prazo com precisão abaixo de 1 ms.
///
/// `recv_timeout`, `SO_RCVTIMEO` e afins dependem do tick de ~15,6 ms do Windows,
/// grosseiro demais para 60 FPS e para o pacer do WebRTC.
pub struct Waiter {
    timer: OwnedHandle,
}

impl Waiter {
    pub fn new() -> Result<Self> {
        let timer = unsafe {
            CreateWaitableTimerExW(
                None,
                PCWSTR::null(),
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS.0,
            )?
        };
        Ok(Self { timer: OwnedHandle(timer) })
    }

    /// Bloqueia até um sinal disparar ou `deadline` (em ticks) chegar.
    pub fn wait(&self, signals: &[&Signal], deadline: Option<i64>) -> Result<Wake> {
        let mut handles = [HANDLE::default(); 8];
        assert!(signals.len() < handles.len(), "sinais demais para um Waiter");
        for (slot, signal) in handles.iter_mut().zip(signals) {
            *slot = signal.handle();
        }
        let mut count = signals.len();
        if let Some(deadline) = deadline {
            let remaining = deadline - now_ticks();
            if remaining <= 0 {
                return Ok(Wake::TimedOut);
            }
            // Valor negativo significa tempo relativo.
            unsafe { SetWaitableTimer(self.timer.0, &-remaining, 0, None, None, false)? };
            handles[count] = self.timer.0;
            count += 1;
        }
        let result = unsafe { WaitForMultipleObjects(&handles[..count], false, INFINITE) };
        if result == WAIT_FAILED {
            return Err(Error::from_thread());
        }
        Ok(if (result.0 as usize) < signals.len() { Wake::Signaled } else { Wake::TimedOut })
    }
}

/// Sobe a prioridade da thread atual. Usado só nas threads de mídia e rede.
pub fn boost_current_thread() {
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timer_is_far_more_precise_than_the_default_tick() {
        let waiter = Waiter::new().unwrap();
        let mut worst = 0;
        let mut total = 0;
        for _ in 0..100 {
            let deadline = now_ticks() + 20_000; // 2 ms
            assert_eq!(waiter.wait(&[], Some(deadline)).unwrap(), Wake::TimedOut);
            let late = now_ticks() - deadline;
            assert!(late > -10_000, "acordou cedo demais: {late}");
            worst = worst.max(late);
            total += late;
        }
        // Média, não o pior caso: uma máquina ocupada pode atrasar uma amostra.
        assert!(total / 100 < 30_000, "atraso médio {} (pior {worst}) x100 ns", total / 100);
    }

    #[test]
    fn signal_from_another_thread_wakes_the_wait() {
        let (waiter, signal) = (Waiter::new().unwrap(), Signal::new().unwrap());
        let remote = signal.clone();
        let thread = std::thread::spawn(move || remote.set());
        let deadline = now_ticks() + 50_000_000;
        assert_eq!(waiter.wait(&[&signal], Some(deadline)).unwrap(), Wake::Signaled);
        thread.join().unwrap();
    }
}
