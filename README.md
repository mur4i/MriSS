# DLSS6

Upscaling e geração de quadros pra qualquer janela do Windows, em Rust. Não injeta nada no jogo: captura a
janela, processa na fila de cálculo do D3D12 e mostra numa camada em tela cheia por cima. Não usa SDK de
fabricante.

## Usar

```
cargo build --release
target\release\dlss6.exe
```

1. Deixe o jogo em **janela** (ou janela sem borda), numa resolução menor que a do monitor.
2. No painel, clique no jogo e em **Escalar**, ou aperte `Ctrl+Alt+S` com o jogo em foco.
3. `Ctrl+Alt+F` liga e desliga só a geração de quadros. Os dois atalhos mudam no painel.

Fechar no X esconde o painel na bandeja; pra encerrar, use **Sair**. Cada jogo pode ter ajuste próprio, e tudo fica
salvo em `%APPDATA%\dlss6\config.json`.

Pelo terminal: `dlss6 run` usa sem painel, `dlss6 demo` abre uma janela animada de teste e `dlss6 --help` mostra o
resto.

## Medir

`dlss6 bench` compara com o gabarito: a cena de teste é calculada, então existe a imagem certa em qualquer
resolução e instante. `--image foto.png` testa o upscale com imagem sua.

RTX 4060 Laptop, saída 1920x1080 (PSNR em dB, maior é melhor):

| Upscale | Bilinear | Nítida (FSR 1) | Neural leve | Neural |
| --- | --- | --- | --- | --- |
| 720p para 1080p | 37,65 | 38,86 | 40,07 | 40,60 |
| 540p para 1080p | 34,10 | 35,58 | 37,15 | 38,33 |
| GPU (720p para 1080p) | 0,04 ms | 0,2 ms | 1,2 ms | 2,9 ms |

Em fotos reduzidas pela metade o ganho é menor: FSR 1 26,16, neural leve 26,11, neural 26,51.

| Quadro gerado (1080p) | Repetir quadro | Misturar dois | DLSS6 | GPU |
| --- | --- | --- | --- | --- |
| 30 fps | 24,03 | 26,46 | 40,52 | 2,0 ms |
| 60 fps | 27,44 | 30,87 | 44,27 | 1,8 ms |
| 120 fps | 31,26 | 35,34 | 46,26 | 1,8 ms |

A cena é sintética: serve pra comparar versões deste projeto, não pra prever nota em jogo real.

## Realismo (experimental)

Uma rede de 58 mil pesos vê o quadro em 640x360 e prevê, por região, como a cor muda pra parecer foto. Não desenha
detalhe novo. Custa cerca de 2 ms em 1080p e vem desligada. Foi treinada só com GTA V, imitando a HyPER-GAN: fica a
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

O código é [GPL-3.0](LICENSE): pode usar, mudar e distribuir, e quem distribuir uma versão modificada tem que abrir o
código dela também. De terceiros:

- EASU e RCAS: AMD FidelityFX FSR 1, MIT (`licenses/FidelityFX-FSR.txt`).
- `train/realism.py` traz a arquitetura da HyPER-GAN, MIT (`licenses/HyPER-GAN.txt`).
- `weights/light.bin` e `weights/full.bin`: treinados com imagens CC0 do Poly Haven.
- `weights/realism.bin`: treinado com quadros do conjunto [Playing for Data](https://download.visinf.tu-darmstadt.de/data/from_games/),
  liberado só pra pesquisa e educação. **Este arquivo não é pra uso comercial.**
