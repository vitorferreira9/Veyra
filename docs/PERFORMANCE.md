# Desempenho

Medições de 22/12/2026. **Host e viewer rodaram no mesmo computador**, com WebRTC real pelo IP local. Elas não substituem o teste entre duas máquinas.

Máquina: Ryzen 5 4600G, 16 GB, Radeon RX 7600, Windows 11 24H2, monitor 1080p de 180 Hz. "Tela a tela" vai da captura até a chamada `Present`; não inclui o tempo do monitor.

## 1080p60, perfil equilibrado, rede livre

| Cenário | FPS exibido | Tela a tela p50 | p95 | Vídeo | CPU do host |
|---|---|---|---|---|---|
| Hardware, fonte de 60 FPS | 61 a 62 | 8 ms | até 11 ms | 11 Mbps | cerca de 1% |
| Hardware, fonte de 180 FPS | 61 a 62 | 10 ms | até 13 ms | 12 Mbps | não anotada |
| Software | 61 a 62 | 18 ms | até 24 ms | 14 Mbps | 10 a 12% |

São os últimos segundos de rodadas de 10 a 11 s. O host usou cerca de 84 MB com hardware e 141 MB com software; o viewer, cerca de 71 MB.

## Salas, no mesmo computador

| Cenário | Resultado |
|---|---|
| 3 participantes | 61 a 62 FPS para todos, p50 de 8 ms, p95 de até 10 ms, CPU do host até 2,5%, 113 MB |
| 4 participantes, 59 s, sem decodificar | 60 FPS recebidos por todos, sem paradas |
| 4 participantes, 49 s, um limitado a 3 Mbps, sem decodificar | Os três rápidos receberam 60 FPS o tempo todo; o lento, 720p a cerca de 2,5 Mbps |
| 2 participantes, 54 s, um limitado a 3 Mbps | O rápido ficou em 60 FPS; o lento, em 60 com dois engasgos de 2 a 3 s |
| Participante encerrado à força e reaberto | Voltou em cerca de 1 s, sem nova aprovação; o outro não foi afetado |
| Mídia cortada de vez | Reconectou sozinho em cerca de 6 s |
| Anfitrião encerrado à força | O participante avisou e desistiu após 76 s |

As três últimas linhas valem como comportamento. As medições com quatro participantes mediram só o recebimento, pelo motivo abaixo.

## Aplicativo e caminho pela internet

| Cenário | Resultado |
|---|---|
| Aplicativo instalado, 1 espectador, vídeo dentro da janela | 61 a 62 FPS, 1080p, 11 Mbps, p50 de 13 a 15 ms |
| Começar a compartilhar com alguém na sala | Imagem em 0,5 a 2,2 s |
| Sala com 2 participantes, 20 s | Mínimo de 61 FPS, p50 de 9 ms, p95 de até 15 ms |
| Só pelo caminho da internet, 2 participantes, 40 s | Mínimo de 60 FPS, p50 de 8 ms, p95 de até 24 ms |
| Só pelo caminho da internet, 1 participante, versão final, 10 s | Mínimo de 61 FPS, p50 de 12 ms, p95 de até 19 ms |

No caminho da internet, o encontro usou a DHT real, mas os pacotes de vídeo não saíram do computador. O atraso da rede real se soma a esses valores.

## Som

`scripts/test-sound.ps1` toca um tom quase inaudível na fonte e captura a fonte e o espectador ao mesmo tempo. O atraso é real, de programa a programa. A incerteza é de alguns milissegundos.

| Cenário | Atraso do som | Falhas dentro dos tons |
|---|---|---|
| Rede livre, várias rodadas | 81 a 101 ms | 0 |
| 50 s seguidos | 101 ms do começo ao fim | 0 |
| 3% de perda | 116 a 122 ms | 0, com até 7 pacotes disfarçados por segundo |
| 8 Mbps | 85 ms | 0 |
| Queda total de 3 s | Volta a 82 ms em cerca de 2 s | Mudo durante a queda |
| Aplicativo final | 86 a 88 ms | 0 |
| Um programa escolhido no mixer | 90 a 96 ms | 0 |

