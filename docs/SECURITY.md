# Segurança

## O que existe hoje

- **Identidade:** cada instalação tem uma chave Ed25519, protegida pela conta do Windows (DPAPI). Uma chave ilegível gera erro e nunca é trocada em silêncio.
- **Sinalização da sala:** usa QUIC com TLS 1.3, e cada lado prova a posse da sua chave. O convite leva a chave do anfitrião, então um impostor na rede não consegue se passar por ele.
- **Mídia:** DTLS-SRTP. As impressões digitais dos certificados viajam pela conexão já autenticada.
- **Autorização:** o código da sala não basta.
  - Desconhecidos dependem da aprovação do anfitrião. Ele só pode dispensá-la em uma sala com senha.
  - Alguém marcado como confiável e com convite válido entra sem perguntar, mas precisa da senha se houver uma.
  - Quem achou a sala pela rede local depende de aprovação, ou da senha se o anfitrião dispensou a aprovação.
  - Bloqueados recebem uma recusa genérica, que não revela o bloqueio.
  - Quem foi removido precisa de nova aprovação, mesmo sabendo a senha ou sendo confiável.
- **Senha da sala:** opcional, de 6 a 64 caracteres.
  - A senha não sai do computador de quem a digita. Pela conexão cifrada vai uma prova (PBKDF2-SHA256, 600 mil rodadas) que só vale para aquele anfitrião e aquela sala.
  - Ela não está no convite, na DHT, na rede local, nos registros nem no disco.
  - São 5 senhas erradas por minuto por identidade e 60 no total. Esgotado o limite, nem a certa entra naquele minuto.
  - Só quem tem o convite, ou vê a sala na rede local, fica sabendo que existe uma senha.
  - Trocar a senha não tira ninguém. Quem já tinha saído precisa da nova.
- **Convite:** segredo aleatório, validade e revogação. Quem já foi aprovado continua na sessão após a revogação.
- **Entrada hostil:** códigos têm limite antes e depois da descompressão. Mensagens de sinalização têm até 32 KB e validação. Nomes são limpos antes de aparecer.
- **Abuso:** até 12 pedidos por minuto por identidade, 600 por minuto no total e 128 pedidos pendentes. Quem já foi aprovado não entra nessa conta. Um pedido sem resposta expira em 2 minutos.
- **Repetição:** a oferta é criada para cada conexão, e o QUIC impede reaproveitar uma conexão gravada.
- **Encontro pela internet:** o registro na DHT é cifrado e assinado com chaves derivadas do convite. Os pacotes que abrem o caminho têm autenticação e contador, então não podem ser forjados nem repetidos.
- **Captura:** só começa quando o anfitrião escolhe uma tela. O microfone nunca é usado.
- **Som:** usa a mesma conexão cifrada do vídeo. A tela do anfitrião diz o tempo todo o que está sendo ouvido, e o som pode ser desligado ali. Com programas escolhidos, um programa novo fica de fora até ser marcado.
- **Atualização:** só por HTTPS, da release mais nova deste repositório, e só para uma versão maior que a instalada. O tamanho e o SHA-256 informados pelo GitHub são conferidos no download, e o SHA-256 de novo antes de abrir o instalador. Nada é instalado com uma sala aberta.
- **Interface:** a WebView só carrega arquivos do próprio aplicativo e só pode chamar os comandos dele.

## Limites

- **O nome é escolhido pela própria pessoa.** Ele não prova quem ela é. Confira a identificação da chave por outro canal antes de confiar.
- **O convite revela endereços IP** a quem o recebe. Um chat pode guardá-lo.
- **Participar revela IPs.** Em P2P, os dois lados conhecem o endereço um do outro.
- **Usar a DHT revela o IP público** aos computadores consultados, que são de desconhecidos, como em qualquer torrent. Eles não veem o convite, os nomes nem o vídeo.
- **Salas do aplicativo aparecem na rede local.** Qualquer aparelho da mesma rede vê o nome da sala, que inclui o nome do anfitrião, e a chave pública dele. Entrar continua exigindo aprovação ou senha. Dá para esconder a sala nas regras dela.
- **Uma senha curta ou comum pode ser adivinhada** por quem tem o convite e insiste por muito tempo. Um anfitrião falso, anunciado na rede local, também pode receber a prova e testar senhas contra ela no próprio computador. Use uma senha longa e prefira entrar por convite.
- **Compartilhar uma tela com som envia tudo o que o computador toca**, inclusive chamadas e notificações. O som vem ligado por padrão. Para limitar, escolha os programas, compartilhe só a janela ou desligue o som.
- **DPAPI não protege contra programas** que já rodam na mesma conta do Windows.
- **O limite por identidade pode ser contornado** criando chaves novas. O limite total ainda vale, mas um atacante pode ocupá-lo e impedir entradas novas. Trocar o convite e esconder a sala o deixam de fora.
- O modo manual (`host` e `view`) não usa a identidade: a confiança depende do canal em que os códigos são trocados.
- **O instalador não é assinado.** O Windows pode alertar, e quem baixa não tem como conferir a origem.
- **A atualização confia no GitHub e na conta do projeto.** O SHA-256 vem do mesmo lugar que o arquivo: detecta download corrompido ou trocado no disco, não uma release publicada por um invasor. Quem preferir pode desligar a atualização automática em Ajustes.
- **Procurar atualização mostra ao GitHub** o seu IP e a versão instalada, uma vez por hora com o Veyra aberto.
- `--test-accept-all` aceita qualquer pessoa e existe só para os testes automáticos.
- Não houve auditoria externa.
