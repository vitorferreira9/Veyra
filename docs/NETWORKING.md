# Rede

## O que funciona sem servidor próprio

| Situação | Infraestrutura externa | Estado |
|---|---|---|
| Achar salas na mesma rede | Nenhuma (mDNS) | Testado só em um computador |
| Convite, mesma rede | Nenhuma | Testado só em um computador |
| Convite, redes domésticas comuns | DHT pública do BitTorrent, só para o encontro | Testado com roteadores simulados e com a DHT real a partir de um computador |
| Convite, uma rede difícil e outra aberta | Idem | Deve funcionar; não testado |
| **Rede difícil com rede difícil** (NAT simétrico, parte dos CGNAT) | Exigiria relay | **Não funciona. O aplicativo avisa** |
| **Rede difícil com roteador restritivo** | Exigiria relay | **Não funciona. O aplicativo avisa** |
| Rede que bloqueia UDP | Exigiria relay TCP | Só salas da rede local |

Não há relay, STUN nem UPnP. O Veyra nunca mexe no roteador e nunca pede para abrir portas.

## Entrada na sala

1. O anfitrião abre a sala e gera um convite `VEYRA2.` com sua chave, os endereços locais, um segredo e a validade.
2. O participante tenta o caminho direto (rede local ou IPv6). Depois de 1,2 s, tenta também o encontro pela internet. Vale o primeiro que conectar.
3. A conexão usa QUIC, e o `iroh` confere a chave do anfitrião.
4. O anfitrião confere a senha, se houver, aplica as [regras de admissão](SECURITY.md) e, se preciso, pergunta.
5. A oferta e a resposta WebRTC passam por essa conexão, e a mídia segue direto entre os dois.

## Encontro pela internet

- **Descobrir o próprio endereço:** as respostas da DHT informam o IP e a porta de quem perguntou. Várias respostas diferentes entre si indicam uma rede difícil.
- **Trocar endereços:** cada lado publica o seu em um registro assinado da DHT, cifrado com uma chave derivada do convite. Quem não tem o convite não lê nem localiza o registro.
- **Abrir o caminho:** os dois enviam pacotes ao mesmo tempo, e cada roteador passa a aceitar o outro. Os pacotes são autenticados com o segredo do convite.
- **Usar o caminho:** sinalização e vídeo dividem a mesma porta UDP. Dentro do programa, um socket local representa a outra pessoa. O WebRTC vê esse socket como candidato `relayed`, mas nenhum terceiro participa.

A sala fica pronta para a internet em 4 a 7 s. Entrar por esse caminho levou cerca de 12 s.

As métricas informam `DirectLan` ou `DirectInternet`.

## Queda e reconexão

| Tempo sem pacotes | O que acontece |
|---|---|
| 2 s | A conexão é dada como interrompida |
| até 5 s | Se o caminho voltar, continua sem reconectar |
| 5 s | O participante refaz a conexão pela sala, sem nova aprovação |
| 17 s | O anfitrião encerra o envio àquele participante |
| 60 s de tentativas | O participante desiste e avisa |

Trocar de rede no meio da sessão ainda não foi testado.

## Firewall do Windows

O Windows pode perguntar se o Veyra tem acesso à rede. Permitir ajuda na rede local. Em tese o caminho pela internet funciona mesmo recusando, pois os dois lados enviam primeiro. **Nenhum dos dois casos foi verificado.**

## Limites atuais

- Não há limite de pessoas, a não ser o que o anfitrião definir. O limite prático é o envio da internet dele: cada pessoa em 1080p60 usa cerca de 11 Mbps. Com pouco envio, a qualidade cai.
- Há proteções contra abuso bem acima do uso esperado: 1024 caminhos abertos pela internet e 64 aberturas ao mesmo tempo.
- A caixa de entrada na DHT guarda no máximo 8 avisos. Se muita gente entrar pela internet no mesmo instante, alguns esperam ou precisam tentar de novo. Isso não foi testado.
- O convite contém IPs locais.
