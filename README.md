<a href="https://github.com/mur4i/MriSS/releases/latest/download/mriss.exe"><img alt="MriSS: sharper image and more frames in any Windows game" src="docs/banner.png"></a>

<p align="center">
  <a href="https://github.com/mur4i/MriSS/releases/latest/download/mriss.exe"><img alt="Download for Windows" src="https://img.shields.io/badge/Download%20for%20Windows-181a1b?style=for-the-badge&labelColor=181a1b&color=c6e05a"></a>
</p>
<p align="center">
  <img alt="Release" src="https://img.shields.io/github/v/release/mur4i/MriSS?color=c6e05a&labelColor=181a1b">
  <img alt="Build" src="https://img.shields.io/github/actions/workflow/status/mur4i/MriSS/build.yml?branch=main&labelColor=181a1b">
  <img alt="License" src="https://img.shields.io/github/license/mur4i/MriSS?color=c6e05a&labelColor=181a1b">
</p>

<p align="center">English | <a href="docs/README.pt-BR.md">Português</a></p>

**MriSS (MRI Super Sampling)** is an open-source alternative to DLSS, FSR, XeSS and Lossless Scaling that works on games
which support none of them. Run the game in a small window and MriSS fills the screen with it: sharper, and with extra
frames in between.

- **AI upscaling** with a small neural network, plus FSR 1 and pixel-perfect scaling.
- **Frame generation** up to 4x.
- **Nothing injected into the game.** It captures the window and draws on top.
- **Not tied to a GPU brand.** One small `.exe`, no install.

> **Beta.** Only tested on an NVIDIA RTX 4060 Laptop so far. If you have AMD or Intel, [tell us how it went](https://github.com/mur4i/MriSS/issues).

## How to use

1. [Download `mriss.exe`](https://github.com/mur4i/MriSS/releases/latest/download/mriss.exe) and open it.
2. Put the game in a **window**, below your monitor's resolution. 1280x720 is a good start.
3. Pick the game in the list and click **Escalar** (scale), or press `Ctrl+Alt+S` inside the game.

`Ctrl+Alt+F` toggles only frame generation. The interface is in Brazilian Portuguese for now. Windows may warn about an
unknown app, because the executable has no paid signature.

**Choppy?** Cap the game's frame rate. A game running uncapped takes the whole GPU and leaves nothing for MriSS.

## Upscaling up close

![Bilinear, FSR 1 and MriSS Neural, 2x upscale](docs/upscale.png)

*2x upscale, enlarged crop of a picture that was not used in training.*

## How it compares

| | MriSS | DLSS | FSR | XeSS | Lossless Scaling |
| --- | --- | --- | --- | --- | --- |
| Works without game support | Yes | No | FSR 1 through other tools | No | Yes |
| Open source | GPL-3.0 | No | Partly | Partly | No |
| Uses the game's motion vectors | No | Yes | Yes, from FSR 2 on | Yes | No |

When a game supports DLSS, FSR or XeSS natively, prefer it: those get motion vectors and depth from the engine, which MriSS
cannot see. MriSS is for the games that have none of them, such as older titles and emulators.

<details>
<summary><b>Measured quality and GPU cost</b></summary>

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

</details>

<details>
<summary><b>Realism mode (experimental, optional)</b></summary>

A 58k-weight network looks at the frame in 640x360 and predicts, per region, how colors should change to look like a
photograph. It does not draw new detail. It was trained on GTA V only, so other scenes may look washed out. To enable it,
copy `extras/realism/realism.bin` next to `mriss.exe` and read the terms in that folder: **no commercial use**.

</details>

<details>
<summary><b>Known limits</b></summary>

- No exclusive full screen, no HDR yet.
- Frame generation delays the image by about half a game frame plus half a monitor refresh.
- It only sees the final image: no motion vectors and no depth. Objects appearing from behind others may glitch briefly.
- A game with no frame cap competes for the GPU. If output is choppy, cap the game's frame rate.

</details>

<details>
<summary><b>Build from source</b></summary>

```
cargo build --release
```

The result is `target\release\mriss.exe`. `mriss --help` lists the command line options and `mriss bench` measures quality
and speed. How it works, and what was tried and dropped, is in the [Portuguese README](docs/README.pt-BR.md).

</details>

## License

The code is [GPL-3.0](LICENSE). EASU and RCAS come from AMD FidelityFX FSR 1 (MIT, in `licenses/`). `weights/` was trained
on CC0 images from Poly Haven. `extras/realism/` has its own terms and is not part of the program.

DLSS is a trademark of NVIDIA, FSR of AMD and XeSS of Intel. This project is not affiliated with any of them.