O som fica de 65 a 110 ms atrás da imagem. A [ITU-R BT.1359](https://www.itu.int/rec/R-REC-BT.1359) dá 125 ms como o ponto em que o atraso do som começa a ser notado.

O atraso que o espectador informa é de 15 a 25 ms menor que o real. O instante que o Windows dá à captura vem cerca de 16 ms depois de o som sair da placa. O som não aumentou o atraso nem reduziu o FPS do vídeo.

Reduzir esse atraso é possível com ciclos menores na placa de som e fica para a Fase 6.

## Salas grandes

Um só processo envia uma janela em 1080p60, perfil equilibrado, e recebe por todos sem decodificar. Tudo no mesmo PC, 14 s por medição.

| Pessoas | FPS recebido depois do 1º segundo | Envio total |
|---|---|---|
| 4 | 61 a 62 para todos | 42 Mbps |
| 12 | 61 a 63 para todos | 127 Mbps |
| 20 | 61 a 62 para todos | 211 Mbps |

O computador aguenta; a internet do anfitrião é o limite real. São cerca de 10,5 Mbps por pessoa. Com 50 Mbps de envio cabem umas quatro nessa qualidade, e o vídeo piora a partir daí. A entrada de 40 pessoas ao mesmo tempo na rede local leva cerca de 0,3 s, contando só a sinalização.

Para repetir, abra uma janela com movimento e rode `cargo run --release -p veyra-session --example crowd -- <título> 20 14`.

## Placa AMD trava quando muitos processos decodificam no mesmo PC

Com quatro espectadores no PC do anfitrião, a RX 7600 (driver 32.0.32031.5009) às vezes para por cerca de 1 s.

- A parada atinge processos sem relação entre si no mesmo instante, então é da GPU ou do driver.
- Com sete encoders ativos e nenhum decoder: 0 paradas em 20 s.
- Com sete encoders e quatro processos decodificando: 11 a 13 paradas em 20 s, mesmo sem exibir nada.
- Encoders e decoders dentro de um só processo não travaram.
- `Flush`, bitrate variável e keyframes forçados não mudaram o resultado.

Num uso real cada espectador decodifica no próprio PC, e o anfitrião não decodifica. Isso ainda precisa ser confirmado com vários computadores. Para repetir o teste, abra uma fonte e rode `cargo run --release -p veyra-video --example stress -- <título> 3 20 0` ao lado de `test-room.ps1 -Viewers 4`.

## Rede ruim simulada

Medido na Fase 2, com um participante. Os cenários rodaram em paralelo. Valem como comportamento, não como medida fina.

| Cenário | Resultado |
|---|---|
| 8 Mbps | 2 s ruins no início; depois 60 FPS, cerca de 9 ms, sem perda |
| 4 Mbps | 2 s ruins no início; depois 25 a 45 FPS, 13 a 24 ms, sem perda |
| 2 Mbps | 2 s ruins no início; depois 15 a 27 FPS, 15 a 40 ms, sem perda |
| 3% de perda | 52 a 58 FPS após o primeiro segundo, p50 de 13 a 25 ms, p95 de até 47 ms, sem erro de decodificação |
| Queda total de 4 s | Congela durante a queda e volta a 60 FPS sozinho, em cerca de 1 s |

## Problemas conhecidos

- **Início em banda baixa:** nos dois primeiros segundos a imagem quase não aparece, pois a sondagem passa da capacidade.
- **Banda baixa é usada com folga demais:** com 4 Mbps, o vídeo estabiliza perto de 1,8 Mbps.
- **Rede no limite:** o participante lento engasga por 2 a 3 s quando o freio volta a testar o limite. O intervalo entre testes cresce, e ficou perto de 24 s no teste.

## Não medido

Dois computadores, NVIDIA, Intel, Windows 10, 1440p, 4K e sessões de mais de um minuto. No som: Bluetooth, troca de dispositivo durante a sessão e aplicativos da Microsoft Store.
