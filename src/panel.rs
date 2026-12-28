use crate::apps::{self, App};
use crate::live::{Command, Options, Shared, State, Status};
use crate::pipeline::Mode;
use crate::settings::{Config, Hotkey, Profile};
use crate::{gpu, icon, live, tray};
use eframe::egui::{self, Align, Align2, Color32, CornerRadius, FontId, Layout, Margin, Rect, RichText, Sense, Stroke, Ui, vec2};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::WindowsAndMessaging::{IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindow};

const GROUND: Color32 = Color32::from_rgb(24, 26, 27);
const RAISED: Color32 = Color32::from_rgb(33, 36, 37);
const CONTROL: Color32 = Color32::from_rgb(47, 51, 52);
const HOVER: Color32 = Color32::from_rgb(58, 63, 64);
const TEXT: Color32 = Color32::from_rgb(233, 232, 226);
const MUTED: Color32 = Color32::from_rgb(163, 167, 163);
const ACCENT: Color32 = Color32::from_rgb(198, 224, 90);
const WARNING: Color32 = Color32::from_rgb(240, 178, 92);

#[derive(Clone, Copy, PartialEq)]
enum Slot {
    Scale,
    FrameGen,
}

struct Panel {
    shared: Arc<Shared>,
    config: Config,
    unsaved: bool,
    apps: Vec<App>,
    listed: Instant,
    icons: HashMap<String, Option<egui::TextureHandle>>,
    selected: Option<App>,
    gpus: Vec<String>,
    recording: Option<Slot>,
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let config = Config::load();
    let shared = Arc::new(Shared::new(config.clone()));
    let engine = shared.clone();
    std::thread::spawn(move || {
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| live::run(&engine, Options::default()).map_err(|e| e.to_string())));
        let problem = match outcome {
            Ok(Ok(())) => None,
            Ok(Err(e)) => Some(e),
            Err(_) => Some("erro interno".into()),
        };
        if let Some(e) = problem {
            engine.update_status(|s| {
                s.state = State::Idle;
                s.message = Some(format!("O motor parou: {e}. Feche e abra o MriSS."));
            });
        }
        engine.done.store(true, Ordering::Relaxed);
    });
    tray::spawn(shared.clone());

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("MriSS")
            .with_inner_size([900.0, 740.0])
            .with_min_inner_size([760.0, 480.0])
            .with_icon(egui::IconData { rgba: icon::rgba(64), width: 64, height: 64 }),
        ..Default::default()
    };
    let owner = shared.clone();
    eframe::run_native(
        "MriSS",
        options,
        Box::new(move |cc| {
            style(&cc.egui_ctx);
            let gpus = gpu::list_adapters()?.into_iter().map(|(_, name)| name).filter(|n| n != "Microsoft Basic Render Driver").collect();
            Ok(Box::new(Panel {
                shared: owner,
                config,
                unsaved: false,
                apps: apps::list(),
                listed: Instant::now(),
                icons: HashMap::new(),
                selected: None,
                gpus,
                recording: None,
            }))
        }),
    )?;
    tray::exit(&shared)
}

fn style(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    for (name, file, family) in [("body", "segoeui.ttf", egui::FontFamily::Proportional), ("strong", "seguisb.ttf", egui::FontFamily::Name("strong".into()))] {
        let mut chain = fonts.families.get(&egui::FontFamily::Proportional).cloned().unwrap_or_default();
        if let Ok(bytes) = std::fs::read(format!(r"C:\Windows\Fonts\{file}")) {
            fonts.font_data.insert(name.into(), Arc::new(egui::FontData::from_owned(bytes)));
            chain.insert(0, name.into());
        }
        fonts.families.insert(family, chain);
    }
    ctx.set_fonts(fonts);
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = vec2(8.0, 8.0);
        s.spacing.button_padding = vec2(14.0, 7.0);
        s.spacing.interact_size.y = 30.0;
        s.spacing.slider_width = 260.0;
        s.interaction.selectable_labels = false;
        for (kind, size) in [(egui::TextStyle::Body, 14.0), (egui::TextStyle::Button, 14.0), (egui::TextStyle::Small, 12.5)] {
            s.text_styles.insert(kind, FontId::proportional(size));
        }
        let v = &mut s.visuals;
        v.panel_fill = GROUND;
        v.window_fill = RAISED;
        v.extreme_bg_color = CONTROL;
        v.override_text_color = Some(TEXT);
        v.selection.bg_fill = ACCENT;
        v.selection.stroke = Stroke::new(1.0, GROUND);
        v.slider_trailing_fill = true;
        for (w, fill) in [(&mut v.widgets.inactive, CONTROL), (&mut v.widgets.hovered, HOVER), (&mut v.widgets.active, HOVER), (&mut v.widgets.open, HOVER)] {
            w.bg_fill = fill;
            w.weak_bg_fill = fill;
            w.bg_stroke = Stroke::NONE;
            w.corner_radius = CornerRadius::same(6);
            w.expansion = 0.0;
        }
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, CONTROL);
    });
}

