# Pipeline de mídia

## Captura

- WGC com três buffers e intervalo mínimo de 4 ms. O padrão do Windows (1/60 s) fazia a captura entregar 52 a 58 quadros em vez de 60.
- O ajuste do intervalo exige Windows 11 24H2. Versões anteriores usam o padrão e podem ficar um pouco abaixo de 60 FPS.
- O instante da captura vem do WGC, limitado ao instante atual, pois o WGC pode informar um horário futuro.
- Tela parada: o último quadro é reenviado para manter o ritmo.

## Conversão e codificação

- O processador de vídeo da GPU converte BGRA em NV12 (BT.709, faixa limitada), redimensiona e mantém a proporção.
- H.264 em CBR, baixa latência, sem B-frames. Keyframe só no início e a pedido.
- **Filler removido:** o encoder AMD completa o CBR com NALs vazios (tipo 12). Eles atrasavam o decoder em um quadro. Sem eles, a latência caiu de 26 para 9 ms e a banda em cerca de 30%.
- **Timer do Windows:** o encoder AMD depende do timer do sistema. Com o padrão de 15,6 ms, ele ficava em 32 FPS. Durante a sessão, usamos 1 ms.

## Adaptação

- O bitrate segue a estimativa de banda. Quando ele fica baixo demais, o FPS cai para 45, 30 ou 15.
- A resolução cai para 720p (ou 480p) para participantes bem mais lentos que o melhor da sala. Com uma pessoa só, ela não muda.
- Perda de 10% ou mais aciona um freio imediato. Perto do limite conhecido, a subida é lenta, e cada transbordo repetido a torna mais lenta.
- O ritmo tem 3% de folga: uma meta de 60 pode enviar até 62 FPS. Com a grade exata, cada quadro podia esperar até 16 ms pela vez.
- Com a estimativa abaixo do necessário e sem perda, uma nova sondagem ocorre a cada 4 s, exceto se o freio estiver limitando.

## Recepção

- Após perda irrecuperável, o viewer descarta quadros até o próximo keyframe e o pede. Assim não mostra imagem corrompida.
- O relógio é sincronizado por um canal de dados, o que permite medir a latência entre máquinas.

## Áudio

**Captura.** Usa o loopback por processo do WASAPI (Windows 10 2004+), em 48 kHz estéreo.

- Janela: só o programa dono dela e os processos que ele abriu. Todas as janelas e abas de um mesmo navegador contam como um programa.
- Tela: tudo o que o computador toca, menos o próprio Veyra. Sem essa exclusão haveria eco.
- Tela com programas escolhidos: uma captura por programa, somadas em `crates/core/src/mix.rs`.
  - A lista vem das sessões do mixer de volume, em todas as saídas de som. Os programas são reconhecidos pelo nome do executável, então continuam valendo ao reabrir. Um navegador embutido (WebView2) conta como o programa que o abriu.
  - Cada som entra na posição do instante em que foi capturado. Tremores de até 5 ms não movem a posição, para não estalar. Um programa atrasado mais de 30 ms não segura os outros.
  - A captura inclui os processos que o programa abriu. Programa aberto por outro que também foi escolhido é capturado uma vez só.
  - Um programa que começa a tocar leva até cerca de 1 s para ser ouvido pela primeira vez.
- O Windows copia o som antes do volume da placa, então funciona com o computador mudo.
- Se a captura falhar, o vídeo continua e o anfitrião é avisado.

**Envio.** Opus estéreo a 128 kbps, em pacotes de 10 ms. Após 200 ms de silêncio total nada é enviado. O vídeo cede 168 kbps da banda estimada para o som.

**Reprodução.** A fila começa com 15 ms de margem.

- Se um pacote chega tarde demais, a margem cresce 10 ms, até 150 ms. Após 10 s sem falhas, começa a encolher.
- O tamanho é corrigido tocando 0,5% mais rápido ou mais devagar. Isso também absorve a diferença entre os relógios das duas placas de som.
- Acúmulo de mais de 80 ms é pulado, com uma transição suave.
- Até cinco pacotes perdidos em sequência são disfarçados pelo Opus.
- A saída acompanha o dispositivo padrão do Windows e tenta de novo a cada segundo se ele falhar.

**Sincronia.** O vídeo nunca espera pelo som. O som espera pelo vídeo quando está adiantado, até 200 ms. Na prática o som fica atrás; veja [PERFORMANCE](PERFORMANCE.md).
