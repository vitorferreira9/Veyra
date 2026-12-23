//! Área dentro da janela do aplicativo onde o vídeo aparece.
//!
//! O aplicativo diz onde ela fica. O vídeo é desenhado direto pela GPU, sem passar
//! pela interface web.

use std::sync::{Arc, Mutex, PoisonError};

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Mouse sobre o vídeo, que a interface web não enxerga.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StageEvent {
    MouseMoved,
    DoubleClicked,
}

/// Posição em pixels físicos, relativa à janela do aplicativo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bounds {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Clone)]
pub struct Stage(Arc<Inner>);

struct Inner {
    parent: isize,
    placed: Mutex<Placed>,
    on_event: Box<dyn Fn(StageEvent) + Send + Sync>,
}

#[derive(Default)]
struct Placed {
    window: Option<isize>,
    bounds: Option<Bounds>,
    has_video: bool,
}

impl Stage {
    /// `parent` é o HWND da janela do aplicativo.
    pub fn new(parent: isize, on_event: impl Fn(StageEvent) + Send + Sync + 'static) -> Self {
        Self(Arc::new(Inner { parent, placed: Mutex::default(), on_event: Box::new(on_event) }))
    }

    /// `None` esconde o vídeo, por exemplo atrás de um diálogo.
    pub fn set_bounds(&self, bounds: Option<Bounds>) {
        self.change(|placed| placed.bounds = bounds);
    }

    pub(crate) fn parent(&self) -> isize {
        self.0.parent
    }

    pub(crate) fn attach(&self, window: Option<isize>) {
        self.change(|placed| {
            placed.window = window;
            placed.has_video = false;
        });
    }

    /// Sem vídeo, a interface por baixo volta a aparecer.
    pub(crate) fn set_has_video(&self, has_video: bool) {
        self.change(|placed| placed.has_video = has_video);
    }

    pub(crate) fn notify(&self, event: StageEvent) {
        (self.0.on_event)(event);
    }

    fn change(&self, change: impl FnOnce(&mut Placed)) {
        let mut placed = self.0.placed.lock().unwrap_or_else(PoisonError::into_inner);
        let before = (placed.window, placed.bounds, placed.has_video);
        change(&mut placed);
        if before == (placed.window, placed.bounds, placed.has_video) {
            return;
        }
        let Some(window) = placed.window else { return };
        let visible = placed.bounds.filter(|b| placed.has_video && b.width > 0 && b.height > 0);
        // Assíncrono: a janela é de outra thread, e ninguém deve esperar por ela.
        let common = SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
        let window = HWND(window as *mut _);
        // Uma janela já fechada não é erro: o vídeo acabou de terminar.
        let _ = match (visible, placed.bounds) {
            (Some(b), _) => unsafe {
                SetWindowPos(window, Some(HWND_TOP), b.x, b.y, b.width, b.height, common | SWP_SHOWWINDOW)
            },
            // Já no tamanho certo, a primeira imagem é desenhada antes de aparecer.
            (None, Some(b)) => unsafe {
                SetWindowPos(window, None, b.x, b.y, b.width.max(1), b.height.max(1), common | SWP_NOZORDER | SWP_HIDEWINDOW)
            },
            (None, None) => unsafe {
                SetWindowPos(window, None, 0, 0, 0, 0, common | SWP_NOZORDER | SWP_NOMOVE | SWP_NOSIZE | SWP_HIDEWINDOW)
            },
        };
    }
}

impl std::fmt::Debug for Stage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Stage")
    }
}
