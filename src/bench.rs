use crate::gpu::{Gpu, GpuTimer, Params, Tex, shader};
use crate::pipeline::{FrameGen, Mode, Upscaler};
use std::error::Error;
use std::path::Path;
use windows::Win32::Graphics::Dxgi::Common::*;

type Res<T> = Result<T, Box<dyn Error>>;

pub struct Scene {
    shader: crate::gpu::Shader,
}

impl Scene {
    pub fn new(gpu: &Gpu) -> windows::core::Result<Self> {
        Ok(Self { shader: shader!(gpu, "cs_scene")? })
    }

    pub fn draw(&self, gpu: &Gpu, uav: &crate::gpu::Handle, size: [u32; 2], t: f32) -> windows::core::Result<()> {
        gpu.dispatch(&self.shader, &Params { dst_size: size, t, ..Default::default() }, [None; 3], 0, uav, size)
    }

    fn render(&self, gpu: &Gpu, size: [u32; 2], t: f32) -> windows::core::Result<Tex> {
        let tex = gpu.texture(size[0], size[1], DXGI_FORMAT_R8G8B8A8_UNORM, 1, true)?;
        self.draw(gpu, &tex.uav[0], size, t)?;
        Ok(tex)
    }
}

fn psnr(a: &[u8], b: &[u8]) -> f64 {
    let (mut sum, mut n) = (0f64, 0f64);
    for (x, y) in a.chunks_exact(4).zip(b.chunks_exact(4)) {
        for c in 0..3 {
            sum += (x[c] as f64 - y[c] as f64).powi(2);
            n += 1.0;
        }
    }
    if sum == 0.0 { f64::INFINITY } else { 10.0 * (255.0 * 255.0 / (sum / n)).log10() }
}

/// Mean SSIM on luma over 8x8 windows with stride 4.
fn ssim(a: &[u8], b: &[u8], width: usize) -> f64 {
    let luma = |v: &[u8]| -> Vec<f64> { v.chunks_exact(4).map(|p| 0.299 * p[0] as f64 + 0.587 * p[1] as f64 + 0.114 * p[2] as f64).collect() };
    let (a, b) = (luma(a), luma(b));
    let height = a.len() / width;
    let (c1, c2) = (6.5025, 58.5225);
    let (mut total, mut n) = (0.0, 0.0);
    for y in (0..height.saturating_sub(7)).step_by(4) {
        for x in (0..width.saturating_sub(7)).step_by(4) {
            let (mut sa, mut sb, mut saa, mut sbb, mut sab) = (0.0, 0.0, 0.0, 0.0, 0.0);
            for j in 0..8 {
                for i in 0..8 {
                    let (p, q) = (a[(y + j) * width + x + i], b[(y + j) * width + x + i]);
                    sa += p;
                    sb += q;
                    saa += p * p;
                    sbb += q * q;
                    sab += p * q;
                }
            }
            let (ma, mb) = (sa / 64.0, sb / 64.0);
            let (va, vb, cov) = (saa / 64.0 - ma * ma, sbb / 64.0 - mb * mb, sab / 64.0 - ma * mb);
            total += (2.0 * ma * mb + c1) * (2.0 * cov + c2) / ((ma * ma + mb * mb + c1) * (va + vb + c2));
            n += 1.0;
        }
    }
    total / n
}

pub fn save_png(path: &Path, rgba: &[u8], width: u32, height: u32) -> Res<()> {
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(path)?), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header()?.write_image_data(rgba)?;
    Ok(())
}

fn load_png(path: &Path) -> Res<(Vec<u8>, u32, u32)> {
    let mut decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path)?));
    decoder.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
    let mut reader = decoder.read_info()?;
    let mut buf = vec![0; reader.output_buffer_size().ok_or("png too large")?];
    let info = reader.next_frame(&mut buf)?;
    buf.truncate(info.buffer_size());
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::GrayscaleAlpha => buf.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        other => return Err(format!("unsupported png color type {other:?}").into()),
    };
    Ok((rgba, info.width, info.height))
}

