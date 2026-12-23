//! Grava um quadro decodificado em BMP. Existe apenas para diagnóstico da PoC.

use std::io::Write;
use std::path::Path;

use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

use crate::convert::{Converter, Direction, full_rect};
use crate::{Context, DecodedFrame, Gpu, Result};

/// Lê o quadro de volta para a CPU como BGRA, linha a linha e sem padding.
pub fn read_bgra(gpu: &Gpu, frame: &DecodedFrame) -> Result<Vec<u8>> {
    let size = frame.size;
    let target = gpu.texture(size, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET, false)?;
    let staging = gpu.texture(size, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_FLAG(0), true)?;
    let mut converter = Converter::new(gpu, frame.coded_size, size, Direction::VideoToRgb)?;
    let view = converter.output_view(&target)?;
    converter.convert(&frame.texture, frame.slice, full_rect(size), &view, full_rect(size))?;
    let row = size.0 as usize * 4;
    let mut pixels = Vec::with_capacity(row * size.1 as usize);
    unsafe {
        gpu.context.CopyResource(&staging, &target);
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        gpu.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map)).context("Map")?;
        for y in 0..size.1 as usize {
            let line = map.pData.cast::<u8>().add(y * map.RowPitch as usize);
            pixels.extend_from_slice(std::slice::from_raw_parts(line, row));
        }
        gpu.context.Unmap(&staging, 0);
    }
    Ok(pixels)
}

pub fn write_bmp(path: &Path, size: (u32, u32), bgra: &[u8]) -> std::io::Result<()> {
    let mut file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let bytes = bgra.len() as u32;
    file.write_all(b"BM")?;
    for value in [54 + bytes, 0, 54, 40, size.0, (-(size.1 as i32)) as u32] {
        file.write_all(&value.to_le_bytes())?;
    }
    file.write_all(&1u16.to_le_bytes())?;
    file.write_all(&32u16.to_le_bytes())?;
    for value in [0, bytes, 2835, 2835, 0, 0] {
        file.write_all(&value.to_le_bytes())?;
    }
    file.write_all(bgra)?;
    file.flush()
}
