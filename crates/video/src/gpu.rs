use windows::Win32::Foundation::{HMODULE, LUID};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0,
    D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter, IDXGIAdapter1, IDXGIDevice, IDXGIFactory1,
};
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::core::Interface;

use crate::{Context, Result};

/// Dispositivo Direct3D 11 compartilhado por todo o pipeline.
#[derive(Clone)]
pub struct Gpu {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    pub adapter_name: String,
    pub adapter_luid: LUID,
}

// O dispositivo é criado com proteção multithread ligada (ver `create`).
unsafe impl Send for Gpu {}
unsafe impl Sync for Gpu {}

impl Gpu {
    /// Usa a GPU que controla `monitor`, evitando cópia entre adaptadores.
    pub fn for_monitor(monitor: Option<HMONITOR>) -> Result<Self> {
        let adapter = match monitor {
            Some(monitor) => find_adapter(monitor)?,
            None => None,
        };
        Self::create(adapter)
    }

    fn create(adapter: Option<IDXGIAdapter1>) -> Result<Self> {
        let adapter = adapter.map(|a| a.cast::<IDXGIAdapter>()).transpose().context("IDXGIAdapter")?;
        let driver = if adapter.is_some() { D3D_DRIVER_TYPE_UNKNOWN } else { D3D_DRIVER_TYPE_HARDWARE };
        let (mut device, mut context) = (None, None);
        unsafe {
            D3D11CreateDevice(
                adapter.as_ref(),
                driver,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        }
        .context("D3D11CreateDevice")?;
        let device: ID3D11Device = device.context("ID3D11Device")?;
        let context: ID3D11DeviceContext = context.context("ID3D11DeviceContext")?;

        // Media Foundation e a captura usam o dispositivo a partir de outras threads.
        let multithread: ID3D11Multithread = context.cast().context("ID3D11Multithread")?;
        let _ = unsafe { multithread.SetMultithreadProtected(true) };

        let dxgi: IDXGIDevice = device.cast().context("IDXGIDevice")?;
        let desc = unsafe { dxgi.GetAdapter().and_then(|a| a.GetDesc()) }.context("GetDesc")?;
        let end = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
        Ok(Self {
            device,
            context,
            adapter_name: String::from_utf16_lossy(&desc.Description[..end]),
            adapter_luid: desc.AdapterLuid,
        })
    }

    pub(crate) fn texture(
        &self,
        size: (u32, u32),
        format: DXGI_FORMAT,
        bind: D3D11_BIND_FLAG,
        staging: bool,
    ) -> Result<ID3D11Texture2D> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.0,
            Height: size.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: if staging { D3D11_USAGE_STAGING } else { D3D11_USAGE_DEFAULT },
            BindFlags: if staging { 0 } else { bind.0 as u32 },
            CPUAccessFlags: if staging { D3D11_CPU_ACCESS_READ.0 as u32 } else { 0 },
            MiscFlags: 0,
        };
        let mut texture = None;
        unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut texture)) }
            .context("CreateTexture2D")?;
        texture.context("ID3D11Texture2D")
    }
}

fn find_adapter(monitor: HMONITOR) -> Result<Option<IDXGIAdapter1>> {
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.context("CreateDXGIFactory1")?;
    // As enumerações terminam com DXGI_ERROR_NOT_FOUND.
    for index in 0.. {
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(index) }) else { break };
        for output in 0.. {
            let Ok(output) = (unsafe { adapter.EnumOutputs(output) }) else { break };
            if unsafe { output.GetDesc() }.context("IDXGIOutput::GetDesc")?.Monitor == monitor {
                return Ok(Some(adapter));
            }
        }
    }
    Ok(None)
}
