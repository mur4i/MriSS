use crate::capture::{Capture, Frame, client_offset, client_rect};
use crate::clock::{SECOND, Timer, now};
use crate::cursor::Cursor;
use crate::gpu::{Gpu, GpuTimer, Handle, Tex, list_adapters};
use crate::pipeline::{CursorSprite, FrameGen, Upscaler};
use crate::realism::Realism;
use crate::settings::{Config, Hotkey, Profile};
use crate::window::{Surface, find_by_title, pump};
use std::collections::VecDeque;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Console::SetConsoleCtrlHandler;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

type Res<T> = Result<T, Box<dyn std::error::Error>>;

static QUIT: AtomicBool = AtomicBool::new(false);

/// Command line extras; the panel leaves them all at default.
#[derive(Default)]
pub struct Options {
    pub title: Option<String>,
    pub ignore_focus: bool,
    pub seconds: Option<f64>,
    pub dump: Option<PathBuf>,
    pub console: bool,
}

pub enum Command {
    Start(isize),
    Stop,
}

#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub enum State {
    #[default]
    Idle,
    Running,
    Paused,
}

#[derive(Clone, Default)]
pub struct Status {
    pub state: State,
    pub exe: String,
    pub source_fps: f64,
    pub output_fps: f64,
    pub gpu_ms: f64,
    pub src: [u32; 2],
    pub out: [u32; 2],
    pub refresh_hz: u32,
    pub generating: bool,
    pub gpu: String,
    pub message: Option<String>,
}

/// Everything the panel and the engine thread exchange.
#[derive(Default)]
pub struct Shared {
    config: Mutex<Config>,
    version: AtomicU64,
    commands: Mutex<Vec<Command>>,
    status: Mutex<Status>,
    pub quit: AtomicBool,
    pub done: AtomicBool,
    /// Set while the panel is reading a new shortcut, so the old one does not fire.
    pub capturing: AtomicBool,
}

impl Shared {
    pub fn new(config: Config) -> Self {
        Self { config: Mutex::new(config), version: AtomicU64::new(1), ..Default::default() }
    }

    pub fn set_config(&self, config: Config) {
        *self.config.lock().unwrap() = config;
        self.version.fetch_add(1, Ordering::Release);
    }

