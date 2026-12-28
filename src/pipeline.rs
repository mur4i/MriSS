use crate::gpu::{Gpu, Handle, Params, Shader, Tex, shader};
use crate::neural::{Model, Network};
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Result;

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Neural,
    NeuralLight,
    Sharp,
    Integer,
    Bilinear,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct View {
    pub off: [i32; 2],
    pub size: [u32; 2],
}

/// Largest centered rectangle that keeps the source aspect ratio.
pub fn fit_view(src: [u32; 2], dst: [u32; 2], mode: Mode) -> View {
    let ratio = (dst[0] as f64 / src[0] as f64).min(dst[1] as f64 / src[1] as f64);
    let ratio = if mode == Mode::Integer && ratio >= 1.0 { ratio.floor() } else { ratio };
    let size = [0, 1].map(|i| ((src[i] as f64 * ratio).round() as u32).clamp(1, dst[i]));
    View { off: [0, 1].map(|i| (dst[i] - size[i]) as i32 / 2), size }
}

pub struct CursorSprite<'a> {
    pub srv: &'a Handle,
    pub pos: [f32; 2],
    pub size: [f32; 2],
}

pub struct Upscaler {
    network: Option<Network>,
    resample: Shader,
    easu: Shader,
    present: Shader,
    scaled: Option<Tex>,
    pub mode: Mode,
    pub sharpness: f32,
    pub view: View,
    src: [u32; 2],
    dst: [u32; 2],
}

impl Upscaler {
    pub fn new(gpu: &Gpu, src: [u32; 2], dst: [u32; 2], mode: Mode, sharpness: f32) -> Result<Self> {
        let view = fit_view(src, dst, mode);
        let enlarges = view.size[0] > src[0];
        let network = match mode {
            Mode::Neural if enlarges => Some(Network::new(gpu, src, Model::Full)?),
            Mode::NeuralLight if enlarges => Some(Network::new(gpu, src, Model::Light)?),
            _ => None,
        };
        let filtered = !matches!(mode, Mode::Integer | Mode::Bilinear) && view.size != src;
        let doubled = network.as_ref().is_some_and(|n| n.output.size() == view.size);
        let scaled = if filtered && !doubled {
            Some(gpu.texture(view.size[0], view.size[1], DXGI_FORMAT_R10G10B10A2_UNORM, 1, true)?)
        } else {
            None
        };
        // Native size and integer scaling stay bit exact.
        let sharpness = if filtered { sharpness } else { 0.0 };
        Ok(Self { network, resample: shader!(gpu, "cs_resample")?, easu: shader!(gpu, "cs_easu")?, present: shader!(gpu, "cs_present")?, scaled, mode, sharpness, view, src, dst })
    }

    pub fn run(&self, gpu: &Gpu, input: &Handle, output: &Handle, cursor: Option<CursorSprite>, meter: Option<&Tex>) -> Result<()> {
        let mut params = Params {
            src_size: self.src,
            dst_size: self.dst,
            view_off: self.view.off,
            view_size: self.view.size,
            sharpness: self.sharpness,
            ..Default::default()
        };
        let mut source = input;
        let mut pass = &self.easu;
        if let Some(network) = &self.network {
            network.run(gpu, input)?;
            source = &network.output.srv[0];
            params.src_size = network.output.size();
            // Past 2x the network image still has to grow, which is EASU's job.
            if self.view.size[0] <= params.src_size[0] {
                pass = &self.resample;
            }
        }
        if let Some(scaled) = &self.scaled {
            gpu.dispatch(pass, &params, [Some(source), None, None], 0, &scaled.uav[0], self.view.size)?;
            source = &scaled.srv[0];
        } else if self.network.is_none() && self.view.size != self.src {
            params.mode = if self.mode == Mode::Integer { 1 } else { 2 };
        }
        if let Some(c) = &cursor {
            params.cursor_pos = c.pos;
            params.cursor_size = c.size;
        }
        if let Some(m) = meter {
            params.meter_pos = [16.0, 16.0];
            params.meter_size = m.size().map(|s| s as f32);
        }
        gpu.dispatch(&self.present, &params, [Some(source), cursor.map(|c| c.srv), meter.map(|m| &m.srv[0])], 0, output, self.dst)
    }
}

pub struct FrameGen {
    luma_pass: Shader,
    downsample: Shader,
    flow_pass: Shader,
    filter: Shader,
    interpolate: Shader,
    luma: [Tex; 2],
    flow: Vec<Tex>,
    smooth: Tex,
    pub output: Tex,
    size: [u32; 2],
    newest: usize,
}

