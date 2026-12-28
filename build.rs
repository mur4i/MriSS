use std::{env, fs, path::PathBuf};
use windows::Win32::Graphics::Direct3D::Fxc::*;
use windows::core::{PCSTR, s};

#[path = "src/icon.rs"]
mod icon;

/// (file, entry point, network vec4s in and out); permutations of one entry get a suffix.
const NETWORK: &[(&str, u32, u32)] = &[
    ("cs_conv", 1, 2),
    ("cs_conv", 2, 2),
    ("cs_shuffle", 2, 3),
    ("cs_conv", 1, 4),
    ("cs_conv", 4, 4),
    ("cs_shuffle", 4, 3),
];

/// Stages of the realism network that need their own weight layout.
const REALISM: &[(&str, &str)] = &[("cs_first", "STAGE_FIRST"), ("cs_body", "STAGE_BODY"), ("cs_scene_vector", "STAGE_SCENE"), ("cs_last", "STAGE_LAST")];

const SHADERS: &[(&str, &str)] = &[
    ("upscale", "cs_easu"),
    ("upscale", "cs_present"),
    ("upscale", "cs_resample"),
    ("flow", "cs_luma"),
    ("flow", "cs_downsample"),
    ("flow", "cs_flow"),
    ("flow", "cs_filter"),
    ("flow", "cs_interpolate"),
    ("realism", "cs_shrink"),
    ("realism", "cs_rows"),
    ("realism", "cs_recolor"),
    ("scene", "cs_scene"),
];

fn main() {
    println!("cargo:rerun-if-changed=shaders");
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    println!("cargo:rerun-if-changed=src/icon.rs");
    let sizes = [16u32, 32, 48, 256];
    let images: Vec<Vec<u8>> = sizes.iter().map(|&s| icon::dib(s)).collect();
    let mut ico = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut offset = 6 + 16 * sizes.len();
    for (size, image) in sizes.iter().zip(&images) {
        // 256 is stored as 0.
        ico.extend_from_slice(&[*size as u8, *size as u8, 0, 0, 1, 0, 32, 0]);
        ico.extend_from_slice(&(image.len() as u32).to_le_bytes());
        ico.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += image.len();
    }
    ico.extend(images.concat());
    let ico_path = out.join("dlss6.ico");
    fs::write(&ico_path, ico).unwrap();
    winresource::WindowsResource::new().set_icon(ico_path.to_str().unwrap()).compile().unwrap();

    let common = fs::read_to_string("shaders/common.hlsli").unwrap();
    let network = NETWORK.iter().map(|&(entry, i, o)| ("neural", entry, format!("{entry}_{i}_{o}"), format!("#define IN4 {i}\n#define OUT4 {o}\n")));
    let realism = REALISM.iter().map(|&(entry, stage)| ("realism", entry, entry.to_string(), format!("#define {stage}\n")));
    let plain = SHADERS.iter().map(|&(file, entry)| (file, entry, entry.to_string(), String::new()));
    for (file, entry, output, defines) in plain.chain(network).chain(realism) {
        let source = fs::read_to_string(format!("shaders/{file}.hlsl")).unwrap();
        let source = source.replace("#include \"common.hlsli\"", &format!("{defines}#line 1 \"common.hlsli\"\n{common}\n#line 1 \"{file}.hlsl\""));
        let name = format!("{entry}\0");
        let (mut code, mut errors) = (None, None);
        let result = unsafe {
            D3DCompile(
                source.as_ptr().cast(),
                source.len(),
                PCSTR::null(),
                None,
                None,
                PCSTR(name.as_ptr()),
                s!("cs_5_0"),
                D3DCOMPILE_OPTIMIZATION_LEVEL3,
                0,
                &mut code,
                Some(&mut errors),
            )
        };
        if let Err(e) = result {
            let text = errors.map(|b| unsafe {
                String::from_utf8_lossy(std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize())).to_string()
            });
            panic!("{file}.hlsl {entry}: {e}\n{}", text.unwrap_or_default());
        }
        let blob = code.unwrap();
        let bytes = unsafe { std::slice::from_raw_parts(blob.GetBufferPointer() as *const u8, blob.GetBufferSize()) };
        fs::write(out.join(format!("{output}.cso")), bytes).unwrap();
    }
}