    pub fn send(&self, command: Command) {
        self.commands.lock().unwrap().push(command);
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    pub fn update_status(&self, change: impl FnOnce(&mut Status)) {
        change(&mut self.status.lock().unwrap());
    }

    fn notify(&self, console: bool, text: impl Into<String>) {
        let text = text.into();
        if console {
            println!("\n{text}");
        }
        self.update_status(|s| s.message = Some(text));
    }
}

struct Job {
    due: i64,
    /// Interpolation instant, or None for the real frame.
    t: Option<f32>,
}

#[derive(Default)]
struct Stats {
    since: i64,
    source: u32,
    output: u32,
    dropped: u32,
    gpu_ms: f64,
    last_present: i64,
    intervals: Vec<f64>,
}

struct Session {
    target: HWND,
    exe: String,
    profile: Profile,
    refresh_hz: u32,
    meter: Option<Tex>,
    /// Shortcut override of the profile's frame generation.
    generating: bool,
    src: [u32; 2],
    capture: Capture,
    overlay: Surface,
    upscaler: Upscaler,
    framegen: FrameGen,
    frames: [Tex; 2],
    /// Recolored copies; an entry is valid only when its flag is set.
    styled: [Tex; 2],
    is_styled: [bool; 2],
    realism: Option<Realism>,
    can_recolor: bool,
    newest: usize,
    count: u64,
    last_time: i64,
    last_arrival: i64,
    interval: f64,
    /// Smoothed capture clock: hides the uneven 1 or 2 refresh steps the compositor introduces.
    phase: f64,
    lag: f64,
    refresh: i64,
    queue: VecDeque<Job>,
    visible: bool,
    cursor_pos: Option<POINT>,
    timers: [GpuTimer; 4],
    stats: Stats,
}

impl Session {
    fn new(gpu: &Gpu, target: HWND, config: &Config) -> Res<Self> {
        let app = crate::apps::describe(target).ok_or("Essa janela não dá pra escalar. Clique no jogo antes de usar o atalho.")?;
        let profile = config.profile(&app.exe);
        let client = client_rect(target)?;
        let src = [(client.right - client.left) as u32, (client.bottom - client.top) as u32];
        if src[0] < 64 || src[1] < 64 {
            return Err("A janela está minimizada ou é pequena demais.".into());
        }
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        let mut display = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
        unsafe {
            let monitor = MonitorFromWindow(target, MONITOR_DEFAULTTONEAREST);
            GetMonitorInfoW(monitor, (&raw mut info).cast()).ok()?;
            let _ = EnumDisplaySettingsW(windows::core::PCWSTR(info.szDevice.as_ptr()), ENUM_CURRENT_SETTINGS, &mut display);
        }
        let refresh_hz = if display.dmDisplayFrequency > 1 { display.dmDisplayFrequency } else { 60 };
        let overlay = Surface::overlay(gpu, info.monitorInfo.rcMonitor)?;
        let upscaler = Upscaler::new(gpu, src, overlay.size, profile.mode, profile.sharpness)?;
        let styled = || gpu.texture(src[0], src[1], DXGI_FORMAT_R8G8B8A8_UNORM, 1, true);
        let frame = || gpu.texture(src[0], src[1], DXGI_FORMAT_B8G8R8A8_UNORM, 1, false);
        Ok(Self {
            target,
            exe: app.exe,
            profile,
            refresh_hz,
            meter: None,
            generating: profile.multiplier > 1,
            src,
            capture: Capture::new(gpu, target, src)?,
            overlay,
            upscaler,
            framegen: FrameGen::new(gpu, src)?,
            frames: [frame()?, frame()?],
            styled: [styled()?, styled()?],
            is_styled: [false; 2],
            realism: None,
            can_recolor: crate::realism::installed(),
            newest: 0,
            count: 0,
            last_time: 0,
            last_arrival: 0,
            interval: SECOND as f64 / 60.0,
            phase: 0.0,
            lag: 0.0,
            refresh: SECOND / refresh_hz as i64,
            queue: VecDeque::new(),
            visible: false,
            cursor_pos: None,
            timers: [GpuTimer::new(gpu)?, GpuTimer::new(gpu)?, GpuTimer::new(gpu)?, GpuTimer::new(gpu)?],
            stats: Stats { since: now(), ..Default::default() },
        })
    }

    fn apply(&mut self, gpu: &Gpu, config: &Config) -> Res<()> {
        let profile = config.profile(&self.exe);
        if profile.mode != self.profile.mode || profile.sharpness != self.profile.sharpness {
            self.upscaler = Upscaler::new(gpu, self.src, self.overlay.size, profile.mode, profile.sharpness)?;
        }
        if profile.multiplier != self.profile.multiplier {
            self.generating = profile.multiplier > 1;
        }
        self.profile = profile;
        self.can_recolor = crate::realism::installed();
        if !config.show_meter {
            self.meter = None;
        }
        Ok(())
    }

    fn image(&self, index: usize) -> &Handle {
        if self.is_styled[index] { &self.styled[index].srv[0] } else { &self.frames[index].srv[0] }
    }

