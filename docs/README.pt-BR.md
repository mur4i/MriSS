<a href="https://github.com/mur4i/MriSS/releases/latest/download/mriss.exe"><img alt="MriSS" src="banner.png"></a>

<p align="center">
  <a href="https://github.com/mur4i/MriSS/releases/latest/download/mriss.exe"><img alt="Baixar para Windows" src="https://img.shields.io/badge/Baixar%20para%20Windows-181a1b?style=for-the-badge&labelColor=181a1b&color=c6e05a"></a>
</p>
<p align="center">
  <img alt="Release" src="https://img.shields.io/github/v/release/mur4i/MriSS?color=c6e05a&labelColor=181a1b">
  <img alt="Build" src="https://img.shields.io/github/actions/workflow/status/mur4i/MriSS/build.yml?branch=main&labelColor=181a1b">
  <img alt="License" src="https://img.shields.io/github/license/mur4i/MriSS?color=c6e05a&labelColor=181a1b">
</p>

<p align="center"><a href="../README.md">English</a> | Português</p>

**MriSS (MRI Super Sampling)** é uma alternativa de código aberto ao DLSS, FSR, XeSS e Lossless Scaling, que funciona em jogo
que não tem nenhum deles. Você roda o jogo numa janela pequena e o MriSS preenche a tela com ele: mais nítido e com
quadros extras no meio.

- **Upscale com IA**, por uma rede neural pequena, mais FSR 1 e pixel exato.
- **Geração de quadros** até 4x.
- **Não injeta nada no jogo.** Captura a janela e desenha por cima.
- **Não depende da marca da placa.** Um `.exe` pequeno, sem instalar.

