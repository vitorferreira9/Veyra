//! Encoder e decoder reais, sem captura nem rede.
//! Precisa de uma GPU com suporte a vídeo D3D11.

use std::time::Duration;

use veyra_platform::{RealtimeGuard, Signal, Waiter, now_ticks};
use veyra_video::{EncoderConfig, EncoderPreference, Gpu, H264Decoder, H264Encoder, MediaRuntime};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};

const SIZE: (u32, u32) = (1280, 720);
const FRAMES: i64 = 60;
const FRAME_TICKS: i64 = 166_667;

struct Canvas(ID3D11Texture2D, ID3D11RenderTargetView);

impl Canvas {
    fn new(gpu: &Gpu) -> Self {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: SIZE.0,
            Height: SIZE.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            ..Default::default()
        };
        let (mut texture, mut view) = (None, None);
        unsafe {
            gpu.device.CreateTexture2D(&desc, None, Some(&mut texture)).unwrap();
            let texture: ID3D11Texture2D = texture.unwrap();
            gpu.device.CreateRenderTargetView(&texture, None, Some(&mut view)).unwrap();
            Self(texture, view.unwrap())
        }
    }
}

struct Outcome {
    encoded: i64,
    decoded: i64,
    keyframes: i64,
    /// Quantos quadros saíram do decoder em uma chamada posterior à da sua entrada.
    retained: i64,
    pixel: [u8; 4],
}

fn run(preference: EncoderPreference) -> Option<Outcome> {
    let _ = tracing_subscriber::fmt().with_max_level(tracing_subscriber::filter::LevelFilter::DEBUG).try_init();
    let _runtime = MediaRuntime::start().unwrap();
    let _realtime = RealtimeGuard::acquire();
    let gpu = Gpu::for_monitor(None).unwrap();
    let signal = Signal::new().unwrap();
    let config = EncoderConfig { size: SIZE, fps: 60, bitrate: 6_000_000, preference };
    let mut encoder = match H264Encoder::new(&gpu, config, signal.clone()) {
        Ok(encoder) => encoder,
        Err(error) if preference == EncoderPreference::Hardware => {
            eprintln!("PULADO: {error}");
            return None;
        }
        Err(error) => panic!("{error}"),
    };
    eprintln!("encoder: {}", encoder.name());
    let mut decoder = H264Decoder::new(&gpu).unwrap();
    let canvas = Canvas::new(&gpu);
    let waiter = Waiter::new().unwrap();
    let mut outcome = Outcome { encoded: 0, decoded: 0, keyframes: 0, retained: 0, pixel: [0; 4] };
    for index in 0..FRAMES {
        if index == 30 {
            encoder.request_keyframe();
        }
        // Verde da marca: denuncia troca de canais ou faixa de cor errada.
        unsafe { gpu.context.ClearRenderTargetView(&canvas.1, &[0.25, 0.75, 0.35, 1.0]) };
        let limit = now_ticks() + 20_000_000;
        while !encoder.is_ready() {
            assert!(now_ticks() < limit, "o encoder parou de aceitar quadros");
            waiter.wait(&[&signal], Some(now_ticks() + 100_000)).unwrap();
        }
        let time = (index + 1) * FRAME_TICKS;
        encoder.submit_texture(&canvas.0, SIZE, time).unwrap();
        let limit = now_ticks() + 1_000_000;
        while now_ticks() < limit {
            let Some(output) = encoder.poll().unwrap() else {
                waiter.wait(&[&signal], Some(now_ticks() + 10_000)).unwrap();
                continue;
            };
            outcome.encoded += 1;
            outcome.keyframes += i64::from(output.frame.keyframe);
            if output.frame.keyframe && outcome.keyframes == 1 {
                eprintln!("início: {:02x?}", &output.frame.data[..48.min(output.frame.data.len())]);
            }
            let input_time = output.frame.captured_at;
            decoder
                .decode(&output.frame.data, input_time, |image| {
                    outcome.decoded += 1;
                    outcome.retained += i64::from(image.captured_at != input_time);
                    assert_eq!(image.size, SIZE);
                    if outcome.decoded == 40 {
                        let pixels = veyra_video::snapshot::read_bgra(&gpu, &image)?;
                        let middle = (SIZE.1 / 2 * SIZE.0 + SIZE.0 / 2) as usize * 4;
                        outcome.pixel.copy_from_slice(&pixels[middle..middle + 4]);
                    }
                    Ok(())
                })
                .unwrap();
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    eprintln!(
        "codificados {} decodificados {} keyframes {} retidos {} pixel {:?}",
        outcome.encoded, outcome.decoded, outcome.keyframes, outcome.retained, outcome.pixel
    );
    Some(outcome)
}

fn check(outcome: &Outcome) {
    assert_eq!(outcome.encoded, FRAMES, "o encoder reteve quadros");
    assert_eq!(outcome.decoded, FRAMES, "o decoder reteve quadros");
    assert_eq!(outcome.retained, 0, "cada quadro deve sair na mesma chamada em que entrou");
    assert_eq!(outcome.keyframes, 2, "um inicial e um pedido");
    for (got, want) in outcome.pixel.iter().zip([89u8, 191, 64, 255]) {
        assert!(got.abs_diff(want) <= 4, "cor {:?}", outcome.pixel);
    }
}

#[test]
fn hardware_round_trip_has_no_frame_delay() {
    if let Some(outcome) = run(EncoderPreference::Hardware) {
        check(&outcome);
    }
}

#[test]
fn software_round_trip_has_no_frame_delay() {
    check(&run(EncoderPreference::Software).unwrap());
}
