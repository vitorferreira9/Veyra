//! Resolução, FPS e bitrate: o que o usuário pede e o que a rede permite.

use std::str::FromStr;

use serde::{Deserialize, Serialize};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("valor de qualidade desconhecido: {0}")]
pub struct ParseQualityError(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Resolution {
    P480,
    P720,
    P900,
    P1080,
    P1440,
    P2160,
}

impl Resolution {
    /// Caixa máxima 16:9. A imagem é encaixada nela preservando a proporção.
    pub const fn bounds(self) -> (u32, u32) {
        match self {
            Self::P480 => (854, 480),
            Self::P720 => (1280, 720),
            Self::P900 => (1600, 900),
            Self::P1080 => (1920, 1080),
            Self::P1440 => (2560, 1440),
            Self::P2160 => (3840, 2160),
        }
    }
}

impl FromStr for Resolution {
    type Err = ParseQualityError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s.trim_end_matches('p') {
            "480" => Self::P480,
            "720" => Self::P720,
            "900" => Self::P900,
            "1080" => Self::P1080,
            "1440" => Self::P1440,
            "2160" | "4k" => Self::P2160,
            _ => return Err(ParseQualityError(s.into())),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Profile {
    Quality,
    Balanced,
    Saver,
}

impl Profile {
    /// Bits por pixel no teto do perfil, a 30 FPS.
    const fn bits_per_pixel(self) -> f64 {
        match self {
            Self::Quality => 0.20,
            Self::Balanced => 0.13,
            Self::Saver => 0.06,
        }
    }
}

impl FromStr for Profile {
    type Err = ParseQualityError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s {
            "quality" => Self::Quality,
            "balanced" => Self::Balanced,
            "saver" => Self::Saver,
            _ => return Err(ParseQualityError(s.into())),
        })
    }
}

/// Encaixa a origem na caixa sem ampliar, com dimensões pares (exigência do NV12).
pub fn fit_within(source: (u32, u32), bounds: (u32, u32)) -> (u32, u32) {
    let (sw, sh) = (source.0.max(2) as f64, source.1.max(2) as f64);
    let scale = (bounds.0 as f64 / sw).min(bounds.1 as f64 / sh).min(1.0);
    let even = |v: f64| ((v / 2.0).round() as u32 * 2).max(2);
    (even(sw * scale), even(sh * scale))
}

/// Teto de bitrate para a configuração, em bits por segundo.
///
/// Dobrar o FPS não dobra o custo, porque quadros vizinhos ficam mais parecidos.
/// O expoente 0,75 modela isso.
pub fn max_bitrate(size: (u32, u32), fps: u32, profile: Profile) -> u32 {
    let pixels = f64::from(size.0) * f64::from(size.1);
    let rate = 30.0 * (f64::from(fps.max(1)) / 30.0).powf(0.75);
    ((pixels * rate * profile.bits_per_pixel()) as u32).clamp(MIN_BITRATE, 80_000_000)
}

pub const MIN_BITRATE: u32 = 300_000;
/// Parcela da banda estimada entregue ao encoder. O resto cobre RTP, RTX e picos.
const MEDIA_SHARE: f64 = 0.88;
/// Abaixo disto cada quadro fica ruim demais e vale mais reduzir o FPS.
const MIN_BITS_PER_PIXEL: f64 = 0.03;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub bitrate: u32,
    pub fps: u32,
}

/// Converte a estimativa da rede em uma meta para o encoder.
pub fn adapt(estimate_bps: u64, size: (u32, u32), fps: u32, profile: Profile) -> Target {
    let ceiling = max_bitrate(size, fps, profile);
    let usable = (estimate_bps as f64 * MEDIA_SHARE).min(f64::from(ceiling)) as u32;
    let bitrate = usable.max(MIN_BITRATE);
    let pixels = f64::from(size.0) * f64::from(size.1);
    let affordable = f64::from(bitrate) / (pixels * MIN_BITS_PER_PIXEL);
    let fps = [60, 45, 30, 15]
        .into_iter()
        .filter(|&step| step <= fps)
        .find(|&step| f64::from(step) <= affordable)
        .unwrap_or(fps.min(15));
    Target { bitrate, fps }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_preserves_aspect_and_never_upscales() {
        assert_eq!(fit_within((1920, 1080), (1920, 1080)), (1920, 1080));
        assert_eq!(fit_within((3840, 2160), (1920, 1080)), (1920, 1080));
        assert_eq!(fit_within((1280, 720), (1920, 1080)), (1280, 720));
        assert_eq!(fit_within((3440, 1440), (1920, 1080)), (1920, 804));
        let (w, h) = fit_within((1367, 769), (854, 480));
        assert!(w % 2 == 0 && h % 2 == 0 && w <= 854 && h <= 480);
    }

    #[test]
    fn bitrate_grows_with_load_and_profile() {
        let hd = (1920, 1080);
        assert!(max_bitrate(hd, 60, Profile::Balanced) > max_bitrate(hd, 30, Profile::Balanced));
        assert!(max_bitrate(hd, 60, Profile::Balanced) < 2 * max_bitrate(hd, 30, Profile::Balanced));
        assert!(max_bitrate(hd, 60, Profile::Quality) > max_bitrate(hd, 60, Profile::Saver));
    }

    #[test]
    fn adapts_bitrate_then_fps() {
        let hd = (1920, 1080);
        let good = adapt(100_000_000, hd, 60, Profile::Balanced);
        assert_eq!(good, Target { bitrate: max_bitrate(hd, 60, Profile::Balanced), fps: 60 });
        let weak = adapt(2_500_000, hd, 60, Profile::Balanced);
        assert!(weak.fps < 60 && weak.bitrate < 2_500_000);
        assert_eq!(adapt(0, hd, 60, Profile::Balanced), Target { bitrate: MIN_BITRATE, fps: 15 });
        assert_eq!(adapt(100_000_000, hd, 30, Profile::Balanced).fps, 30);
    }
}