    fn accept(&mut self, gpu: &Gpu, frame: Frame, multiplier: u32) -> Res<()> {
        self.newest ^= 1;
        gpu.copy(&frame.image, &self.frames[self.newest].raw);
        gpu.release(&frame.image);
        self.is_styled[self.newest] = self.can_recolor && self.profile.realism > 0.0;
        if self.is_styled[self.newest] {
            let gap = frame.time - self.last_time;
            let restart = self.realism.is_none() || gap > SECOND / 5;
            if self.realism.is_none() {
                self.realism = Some(Realism::new(gpu, self.src)?);
            }
            let fresh = if restart { 1.0 } else { 1.0 - (-gap as f32 / RECOLOR_MEMORY).exp() };
            let (input, output) = (&self.frames[self.newest].srv[0], &self.styled[self.newest].uav[0]);
            self.realism.as_mut().unwrap().run(gpu, input, self.profile.realism, fresh, output)?;
        }
        self.count += 1;
        self.stats.source += 1;
        self.stats.dropped += self.queue.iter().filter(|j| j.t.is_none()).count() as u32;
        self.queue.clear();

        let gap = frame.time - self.last_time;
        self.last_time = frame.time;
        let arrival = now();
        self.last_arrival = arrival;
        let steady = self.count > 1 && gap < SECOND / 10;
        if steady {
            self.interval += (gap as f64 - self.interval) * 0.05;
            self.phase += self.interval;
        }
        let error = frame.time as f64 - self.phase;
        if !steady || error.abs() > self.interval {
            self.phase = frame.time as f64;
            self.lag = (arrival - frame.time) as f64;
        } else {
            self.phase += error * 0.1;
            self.lag += ((arrival - frame.time) as f64 - self.lag) * 0.05;
        }
        let base = (self.phase + self.lag) as i64 + self.refresh / 2;
        // Frames beyond the refresh rate would never be seen, so do not generate them.
        let useful = (self.interval / self.refresh as f64 + 0.15).floor().max(1.0) as u32;
        let steps = multiplier.min(useful);
        if multiplier > 1 {
            let newest = self.image(self.newest).clone();
            self.framegen.push(gpu, &newest)?;
        }
        // Start now, so the work is done by the time the frame is due.
        gpu.flush()?;
        if steady && steps > 1 {
            let slot = self.interval / steps as f64;
            for k in 1..steps {
                self.queue.push_back(Job { due: base + (slot * (k - 1) as f64) as i64, t: Some(k as f32 / steps as f32) });
            }
            self.queue.push_back(Job { due: base + (slot * (steps - 1) as f64) as i64, t: None });
        } else {
            self.queue.push_back(Job { due: arrival, t: None });
        }
        Ok(())
    }

    fn render(&mut self, gpu: &Gpu, t: Option<f32>, cursor: &Cursor, client: &RECT) -> Res<()> {
        let timing = self.timers.iter_mut().position(|t| t.begin(gpu));
        let current = self.image(self.newest);
        let input = match t {
            Some(t) => {
                self.framegen.generate(gpu, self.image(self.newest ^ 1), current, t)?;
                &self.framegen.output.srv[0]
            }
            None => current,
        };
        let sprite = self.cursor_pos.zip(cursor.shape.as_ref()).map(|(p, shape)| {
            let view = &self.upscaler.view;
            let scale = [0, 1].map(|i| view.size[i] as f32 / self.src[i] as f32);
            let local = [(p.x - client.left) as f32 - shape.hotspot[0], (p.y - client.top) as f32 - shape.hotspot[1]];
            CursorSprite {
                srv: &shape.tex.srv[0],
                pos: [0, 1].map(|i| view.off[i] as f32 + local[i] * scale[i]),
                size: [shape.tex.width as f32 * scale[0], shape.tex.height as f32 * scale[1]],
            }
        });
        self.upscaler.run(gpu, input, self.overlay.target(), sprite, self.meter.as_ref())?;
        if let Some(i) = timing {
            self.timers[i].end(gpu);
        }
        self.overlay.present(gpu)?;
        for ms in self.timers.iter_mut().filter_map(|t| t.poll(gpu)) {
            self.stats.gpu_ms = if self.stats.gpu_ms == 0.0 { ms } else { self.stats.gpu_ms * 0.95 + ms * 0.05 };
        }
        let time = now();
        if self.stats.last_present > 0 && self.stats.intervals.len() < 1 << 20 {
            self.stats.intervals.push((time - self.stats.last_present) as f64 / 10_000.0);
        }
        self.stats.last_present = time;
        self.stats.output += 1;
        Ok(())
    }

