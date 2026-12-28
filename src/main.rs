// GUI subsystem: a double click opens only the panel, never a console.
#![windows_subsystem = "windows"]

mod apps;
mod bench;
mod capture;
mod clock;
mod cursor;
mod gpu;
mod icon;
mod live;
mod meter;
mod neural;
mod panel;
mod pipeline;
mod realism;
mod settings;
mod tray;
mod window;

use pipeline::Mode;
use settings::{Config, Profile};
use std::error::Error;
use std::path::PathBuf;
use std::str::FromStr;
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW};
use windows::core::{HSTRING, w};

const HELP: &str = "\
MriSS (MRI Super Sampling): upscaling e geração de quadros pra qualquer janela, em qualquer placa com DirectX 12

  mriss                  abre o painel
  mriss run              usa pelo terminal: Ctrl+Alt+S escala a janela em foco
    --mode MODO          neural (padrão), neural-light, sharp, integer (pixel exato), bilinear
    --sharpness N        0.0 a 1.0, padrão 0.3
    --framegen N         1 (desligado) a 4, padrão 2
    --realism N          0.0 (desligado, padrão) a 1.0
    --title TEXTO        escala na hora a janela com TEXTO no título
    --ignore-focus       continua escalando com a janela fora de foco
    --meter              mostra o fps no canto
    --seconds N          para depois de N segundos
    --dump ARQUIVO.png   salva a última tela ao sair
  mriss demo             janela animada de teste
    --size LxA           padrão 1280x720
    --fps N              padrão 60
  mriss bench            mede qualidade e custo de GPU
    --image ARQUIVO.png  usa uma imagem sua no teste de upscale
    --out PASTA          salva as imagens do resultado
  mriss realism A.png B.png  aplica o modo Realista numa imagem
    --strength N         0.0 a 1.0, padrão 1.0
  mriss gpus             lista as placas
  mriss licenses         mostra as licenças
    --gpu N              (qualquer comando) escolhe a placa dessa lista, padrão 0";

struct Args(Vec<String>);

impl Args {
    fn flag(&mut self, name: &str) -> bool {
        let at = self.0.iter().position(|a| a == name);
        at.map(|i| self.0.remove(i)).is_some()
    }

    fn value<T: FromStr>(&mut self, name: &str) -> Result<Option<T>, String> {
        let Some(i) = self.0.iter().position(|a| a == name) else { return Ok(None) };
        self.0.remove(i);
        if i >= self.0.len() {
            return Err(format!("{name} needs a value"));
        }
        let raw = self.0.remove(i);
        raw.parse().map(Some).map_err(|_| format!("invalid value for {name}: {raw}"))
    }

    fn finish(self) -> Result<(), String> {
        if self.0.is_empty() { Ok(()) } else { Err(format!("unknown arguments: {}\n\n{HELP}", self.0.join(" "))) }
    }
}

fn start() -> Result<(), Box<dyn Error>> {
    let mut args = Args(std::env::args().skip(1).collect());
    if args.flag("--help") || args.flag("-h") {
        println!("{HELP}");
        return Ok(());
    }
    let command = if args.0.first().is_some_and(|a| !a.starts_with("--")) { args.0.remove(0) } else { "run".into() };
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)? };
    let index = args.value("--gpu")?.unwrap_or(0);

    match command.as_str() {
        "run" => {
            let mode = match args.value::<String>("--mode")?.as_deref() {
                None | Some("neural") => Mode::Neural,
                Some("sharp") => Mode::Sharp,
                Some("neural-light") => Mode::NeuralLight,
                Some("integer") => Mode::Integer,
                Some("bilinear") => Mode::Bilinear,
                Some(other) => return Err(format!("unknown mode: {other}").into()),
            };
            let default = Profile {
                mode,
                sharpness: args.value::<f32>("--sharpness")?.unwrap_or(0.3).clamp(0.0, 1.0),
                multiplier: args.value::<u32>("--framegen")?.unwrap_or(2).clamp(1, 4),
                realism: args.value::<f32>("--realism")?.unwrap_or(0.0).clamp(0.0, 1.0),
            };
            let options = live::Options {
                title: args.value("--title")?,
                ignore_focus: args.flag("--ignore-focus"),
                seconds: args.value("--seconds")?,
                dump: args.value::<PathBuf>("--dump")?,
                console: true,
            };
            let show_meter = args.flag("--meter");
            args.finish()?;
            let gpu = gpu::list_adapters()?.get(index).map(|(_, name)| name.clone());
            live::run(&live::Shared::new(Config { default, show_meter, gpu, ..Default::default() }), options)
        }
        "demo" => {
            let size = args.value::<String>("--size")?.unwrap_or("1280x720".into());
            let (w, h) = size.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))).ok_or("--size must look like 1280x720")?;
            let fps = args.value::<f64>("--fps")?.unwrap_or(60.0).clamp(1.0, 1000.0);
            args.finish()?;
            live::demo(&gpu::Gpu::new(index)?, [w, h], fps)
        }
        "bench" => {
            let (image, out) = (args.value::<PathBuf>("--image")?, args.value::<PathBuf>("--out")?);
            args.finish()?;
            bench::run(&gpu::Gpu::new(index)?, image.as_deref(), out.as_deref())
        }
        "realism" => {
            let strength = args.value::<f32>("--strength")?.unwrap_or(1.0).clamp(0.0, 1.0);
            let [input, output] = args.0.as_slice() else { return Err("uso: mriss realism ENTRADA.png SAIDA.png".into()) };
            bench::realism(&gpu::Gpu::new(index)?, input.as_ref(), output.as_ref(), strength)
        }
        // The download is a lone executable, so the notices travel inside it.
        "licenses" => {
            println!("{}\n\n{}", include_str!("../LICENSE"), include_str!("../licenses/FidelityFX-FSR.txt"));
            Ok(())
        }
        "gpus" => {
            args.finish()?;
            for (i, (_, name)) in gpu::list_adapters()?.iter().enumerate() {
                println!("{i}: {name}");
            }
            Ok(())
        }
        other => Err(format!("unknown command: {other}\n\n{HELP}").into()),
    }
}

fn open_panel() -> Result<(), Box<dyn Error>> {
    unsafe {
        // Held until the process ends; two copies would fight over the shortcuts.
        let _ = CreateMutexW(None, true, w!("mriss_panel"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            tray::show_panel();
            return Ok(());
        }
    }
    panel::run()
}

fn main() {
    if std::env::args().len() == 1 {
        if let Err(e) = open_panel() {
            unsafe { MessageBoxW(None, &HSTRING::from(format!("O MriSS não conseguiu abrir: {e}")), w!("MriSS"), MB_ICONERROR) };
            std::process::exit(1);
        }
        return;
    }
    // Fails when there is no parent console, such as when output is redirected.
    let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    if let Err(e) = start() {
        eprintln!("Erro: {e}");
        std::process::exit(1);
    }
}
