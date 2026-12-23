//! Miniaturas estáticas para escolher o que compartilhar.

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsHungAppWindow, PW_RENDERFULLCONTENT};

use crate::source::Handle;
use crate::Source;
use veyra_core::quality::fit_within;

const HEADER: usize = 54;

/// Imagem BMP que cabe em `bounds`, ou `None` se a fonte não puder ser lida agora.
pub fn thumbnail(source: &Source, bounds: (u32, u32)) -> Option<Vec<u8>> {
    match source.handle {
        Handle::Monitor(monitor) => unsafe {
            let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            GetMonitorInfoW(monitor, &mut info).as_bool().then_some(())?;
            let screen = ScreenDc(GetDC(None));
            shrink(screen.0, info.rcMonitor, bounds)
        },
        Handle::Window(window) => unsafe { window_thumbnail(window, bounds) },
    }
}

unsafe fn window_thumbnail(window: HWND, bounds: (u32, u32)) -> Option<Vec<u8>> {
    unsafe {
        // Uma janela travada prenderia `PrintWindow`.
        if IsHungAppWindow(window).as_bool() {
            return None;
        }
        let mut rect = RECT::default();
        GetWindowRect(window, &mut rect).ok()?;
        let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
        let screen = ScreenDc(GetDC(None));
        let canvas = Canvas::new(screen.0, CreateCompatibleBitmap(screen.0, width, height))?;
        PrintWindow(window, canvas.dc, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT)).as_bool().then_some(())?;
        shrink(canvas.dc, RECT { left: 0, top: 0, right: width, bottom: height }, bounds)
    }
}

unsafe fn shrink(from: HDC, area: RECT, bounds: (u32, u32)) -> Option<Vec<u8>> {
    let (width, height) = (area.right - area.left, area.bottom - area.top);
    if width <= 0 || height <= 0 {
        return None;
    }
    let (w, h) = fit_within((width as u32, height as u32), bounds);
    let header = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w as i32,
        biHeight: h as i32,
        biPlanes: 1,
        biBitCount: 24,
        ..Default::default()
    };
    let bytes = (w as usize * 3).next_multiple_of(4) * h as usize;
    unsafe {
        let mut info = BITMAPINFO { bmiHeader: header, ..Default::default() };
        let canvas = Canvas::new(from, CreateCompatibleBitmap(from, w as i32, h as i32))?;
        SetStretchBltMode(canvas.dc, HALFTONE);
        StretchBlt(canvas.dc, 0, 0, w as i32, h as i32, Some(from), area.left, area.top, width, height, SRCCOPY)
            .as_bool()
            .then_some(())?;
        let mut file = vec![0; HEADER + bytes];
        file[..2].copy_from_slice(b"BM");
        file[2..6].copy_from_slice(&((HEADER + bytes) as u32).to_le_bytes());
        file[10..14].copy_from_slice(&(HEADER as u32).to_le_bytes());
        for (at, value) in [(14, 40), (18, w), (22, h), (26, 1 | (24 << 16)), (34, bytes as u32)] {
            file[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        let pixels = file[HEADER..].as_mut_ptr().cast();
        let lines = GetDIBits(canvas.dc, canvas.bitmap, 0, h, Some(pixels), &mut info, DIB_RGB_COLORS);
        (lines == h as i32).then_some(file)
    }
}

struct ScreenDc(HDC);

impl Drop for ScreenDc {
    fn drop(&mut self) {
        unsafe { ReleaseDC(None, self.0) };
    }
}

/// Bitmap com um contexto próprio para desenhar nele.
struct Canvas {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
}

impl Canvas {
    unsafe fn new(like: HDC, bitmap: HBITMAP) -> Option<Self> {
        if bitmap.is_invalid() {
            return None;
        }
        unsafe {
            let dc = CreateCompatibleDC(Some(like));
            let previous = SelectObject(dc, bitmap.into());
            Some(Self { dc, bitmap, previous })
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(self.bitmap.into());
        }
    }
}