> **Beta.** Só testado numa RTX 4060 Laptop até agora. Se a sua placa é AMD ou Intel, [conta como foi](https://github.com/mur4i/MriSS/issues).

## Como usar

1. [Baixe o `mriss.exe`](https://github.com/mur4i/MriSS/releases/latest/download/mriss.exe) e abra.
2. Deixe o jogo em **janela**, numa resolução menor que a do monitor. 1280x720 é um bom começo.
3. Clique no jogo na lista e em **Escalar**, ou aperte `Ctrl+Alt+S` dentro do jogo.

`Ctrl+Alt+F` liga e desliga só a geração de quadros. Fechar no X esconde na bandeja, e **Sair** encerra. Cada jogo pode ter
ajuste próprio, salvo em `%APPDATA%\mriss\config.json`.

**Engasgou?** Limite o FPS do jogo. Sem limite, ele ocupa a placa inteira e não sobra pro MriSS.

![Painel do MriSS](panel.png)

## Upscale de perto

![Bilinear, FSR 1 e MriSS Neural, imagem ampliada em 2x](upscale.png)

*Imagem em 2x, recorte ampliado de uma foto que não foi usada no treino.*

## Comparação

| | MriSS | DLSS | FSR | XeSS | Lossless Scaling |
| --- | --- | --- | --- | --- | --- |
| Funciona sem suporte do jogo | Sim | Não | FSR 1, por outros programas | Não | Sim |
| Código aberto | GPL-3.0 | Não | Em parte | Em parte | Não |
| Usa os vetores de movimento do jogo | Não | Sim | Sim, a partir do FSR 2 | Sim | Não |

Se o jogo já tem DLSS, FSR ou XeSS, prefira o dele: eles recebem movimento e profundidade direto do jogo, e o MriSS não
enxerga isso. O MriSS é pros jogos que não têm nenhum, como os antigos e os emuladores.

## Medir

`mriss bench` compara com o gabarito: a cena de teste é calculada, então existe a imagem certa em qualquer
resolução e instante. `--image foto.png` testa o upscale com imagem sua.

RTX 4060 Laptop, saída 1920x1080 (PSNR em dB, maior é melhor):

| Upscale | Bilinear | Nítida (FSR 1) | Neural leve | Neural |
| --- | --- | --- | --- | --- |
| 720p para 1080p | 37,65 | 38,86 | 40,07 | 40,60 |
| 540p para 1080p | 34,10 | 35,58 | 37,15 | 38,33 |
| GPU (720p para 1080p) | 0,04 ms | 0,2 ms | 1,2 ms | 2,9 ms |

Em fotos reduzidas pela metade o ganho é menor: FSR 1 26,16, neural leve 26,11, neural 26,51.

| Quadro gerado (1080p) | Repetir quadro | Misturar dois | MriSS | GPU |
| --- | --- | --- | --- | --- |
| 30 fps | 24,03 | 26,46 | 40,52 | 2,0 ms |
| 60 fps | 27,44 | 30,87 | 44,27 | 1,8 ms |
| 120 fps | 31,26 | 35,34 | 46,26 | 1,8 ms |

A cena é sintética: serve pra comparar versões deste projeto, não pra prever nota em jogo real.

## Realismo (experimental)

Uma rede de 58 mil pesos vê o quadro em 640x360 e prevê, por região, como a cor muda pra parecer foto. Não desenha
detalhe novo. Custa cerca de 2 ms em 1080p e vem desligada. É
**opcional**: pra ativar, copie `extras/realism/realism.bin` pra pasta do `mriss.exe`. Foi treinada só com GTA V, imitando a HyPER-GAN: fica a
30,3 dB dela em cenas fora do treino (sem efeito, 21,5 dB). Cena muito diferente pode ficar lavada.

## Tentado e descartado

- **Somar quadros anteriores pelo fluxo óptico** (estilo TAA, sem rede treinada pra isso): de 540p pra 1080p em
  movimento caiu de 38,69 pra 37,38 dB com entrada limpa e empatou com entrada serrilhada. Refinar o fluxo não resolveu.
- **Rede que aprende o jogo enquanto você joga** (`train/adapt.py`): de 540p pra 1080p em GTA V sobe de 31,69 pra
  32,08 dB, mas aprender com fotos comuns reduzidas do mesmo jeito já dá 31,98. Quase todo o ganho vem do tipo de
  redução usado no teste, só 0,1 dB vem do jogo.
- **Fluxo óptico com passo mais fino que 3 divisões:** ganha até 0,1 dB e custa mais GPU.

## Placa lotada pelo jogo

Sem limite de FPS, o jogo enche a fila da GPU e quem roda por fora espera a vez. Por isso o processamento fica numa fila
de cálculo do D3D12, separada da fila gráfica do jogo. Na fila gráfica sobram só duas cópias: a da captura (D3D11) e a do
quadro pronto pra tela, porque o Windows não aceita outra fila escrevendo na tela.

Realismo em 1080p até ficar pronto (RTX 4060 Laptop, jogo simulado sem limite de FPS): 5,3 ms na versão D3D11 e 4,4 ms
nesta. Falta medir com jogo de verdade. A captura depende do compositor do Windows, que também disputa a placa.

`cargo test -- --ignored` testa captura e exibição de ponta a ponta numa janela pequena no canto da tela.

## Aviso do Windows

O `.exe` não tem assinatura paga, então o SmartScreen pode avisar que é um aplicativo desconhecido. O código está todo
aqui pra conferir e compilar.

## Limites

- Tela cheia exclusiva não dá pra capturar. HDR ainda não é tratado.
- Gerar quadro atrasa a imagem em cerca de meio intervalo do jogo, mais meio ciclo do monitor.
- Só vê a imagem final, sem vetores de movimento nem profundidade do jogo. Objeto que surge de trás de outro e
  padrão repetitivo girando podem falhar por um instante.
- Testado em NVIDIA. Em AMD e Intel deve rodar (só exige Direct3D 12), mas ainda não foi testado.

## Como funciona

0. `src/panel.rs` e `src/tray.rs`: painel em egui e bandeja. O motor roda em outra thread.
1. `src/capture.rs`: Windows.Graphics.Capture, só a área do jogo.
2. `shaders/flow.hlsl`: fluxo óptico em pirâmide, calculado direto no instante do quadro gerado, e interpolação.
3. `shaders/upscale.hlsl`: EASU e RCAS, portados do FidelityFX FSR 1 da AMD (MIT, em `licenses/`).
4. `shaders/neural.hlsl` e `shaders/realism.hlsl`: as redes, com pesos em `weights/` e treino em `train/`.
5. `src/gpu.rs`: fila de cálculo do D3D12 e a ponte com a captura em D3D11.
6. `src/live.rs`: relógio de fase que distribui os quadros por igual, cursor escalado e foco.

## Licenças

O código é [GPL-3.0](../LICENSE): pode usar, mudar e distribuir, e quem distribuir uma versão modificada tem que abrir o
código dela também. De terceiros:

- EASU e RCAS: AMD FidelityFX FSR 1, MIT (`licenses/FidelityFX-FSR.txt`).
- `train/realism.py` traz a arquitetura da HyPER-GAN, MIT (`extras/realism/HyPER-GAN-LICENSE.txt`).
- `weights/light.bin` e `weights/full.bin`: treinados com imagens CC0 do Poly Haven.
- `extras/realism/realism.bin`: **fora da GPL e fora do programa**. Treinado com quadros do conjunto [Playing for Data](https://download.visinf.tu-darmstadt.de/data/from_games/),
  liberado só pra pesquisa e educação. **Este arquivo não é pra uso comercial.**

DLSS é marca da NVIDIA, FSR é da AMD e XeSS é da Intel. Este projeto não tem ligação com nenhuma delas.
