//! Janela nativa que mostra o vídeo recebido, sem passar pelo WebView.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;

use veyra_platform::Signal;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::{
    BLACK_BRUSH, GetMonitorInfoW, GetStockObject, HBRUSH, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext};
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_F11};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Interface, w};

use crate::convert::{Converter, Direction, full_rect, letterbox};
use crate::stage::{Stage, StageEvent};
use crate::{Context, DecodedFrame, Gpu, Result};

/// Onde a janela de vídeo fica.
#[derive(Debug, Clone)]
pub enum Placement {
    Window,
    /// Sem barra de título, para servir de fonte em testes.
    Borderless,
    /// Dentro da janela do aplicativo.
    Embedded(Stage),
}

struct WindowState {
    stage: Option<Stage>,
    size: AtomicU64,
    closed: AtomicBool,
    signal: Signal,
}

pub struct Presenter {
    gpu: Gpu,
    window: isize,
    state: Arc<WindowState>,
    swapchain: IDXGISwapChain1,
    size: (u32, u32),
    /// (conversor, tamanho codificado da entrada, tamanho da saída)
    converter: Option<(Converter, (u32, u32), (u32, u32))>,
}

impl Presenter {
    /// Abre a janela em uma thread própria. `signal` dispara quando ela é fechada.
    pub fn open(
        gpu: &Gpu,
        title: &str,
        size: (u32, u32),
        placement: Placement,
        signal: Signal,
    ) -> Result<Self> {
        let state = Arc::new(WindowState {
            size: AtomicU64::new(0),
            closed: AtomicBool::new(false),
            signal,
            stage: match &placement {
                Placement::Embedded(stage) => Some(stage.clone()),
                _ => None,
            },
        });
        let (ready, opened) = mpsc::sync_channel(1);
        let (thread_state, title) = (Arc::clone(&state), HSTRING::from(title));
        std::thread::Builder::new()
            .name("veyra-window".into())
            .spawn(move || run_window(&title, size, &placement, thread_state, &ready))
            .expect("criar a thread da janela");
        let window = opened.recv().ok().context("thread da janela")?.context("CreateWindowExW")?;

        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_NONE,
            // DISCARD mostra sempre a imagem mais nova em vez de enfileirar.
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            ..Default::default()
        };
        let hwnd = HWND(window as *mut _);
        let swapchain = unsafe {
            let dxgi: IDXGIDevice1 = gpu.device.cast().context("IDXGIDevice1")?;
            dxgi.SetMaximumFrameLatency(1).context("SetMaximumFrameLatency")?;
            let factory: IDXGIFactory2 =
                dxgi.GetAdapter().and_then(|a| a.GetParent()).context("IDXGIFactory2")?;
            let swapchain = factory
                .CreateSwapChainForHwnd(&gpu.device, hwnd, &desc, None, None)
                .context("CreateSwapChainForHwnd")?;
            factory
                .MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER)
                .context("MakeWindowAssociation")?;
            swapchain
        };
        if let Some(stage) = &state.stage {
            stage.attach(Some(window));
        }
        Ok(Self { gpu: gpu.clone(), window, state, swapchain, size: (0, 0), converter: None })
    }

    pub fn is_closed(&self) -> bool {
        self.state.closed.load(Ordering::Acquire)
    }

    /// Em uma janela embutida, mostra ou esconde o vídeo.
    pub fn set_has_video(&self, has_video: bool) {
        if let Some(stage) = &self.state.stage {
            stage.set_has_video(has_video);
        }
    }

    pub fn set_title(&self, title: &str) {
        if self.state.stage.is_some() {
            return;
        }
        // Assíncrono em relação à thread da janela, para não travar a reprodução.
        let _ = unsafe { SetWindowTextW(HWND(self.window as *mut _), &HSTRING::from(title)) };
    }

    /// Ajusta o swapchain à janela. `None` quando não há onde desenhar.
    fn prepare(&mut self) -> Result<Option<(u32, u32)>> {
        let packed = self.state.size.load(Ordering::Acquire);
        let size = ((packed >> 32) as u32, packed as u32);
        if size.0 == 0 || size.1 == 0 || self.is_closed() {
            return Ok(None); // minimizada ou fechando
        }
        if size != self.size {
            unsafe {
                self.swapchain.ResizeBuffers(0, size.0, size.1, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))
            }
            .context("ResizeBuffers")?;
            self.size = size;
        }
        Ok(Some(size))
    }

    /// Mostra a imagem encaixada na janela, com barras pretas se preciso.
    pub fn present(&mut self, frame: &DecodedFrame) -> Result<()> {
        let Some(size) = self.prepare()? else { return Ok(()) };
        if self.converter.as_ref().is_none_or(|(_, i, o)| (*i, *o) != (frame.coded_size, size)) {
            let converter = Converter::new(&self.gpu, frame.coded_size, size, Direction::VideoToRgb)?;
            self.converter = Some((converter, frame.coded_size, size));
        }
        let (converter, ..) = self.converter.as_mut().context("conversor da janela")?;
        let target: ID3D11Texture2D = unsafe { self.swapchain.GetBuffer(0) }.context("GetBuffer")?;
        let view = converter.output_view(&target)?;
        converter.convert(
            &frame.texture,
            frame.slice,
            full_rect(frame.size),
            &view,
            letterbox(frame.size, size),
        )?;
        unsafe { self.swapchain.Present(0, DXGI_PRESENT(0)) }.ok().context("Present")
    }

    /// Desenha retângulos sólidos sobre fundo preto. Serve de fonte sintética nos testes.
    pub fn present_rects(&mut self, rects: &[(RECT, [f32; 4])]) -> Result<()> {
        if self.prepare()?.is_none() {
            return Ok(());
        }
        let context: ID3D11DeviceContext1 = self.gpu.context.cast().context("ID3D11DeviceContext1")?;
        unsafe {
            let target: ID3D11Texture2D = self.swapchain.GetBuffer(0).context("GetBuffer")?;
            let mut view = None;
            self.gpu
                .device
                .CreateRenderTargetView(&target, None, Some(&mut view))
                .context("CreateRenderTargetView")?;
            let view: ID3D11RenderTargetView = view.context("ID3D11RenderTargetView")?;
            context.ClearRenderTargetView(&view, &[0.0, 0.0, 0.0, 1.0]);
            for (rect, color) in rects {
                context.ClearView(&view, color, Some(std::slice::from_ref(rect)));
            }
            self.swapchain.Present(0, DXGI_PRESENT(0)).ok().context("Present")
        }
    }
}