    fn report(&mut self, gpu: &Gpu, shared: &Shared, console: bool, show_meter: bool) -> Res<()> {
        let elapsed = (now() - self.stats.since) as f64 / SECOND as f64;
        if elapsed < 1.0 {
            return Ok(());
        }
        let s = &mut self.stats;
        let (source, output) = (s.source as f64 / elapsed, s.output as f64 / elapsed);
        (s.source, s.output, s.since) = (0, 0, now());
        shared.update_status(|st| {
            (st.source_fps, st.output_fps, st.gpu_ms) = (source, output, s.gpu_ms);
        });
        if console {
            print!("\rjogo {source:>5.1} fps -> tela {output:>5.1} fps | GPU {:>5.2} ms por quadro | perdidos {:<4}", s.gpu_ms, s.dropped);
            let _ = std::io::stdout().flush();
        }
        if show_meter {
            let height = (self.overlay.size[1] as i32 / 54).max(14);
            self.meter = Some(crate::meter::label(gpu, &format!("{source:.0} > {output:.0} fps"), height)?);
        }
        Ok(())
    }

    fn publish(&self, shared: &Shared) {
        shared.update_status(|s| {
            s.state = if self.visible { State::Running } else { State::Paused };
            s.exe = self.exe.clone();
            (s.src, s.out, s.refresh_hz, s.generating) = (self.src, self.upscaler.view.size, self.refresh_hz, self.generating);
            if !self.visible {
                (s.source_fps, s.output_fps, s.gpu_ms) = (0.0, 0.0, 0.0);
            }
        });
    }

    fn resized(&self, client: &RECT) -> bool {
        [(client.right - client.left) as u32, (client.bottom - client.top) as u32] != self.src
    }

