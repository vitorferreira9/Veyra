# Decisões técnicas

Versões consultadas em dezembro de 2026.

## 1. WebRTC com `str0m` 0.26

O `str0m` não cria threads nem sockets próprios. Isso permite controlar latência e filas. Ele traz estimativa de banda (GCC/TWCC), pacer, NACK/RTX e pedido de keyframe. Com `wincrypto`, usa a criptografia do Windows e dispensa NASM e CMake.

- **`webrtc-rs`:** a [versão 0.20](https://webrtc.rs/blog/2026/07/31/announcing-webrtc-v0.20.0) também ficou estável e é a alternativa mais próxima.
- **libwebrtc por FFI:** mais madura, porém pesada para compilar e manter. Não foi necessária.
- **Custo aceito:** ICE, STUN e sockets são responsabilidade nossa.

## 2. Captura com Windows Graphics Capture, direto pelo crate `windows`

WGC captura monitores e janelas com a mesma API e entrega texturas D3D11. O crate `windows-capture` foi descartado porque o código necessário é pequeno e precisamos dividir o dispositivo D3D11 com o encoder.

## 3. Codificação com Media Foundation

Uma interface alcança AMF, NVENC e Quick Sync, com o [encoder da Microsoft](https://learn.microsoft.com/en-us/windows/win32/medfound/h-264-video-encoder) como reserva em software. **Só AMD e software foram testados.** SDKs de fabricante só entram se uma medição mostrar necessidade.

## 4. H.264 High, sem B-frames

É o formato mais compatível em hardware. AV1 e HEVC ficam para a Fase 6.

## 5. Janela nativa para o vídeo

Decodificar para uma textura e apresentá-la evita cópias pela CPU e pelo IPC do Tauri.

## 6. Freio por perda acima do estimador

Em testes com banda limitada, o estimador subia de novo enquanto a fila transbordava. Com perda de 10% ou mais, um teto baseado no que foi entregue prevalece e se recupera aos poucos.

## 7. `iroh` 1.7 para identidade, descoberta e sinalização

O `iroh` cuida da chave, do mDNS e da conexão autenticada. A mídia continua no `str0m`. Um experimento com dois processos respondeu às dúvidas da Fase 1:

- **Sem infraestrutura do fornecedor:** sim. A configuração padrão usa servidores da n0. Usamos a mínima, com `RelayMode::Disabled`.
- **Descoberta local:** o mDNS encontrou o outro processo em cerca de 0,5 s, e a conexão levou cerca de 5 ms, em três de três tentativas.
- **Furo de NAT:** sem relay, o `iroh` não tem por onde coordenar o furo. A decisão 8 resolve isso.

**Custo aceito:** cerca de 338 crates na árvore e um executável de 22 MB. `libp2p` oferece mais protocolos do que precisamos e tem o mesmo limite: DCUtR também exige um relay para coordenar.

## 8. Encontro pela DHT pública, sem relay

O requisito é simples para quem usa: baixar, criar a sala e compartilhar. Isso exclui abrir portas, configurar servidores e trocar códigos nos dois sentidos.

A DHT do BitTorrent (`mainline` 8) serve de ponto de encontro. Ela não pertence ao projeto, não custa nada e ainda informa o endereço público de cada lado, o que dispensa STUN. O furo de NAT é nosso; veja [NETWORKING](NETWORKING.md).

- **Relay:** descartado. Alguém teria de mantê-lo, e o vídeo poderia passar por ele. Consequência aceita: algumas combinações de rede não conectam, e o aplicativo diz isso.
- **UPnP:** descartado. O Veyra não altera o roteador.
- **Custo aceito:** os computadores consultados na DHT veem o IP do usuário, como em qualquer torrent. O conteúdo publicado é cifrado. A tela de ajustes explica isso.

## 9. SQLite com `rusqlite`

Guarda preferências, pessoas conhecidas e confiança. O SQLite vai embutido no executável. Vídeo nunca é gravado.

## 10. No máximo duas versões do vídeo

Um encoder por participante funciona, mas o custo cresce com a sala: com quatro pessoas, o tempo de codificação subiu de 6 para 12 ms e a memória de 119 para 220 MB. Uma versão única deixaria a pior rede ditar a qualidade de todos. Duas versões limitam o custo e isolam quem está em rede lenta. Simulcast com mais versões só se justificaria em salas maiores.

## 11. Tauri 2, com o vídeo em uma janela nativa filha

A interface é React e só apresenta. O vídeo fica em uma janela Win32 filha, acima da WebView, e acompanha a posição de um elemento da página. Nada do vídeo passa pelo IPC. Como a janela cobre a página, os controles ficam fora da área do vídeo.

- **Componentes próprios em vez de `shadcn/ui`:** a interface usa botão, seletor e caixa de marcação. Não justificava as dependências. O Tailwind, o Lucide e o acesso por teclado foram mantidos.
- **Sem Zustand:** um `useReducer` guarda a sala.
- **Instalador NSIS por usuário:** não pede administrador. Tem 8 MB e não depende do Visual C++ Redistributable.

## 12. Som por processo com WASAPI

O loopback por processo permite as duas regras de que o produto precisa: só o programa da janela, ou tudo menos o Veyra. O loopback clássico captura a placa inteira e devolveria a voz e o som de quem assiste.

- **Custo aceito:** exige Windows 10 2004. Antes disso, a sala funciona sem som.

## 13. Opus com `unsafe-libopus` 0.2

É a libopus 1.3.1 convertida para Rust. Mantém o projeto sem CMake nem compilador C. O código convertido é `unsafe`, então fica atrás de um módulo pequeno que limita o tamanho dos pacotes e recusa durações inesperadas. Um teste passa 20 mil pacotes aleatórios pelo decoder.

- **`opus`:** exige a biblioteca em C.
- **Custo aceito:** correções da libopus chegam com atraso. Se isso virar problema, só `crates/audio/src/opus.rs` muda.

## 14. Fila de som própria

O WebRTC do navegador traz uma fila pronta; o `str0m`, não. A nossa é lógica pura em `crates/core/src/playout.rs`, testada com rede irregular, relógios diferentes e acúmulo.

## 15. Sala sem limite fixo de pessoas

O teto de quatro era só o que tinha sido medido. O custo de vídeo não cresce com a sala, pois há no máximo dois encoders. O que cresce é o envio: cada pessoa recebe direto do anfitrião. O aplicativo avisa isso ao lado do campo de limite, em vez de impor um número.

- **Custo aceito:** uma sala grande demais para a internet do anfitrião perde qualidade.
- **Alternativa futura:** participantes repassarem o vídeo uns aos outros. Aumenta o atraso e a complexidade.

## 16. Senha por prova, conferida pelo anfitrião

Quem entra envia uma prova lenta de calcular, ligada à chave do anfitrião e à sala. Um anfitrião falso não consegue reaproveitá-la na sala verdadeira. O `ring`, que já era usado, traz o PBKDF2.

- **PAKE (SPAKE2, OPAQUE):** impediria também que um anfitrião falso testasse senhas depois. Exigiria uma dependência criptográfica nova e pouco auditada. O convite já traz a chave do anfitrião, então o risco fica restrito a quem entra pela lista da rede local.
- **Senha misturada ao convite:** esconderia até a existência da sala, mas trocar a senha invalidaria os convites, e o erro seria "sala não encontrada" em vez de "senha incorreta".
- **Aprovação continua ligada por padrão.** Só pode ser dispensada com senha.

## 17. Só os programas marcados, em vez de "tudo menos"

A escolha de programas é uma lista do que se ouve. Um programa que a pessoa abrir depois fica de fora até ser marcado, então nada vaza por esquecimento. O padrão continua sendo o computador todo, que não exige nenhuma escolha.

- **Lista do que silenciar:** o Windows só exclui um programa por captura, e o Veyra já ocupa essa exclusão.
- **Custo aceito:** uma captura por programa e até 30 ms de espera para somá-las.

## 18. Atualização pelas releases, sem chave própria

O aplicativo consulta a API do GitHub, confere o SHA-256 e abre o mesmo instalador que as pessoas baixam. O `reqwest` já vinha com o iroh.

- **Plugin de atualização do Tauri:** exige uma chave de assinatura. Ela ficaria nos segredos do GitHub Actions, na mesma conta que publica a release, e protegeria pouco além do que o HTTPS já protege. Volta a fazer sentido com a chave guardada fora do GitHub.
- **Custo aceito:** quem invadir a conta do projeto consegue distribuir uma versão falsa.
