# MriSS

[Português](README.pt-BR.md)

### [⬇ Download mriss.exe](https://github.com/mur4i/MriSS/releases)

**MRI Super Sampling: an open-source alternative to DLSS, FSR, XeSS and Lossless Scaling for any game.** Upscaling, frame generation and recoloring for any Windows game window, written in Rust. Nothing is
injected into the game: MriSS captures its window, processes it on the GPU and shows the result in a full-screen layer on
top. No vendor SDK, so it is not tied to one brand of GPU. The interface is in Brazilian Portuguese for now.

![Bilinear, FSR 1 and MriSS Neural, 2x upscale](docs/upscale.png)

*2x upscale, enlarged crop. This picture was not used in training.*

> **Beta.** Only tested on an NVIDIA RTX 4060 Laptop. AMD and Intel should work (Direct3D 12 is all it needs), but nobody
> has tried yet: reports are welcome.

## How it compares

| | MriSS | DLSS | FSR | XeSS | Lossless Scaling |
| --- | --- | --- | --- | --- | --- |
| Works without game support | Yes | No | FSR 1 through other tools | No | Yes |
| Open source | GPL-3.0 | No | Partly | Partly | No |
| Uses the game's motion vectors | No | Yes | Yes, from FSR 2 on | Yes | No |

When a game supports DLSS, FSR or XeSS natively, prefer it: those get motion vectors and depth from the engine, which MriSS
cannot see. MriSS is for the games that have none of them, such as older titles and emulators.

## Use

Download `mriss.exe` and open it, no install needed. To build it yourself: `cargo build --release`.

1. Run the game in a **window** or borderless window, below your monitor's resolution.
2. Pick the game in the panel and click **Escalar**, or press `Ctrl+Alt+S` with the game focused.
3. `Ctrl+Alt+F` toggles frame generation only.

Closing with X hides the panel in the tray; use **Sair** to quit. `mriss --help` lists the command line options.

Windows SmartScreen may warn about an unknown app, because the executable has no paid signature.

## Measured quality

`mriss bench`, synthetic scene with a known correct answer, RTX 4060 Laptop, 1920x1080 output (PSNR in dB, higher is better):

| Upscale | Bilinear | FSR 1 | Neural light | Neural |
| --- | --- | --- | --- | --- |
| 720p to 1080p | 37.65 | 38.86 | 40.07 | 40.60 |
| 540p to 1080p | 34.10 | 35.58 | 37.15 | 38.33 |
| GPU time (720p to 1080p) | 0.04 ms | 0.2 ms | 1.2 ms | 2.9 ms |

On photos shrunk by half the gain is smaller: FSR 1 26.16, neural light 26.11, neural 26.51.

| Generated frame (1080p) | Repeat frame | Blend two | MriSS | GPU time |
| --- | --- | --- | --- | --- |
| 30 fps | 24.02 | 26.45 | 40.54 | about 2 ms |
| 60 fps | 27.43 | 30.87 | 44.24 | about 2 ms |
| 120 fps | 31.25 | 35.34 | 46.26 | about 2 ms |

The scene is synthetic: it compares methods, it does not predict scores in real games.

## Realism (experimental, optional)

A 58k-weight network looks at the frame in 640x360 and predicts, per region, how colors should change to look like a
photograph. It does not draw new detail. It was trained on GTA V only, so other scenes may look washed out. To enable it,
copy `extras/realism/realism.bin` next to `mriss.exe` and read the terms in that folder: **no commercial use**.

## Limits

- No exclusive full screen, no HDR yet.
- Frame generation delays the image by about half a game frame plus half a monitor refresh.
- It only sees the final image: no motion vectors and no depth. Objects appearing from behind others may glitch briefly.
- A game with no frame cap competes for the GPU. If output is choppy, cap the game's frame rate.

How it works, and what was tried and dropped, is in the [Portuguese README](README.pt-BR.md).

## License

The code is [GPL-3.0](LICENSE). EASU and RCAS come from AMD FidelityFX FSR 1 (MIT, in `licenses/`). `weights/` was trained
on CC0 images from Poly Haven. `extras/realism/` has its own terms and is not part of the program.

DLSS is a trademark of NVIDIA, FSR of AMD and XeSS of Intel. This project is not affiliated with any of them.
