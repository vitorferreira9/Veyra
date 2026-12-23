//! Captura por Windows Graphics Capture.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use veyra_core::{TICKS_PER_MS, Ticks};
use veyra_platform::{Signal, now_ticks};
use windows::Foundation::Metadata::ApiInformation;
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::*;
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::core::{Interface, h};

use crate::{Context, Gpu, Result, Source, VideoError};

/// Um para o DWM escrever, um na vaga e um em conversão.
const POOL_BUFFERS: i32 = 3;
/// O padrão do Windows é 1/60 s, que descarta quadros adiantados por uma fração de
/// milissegundo e derruba uma fonte de 60 FPS para 52 a 58. O pacer cuida da cadência.
const MIN_UPDATE_INTERVAL: Ticks = 4 * TICKS_PER_MS;

/// Quadro ainda na textura original do DWM. Ao ser solto, devolve o buffer ao pool.
pub struct CapturedFrame {
    pub texture: ID3D11Texture2D,
    pub size: (u32, u32),
    pub captured_at: Ticks,
    frame: Direct3D11CaptureFrame,
}

// O pool é free-threaded e a textura pertence a um dispositivo protegido.
unsafe impl Send for CapturedFrame {}

impl Drop for CapturedFrame {
    fn drop(&mut self) {
        let _ = self.frame.Close();
    }
}

/// Permite que o callback do pool recrie os buffers a partir da thread dele.
struct SharedDevice(IDirect3DDevice);

// `IDirect3DDevice` criado de um ID3D11Device protegido é ágil.
unsafe impl Send for SharedDevice {}
unsafe impl Sync for SharedDevice {}

impl SharedDevice {
    fn get(&self) -> &IDirect3DDevice {
        &self.0
    }
}

struct Shared {
    /// Só o quadro mais novo importa. Um quadro não consumido é substituído.
    latest: Mutex<Option<CapturedFrame>>,
    arrived: AtomicU64,
    replaced: AtomicU64,
    closed: AtomicBool,
    signal: Signal,
}

impl Shared {
    fn latest(&self) -> std::sync::MutexGuard<'_, Option<CapturedFrame>> {
        self.latest.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub struct Capturer {
    /// Soltar o item cancela o aviso `Closed`.
    _item: GraphicsCaptureItem,
    session: GraphicsCaptureSession,
    pool: Direct3D11CaptureFramePool,
    shared: Arc<Shared>,
}

impl Capturer {
    /// Começa a capturar. `signal` dispara a cada quadro novo e quando a fonte fecha.
    pub fn start(gpu: &Gpu, source: &Source, cursor: bool, signal: Signal) -> Result<Self> {
        if !GraphicsCaptureSession::IsSupported().unwrap_or(false) {
            return Err(VideoError::CaptureUnsupported);
        }
        let dxgi: IDXGIDevice = gpu.device.cast().context("IDXGIDevice")?;
        let device: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }
            .and_then(|d| d.cast())
            .context("IDirect3DDevice")?;
        let item = source.capture_item()?;
        let size = item.Size().context("GraphicsCaptureItem::Size")?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &device,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            POOL_BUFFERS,
            size,
        )
        .context("CreateFreeThreaded")?;
        let shared = Arc::new(Shared {
            latest: Mutex::new(None),
            arrived: AtomicU64::new(0),
            replaced: AtomicU64::new(0),
            closed: AtomicBool::new(false),
            signal,
        });

        let on_frame = Arc::clone(&shared);
        let pool_size = Mutex::new(size);
        let device = SharedDevice(device);
        pool.FrameArrived(&TypedEventHandler::new(
            move |pool: windows::core::Ref<'_, Direct3D11CaptureFramePool>, _| {
                if let Some(pool) = pool.as_ref() {
                    receive(pool, device.get(), &pool_size, &on_frame)?;
                }
                Ok(())
            },
        ))
        .context("FrameArrived")?;

        let on_close = Arc::clone(&shared);
        item.Closed(&TypedEventHandler::new(move |_, _| {
            on_close.closed.store(true, Ordering::Release);
            on_close.signal.set();
            Ok(())
        }))
        .context("GraphicsCaptureItem::Closed")?;

        let session = pool.CreateCaptureSession(&item).context("CreateCaptureSession")?;
        session.SetIsCursorCaptureEnabled(cursor).context("SetIsCursorCaptureEnabled")?;
        // A borda amarela só pode ser removida a partir do Windows 11. Falhar aqui não impede a captura.
        let class = h!("Windows.Graphics.Capture.GraphicsCaptureSession");
        if ApiInformation::IsPropertyPresent(class, h!("IsBorderRequired")).unwrap_or(false)
            && let Err(error) = session.SetIsBorderRequired(false)
        {
            tracing::debug!(%error, "o Windows manteve a borda de captura");
        }
        // Só existe a partir do Windows 11 24H2.
        if ApiInformation::IsPropertyPresent(class, h!("MinUpdateInterval")).unwrap_or(false)
            && let Err(error) = session.SetMinUpdateInterval(TimeSpan { Duration: MIN_UPDATE_INTERVAL })
        {
            tracing::debug!(%error, "intervalo mínimo de captura mantido no padrão");
        }
        session.StartCapture().context("StartCapture")?;
        Ok(Self { _item: item, session, pool, shared })
    }

    /// Retira o quadro mais novo, se houver um ainda não consumido.
    pub fn take(&self) -> Option<CapturedFrame> {
        self.shared.latest().take()
    }

    pub fn has_frame(&self) -> bool {
        self.shared.latest().is_some()
    }

    /// `true` quando a janela ou o monitor deixou de existir.
    pub fn is_closed(&self) -> bool {
        self.shared.closed.load(Ordering::Acquire)
    }

    /// Total de quadros entregues pelo Windows e quantos foram substituídos antes do uso.
    pub fn counters(&self) -> (u64, u64) {
        (self.shared.arrived.load(Ordering::Relaxed), self.shared.replaced.load(Ordering::Relaxed))
    }
}

impl Drop for Capturer {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
        self.shared.latest().take();
    }
}

fn receive(
    pool: &Direct3D11CaptureFramePool,
    device: &IDirect3DDevice,
    pool_size: &Mutex<SizeInt32>,
    shared: &Shared,
) -> windows::core::Result<()> {
    let Ok(frame) = pool.TryGetNextFrame() else { return Ok(()) };
    let content = frame.ContentSize()?;
    let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
    let mut current = pool_size.lock().unwrap_or_else(PoisonError::into_inner);
    let captured = CapturedFrame {
        texture: unsafe { access.GetInterface()? },
        // Durante um redimensionamento a textura ainda tem o tamanho antigo.
        size: (
            content.Width.min(current.Width).max(1) as u32,
            content.Height.min(current.Height).max(1) as u32,
        ),
        // O Windows informa o vblank previsto, que pode estar no futuro. Usá-lo
        // direto faria a latência medida parecer menor que a real.
        captured_at: frame.SystemRelativeTime()?.Duration.min(now_ticks()),
        frame,
    };
    shared.arrived.fetch_add(1, Ordering::Relaxed);
    if shared.latest().replace(captured).is_some() {
        shared.replaced.fetch_add(1, Ordering::Relaxed);
    }
    if content != *current && content.Width > 0 && content.Height > 0 {
        pool.Recreate(device, DirectXPixelFormat::B8G8R8A8UIntNormalized, POOL_BUFFERS, content)?;
        *current = content;
    }
    drop(current);
    shared.signal.set();
    Ok(())
}
