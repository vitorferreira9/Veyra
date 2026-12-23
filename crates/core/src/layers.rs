//! Qual versão do vídeo cada participante recebe.
//!
//! Codificar uma vez por participante esgota a GPU. Uma versão só faria a pior
//! rede piorar a imagem de todos. Duas resolvem os dois problemas.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Layer {
    /// Resolução escolhida pelo anfitrião.
    Main,
    /// Resolução menor, para redes bem mais lentas que a melhor da sala.
    Reduced,
}

const ENTER_REDUCED: f64 = 0.5;
/// Maior que o limite de entrada, para ninguém ficar oscilando entre as duas.
const LEAVE_REDUCED: f64 = 0.7;

/// `own` e `best` são as bandas utilizáveis deste participante e do melhor da sala.
pub fn choose(current: Layer, own: u64, best: u64) -> Layer {
    let ratio = own as f64 / best.max(1) as f64;
    match current {
        Layer::Main if ratio < ENTER_REDUCED => Layer::Reduced,
        Layer::Reduced if ratio >= LEAVE_REDUCED => Layer::Main,
        _ => current,
    }
}

/// Limites da versão reduzida, dado o tamanho da principal.
pub fn reduced_bounds(main: (u32, u32)) -> (u32, u32) {
    if main.0 > 1280 || main.1 > 720 { (1280, 720) } else { (854, 480) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lone_viewer_or_an_even_room_stays_on_main() {
        assert_eq!(choose(Layer::Main, 1_000_000, 1_000_000), Layer::Main);
        assert_eq!(choose(Layer::Main, 9_000_000, 12_000_000), Layer::Main);
        // Quando o melhor sai, quem ficou volta a ser o melhor.
        assert_eq!(choose(Layer::Reduced, 1_000_000, 1_000_000), Layer::Main);
    }

    #[test]
    fn switching_has_hysteresis() {
        assert_eq!(choose(Layer::Main, 4_000_000, 10_000_000), Layer::Reduced);
        for layer in [Layer::Main, Layer::Reduced] {
            assert_eq!(choose(layer, 6_000_000, 10_000_000), layer);
        }
        assert_eq!(choose(Layer::Reduced, 7_000_000, 10_000_000), Layer::Main);
    }
}
