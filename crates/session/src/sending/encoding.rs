//! Uma versão codificada do vídeo, compartilhada por quem a recebe.

use veyra_core::metrics::Samples;
use veyra_core::pacing::FramePacer;
use veyra_core::quality::{Target, max_bitrate};
use veyra_core::{EncodedFrame, TICKS_PER_MS, TICKS_PER_SECOND, Ticks};
use veyra_platform::{Signal, now_ticks};
use veyra_video::{CapturedFrame, EncoderConfig, Gpu, H264Encoder};

use super::SenderConfig;
use crate::{Result, ms};

/// Com a tela parada, reenvia a imagem nesta cadência para refinar a qualidade.
const IDLE_REPEAT: Ticks = 250 * TICKS_PER_MS;
/// Mudanças menores que isto não valem reconfigurar o encoder.
const BITRATE_STEP: f64 = 0.05;
/// Um participante com perda não pode encher de keyframes o vídeo dos outros.
const KEYFRAME_INTERVAL: Ticks = 500 * TICKS_PER_MS;
/// Encoder sem resposta por este tempo travou no driver e precisa ser recriado.
const STALL_LIMIT: Ticks = 2 * TICKS_PER_SECOND;

pub struct Encoding {
    pub size: (u32, u32),
    pub encoder: H264Encoder,
    pub target: Target,
    pub encode_time: Samples,
    config: EncoderConfig,
    signal: Signal,
    pacer: FramePacer,
    last_submit: Ticks,
    last_keyframe: Ticks,
    keyframe_wanted: bool,
}

impl Encoding {
    pub fn new(gpu: &Gpu, size: (u32, u32), bitrate: u32, sender: &SenderConfig, signal: Signal) -> Result<Self> {
        let bitrate = bitrate.min(max_bitrate(size, sender.fps, sender.profile));
        let config = EncoderConfig { size, fps: sender.fps, bitrate, preference: sender.encoder };
        let encoder = H264Encoder::new(gpu, config, signal.clone())?;
        tracing::info!(encoder = encoder.name(), gpu = gpu.adapter_name, ?size, "encoder pronto");
        Ok(Self {
            size,
            encoder,
            target: Target { bitrate, fps: sender.fps },
            encode_time: Samples::new(256),
            config,
            signal,
            pacer: FramePacer::new(sender.fps),
            last_submit: 0,
            last_keyframe: 0,
            keyframe_wanted: true,
        })
    }

    pub fn request_keyframe(&mut self) {
        self.keyframe_wanted = true;
    }

    pub fn retarget(&mut self, target: Target) {
        let change = (f64::from(target.bitrate) / f64::from(self.target.bitrate) - 1.0).abs();
        if change >= BITRATE_STEP || target.fps != self.target.fps {
            self.encoder.set_bitrate(target.bitrate);
            self.pacer.set_fps(target.fps);
            self.target = target;
        }
    }

    pub fn wants_frame(&self, now: Ticks) -> bool {
        self.encoder.is_ready() && self.pacer.is_due(now)
    }

    /// Guarda a imagem nova. Ela será codificada quando for a vez desta versão.
    pub fn stage(&mut self, frame: &CapturedFrame) -> Result<()> {
        Ok(self.encoder.stage(frame)?)
    }

    pub fn encode_next(&mut self, gpu: &Gpu, now: Ticks) -> Result<()> {
        if self.encoder.waiting_since().is_some_and(|since| now - since > STALL_LIMIT) {
            tracing::warn!(size = ?self.size, "encoder travado, recriando");
            self.config.bitrate = self.target.bitrate;
            self.encoder = H264Encoder::new(gpu, self.config, self.signal.clone())?;
            self.keyframe_wanted = true;
        }
        if !self.wants_frame(now) {
            return Ok(());
        }
        let keyframe = self.keyframe_due(now);
        if keyframe {
            self.encoder.request_keyframe();
        }
        let submitted = self.encoder.encode_staged()?
            || ((keyframe || now - self.last_submit >= IDLE_REPEAT) && self.encoder.resubmit(now)?);
        if submitted {
            if keyframe {
                self.keyframe_wanted = false;
                self.last_keyframe = now;
            }
            self.pacer.advance(now);
            self.last_submit = now;
        }
        Ok(())
    }

    fn keyframe_due(&self, now: Ticks) -> bool {
        self.keyframe_wanted && now - self.last_keyframe >= KEYFRAME_INTERVAL
    }

    pub fn poll(&mut self) -> Result<Option<EncodedFrame>> {
        Ok(self.encoder.poll()?.map(|output| {
            self.encode_time.push(ms(output.encode_time));
            output.frame
        }))
    }

    /// Próximo instante com trabalho garantido. Fora disso, só um sinal acorda o laço.
    pub fn deadline(&self, frame_waiting: bool) -> Ticks {
        if !self.encoder.is_ready() {
            return self.encoder.waiting_since().unwrap_or_else(now_ticks) + STALL_LIMIT;
        }
        if frame_waiting || self.encoder.has_staged() {
            return self.pacer.next_due();
        }
        let idle = self.last_submit + IDLE_REPEAT;
        let next = if self.keyframe_wanted { idle.min(self.last_keyframe + KEYFRAME_INTERVAL) } else { idle };
        next.max(self.pacer.next_due())
    }
}
