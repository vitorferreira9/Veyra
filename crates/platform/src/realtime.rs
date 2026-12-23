//! Pede ao Windows que trate o processo como mídia em tempo real.

use std::sync::{Mutex, PoisonError};

use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::Threading::{
    GetCurrentProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
    PROCESS_POWER_THROTTLING_STATE, ProcessPowerThrottling, SetProcessInformation,
};

/// Sessões ativas. A economia de energia só pode voltar quando a última terminar.
static ACTIVE: Mutex<u32> = Mutex::new(0);

/// Enquanto existir, o timer do processo roda a 1 ms e a economia de energia fica desligada.
///
/// Nossos laços não dependem disto (ver [`crate::Waiter`]), mas os MFTs dos
/// fabricantes dormem com o timer comum: no tick padrão de 15,6 ms o encoder da
/// AMD leva ~31 ms por quadro em vez de ~7 ms. Mantenha só durante uma sessão,
/// porque aumenta o consumo de energia.
pub struct RealtimeGuard(());

impl RealtimeGuard {
    pub fn acquire() -> Self {
        // O Windows 11 ignora timeBeginPeriod quando a janela está minimizada ou
        // coberta, justamente a situação normal de quem está compartilhando.
        let mut active = ACTIVE.lock().unwrap_or_else(PoisonError::into_inner);
        if *active == 0 {
            set_throttling_opt_out(true);
        }
        *active += 1;
        unsafe { timeBeginPeriod(1) };
        Self(())
    }
}

impl Drop for RealtimeGuard {
    fn drop(&mut self) {
        unsafe { timeEndPeriod(1) };
        let mut active = ACTIVE.lock().unwrap_or_else(PoisonError::into_inner);
        *active -= 1;
        if *active == 0 {
            set_throttling_opt_out(false);
        }
    }
}

fn set_throttling_opt_out(enabled: bool) {
    let flags =
        PROCESS_POWER_THROTTLING_EXECUTION_SPEED | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION;
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        // Máscara ligada e estado zerado: nunca limitar. Máscara zerada: o Windows decide.
        ControlMask: if enabled { flags } else { 0 },
        StateMask: 0,
    };
    // Windows 10 antigo não conhece a segunda flag. A falha só mantém o padrão.
    let _ = unsafe {
        SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            (&raw const state).cast(),
            size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
    };
}