impl FrameGen {
    pub fn new(gpu: &Gpu, size: [u32; 2]) -> Result<Self> {
        let half = size.map(|s| s.div_ceil(2).max(1));
        let mut levels = 1;
        while levels < 6 && half[0].min(half[1]) >> levels >= 24 {
            levels += 1;
        }
        let luma = || gpu.texture(half[0], half[1], DXGI_FORMAT_R8_UNORM, levels, true);
        let mut flow = Vec::new();
        for level in 0..levels {
            let dims = half.map(|s| (s >> level).div_ceil(2).max(1));
            flow.push(gpu.texture(dims[0], dims[1], DXGI_FORMAT_R16G16_FLOAT, 1, true)?);
        }
        Ok(Self {
            luma_pass: shader!(gpu, "cs_luma")?,
            downsample: shader!(gpu, "cs_downsample")?,
            flow_pass: shader!(gpu, "cs_flow")?,
            filter: shader!(gpu, "cs_filter")?,
            interpolate: shader!(gpu, "cs_interpolate")?,
            luma: [luma()?, luma()?],
            smooth: gpu.texture(flow[0].width, flow[0].height, DXGI_FORMAT_R16G16_FLOAT, 1, true)?,
            flow,
            output: gpu.texture(size[0], size[1], DXGI_FORMAT_R8G8B8A8_UNORM, 1, true)?,
            size,
            newest: 0,
        })
    }

    /// Builds the luma pyramid of a new real frame. Call once per frame, in order.
    pub fn push(&mut self, gpu: &Gpu, frame: &Handle) -> Result<()> {
        self.newest ^= 1;
        let luma = &self.luma[self.newest];
        let params = Params { src_size: self.size, ..Default::default() };
        gpu.dispatch(&self.luma_pass, &params, [Some(frame), None, None], 1, &luma.uav[0], luma.size())?;
        for mip in 1..luma.uav.len() {
            let size = luma.size().map(|s| (s >> mip).max(1));
            gpu.dispatch(&self.downsample, &params, [Some(&luma.srv[mip - 1]), None, None], 1, &luma.uav[mip], size)?;
        }
        Ok(())
    }

    /// Synthesizes the frame at instant `t` (0..1) between the last two pushed frames into `output`.
    pub fn generate(&self, gpu: &Gpu, prev: &Handle, cur: &Handle, t: f32) -> Result<()> {
        self.estimate(gpu, t)?;
        let params = Params { src_size: self.size, t, ..Default::default() };
        gpu.dispatch(&self.interpolate, &params, [Some(prev), Some(cur), Some(&self.smooth.srv[0])], 0, &self.output.uav[0], self.size)
    }

    fn estimate(&self, gpu: &Gpu, t: f32) -> Result<()> {
        let (luma_prev, luma_cur) = (&self.luma[self.newest ^ 1], &self.luma[self.newest]);
        let last = self.flow.len() - 1;
        for level in (0..=last).rev() {
            let mode = (level == last) as u32 | ((level == 0) as u32) << 1;
            let params = Params { src_size: self.size, t, level: level as u32, mode, ..Default::default() };
            let coarse = self.flow.get(level + 1).map(|f| &f.srv[0]);
            let srvs = [Some(&luma_prev.srv[level]), Some(&luma_cur.srv[level]), coarse];
            gpu.dispatch(&self.flow_pass, &params, srvs, 2, &self.flow[level].uav[0], self.flow[level].size())?;
        }
        let params = Params { src_size: self.size, t, ..Default::default() };
        gpu.dispatch(&self.filter, &params, [None, None, Some(&self.flow[0].srv[0])], 2, &self.smooth.uav[0], self.smooth.size())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_keeps_aspect_and_centers() {
        assert_eq!(fit_view([1280, 720], [1920, 1200], Mode::Sharp), View { off: [0, 60], size: [1920, 1080] });
        assert_eq!(fit_view([1920, 1200], [1920, 1200], Mode::Sharp), View { off: [0, 0], size: [1920, 1200] });
    }

    #[test]
    fn integer_mode_uses_whole_factor() {
        assert_eq!(fit_view([640, 360], [1920, 1200], Mode::Integer), View { off: [0, 60], size: [1920, 1080] });
        assert_eq!(fit_view([800, 600], [1920, 1200], Mode::Integer), View { off: [160, 0], size: [1600, 1200] });
    }

    #[test]
    fn oversized_source_shrinks_to_fit() {
        assert_eq!(fit_view([3840, 2160], [1920, 1080], Mode::Integer).size, [1920, 1080]);
    }
}
