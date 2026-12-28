use crate::gpu::{Gpu, Handle, Params, Shader, Tex, Weights, shader};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R10G10B10A2_UNORM;
use windows::core::Result;

struct Layer {
    shader: Shader,
    weights: Weights,
}

/// The trained 2x upscaler.
pub struct Network {
    layers: Vec<Layer>,
    features: [Handle; 2],
    pub output: Tex,
    size: [u32; 2],
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Model {
    Light,
    Full,
}

impl Network {
    pub fn new(gpu: &Gpu, size: [u32; 2], model: Model) -> Result<Self> {
        let blob: &[u8] = match model {
            Model::Light => include_bytes!("../weights/light.bin"),
            Model::Full => include_bytes!("../weights/full.bin"),
        };
        let word = |i: usize| u32::from_le_bytes(blob[i * 4..i * 4 + 4].try_into().unwrap());
        let (wide, hidden) = (word(0) as usize / 4, word(1) as usize);
        let mut rest = &blob[8..];
        let mut layers = Vec::new();
        for i in 0..hidden + 2 {
            let inputs = if i == 0 { 1 } else { wide };
            let outputs = if i == hidden + 1 { 3 } else { wide };
            let (data, tail) = rest.split_at(outputs * 9 * inputs * 64 + outputs * 16);
            rest = tail;
            let shader = match (inputs, outputs) {
                (1, 2) => shader!(gpu, "cs_conv_1_2"),
                (2, 2) => shader!(gpu, "cs_conv_2_2"),
                (2, 3) => shader!(gpu, "cs_shuffle_2_3"),
                (1, 4) => shader!(gpu, "cs_conv_1_4"),
                (4, 4) => shader!(gpu, "cs_conv_4_4"),
                (4, 3) => shader!(gpu, "cs_shuffle_4_3"),
                other => unreachable!("no shader permutation for {other:?}"),
            }?;
            layers.push(Layer { shader, weights: gpu.constants(data)? });
        }
        assert!(rest.is_empty(), "weights do not match the network shape");
        let features = || gpu.features(size[0], size[1], wide as u32);
        Ok(Self {
            layers,
            features: [features()?, features()?],
            output: gpu.texture(size[0] * 2, size[1] * 2, DXGI_FORMAT_R10G10B10A2_UNORM, 1, true)?,
            size,
        })
    }

    pub fn run(&self, gpu: &Gpu, image: &Handle) -> Result<()> {
        let params = Params { src_size: self.size, ..Default::default() };
        let last = self.layers.len() - 1;
        for (i, layer) in self.layers.iter().enumerate() {
            gpu.bind_weights(&layer.weights);
            let input = if i == 0 { image } else { &self.features[(i - 1) % 2] };
            let (slot, target) = if i == last { (1, &self.output.uav[0]) } else { (0, &self.features[i % 2]) };
            gpu.dispatch(&layer.shader, &params, [Some(input), Some(image), None], slot, target, self.size)?;
        }
        Ok(())
    }
}