impl Drop for Presenter {
    fn drop(&mut self) {
        if let Some(stage) = &self.state.stage {
            stage.attach(None);
        }
        let _ = unsafe { PostMessageW(Some(HWND(self.window as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0)) };
    }
}

fn run_window(
    title: &HSTRING,
    size: (u32, u32),
    placement: &Placement,
    state: Arc<WindowState>,
    ready: &mpsc::SyncSender<windows::core::Result<isize>>,
) {
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let created = (|| {
            let instance: HINSTANCE = GetModuleHandleW(None)?.into();
            let class = WNDCLASSW {
                style: CS_DBLCLKS,
                lpfnWndProc: Some(window_proc),
                hInstance: instance,
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
                lpszClassName: w!("VeyraViewer"),
                ..Default::default()
            };
            RegisterClassW(&class); // repetir o registro só devolve zero
            let mut rect = RECT { left: 0, top: 0, right: size.0 as i32, bottom: size.1 as i32 };
            let (style, position, parent) = match placement {
                Placement::Window => (WS_OVERLAPPEDWINDOW, CW_USEDEFAULT, None),
                Placement::Borderless => (WS_POPUP, 0, None),
                Placement::Embedded(stage) => {
                    (WS_CHILD | WS_CLIPSIBLINGS, 0, Some(HWND(stage.parent() as *mut _)))
                }
            };
            AdjustWindowRect(&mut rect, style, false)?;
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class.lpszClassName,
                title,
                style,
                position,
                position,
                rect.right - rect.left,
                rect.bottom - rect.top,
                parent,
                None,
                Some(instance),
                Some(Arc::as_ptr(&state).cast()),
            )
        })();
        let window = match created {
            Ok(window) => window,
            Err(error) => {
                let _ = ready.send(Err(error));
                return;
            }
        };
        // Sem ativar: a janela não rouba o foco do que o usuário está fazendo.
        if !matches!(placement, Placement::Embedded(_)) {
            let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
        }
        let _ = ready.send(Ok(window.0 as isize));
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    // `state` vive até aqui, depois da última mensagem que usa o ponteiro.
    drop(state);
}

unsafe extern "system" fn window_proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if message == WM_NCCREATE {
            let create = &*(lparam.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(window, GWLP_USERDATA, create.lpCreateParams as isize);
        }
        let state = GetWindowLongPtrW(window, GWLP_USERDATA) as *const WindowState;
        let Some(state) = state.as_ref() else {
            return DefWindowProcW(window, message, wparam, lparam);
        };
        match message {
            WM_SIZE => {
                let (width, height) = (lparam.0 as u64 & 0xffff, (lparam.0 as u64 >> 16) & 0xffff);
                state.size.store((width << 32) | height, Ordering::Release);
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_MOUSEMOVE | WM_LBUTTONDBLCLK if state.stage.is_some() => {
                let event = match message {
                    WM_MOUSEMOVE => StageEvent::MouseMoved,
                    _ => StageEvent::DoubleClicked,
                };
                state.stage.iter().for_each(|s| s.notify(event));
                LRESULT(0)
            }
            WM_LBUTTONDBLCLK => {
                toggle_fullscreen(window, None);
                LRESULT(0)
            }
            WM_KEYDOWN if wparam.0 == usize::from(VK_F11.0) => {
                toggle_fullscreen(window, None);
                LRESULT(0)
            }
            WM_KEYDOWN if wparam.0 == usize::from(VK_ESCAPE.0) => {
                toggle_fullscreen(window, Some(false));
                LRESULT(0)
            }
            WM_DESTROY => {
                state.closed.store(true, Ordering::Release);
                state.signal.set();
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(window, message, wparam, lparam),
        }
    }
}

/// Tela cheia sem borda. `target` força um estado, `None` alterna.
unsafe fn toggle_fullscreen(window: HWND, target: Option<bool>) {
    unsafe {
        let style = WINDOW_STYLE(GetWindowLongPtrW(window, GWL_STYLE) as u32);
        let is_fullscreen = !style.contains(WS_CAPTION);
        let enter = target.unwrap_or(!is_fullscreen);
        if enter == is_fullscreen {
            return;
        }
        if enter {
            let mut info =
                MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
            if !GetMonitorInfoW(monitor, &mut info).as_bool() {
                return;
            }
            let r = info.rcMonitor;
            SetWindowLongPtrW(window, GWL_STYLE, (style & !WS_OVERLAPPEDWINDOW).0 as isize);
            let _ = SetWindowPos(
                window,
                Some(HWND_TOP),
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_FRAMECHANGED,
            );
        } else {
            SetWindowLongPtrW(window, GWL_STYLE, (style | WS_OVERLAPPEDWINDOW).0 as isize);
            let _ = SetWindowPos(window, None, 100, 100, 1280, 760, SWP_FRAMECHANGED | SWP_NOZORDER);
        }
    }
}