fn strong(size: f32) -> FontId {
    FontId::new(size, egui::FontFamily::Name("strong".into()))
}

fn heading(ui: &mut Ui, text: &str, size: f32) {
    ui.add(egui::Label::new(RichText::new(text).font(strong(size))).truncate());
}

fn hint(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(12.5).color(MUTED));
}

/// Row of mutually exclusive choices; returns true when the value changed.
fn choice<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, items: &[(T, &str)]) -> bool {
    let mut changed = false;
    egui::Frame::new().fill(CONTROL).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(3)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (item, label) in items {
                let on = value == item;
                let text = RichText::new(*label).color(if on { GROUND } else { TEXT });
                let fill = if on { ACCENT } else { Color32::TRANSPARENT };
                let button = egui::Button::new(text).fill(fill).corner_radius(CornerRadius::same(6)).min_size(vec2(78.0, 28.0));
                if ui.add(button).clicked() && !on {
                    *value = *item;
                    changed = true;
                }
            }
        });
    });
    changed
}

fn setting(ui: &mut Ui, label: &str, content: impl FnOnce(&mut Ui)) {
    ui.horizontal_top(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(112.0, 34.0), Sense::hover());
        ui.painter().text(rect.left_center(), Align2::LEFT_CENTER, label, FontId::proportional(14.0), TEXT);
        ui.vertical(content);
    });
    ui.add_space(12.0);
}

impl Panel {
    fn commit(&mut self) {
        self.shared.set_config(self.config.clone());
        self.unsaved = true;
    }