fn halve(rgba: &[u8], width: usize, height: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len() / 4);
    for y in 0..height / 2 {
        for x in 0..width / 2 {
            for c in 0..4 {
                let at = |dx: usize, dy: usize| rgba[((y * 2 + dy) * width + x * 2 + dx) * 4 + c] as u32;
                out.push(((at(0, 0) + at(1, 0) + at(0, 1) + at(1, 1) + 2) / 4) as u8);
            }
        }
    }
    out
}

/// Median GPU milliseconds of `work`, which is warmed up first.
fn measure(gpu: &Gpu, mut work: impl FnMut() -> windows::core::Result<()>) -> windows::core::Result<f64> {
    let mut timer = GpuTimer::new(gpu)?;
    let mut samples = Vec::new();
    for i in 0..60 {
        timer.begin(gpu);
        work()?;
        timer.end(gpu);
        let ms = timer.wait(gpu);
        if i >= 20 && ms.is_finite() {
            samples.push(ms);
        }
    }
    samples.sort_by(f64::total_cmp);
    Ok(samples.get(samples.len() / 2).copied().unwrap_or(f64::NAN))
}

fn bench_upscale(gpu: &Gpu, label: &str, input: &Tex, truth: &[u8], out_size: [u32; 2], dump: Option<&Path>) -> Res<()> {
    println!("\nUpscale {label}: {}x{} -> {}x{}", input.width, input.height, out_size[0], out_size[1]);
    println!("  {:<18}{:>9}{:>9}{:>10}", "method", "PSNR dB", "SSIM", "GPU ms");
    let out = gpu.texture(out_size[0], out_size[1], DXGI_FORMAT_R8G8B8A8_UNORM, 1, true)?;
    for (name, mode, sharpness) in [
        ("bilinear", Mode::Bilinear, 0.0),
        ("fsr1 s=0.0", Mode::Sharp, 0.0),
        ("fsr1 s=0.3", Mode::Sharp, 0.3),
        ("neural light", Mode::NeuralLight, 0.0),
        ("neural", Mode::Neural, 0.0),
        ("neural s=0.3", Mode::Neural, 0.3),
    ] {
        let up = Upscaler::new(gpu, input.size(), out_size, mode, sharpness)?;
        let ms = measure(gpu, || up.run(gpu, &input.srv[0], &out.uav[0], None, None))?;
        let pixels = gpu.read(&out.raw)?;
        println!("  {name:<18}{:>9.2}{:>9.4}{ms:>10.3}", psnr(&pixels, truth), ssim(&pixels, truth, out_size[0] as usize));
        if let Some(dir) = dump {
            save_png(&dir.join(format!("upscale_{}.png", name.replace(' ', "_"))), &pixels, out_size[0], out_size[1])?;
        }
    }
    Ok(())
}

