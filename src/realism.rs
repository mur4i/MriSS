use std::path::PathBuf;
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use crate::gpu::{Gpu, Handle, Params, Shader, Tex, Weights, shader};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM;
use windows::core::Result;

const WIDE: usize = 8;
/// Dilation of each body layer; the scene vector joins after layer `SCENE_AFTER`.
const DILATION: [u32; 6] = [1, 2, 4, 8, 1, 2];
const SCENE_AFTER: usize = 3;

/// Matrices and output vec4s of the first layer, the body layers, the scene vector and the last layer.
fn shapes() -> impl Iterator<Item = (usize, usize)> {
    std::iter::once((WIDE * 16, WIDE)).chain(DILATION.map(|_| (WIDE * 9 * WIDE, WIDE))).chain([(WIDE * WIDE, WIDE), (3 * WIDE, 3)])
}

/// The weights are an optional download with their own terms, so they stay out of the GPL program.
fn weights_file() -> PathBuf {
    if cfg!(test) {
        return concat!(env!("CARGO_MANIFEST_DIR"), "/extras/realism/realism.bin").into();
    }
    std::env::current_exe().unwrap_or_default().with_file_name("realism.bin")
}

pub fn installed() -> bool {
    let expected: usize = shapes().map(|(matrices, outputs)| matrices * 64 + outputs * 16).sum();
    std::fs::metadata(weights_file()).is_ok_and(|m| m.len() == expected as u64)
}

/// Recolors the image toward the look of a photograph.
pub struct Realism {
    shrink: Shader,
    first: Shader,
    body: Shader,
    rows: Shader,
    scene_vector: Shader,
    last: Shader,
    recolor: Shader,
    /// First layer, body layers, scene vector, last layer.
    weights: Vec<Weights>,
    small: Tex,
    features: [Handle; 2],
    row_means: Handle,
    scene: Handle,
    /// This frame's recolor grid and the previous one, taking turns.
    grids: [Handle; 2],
    newest: usize,
    cells: [u32; 2],
    size: [u32; 2],
}

impl Realism {
    pub fn new(gpu: &Gpu, size: [u32; 2]) -> Result<Self> {
        // The network was trained on 360-line images.
        let cells = [(90.0 * size[0] as f32 / size[1] as f32).round().max(1.0) as u32, 90];
        if !installed() {
            return Err(windows::core::Error::new(ERROR_FILE_NOT_FOUND.into(), "Falta o arquivo realism.bin na pasta do programa."));
        }
        let data = std::fs::read(weights_file())?;
        let mut rest = &data[..];
        let mut weights = Vec::new();
        for (matrices, outputs) in shapes() {
            let (data, tail) = rest.split_at(matrices * 64 + outputs * 16);
            weights.push(gpu.constants(data)?);
            rest = tail;
        }
        let wide = WIDE as u32;
        Ok(Self {
            shrink: shader!(gpu, "cs_shrink")?,
            first: shader!(gpu, "cs_first")?,
            body: shader!(gpu, "cs_body")?,
            rows: shader!(gpu, "cs_rows")?,
            scene_vector: shader!(gpu, "cs_scene_vector")?,
            last: shader!(gpu, "cs_last")?,
            recolor: shader!(gpu, "cs_recolor")?,
            weights,
            small: gpu.texture(cells[0] * 4, cells[1] * 4, DXGI_FORMAT_R8G8B8A8_UNORM, 1, true)?,
            features: [gpu.features(cells[0], cells[1], wide)?, gpu.features(cells[0], cells[1], wide)?],
            row_means: gpu.features(1, cells[1], wide)?,
            scene: gpu.features(1, 1, wide)?,
            grids: [gpu.features(cells[0], cells[1], 3)?, gpu.features(cells[0], cells[1], 3)?],
            newest: 0,
            cells,
            size,
        })
    }

    /// `fresh` is how much of the new recolor replaces the previous one; 1 forgets the past.
    pub fn run(&mut self, gpu: &Gpu, image: &Handle, strength: f32, fresh: f32, output: &Handle) -> Result<()> {
        let base = Params { src_size: self.size, dst_size: self.cells, ..Default::default() };
        let small = Params { dst_size: self.small.size(), ..base };
        gpu.dispatch(&self.shrink, &small, [Some(image), None, None], 1, &self.small.uav[0], self.small.size())?;
        gpu.bind_weights(&self.weights[0]);
        gpu.dispatch(&self.first, &base, [Some(&self.small.srv[0]), None, None], 0, &self.features[0], self.cells)?;
        for (i, dilation) in DILATION.into_iter().enumerate() {
            let input = &self.features[i % 2];
            let params = Params { level: dilation, mode: (i == SCENE_AFTER + 1) as u32, ..base };
            gpu.bind_weights(&self.weights[1 + i]);
            gpu.dispatch(&self.body, &params, [None, Some(input), Some(&self.scene)], 0, &self.features[(i + 1) % 2], self.cells)?;
            if i == SCENE_AFTER {
                gpu.dispatch_groups(&self.rows, &base, [None, Some(&self.features[(i + 1) % 2]), None], 0, &self.row_means, [1, self.cells[1].div_ceil(8)])?;
                gpu.bind_weights(&self.weights[1 + DILATION.len()]);
                gpu.dispatch_groups(&self.scene_vector, &base, [None, Some(&self.row_means), None], 0, &self.scene, [1, 1])?;
            }
        }
        gpu.bind_weights(&self.weights[2 + DILATION.len()]);
        let old = self.newest;
        self.newest ^= 1;
        let grid = &self.grids[self.newest];
        let blend = Params { t: fresh, ..base };
        gpu.dispatch(&self.last, &blend, [None, Some(&self.features[DILATION.len() % 2]), Some(&self.grids[old])], 0, &grid, self.cells)?;
        let params = Params { sharpness: strength, ..base };
        gpu.dispatch(&self.recolor, &params, [Some(image), Some(&grid), None], 1, output, self.size)
    }
}