    fn start(&self, app: &App) {
        let hwnd = HWND(app.hwnd as _);
        unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            let _ = SetForegroundWindow(hwnd);
        }
        self.shared.send(Command::Start(app.hwnd));
    }

    fn icon(&mut self, ctx: &egui::Context, path: &str) -> Option<egui::TextureId> {
        if !self.icons.contains_key(path) {
            let texture = apps::icon(path).map(|px| ctx.load_texture(path, egui::ColorImage::from_rgba_unmultiplied([32, 32], &px), egui::TextureOptions::LINEAR));
            self.icons.insert(path.to_string(), texture);
        }
        self.icons[path].as_ref().map(|t| t.id())
    }

    fn header(&mut self, ui: &mut Ui, status: &Status) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width((ui.available_width() - 370.0).max(240.0));
                let (title, detail) = match status.state {
                    State::Idle => ("Pronto".to_string(), format!("Com o jogo em janela e em foco, aperte {}.", self.config.scale_key.label())),
                    State::Running => (format!("Escalando {}", status.exe), String::new()),
                    State::Paused => (format!("{} em pausa", status.exe), "Volte pro jogo pra continuar.".into()),
                };
                heading(ui, &title, 21.0);
                let detail = if detail.is_empty() {
                    format!("{}x{} para {}x{}, monitor de {} Hz", status.src[0], status.src[1], status.out[0], status.out[1], status.refresh_hz)
                } else {
                    detail
                };
                hint(ui, &detail);
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if status.state == State::Idle {
                    return;
                }
                if ui.button("Parar").clicked() {
                    self.shared.send(Command::Stop);
                }
                ui.add_space(8.0);
                let live = status.state == State::Running && status.output_fps > 0.0;
                let value = |v: f64, digits: usize| if live { format!("{v:.digits$}") } else { "-".into() };
                for (label, number) in [("ms de GPU", value(status.gpu_ms, 1)), ("fps na tela", value(status.output_fps, 0)), ("fps do jogo", value(status.source_fps, 0))] {
                    let (rect, _) = ui.allocate_exact_size(vec2(78.0, 44.0), Sense::hover());
                    ui.painter().text(rect.right_top(), Align2::RIGHT_TOP, number, strong(22.0), TEXT);
                    ui.painter().text(rect.right_bottom(), Align2::RIGHT_BOTTOM, label, FontId::proportional(12.0), MUTED);
                }
            });
        });
        if let Some(message) = &status.message {
            ui.horizontal(|ui| {
                ui.label(RichText::new(message).color(WARNING));
                if ui.small_button("Ok").clicked() {
                    self.shared.update_status(|s| s.message = None);
                }
            });
        }
    }

    fn row(&mut self, ui: &mut Ui, app: Option<&App>, status: &Status) {
        let on = self.selected.as_ref().map(|a| a.hwnd) == app.map(|a| a.hwnd);
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), Sense::click());
        let name = app.map_or("Ajustes padrão", |a| a.title.as_str());
        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, name));
        if on || response.hovered() || response.has_focus() {
            ui.painter().rect_filled(rect, 8.0, if on { CONTROL } else { RAISED.gamma_multiply(1.5) });
        }
        let mut left = rect.left() + 12.0;
        if let Some(app) = app {
            if let Some(texture) = self.icon(ui.ctx(), &app.path) {
                let at = Rect::from_center_size(egui::pos2(left + 13.0, rect.center().y), vec2(26.0, 26.0));
                ui.painter().image(texture, at, Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
            }
            left += 38.0;
        }
        let detail = match app {
            None => "Valem pra todo jogo sem ajuste próprio".to_string(),
            Some(a) if status.state != State::Idle && a.exe == status.exe => format!("{}, escalando", a.exe),
            Some(a) if self.config.games.contains_key(&a.exe) => format!("{}, ajuste próprio", a.exe),
            Some(a) => a.exe.clone(),
        };
        let clip = ui.painter().with_clip_rect(Rect::from_min_max(egui::pos2(left, rect.top()), egui::pos2(rect.right() - 10.0, rect.bottom())));
        clip.text(egui::pos2(left, rect.center().y - 1.0), Align2::LEFT_BOTTOM, name, FontId::proportional(14.0), TEXT);
        clip.text(egui::pos2(left, rect.center().y + 2.0), Align2::LEFT_TOP, detail, FontId::proportional(12.0), MUTED);
        if response.clicked() {
            self.selected = app.cloned();
        }
        if let (true, Some(app)) = (response.double_clicked(), app) {
            self.start(app);
        }
        if app.is_some() {
            response.on_hover_text(name);
        }
    }

    fn list(&mut self, ui: &mut Ui, status: &Status) {
        heading(ui, "Janelas abertas", 15.0);
        ui.add_space(2.0);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            self.row(ui, None, status);
            for app in self.apps.clone() {
                self.row(ui, Some(&app), status);
            }
            if self.apps.is_empty() {
                hint(ui, "Abra um jogo em janela e ele aparece aqui.");
            }
        });
    }

    fn profile(&mut self, ui: &mut Ui, status: &Status) {
        let exe = self.selected.as_ref().map(|a| a.exe.clone());
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width((ui.available_width() - 150.0).max(160.0));
                heading(ui, exe.as_deref().unwrap_or("Ajustes padrão"), 18.0);
                let own = exe.as_ref().is_some_and(|e| self.config.games.contains_key(e));
                hint(ui, match (&exe, own) {
                    (None, _) => "Valem pra todo jogo sem ajuste próprio.",
                    (_, true) => "Este jogo tem ajuste próprio.",
                    _ => "Usando o padrão. Mudou algo aqui, vale só pra este jogo.",
                });
            });
            if let Some(app) = self.selected.clone() {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let running = status.state != State::Idle && status.exe == app.exe;
                    let label = if running { "Voltar pro jogo" } else { "Escalar" };
                    let button = egui::Button::new(RichText::new(label).font(strong(15.0)).color(GROUND)).fill(ACCENT).min_size(vec2(130.0, 40.0));
                    if ui.add(button).clicked() {
                        if running {
                            unsafe { let _ = SetForegroundWindow(HWND(app.hwnd as _)); }
                        } else {
                            self.start(&app);
                        }
                    }
                });
            }
        });
        ui.add_space(16.0);

        let before = exe.as_ref().map_or(self.config.default, |e| self.config.profile(e));
        let mut p: Profile = before;
        setting(ui, "Imagem", |ui| {
            choice(ui, &mut p.mode, &[(Mode::Neural, "Neural"), (Mode::NeuralLight, "Neural leve"), (Mode::Sharp, "Nítida"), (Mode::Integer, "Pixel exato"), (Mode::Bilinear, "Suave")]);
            hint(ui, match p.mode {
                Mode::Neural => "Rede neural treinada pra reconstruir detalhe. A melhor imagem.",
                Mode::NeuralLight => "A mesma ideia numa rede menor, pra placa mais fraca.",
                Mode::Sharp => "Filtro de bordas clássico (FSR 1), bem leve.",
                Mode::Integer => "Aumenta em fator inteiro, sem perda. Boa pra pixel art e jogo antigo.",
                Mode::Bilinear => "Aumento simples, o mais leve pra GPU.",
            });
        });
        setting(ui, "Nitidez", |ui| {
            ui.add_enabled_ui(!matches!(p.mode, Mode::Integer | Mode::Bilinear), |ui| {
                let mut percent = (p.sharpness * 100.0).round();
                if ui.add(egui::Slider::new(&mut percent, 0.0..=100.0).step_by(5.0).fixed_decimals(0).suffix("%")).changed() {
                    p.sharpness = percent / 100.0;
                }
            });
        });
        setting(ui, "Realismo", |ui| {
            let installed = crate::realism::installed();
            ui.add_enabled_ui(installed, |ui| {
                let mut percent = (p.realism * 100.0).round();
                if ui.add(egui::Slider::new(&mut percent, 0.0..=100.0).step_by(5.0).fixed_decimals(0).suffix("%")).changed() {
                    p.realism = percent / 100.0;
                }
            });
            hint(ui, if installed { "Experimental: muda luz e cor pra parecer foto. Treinado com GTA V. 0% desliga." } else { "Opcional: coloque o arquivo realism.bin na pasta do programa pra usar." });
        });
        setting(ui, "Gerar quadros", |ui| {
            choice(ui, &mut p.multiplier, &[(1, "Desligado"), (2, "2x"), (3, "3x"), (4, "4x")]);
            hint(ui, "Mais fluidez com um pouco mais de atraso. Nunca passa da taxa do monitor.");
        });
        if p != before {
            match &exe {
                Some(e) => {
                    self.config.games.insert(e.clone(), p);
                }
                None => self.config.default = p,
            }
            self.commit();
        }
        if let Some(e) = exe.filter(|e| self.config.games.contains_key(e))
            && ui.button("Voltar pro padrão").clicked()
        {
            self.config.games.remove(&e);
            self.commit();
        }
    }

    fn record(&mut self) {
        let Some(slot) = self.recording else { return };
        let down = |key: i32| unsafe { GetAsyncKeyState(key) } < 0;
        if down(0x1b) {
            self.recording = None;
        } else if let Some(key) = (0x30..=0x39).chain(0x41..=0x5a).chain(0x70..=0x7b).find(|&k| down(k)) {
            let hotkey = Hotkey { ctrl: down(0x11), alt: down(0x12), shift: down(0x10), key: key as u32 };
            let other = if slot == Slot::Scale { self.config.framegen_key } else { self.config.scale_key };
            if hotkey.is_safe() && hotkey != other {
                match slot {
                    Slot::Scale => self.config.scale_key = hotkey,
                    Slot::FrameGen => self.config.framegen_key = hotkey,
                }
                self.recording = None;
                self.commit();
            }
        }
    }

    fn general(&mut self, ui: &mut Ui, status: &Status) {
        heading(ui, "Geral", 15.0);
        ui.add_space(6.0);
        for (slot, label, key) in [(Slot::Scale, "Ligar e desligar", self.config.scale_key), (Slot::FrameGen, "Só os quadros", self.config.framegen_key)] {
            setting(ui, label, |ui| {
                let recording = self.recording == Some(slot);
                let text = if recording { "Aperte o novo atalho".to_string() } else { key.label() };
                if ui.add(egui::Button::new(text).min_size(vec2(170.0, 32.0))).clicked() {
                    self.recording = if recording { None } else { Some(slot) };
                }
                if recording {
                    hint(ui, "Use Ctrl ou Alt com uma letra ou número, ou uma tecla F. Esc cancela.");
                }
            });
        }
        setting(ui, "Medidor", |ui| {
            if ui.checkbox(&mut self.config.show_meter, "Mostrar fps no canto do jogo").changed() {
                self.commit();
            }
        });
        setting(ui, "Placa de vídeo", |ui| {
            let mut picked = self.config.gpu.clone();
            let shown = picked.clone().unwrap_or_else(|| format!("Automática ({})", status.gpu));
            egui::ComboBox::from_id_salt("gpu").selected_text(shown).width(320.0).show_ui(ui, |ui| {
                ui.visuals_mut().override_text_color = None;
                ui.selectable_value(&mut picked, None, "Automática");
                for name in &self.gpus {
                    ui.selectable_value(&mut picked, Some(name.clone()), name);
                }
            });
            if picked != self.config.gpu {
                self.config.gpu = picked;
                self.commit();
            }
        });
        if ui.button("Sair do MriSS").on_hover_text("Fechar no X só esconde na bandeja.").clicked() {
            let _ = self.config.save();
            tray::exit(&self.shared);
        }
    }
}