/// Applies the realism network to one picture.
pub fn realism(gpu: &Gpu, input: &Path, output: &Path, strength: f32) -> Res<()> {
    let (rgba, w, h) = load_png(input)?;
    let tex = gpu.texture(w, h, DXGI_FORMAT_R8G8B8A8_UNORM, 1, false)?;
    gpu.upload(&tex, &rgba)?;
    let out = gpu.texture(w, h, DXGI_FORMAT_R8G8B8A8_UNORM, 1, true)?;
    let mut realism = crate::realism::Realism::new(gpu, [w, h])?;
    let ms = measure(gpu, || realism.run(gpu, &tex.srv[0], strength, 1.0, &out.uav[0]))?;
    let mut waits = Vec::new();
    for _ in 0..90 {
        std::thread::sleep(std::time::Duration::from_millis(9));
        let start = std::time::Instant::now();
        realism.run(gpu, &tex.srv[0], strength, 1.0, &out.uav[0])?;
        gpu.wait_for(gpu.flush()?)?;
        waits.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    waits.sort_by(f64::total_cmp);
    let (wait, worst) = (waits[45], waits[85]);
    save_png(output, &gpu.read(&out.raw)?, w, h)?;
    println!("{w}x{h}: {ms:.2} ms de GPU, {wait:.1} ms até ficar pronto, p95 {worst:.1}");
    Ok(())
}

pub fn run(gpu: &Gpu, image: Option<&Path>, dump: Option<&Path>) -> Res<()> {
    println!("GPU: {}", gpu.name);
    if let Some(dir) = dump {
        std::fs::create_dir_all(dir)?;
    }
    if let Some(path) = image {
        let (rgba, w, h) = load_png(path)?;
        let (w2, h2) = (w / 2 * 2, h / 2 * 2);
        let truth: Vec<u8> = rgba.chunks_exact(w as usize * 4).take(h2 as usize).flat_map(|r| r[..w2 as usize * 4].iter().copied()).collect();
        let input = gpu.texture(w2 / 2, h2 / 2, DXGI_FORMAT_R8G8B8A8_UNORM, 1, false)?;
        gpu.upload(&input, &halve(&truth, w2 as usize, h2 as usize))?;
        return bench_upscale(gpu, "image", &input, &truth, [w2, h2], dump);
    }

    let scene = Scene::new(gpu)?;
    let truth = gpu.read(&scene.render(gpu, [1920, 1080], 3.0)?.raw)?;
    bench_upscale(gpu, "scene", &scene.render(gpu, [1280, 720], 3.0)?, &truth, [1920, 1080], dump)?;
    bench_upscale(gpu, "scene", &scene.render(gpu, [960, 540], 3.0)?, &truth, [1920, 1080], None)?;

    let size = [1920, 1080];
    println!("\nFrame generation at {}x{}, average of 8 moments, against the true in-between frame", size[0], size[1]);
    println!("  {:<12}{:>12}{:>12}{:>12}{:>12}{:>12}{:>10}", "source fps", "repeat dB", "blend dB", "mriss dB", "blend SSIM", "mriss SSIM", "GPU ms");
    for fps in [30.0f32, 60.0, 120.0] {
        let mut fg = FrameGen::new(gpu, size)?;
        let mut acc = [0f64; 5];
        let mut ms = 0.0;
        for i in 0..8 {
            let start = 1.0 + i as f32 * 1.37;
            let a = scene.render(gpu, size, start)?;
            let b = scene.render(gpu, size, start + 1.0 / fps)?;
            let truth = gpu.read(&scene.render(gpu, size, start + 0.5 / fps)?.raw)?;
            fg.push(gpu, &a.srv[0])?;
            fg.push(gpu, &b.srv[0])?;
            fg.generate(gpu, &a.srv[0], &b.srv[0], 0.5)?;
            let (pa, pb, out) = (gpu.read(&a.raw)?, gpu.read(&b.raw)?, gpu.read(&fg.output.raw)?);
            let blend: Vec<u8> = pa.iter().zip(&pb).map(|(x, y)| (*x as u16 + *y as u16).div_ceil(2) as u8).collect();
            let w = size[0] as usize;
            for (slot, v) in acc.iter_mut().zip([psnr(&pa, &truth), psnr(&blend, &truth), psnr(&out, &truth), ssim(&blend, &truth, w), ssim(&out, &truth, w)]) {
                *slot += v / 8.0;
            }
            if i == 0 {
                ms = measure(gpu, || {
                    fg.push(gpu, &a.srv[0])?;
                    fg.push(gpu, &b.srv[0])?;
                    fg.generate(gpu, &a.srv[0], &b.srv[0], 0.5)
                })?;
                if let (Some(dir), true) = (dump, fps == 30.0) {
                    save_png(&dir.join("framegen_mriss.png"), &out, size[0], size[1])?;
                    save_png(&dir.join("framegen_blend.png"), &blend, size[0], size[1])?;
                    save_png(&dir.join("framegen_truth.png"), &truth, size[0], size[1])?;
                }
            }
        }
        println!("  {fps:<12}{:>12.2}{:>12.2}{:>12.2}{:>12.4}{:>12.4}{ms:>10.3}", acc[0], acc[1], acc[2], acc[3], acc[4]);
    }
    Ok(())
}
