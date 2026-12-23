<div align="center">

<img src="docs/logo.svg" alt="Logotipo do Veyra" width="150" />

# Veyra

**Compartilhe sua tela direto do seu computador para o dos seus amigos. Sem conta, sem servidor, sem mexer no roteador.**

[Baixar](https://github.com/vitorferreira9/Veyra/releases/latest) · [Como usar](#como-usar) · [Limitações](#limitações) · [English](README.md)

</div>

<p align="center">
  <img src="docs/screenshots/watching.png" alt="Assistindo a uma janela a 62 FPS com 11 ms de atraso" width="100%" />
</p>

> [!IMPORTANT]
> O Veyra é novo. Tudo foi testado com várias cópias em **um só computador**, com redes simuladas
> e com a DHT pública real. Ainda não houve teste entre dois computadores nem entre duas redes
> reais. [Conte como foi](https://github.com/vitorferreira9/Veyra/issues/new/choose).

## Como usar

1. Baixe `Veyra-<versão>-x64-setup.exe` em [Releases](https://github.com/vitorferreira9/Veyra/releases/latest)
   e instale. Não precisa de administrador. Como o instalador ainda não tem assinatura digital, o
   Windows pode mostrar um aviso.
2. Clique em **Criar sala**. O convite já vai para a área de transferência.
3. Envie o convite e clique na tela ou janela que quer mostrar.

Quem assiste também precisa do Veyra: cola o convite, clica em **Entrar** e espera você aceitar. Na
mesma rede, a sala aparece sozinha na tela inicial.

<p align="center">
  <img src="docs/screenshots/home.png" alt="Início: criar sala ou entrar com convite" width="32%" />
  <img src="docs/screenshots/picker.png" alt="Escolhendo a janela enquanto alguém pede para entrar" width="32%" />
  <img src="docs/screenshots/host.png" alt="Compartilhando uma janela com três pessoas" width="32%" />
</p>

- **Som:** ao mostrar uma janela, as pessoas ouvem só aquele programa. Ao mostrar uma tela, ouvem
  tudo o que o computador toca, inclusive chamadas. Dá para desligar a qualquer momento.
- **Sala privada:** em **Criar com senha ou limite** você define senha, limite de pessoas e se a
  sala aparece na sua rede. As regras podem mudar com a sala aberta.
- **Quantas pessoas cabem:** não há limite fixo. Cada pessoa em 1080p60 usa cerca de 10,5 Mbps do
  seu **upload**.

## Limitações

- **Algumas redes não conectam direto**, como dois roteadores restritivos ou certas redes móveis e
  com CGNAT. Não há servidor reserva, e o Veyra avisa quando isso acontece.
- **P2P mostra o IP** de cada um aos outros da sala. O convite contém o do anfitrião: envie só a
  quem vai assistir.
- Ainda não há microfone, chat nem atualização automática.
- Não testado em Windows 10, placas NVIDIA ou Intel, acima de 1080p nem em sessões longas.

## Documentos

[Arquitetura](docs/ARCHITECTURE.md) · [Rede](docs/NETWORKING.md) · [Mídia](docs/MEDIA-PIPELINE.md) ·
[Desempenho](docs/PERFORMANCE.md) · [Segurança](docs/SECURITY.md) · [Decisões](docs/DECISIONS.md) ·
[Roteiro](docs/ROADMAP.md)

Para compilar ou contribuir, veja o [README em inglês](README.md#building-from-source) e o
[CONTRIBUTING](CONTRIBUTING.md).

Software livre sob a [GPL-3.0](LICENSE).