impl Panel {
    fn refresh(&mut self) {
        if self.listed.elapsed() > Duration::from_secs(1) {
            self.apps = apps::list();
            self.listed = Instant::now();
            if let Some(selected) = &self.selected {
                let same = self.apps.iter().find(|a| a.hwnd == selected.hwnd);
                self.selected = same.or_else(|| self.apps.iter().find(|a| a.exe == selected.exe)).cloned();
            }
        }
    }

    fn draw(&mut self, ui: &mut Ui) {
        let status = self.shared.status();

        let side = Margin::symmetric(20, 16);
        egui::Panel::top("status").frame(egui::Frame::new().fill(RAISED).inner_margin(side)).show(ui, |ui| self.header(ui, &status));
        egui::Panel::left("windows").resizable(false).exact_size(290.0).frame(egui::Frame::new().fill(GROUND).inner_margin(Margin::symmetric(12, 16))).show(ui, |ui| self.list(ui, &status));
        egui::CentralPanel::default().frame(egui::Frame::new().fill(GROUND).inner_margin(side)).show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                self.profile(ui, &status);
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(12.0);
                self.general(ui, &status);
            });
        });
    }
}

impl eframe::App for Panel {
    // Runs even while minimized, when `ui` does not; closing must reach the tray from there too.
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            tray::hide_panel();
            if !self.config.tray_notice_seen {
                self.config.tray_notice_seen = true;
                let _ = self.config.save();
                tray::announce();
            }
        }
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.refresh();
        self.record();
        self.shared.capturing.store(self.recording.is_some(), Ordering::Relaxed);
        self.draw(ui);

        // Dragging a slider changes the config every frame; write the file once it is released.
        if self.unsaved && !ctx.input(|i| i.pointer.any_down()) {
            self.unsaved = false;
            if let Err(e) = self.config.save() {
                self.shared.update_status(|s| s.message = Some(format!("Não consegui salvar os ajustes: {e}")));
            }
        }
        ctx.request_repaint_after(Duration::from_millis(if self.recording.is_some() { 30 } else { 500 }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rig {
        ctx: egui::Context,
        panel: Panel,
    }

    impl Rig {
        fn new() -> Self {
            let app = |hwnd, exe: &str| App { hwnd, title: format!("{exe} window"), path: String::new(), exe: exe.into() };
            let config = Config::default();
            let panel = Panel {
                shared: Arc::new(Shared::new(config.clone())),
                config,
                unsaved: false,
                apps: vec![app(1, "alpha.exe"), app(2, "beta.exe")],
                listed: Instant::now(),
                icons: HashMap::new(),
                selected: None,
                gpus: Vec::new(),
                recording: None,
            };
            let ctx = egui::Context::default();
            style(&ctx);
            let mut rig = Self { ctx, panel };
            rig.frame(vec![]);
            rig.frame(vec![]);
            rig
        }

        fn frame(&mut self, events: Vec<egui::Event>) {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(900.0, 740.0))), events, ..Default::default() };
            self.ctx.run_ui(input, |ui| self.panel.draw(ui)).textures_delta.clear();
        }

        fn click(&mut self, x: f32, y: f32) {
            let pos = egui::pos2(x, y);
            let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            self.frame(vec![egui::Event::PointerMoved(pos)]);
            self.frame(vec![button(true)]);
            self.frame(vec![button(false)]);
            self.frame(vec![]);
        }
    }

    #[test]
    fn clicking_a_window_edits_only_its_profile() {
        let mut rig = Rig::new();
        rig.click(150.0, 262.0);
        assert_eq!(rig.panel.selected.as_ref().map(|a| a.exe.as_str()), Some("beta.exe"));
        rig.click(724.0, 405.0);
        assert_eq!(rig.panel.config.games["beta.exe"].multiplier, 4);
        assert_eq!(rig.panel.config.default, Profile::default());
        rig.click(150.0, 157.0);
        assert!(rig.panel.selected.is_none());
        rig.click(462.0, 405.0);
        assert_eq!(rig.panel.config.default.multiplier, 1);
        assert_eq!(rig.panel.config.games["beta.exe"].multiplier, 4);
    }
}
