# Roteiro

## Fase 1: pesquisa — concluída

Decisões em [DECISIONS](DECISIONS.md).

## Fase 2: prova de mídia — falta o teste entre computadores

- [x] Captura de monitor e janela, com cursor
- [x] H.264 por hardware (AMD) e software
- [x] WebRTC direto, convite por texto
- [x] Decodificação e exibição por GPU
- [x] Métricas e simulação de rede ruim
- [x] 1080p60 em um computador
- [ ] **1080p60 entre dois computadores** (sem segunda máquina disponível)
- [ ] `clippy` e `rustfmt` (não instalados na máquina de desenvolvimento)

## Fase 3: P2P — implementada, testada em um computador

- [x] Identidade por dispositivo, protegida pelo Windows
- [x] Descoberta de salas por mDNS
- [x] Salas com convite, aprovação, confiança, bloqueio, remoção e revogação
- [x] Sem limite de pessoas, ou com o limite que o anfitrião definir; versão reduzida para redes lentas
- [x] Senha opcional, regras que mudam com a sala aberta e sala fora da lista da rede
- [x] Reconexão automática sem nova aprovação
- [x] Pessoas conhecidas e preferências em SQLite
- [x] Salas entre redes com NAT, sem relay e sem abrir portas (NAT simulado e DHT real)
- [ ] Troca de rede no meio da sessão
- [ ] Qualquer teste entre computadores diferentes

### Testes obrigatórios

| # | Cenário | Resultado |
|---|---|---|
| 1 | Dois computadores na mesma rede | Pendente |
| 2 | Redes diferentes | Pendente |
| 3 | NAT | Passou com dois roteadores simulados; real pendente |
| 4 | CGNAT | Pendente |
| 5 | Firewall ativo | Pendente |
| 6 | Desconexão inesperada | Passou em um computador |
| 7 | Reconexão | Passou em um computador |
| 8 | Vários viewers | Passou com 3 em um computador; com 4, só o recebimento |
| 9 | 1080p60 | Só em um computador |
| 10 | Sem encoder de hardware | Só em um computador, forçando software |

## Fase 4: aplicativo — implementada, testada em um computador

- [x] Criar sala, convite copiado sozinho, entrar por convite ou pela rede local
- [x] Escolher monitor ou janela com miniatura; trocar e parar sem fechar a sala
- [x] Vídeo dentro do aplicativo e em tela cheia
- [x] Aceitar, recusar, lembrar a resposta, remover pessoas e trocar o convite
- [x] Instalador por usuário (adiantado da Fase 7)
- [ ] Lembrar a qualidade ajustada por participante; hoje a escolha vale para a sala
- [ ] Teste em Windows 10 e em telas com escala diferente de 100%

O fluxo completo rodou com duas cópias do aplicativo instalado: criar, entrar, aceitar, compartilhar, parar, voltar, tela cheia e fechar. Também passaram convite inválido, convite trocado, recusa, remoção, janela compartilhada fechada e anfitrião encerrado à força. Senha errada e certa, sala cheia, troca de regras com gente dentro e volta de quem foi removido também passaram. A suíte tem 85 testes.

## Fase 5: recursos

- [x] Som do computador ou só do programa compartilhado, com volume para quem assiste (testado em um computador)
- [x] Escolha dos programas do mixer que são ouvidos ao compartilhar uma tela (testado em um computador)
- [ ] Som em Windows 10, fones Bluetooth e troca de dispositivo no meio da sessão
- [ ] Som de aplicativos da Microsoft Store (implementado, não testado)
- [ ] Microfone
- [ ] Contatos, histórico, chat

## Fase 6: otimização

Início em banda baixa, engasgos no limite da rede, NVIDIA e Intel, 1440p e 4K, sessões longas, AV1 e HEVC.

## Fase 7: distribuição

- [x] Atualização automática pelas releases do GitHub (testada da 0.0.9 de teste para a 0.1.0 publicada)
- [ ] Assinatura do instalador
