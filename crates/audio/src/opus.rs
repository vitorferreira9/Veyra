//! Opus a 48 kHz, estéreo, pacotes de 10 ms.

use std::ptr::NonNull;
use std::sync::Arc;

use unsafe_libopus::*;
use veyra_core::Ticks;
use veyra_core::playout::{CHANNELS, PACKET_FRAMES, SAMPLE_RATE};

use crate::{AudioError, Result};

/// Transparente para música em estéreo.
pub const BITRATE: u32 = 128_000;
/// Atraso do próprio codec: o som de um pacote é este tanto mais antigo que o bloco
/// que o gerou. São 312 amostras.
pub const ENCODER_DELAY: Ticks = 65_000;
/// Maior pacote que cabe em um datagrama sem fragmentar.
const MAX_PACKET: usize = 1_000;
const SAMPLES: usize = PACKET_FRAMES * CHANNELS;

pub struct Encoder(NonNull<OpusEncoder>);

// O estado do Opus não depende da thread, e `&mut self` impede o uso simultâneo.
unsafe impl Send for Encoder {}

impl Encoder {
    pub fn new() -> Result<Self> {
        let mut error = 0;
        let state = unsafe {
            opus_encoder_create(SAMPLE_RATE as i32, CHANNELS as i32, OPUS_APPLICATION_AUDIO, &mut error)
        };
        let encoder = Self(NonNull::new(state).ok_or(AudioError::Opus(error))?);
        check(unsafe {
            opus_encoder_ctl!(encoder.0.as_ptr(), OPUS_SET_BITRATE_REQUEST, BITRATE as i32)
        })?;
        Ok(encoder)
    }

    /// `block` tem exatamente um pacote de amostras intercaladas.
    pub fn encode(&mut self, block: &[f32]) -> Result<Arc<[u8]>> {
        assert_eq!(block.len(), SAMPLES, "bloco de tamanho errado");
        let mut packet = [0u8; MAX_PACKET];
        let length = check(unsafe {
            opus_encode_float(
                self.0.as_ptr(),
                block.as_ptr(),
                PACKET_FRAMES as i32,
                packet.as_mut_ptr(),
                MAX_PACKET as i32,
            )
        })?;
        Ok(packet[..length].into())
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe { opus_encoder_destroy(self.0.as_ptr()) };
    }
}

pub struct Decoder(NonNull<OpusDecoder>);

unsafe impl Send for Decoder {}

impl Decoder {
    pub fn new() -> Result<Self> {
        let mut error = 0;
        let state = unsafe { opus_decoder_create(SAMPLE_RATE as i32, CHANNELS as i32, &mut error) };
        NonNull::new(state).map(Self).ok_or(AudioError::Opus(error))
    }

    /// Decodifica um pacote. Recusa durações diferentes da combinada.
    pub fn decode(&mut self, packet: &[u8]) -> Result<[f32; SAMPLES]> {
        if packet.is_empty() || packet.len() > MAX_PACKET {
            return Err(AudioError::Opus(OPUS_INVALID_PACKET));
        }
        self.run(packet.as_ptr(), packet.len() as i32)
    }

    /// Inventa 10 ms parecidos com os anteriores, no lugar de um pacote perdido.
    pub fn conceal(&mut self) -> Result<[f32; SAMPLES]> {
        self.run(std::ptr::null(), 0)
    }

    fn run(&mut self, data: *const u8, length: i32) -> Result<[f32; SAMPLES]> {
        let mut pcm = [0.0; SAMPLES];
        let frames = check(unsafe {
            opus_decode_float(self.0.as_ptr(), data, length, pcm.as_mut_ptr(), PACKET_FRAMES as i32, 0)
        })?;
        if frames == PACKET_FRAMES { Ok(pcm) } else { Err(AudioError::Opus(OPUS_INVALID_PACKET)) }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe { opus_decoder_destroy(self.0.as_ptr()) };
    }
}

fn check(code: i32) -> Result<usize> {
    usize::try_from(code).map_err(|_| AudioError::Opus(code))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(packet: usize) -> Vec<f32> {
        (0..PACKET_FRAMES)
            .flat_map(|i| {
                let t = (packet * PACKET_FRAMES + i) as f32 / SAMPLE_RATE as f32;
                let wave = |hz: f32| (t * hz * std::f32::consts::TAU).sin() * 0.4;
                [wave(440.0), wave(1_000.0)]
            })
            .collect()
    }

    #[test]
    fn music_survives_the_round_trip() {
        let (mut encoder, mut decoder) = (Encoder::new().unwrap(), Decoder::new().unwrap());
        let (mut input, mut output, mut bytes) = (Vec::new(), Vec::new(), 0);
        for i in 0..100 {
            let block = tone(i);
            let packet = encoder.encode(&block).unwrap();
            bytes += packet.len();
            output.extend(decoder.decode(&packet).unwrap());
            input.extend(block);
        }
        assert!((8_000..24_000).contains(&bytes), "{bytes} bytes por segundo");
        let delay = (ENCODER_DELAY * SAMPLE_RATE as Ticks / veyra_core::TICKS_PER_SECOND) as usize * CHANNELS;
        let (mut signal, mut noise) = (0.0, 0.0);
        for i in 20 * SAMPLES..90 * SAMPLES {
            signal += input[i] * input[i];
            noise += (output[i + delay] - input[i]).powi(2);
        }
        let snr = 10.0 * (signal / noise).log10();
        assert!(snr > 25.0, "{snr:.1} dB");
    }

    #[test]
    fn hostile_packets_are_errors_and_not_crashes() {
        let mut decoder = Decoder::new().unwrap();
        assert!(decoder.decode(&[]).is_err());
        assert!(decoder.decode(&[0; MAX_PACKET + 1]).is_err());
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        for size in (1..MAX_PACKET).cycle().take(20_000) {
            let packet: Vec<u8> = (0..size % 160 + 1)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    seed as u8
                })
                .collect();
            if let Ok(pcm) = decoder.decode(&packet) {
                assert!(pcm.iter().all(|s| s.is_finite()));
            }
        }
        decoder.conceal().unwrap();
    }
}
