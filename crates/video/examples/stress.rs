//! Procura travamentos: captura uma janela e a codifica em N encoders ao mesmo tempo, com M decoders ativos.
//! Uso: stress <título da janela> <encoders> <segundos> <decoders> [bitrate] [keyframe]
use veyra_platform::{RealtimeGuard, Signal, Waiter, boost_current_thread, now_ticks};
use veyra_video::{Capturer, EncoderConfig, EncoderPreference, Gpu, H264Decoder, H264Encoder, MediaRuntime, Source};

const MS: i64 = 10_000;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let count: usize = args[2].parse().unwrap();
    let seconds: i64 = args[3].parse().unwrap();
    let _runtime = MediaRuntime::start().unwrap();
    let _realtime = RealtimeGuard::acquire();
    boost_current_thread();
    let source = Source::window(&args[1]).unwrap();
    let gpu = Gpu::for_monitor(Some(source.hmonitor())).unwrap();
    let (signal, waiter) = (Signal::new().unwrap(), Waiter::new().unwrap());
    let config = EncoderConfig {
        size: (1920, 1080),
        fps: 60,
        bitrate: 12_000_000,
        preference: EncoderPreference::Hardware,
    };
    let mut encoders: Vec<_> =
        (0..count).map(|_| H264Encoder::new(&gpu, config, signal.clone()).unwrap()).collect();
    let capturer = Capturer::start(&gpu, &source, true, signal.clone()).unwrap();
    let decoders: Vec<_> = (0..args[4].parse().unwrap())
        .map(|_| {
            let (sender, frames) = std::sync::mpsc::sync_channel::<veyra_core::EncodedFrame>(600);
            std::thread::spawn(move || {
                let gpu = Gpu::for_monitor(None).unwrap();
                let mut decoder = H264Decoder::new(&gpu).unwrap();
                for frame in frames {
                    let begin = now_ticks();
                    decoder.decode(&frame.data, frame.captured_at, |_| Ok(())).unwrap();
                    if now_ticks() - begin > 100 * MS {
                        println!("  decoder parou {} ms", (now_ticks() - begin) / MS);
                    }
                }
            });
            sender
        })
        .collect();
    let start = now_ticks();
    let has = |name: &str| args.iter().any(|a| a == name);
    let (vary_bitrate, force_keyframes, mut next_change) = (has("bitrate"), has("keyframe"), start);
    let (mut last_capture, mut encoded) = (start, 0u32);
    while now_ticks() - start < seconds * 1000 * MS {
        waiter.wait(&[&signal], Some(now_ticks() + 5 * MS)).unwrap();
        for (index, encoder) in encoders.iter_mut().enumerate() {
            while let Some(output) = encoder.poll().unwrap() {
                encoded += 1;
                for (_, decoder) in decoders.iter().enumerate().filter(|(d, _)| d % count == index) {
                    let _ = decoder.try_send(output.frame.clone());
                }
                if output.encode_time > 100 * MS {
                    println!("  {} {:5.1}s encoder parou {} ms", clock(), (now_ticks() - start) as f64 / 1e7, output.encode_time / MS);
                }
            }
        }
        if now_ticks() >= next_change {
            next_change = now_ticks() + 100 * MS;
            for encoder in &mut encoders {
                if vary_bitrate {
                    encoder.set_bitrate(2_000_000 + (now_ticks() % 12_000_000) as u32);
                }
                if force_keyframes {
                    encoder.request_keyframe();
                }
            }
        }
        if encoders.iter().any(H264Encoder::is_ready) && let Some(frame) = capturer.take() {
            let now = now_ticks();
            if now - last_capture > 100 * MS && now - start > 1000 * MS {
                println!("  {} {:5.1}s captura parou {} ms", clock(), (now - start) as f64 / 1e7, (now - last_capture) / MS);
            }
            last_capture = now;
            for encoder in &mut encoders {
                encoder.stage(&frame).unwrap();
                if encoder.is_ready() {
                    encoder.encode_staged().unwrap();
                }
            }
        }
    }
    println!("  {:.1} quadros/s por encoder", f64::from(encoded) / count as f64 / seconds as f64);
}

/// Segundos do dia em UTC, para comparar com outros processos.
fn clock() -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
    format!("{:.1}", now.as_secs_f64() % 86_400.0)
}
