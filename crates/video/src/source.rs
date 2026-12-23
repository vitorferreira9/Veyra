//! Enumeração de monitores e janelas que podem ser compartilhados.

use windows::Graphics::Capture::GraphicsCaptureItem;
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, factory};

use crate::{Context, Result, VideoError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Handle {
    Monitor(HMONITOR),
    Window(HWND),
}

#[derive(Debug, Clone)]
pub struct Source {
    pub name: String,
    pub size: (u32, u32),
    pub primary: bool,
    pub(crate) handle: Handle,
}

// Handles de janela e monitor são identificadores globais, sem afinidade de thread.
unsafe impl Send for Source {}
unsafe impl Sync for Source {}

impl Source {
    pub fn monitors() -> Vec<Source> {
        let mut found: Vec<Source> = Vec::new();
        let _ = unsafe {
            EnumDisplayMonitors(None, None, Some(on_monitor), LPARAM(&raw mut found as isize))
        };
        found.sort_by_key(|m| !m.primary);
        found
    }

    pub fn windows() -> Vec<Source> {
        let mut found: Vec<Source> = Vec::new();
        let _ = unsafe { EnumWindows(Some(on_window), LPARAM(&raw mut found as isize)) };
        found
    }

    pub fn monitor(index: usize) -> Result<Source> {
        Self::monitors()
            .into_iter()
            .nth(index)
            .ok_or_else(|| VideoError::SourceNotFound(format!("monitor {index}")))
    }

    /// Primeira janela cujo título contém `title`.
    pub fn window(title: &str) -> Result<Source> {
        Self::windows()
            .into_iter()
            .find(|w| w.name.contains(title))
            .ok_or_else(|| VideoError::SourceNotFound(title.to_owned()))
    }

    /// Monitor onde a fonte está, usado para escolher a GPU.
    pub fn hmonitor(&self) -> HMONITOR {
        match self.handle {
            Handle::Monitor(monitor) => monitor,
            Handle::Window(window) => unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTOPRIMARY) },
        }
    }

    /// `false` quando a janela foi fechada ou o monitor foi desligado.
    pub fn exists(&self) -> bool {
        match self.handle {
            Handle::Window(window) => unsafe { IsWindow(Some(window)) }.as_bool(),
            Handle::Monitor(monitor) => {
                let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                unsafe { GetMonitorInfoW(monitor, &raw mut info) }.as_bool()
            }
        }
    }

    /// Programa dono da janela. `None` para monitores.
    pub fn process(&self) -> Option<u32> {
        let Handle::Window(window) = self.handle else { return None };
        let owner = process_of(window);
        // Aplicativos da Microsoft Store ficam dentro de uma moldura de outro processo.
        let mut search = (owner, 0);
        let _ = unsafe { EnumChildWindows(Some(window), Some(on_child), LPARAM(&raw mut search as isize)) };
        let framed = search.1 != 0 && class_name(window) == "ApplicationFrameWindow";
        Some(if framed { search.1 } else { owner }).filter(|id| *id != 0)
    }

    pub(crate) fn capture_item(&self) -> Result<GraphicsCaptureItem> {
        let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
            .context("IGraphicsCaptureItemInterop")?;
        match self.handle {
            Handle::Monitor(m) => unsafe { interop.CreateForMonitor(m) }.context("CreateForMonitor"),
            Handle::Window(w) => unsafe { interop.CreateForWindow(w) }.context("CreateForWindow"),
        }
    }
}

fn rect_size(r: RECT) -> (u32, u32) {
    ((r.right - r.left).max(0) as u32, (r.bottom - r.top).max(0) as u32)
}

unsafe extern "system" fn on_monitor(monitor: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    if unsafe { GetMonitorInfoW(monitor, (&raw mut info).cast()) }.as_bool() {
        let end = info.szDevice.iter().position(|&c| c == 0).unwrap_or(info.szDevice.len());
        // `out` aponta para o Vec de `Source::monitors`, vivo durante a enumeração síncrona.
        let found = unsafe { &mut *(out.0 as *mut Vec<Source>) };
        found.push(Source {
            name: String::from_utf16_lossy(&info.szDevice[..end]),
            size: rect_size(info.monitorInfo.rcMonitor),
            primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
            handle: Handle::Monitor(monitor),
        });
    }
    true.into()
}

/// Compartilhar a própria janela mostraria um espelho infinito.
fn is_ours(window: HWND) -> bool {
    process_of(window) == std::process::id()
}

fn process_of(window: HWND) -> u32 {
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
    process
}

fn class_name(window: HWND) -> String {
    let mut name = [0u16; 64];
    let length = unsafe { GetClassNameW(window, &mut name) }.max(0) as usize;
    String::from_utf16_lossy(&name[..length])
}

/// Procura a primeira janela filha de outro processo.
unsafe extern "system" fn on_child(window: HWND, out: LPARAM) -> BOOL {
    // `out` aponta para o par de `Source::process`, vivo durante a enumeração síncrona.
    let search = unsafe { &mut *(out.0 as *mut (u32, u32)) };
    let process = process_of(window);
    if process != search.0 {
        search.1 = process;
    }
    (search.1 == 0).into()
}

unsafe extern "system" fn on_window(window: HWND, out: LPARAM) -> BOOL {
    unsafe {
        let style = WINDOW_EX_STYLE(GetWindowLongPtrW(window, GWL_EXSTYLE) as u32);
        let hidden = !IsWindowVisible(window).as_bool()
            || IsIconic(window).as_bool()
            || style.contains(WS_EX_TOOLWINDOW)
            || GetAncestor(window, GA_ROOT) != window
            || is_ours(window);
        // Aplicativos UWP suspensos continuam "visíveis", porém ocultos pelo DWM.
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(window, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4);
        let mut title = [0u16; 256];
        let length = GetWindowTextW(window, &mut title) as usize;
        if hidden || cloaked != 0 || length == 0 {
            return true.into();
        }
        let mut rect = RECT::default();
        let _ = GetWindowRect(window, &mut rect);
        let found = &mut *(out.0 as *mut Vec<Source>);
        found.push(Source {
            name: String::from_utf16_lossy(&title[..length]),
            size: rect_size(rect),
            primary: false,
            handle: Handle::Window(window),
        });
    }
    true.into()
}
