# Arquitetura

## Módulos

| Módulo | Responsabilidade | Depende de |
|---|---|---|
| `crates/core` | Regras puras: ritmo de quadros, fila do som, qualidade, versões do vídeo, freio por perda, admissão na sala, formato dos códigos | nada do Windows |
| `crates/platform` | Relógio QPC, espera precisa, prioridade, uso de CPU e memória | Windows |
| `crates/video` | Captura, conversão na GPU, codificação, decodificação, janela | `core`, `platform` |
| `crates/audio` | Captura do som do computador ou de um programa, Opus, reprodução | `core`, `platform` |
| `crates/transport` | WebRTC, sincronização de relógio, convite manual | `core`, `platform` |
| `crates/session` | Liga vídeo, som e transporte: transmitir e assistir | `core`, `platform`, `video`, `audio`, `transport` |
| `crates/storage` | SQLite: preferências, pessoas conhecidas e confiança | `core` |
| `crates/p2p` | Identidade, descoberta na rede local, encontro pela internet, convite e sinalização da sala | `core` |
| `crates/app` | Casos de uso: hospedar e assistir a uma sala | todos acima |
| `apps/desktop` | Aplicativo: `src` é a interface em React, `src-tauri` são os comandos e avisos | `app` |
| `tools/poc` | Linha de comando de teste e diagnóstico | `app`, `session` |

`p2p` não conhece mídia, `session` não conhece salas, e só `app` une os dois. O aplicativo e a linha de comando usam `app`.

## Fluxo

```text
SALA    convite, mDNS ou DHT → iroh (QUIC, chave da pessoa) → pedido → senha e aprovação → oferta e resposta WebRTC
HOST    WGC → quadro mais novo → GPU BGRA→NV12 → H.264 principal ─┬→ str0m → UDP (um por participante)
                                              └→ H.264 reduzido ──┘
        WASAPI (programa ou PC) → blocos de 10 ms → Opus ───────→ str0m
VIEWER  UDP → str0m → espera keyframe se perdeu → fila 8 → decoder D3D11 → janela
                    → Opus → fila adaptável → placa de som
```

As filas são limitadas. A captura guarda somente o quadro mais novo. Um quadro atrasado é descartado, nunca acumulado.

## Uma transmissão, no máximo dois encoders

Há uma captura e uma versão principal para a sala inteira. A versão reduzida só existe enquanto alguém precisa dela. Cada participante mantém conexão, estimativa de banda e medidas próprias.

- Quem chega a uma sala ativa começa na reduzida, pois sua banda ainda é desconhecida.
- Quem tem menos de metade da banda do melhor participante vai para a reduzida e volta ao atingir 70%.
- Dentro de uma versão vale a menor meta. Sem isso, os mais lentos perderiam pacotes.
- A troca acontece em um keyframe, então não há imagem corrompida.

A primeira implementação usava um encoder por participante. A versão compartilhada codifica em metade do tempo e usa metade da memória com quatro pessoas; veja [PERFORMANCE](PERFORMANCE.md).

Um encoder que não responde por 2 s é recriado.

## Threads

- **Captura:** callback do Windows; só guarda o quadro mais novo.
- **Transmissão:** uma por sala, com ou sem tela compartilhada; ritmo, conversão e encoders. Dorme quando não há participantes, e a captura é desligada.
- **Som, no anfitrião:** uma por sala, enquanto há som ligado e alguém assistindo. Captura, codifica e entrega às redes.
- **Busca de programas:** uma, só quando o anfitrião escolheu programas. Lê o mixer do Windows a cada segundo.
- **Som, em quem assiste:** uma. Decodifica e abastece a placa; fecha a placa após 3 s sem som.
- **Rede de mídia:** uma por conexão. Dorme até chegar pacote, comando ou prazo; não faz polling.
- **Exibição:** decodifica e apresenta.
- **Tokio:** sinalização, descoberta e salas. Nenhum quadro passa por ele.

## Aplicativo

Os comandos do Tauri só traduzem chamadas para `veyra-app`. O caminho inverso são três eventos: `room`, com tudo o que acontece na sala, `neighbors`, com as salas da rede, e `update`, com o estado da atualização, que fica em `updater.rs`. `src/room.ts` transforma esses avisos no estado da tela.

O vídeo é uma janela nativa filha. A página informa onde ela deve ficar com `place_video` e a esconde quando não há imagem. O Media Foundation roda em uma thread própria, porque a thread principal pertence à janela e exige outro modo de COM.

A sala existe sem tela compartilhada. Compartilhar, trocar e parar não derrubam quem está nela.

## O que mudou em relação à estrutura sugerida

`capture`, `encoder` e `decoder` ficaram em um só crate, porque compartilham o mesmo dispositivo D3D11. `discovery` e `rooms` ficaram em `p2p`, porque usam a mesma identidade e conexão.