    /// One turn of the live loop: take a capture, show what is due, sleep until the next event.
    fn step(&mut self, gpu: &Gpu, shared: &Shared, options: &Options, config: &Config, cursor: &mut Cursor, timer: &Timer, client: &RECT) -> Res<()> {
        let minimized = unsafe { IsIconic(self.target) }.as_bool();
        let focused = !minimized && unsafe { GetForegroundWindow() } == self.target;
        if !focused && (minimized || !options.ignore_focus) {
            if self.visible {
                self.overlay.show(false);
                self.visible = false;
                self.queue.clear();
                cursor.release();
                self.publish(shared);
            }
            self.capture.advance(client_offset(self.target, client))?;
            self.capture.take();
            unsafe { MsgWaitForMultipleObjectsEx(None, 30, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
            return Ok(());
        }

        self.capture.advance(client_offset(self.target, client))?;
        // A frame about to be shown goes out first; the new capture waits meanwhile.
        if self.queue.iter().all(|j| j.due > now() + self.refresh)
            && let Some(frame) = self.capture.take()
        {
            let multiplier = if self.generating { self.profile.multiplier.max(2) } else { 1 };
            self.accept(gpu, frame, multiplier)?;
        }
        let position = if focused {
            cursor.engage(client);
            cursor.update(gpu)
        } else {
            None
        };
        self.report(gpu, shared, options.console, config.show_meter)?;
        let due = self.queue.front().map(|j| j.due);
        if due.is_some_and(|d| d <= now()) {
            let job = self.queue.pop_front().unwrap();
            self.cursor_pos = position;
            self.render(gpu, job.t, cursor, client)?;
            if !self.visible {
                self.overlay.show(true);
                self.visible = true;
                self.stats.since = now();
                (self.stats.source, self.stats.output) = (0, 0);
                self.publish(shared);
            }
            return Ok(());
        }
        // On resume a static game sends no new frame, so show the last one again.
        let stale = due.is_none() && self.count > 0 && now() - self.last_arrival > (self.interval * 1.5) as i64;
        if stale && (!self.visible || (position != self.cursor_pos && now() - self.stats.last_present >= self.refresh)) {
            self.queue.push_back(Job { due: now(), t: None });
            return Ok(());
        }
        if let Some(d) = due {
            timer.arm(d)?;
        }
        let handles = [self.capture.event, timer.0];
        unsafe { MsgWaitForMultipleObjectsEx(Some(&handles), 5, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
        Ok(())
    }

    fn summary(&mut self) {
        let v = &mut self.stats.intervals;
        // The first second is startup noise.
        if v.len() < 200 {
            return println!();
        }
        v.drain(..v.len() / 5);
        v.sort_by(f64::total_cmp);
        let mean = v.iter().sum::<f64>() / v.len() as f64;
        let at = |q: f64| v[((v.len() - 1) as f64 * q) as usize];
        println!("\nRitmo: media {:.2} ms, p5 {:.2}, p50 {:.2}, p95 {:.2}, p99 {:.2}", mean, at(0.05), at(0.5), at(0.95), at(0.99));
    }
}

unsafe extern "system" fn on_console_close(_: u32) -> windows::core::BOOL {
    QUIT.store(true, Ordering::Relaxed);
    // Gives the main loop time to bring the cursor back before the process dies.
    std::thread::sleep(std::time::Duration::from_millis(400));
    true.into()
}

/// 48 ms in 100 ns units: the shortest memory that calmed the recolor without costing quality.
const RECOLOR_MEMORY: f32 = 480_000.0;

const HOTKEY_SCALE: i32 = 1;
const HOTKEY_FRAMEGEN: i32 = 2;

fn bind_hotkeys(config: &Config) -> Option<String> {
    let mut taken = Vec::new();
    for (id, key) in [(HOTKEY_SCALE, config.scale_key), (HOTKEY_FRAMEGEN, config.framegen_key)] {
        let Hotkey { ctrl, alt, shift, key: code } = key;
        let mut modifiers = MOD_NOREPEAT;
        for (on, flag) in [(ctrl, MOD_CONTROL), (alt, MOD_ALT), (shift, MOD_SHIFT)] {
            if on {
                modifiers |= flag;
            }
        }
        unsafe {
            let _ = UnregisterHotKey(None, id);
            if RegisterHotKey(None, id, modifiers, code).is_err() {
                taken.push(key.label());
            }
        }
    }
    (!taken.is_empty()).then(|| format!("Outro programa já usa {}. Escolha outro atalho.", taken.join(" e ")))
}

fn open_gpu(config: &Config, shared: &Shared) -> Res<Gpu> {
    let index = config.gpu.as_ref().and_then(|name| list_adapters().ok()?.iter().position(|(_, n)| n == name)).unwrap_or(0);
    let gpu = Gpu::new(index)?;
    shared.update_status(|s| s.gpu = gpu.name.clone());
    Ok(gpu)
}

/// Runs until `shared.quit`. Owns the GPU device, the overlay, the cursor and the shortcuts.
pub fn run(shared: &Shared, options: Options) -> Res<()> {
    if options.console {
        unsafe { SetConsoleCtrlHandler(Some(on_console_close), true)? };
    }
    let mut version = 0;
    let mut config = shared.config.lock().unwrap().clone();
    let mut gpu = open_gpu(&config, shared)?;
    let mut cursor = Cursor::new();
    let timer = Timer::new()?;
    let mut session: Option<Session> = None;
    if let Some(title) = &options.title {
        session = Some(Session::new(&gpu, find_by_title(title).ok_or("Nenhuma janela aberta tem esse título.")?, &config)?);
    }
    if options.console {
        println!("GPU: {}\n{} escala a janela em foco, {} liga e desliga a geração de quadros, Ctrl+C sai.", gpu.name, config.scale_key.label(), config.framegen_key.label());
    }
    let deadline = options.seconds.map(|s| now() + (s * SECOND as f64) as i64);

    while !QUIT.load(Ordering::Relaxed) && !shared.quit.load(Ordering::Relaxed) && deadline.is_none_or(|d| now() < d) {
        let mut start: Option<HWND> = None;
        let mut stop = false;

        let current = shared.version.load(Ordering::Acquire);
        if current != version {
            let old_gpu = config.gpu.clone();
            config = shared.config.lock().unwrap().clone();
            if let Some(problem) = bind_hotkeys(&config) {
                shared.notify(options.console, problem);
            }
            if old_gpu != config.gpu {
                start = session.as_ref().map(|s| s.target);
                cursor = Cursor::new_after(cursor);
                drop(session.take());
                gpu = open_gpu(&config, shared)?;
            } else if let Some(active) = &mut session {
                active.apply(&gpu, &config)?;
                active.publish(shared);
            }
            version = current;
        }

        let mut toggled = false;
        pump(|id| {
            if shared.capturing.load(Ordering::Relaxed) {
                return;
            }
            if id == HOTKEY_SCALE {
                toggled = true;
            } else if let Some(active) = &mut session {
                active.generating = !active.generating;
                active.publish(shared);
            }
        });
        if toggled {
            if session.is_some() {
                stop = true;
            } else {
                start = Some(unsafe { GetForegroundWindow() });
            }
        }
        for command in shared.commands.lock().unwrap().drain(..) {
            match command {
                Command::Start(hwnd) => (start, stop) = (Some(HWND(hwnd as _)), false),
                Command::Stop => (start, stop) = (None, true),
            }
        }
        if stop || start.is_some() {
            cursor.release();
            drop(session.take());
            shared.update_status(|s| (s.state, s.message) = (State::Idle, None));
        }
        if let Some(target) = start {
            match Session::new(&gpu, target, &config) {
                Ok(s) => {
                    s.publish(shared);
                    session = Some(s);
                }
                Err(e) => shared.notify(options.console, e.to_string()),
            }
        }

        let Some(active) = &mut session else {
            unsafe { MsgWaitForMultipleObjectsEx(None, 50, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
            continue;
        };
        let target = active.target;
        let client = client_rect(target);
        let result = match client {
            _ if !unsafe { IsWindow(Some(target)) }.as_bool() => Err("O jogo foi fechado.".into()),
            Ok(client) if active.resized(&client) && !unsafe { IsIconic(target) }.as_bool() => {
                cursor.release();
                drop(session.take());
                Session::new(&gpu, target, &config).map(|s| session = Some(s))
            }
            Ok(client) => active.step(&gpu, shared, &options, &config, &mut cursor, &timer, &client),
            Err(e) => Err(e.into()),
        };
        if let Err(e) = result {
            cursor.release();
            drop(session.take());
            shared.update_status(|s| s.state = State::Idle);
            shared.notify(options.console, e.to_string());
            if gpu.lost() {
                cursor = Cursor::new_after(cursor);
                gpu = open_gpu(&config, shared)?;
            }
            if options.title.is_some() {
                break;
            }
        }
    }

    cursor.release();
    if let (Some(mut active), true) = (session, options.console) {
        active.summary();
        if let Some(path) = &options.dump {
            let shown = gpu.texture(active.overlay.size[0], active.overlay.size[1], DXGI_FORMAT_R8G8B8A8_UNORM, 1, true)?;
            active.upscaler.run(&gpu, active.image(active.newest), &shown.uav[0], None, active.meter.as_ref())?;
            let pixels = gpu.read(&shown.raw)?;
            crate::bench::save_png(path, &pixels, active.overlay.size[0], active.overlay.size[1])?;
        }
    }
    Ok(())
}

/// Animated test window that stands in for a game.
pub fn demo(gpu: &Gpu, size: [u32; 2], fps: f64) -> Res<()> {
    let scene = crate::bench::Scene::new(gpu)?;
    let mut surface = Surface::window(gpu, "mriss demo", size)?;
    let timer = Timer::new()?;
    let start = now();
    let step = SECOND as f64 / fps;
    let mut frame = 0u64;
    while pump(|_| {}) {
        let due = start + (frame as f64 * step) as i64;
        timer.sleep_until(due)?;
        scene.draw(gpu, surface.target(), size, (frame as f64 / fps) as f32)?;
        surface.present(gpu)?;
        frame = (frame + 1).max(((now() - start) as f64 / step) as u64);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shows a small click-through window for a moment: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn frames_survive_capture_processing_and_display() {
        let gpu = Gpu::new(0).unwrap();
        let size = [320, 180];
        let corner = RECT { left: 0, top: 0, right: 320, bottom: 180 };
        let scene = crate::bench::Scene::new(&gpu).unwrap();
        let mut game = Surface::overlay(&gpu, corner).unwrap();
        let mut shown = Surface::overlay(&gpu, RECT { right: 640, bottom: 360, ..corner }).unwrap();
        game.show(true);
        let mut capture = Capture::new(&gpu, game.hwnd, size).unwrap();
        let frames = [0, 1].map(|_| gpu.texture(size[0], size[1], DXGI_FORMAT_B8G8R8A8_UNORM, 1, false).unwrap());
        let styled = gpu.texture(size[0], size[1], DXGI_FORMAT_R8G8B8A8_UNORM, 1, true).unwrap();
        let mut realism = Realism::new(&gpu, size).unwrap();
        let mut framegen = FrameGen::new(&gpu, size).unwrap();
        let upscaler = Upscaler::new(&gpu, size, shown.size, crate::pipeline::Mode::Neural, 0.3).unwrap();
        let mut taken = 0;
        for _ in 0..120 {
            pump(|_| {});
            scene.draw(&gpu, game.target(), size, 3.0).unwrap();
            if let Err(e) = game.present(&gpu) {
                panic!("{e}, debug layer {:#?}", gpu.complaints());
            }
            std::thread::sleep(std::time::Duration::from_millis(8));
            capture.advance([0, 0]).unwrap();
            let Some(frame) = capture.take() else { continue };
            gpu.copy(&frame.image, &frames[taken % 2].raw);
            gpu.release(&frame.image);
            realism.run(&gpu, &frames[taken % 2].srv[0], 1.0, 0.5, &styled.uav[0]).unwrap();
            framegen.push(&gpu, &styled.srv[0]).unwrap();
            framegen.generate(&gpu, &styled.srv[0], &styled.srv[0], 0.5).unwrap();
            // Never made visible: the flip is what matters here.
            upscaler.run(&gpu, &framegen.output.srv[0], shown.target(), None, None).unwrap();
            shown.present(&gpu).unwrap();
            taken += 1;
        }
        let expected = gpu.texture(size[0], size[1], DXGI_FORMAT_R8G8B8A8_UNORM, 1, true).unwrap();
        scene.draw(&gpu, &expected.uav[0], size, 3.0).unwrap();
        let (seen, truth) = (gpu.read(&frames[(taken + 1) % 2].raw).unwrap(), gpu.read(&expected.raw).unwrap());
        let worst = seen.chunks_exact(4).zip(truth.chunks_exact(4)).map(|(a, b)| (0..3).map(|c| a[2 - c].abs_diff(b[c])).max().unwrap()).max().unwrap();
        println!("{taken} frames, largest difference {worst}, debug layer {:?}", gpu.complaints());
        assert!(taken > 30 && worst <= 2 && !gpu.lost());
        assert!(gpu.complaints().unwrap_or_default().is_empty());
    }
}
