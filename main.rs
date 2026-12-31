#![windows_subsystem = "windows"]

mod engine;
mod loaders;
mod panels;
mod sys;
mod theme;
mod uninstall;

use eframe::egui;
use theme::*;
use egui::{pos2, vec2, Align, Align2, Color32, FontId, Layout, Rect, RichText, Stroke};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};


const WIN_W: u32 = 983;
const WIN_H: u32 = 560;
const SIZES: [&str; 6] = ["983x560", "1024x640", "1100x650", "1280x720", "1366x768", "1600x900"];

fn parse_size(t: &str) -> Option<(u32, u32)> {
    let t = t.trim();
    let idx = t.find(|c: char| matches!(c, 'x' | 'X' | 'х' | 'Х' | '×' | '*'))?;
    let sep_len = t[idx..].chars().next()?.len_utf8();
    let a = t[..idx].trim();
    let b = t[idx + sep_len..].trim();
    if a.len() < 3 || a.len() > 4 || b.len() < 3 || b.len() > 4 {
        return None;
    }
    Some((a.parse().ok()?, b.parse().ok()?))
}

// ---------------------------------------------------------------- звёзды

/// Псевдослучайное число 0..1, одинаковое для одного и того же номера.
fn noise(n: u32) -> f32 {
    let mut x = n.wrapping_mul(0x9E37_79B9) ^ 0x5bd1_e995;
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 13;
    (x % 10_000) as f32 / 10_000.0
}

fn draw_stars(p: &egui::Painter, r: Rect, t: f32) {
    // мерцающие неподвижные звёзды
    for i in 0..90u32 {
        let pos = pos2(r.left() + noise(i * 3) * r.width(), r.top() + noise(i * 3 + 1) * r.height());
        let glow = 0.5 + 0.5 * (t * (0.6 + noise(i * 3 + 2) * 1.8) + i as f32).sin();
        let a = (40.0 + 150.0 * glow) as u8;
        p.circle_filled(pos, 0.6 + noise(i + 700) * 0.9, Color32::from_white_alpha(a));
    }
    // падающие звёзды: летят сверху вправо-налево и гаснут
    let dir = vec2(-0.55, 0.83);
    for i in 0..7u32 {
        let period = 2.2 + noise(i + 900) * 3.0;
        let local = t + noise(i + 950) * period;
        let cycle = (local / period) as u32;
        let k = (local % period) / period;
        let x = r.left() + (0.15 + noise(cycle.wrapping_mul(31) + i) * 1.1) * r.width();
        let head = pos2(x, r.top() - 20.0) + dir * (k * r.height() * 1.4);
        let fade = (k * 6.0).min(1.0) * (1.0 - k);
        let parts = 14;
        for s in 0..parts {
            let a = s as f32 / parts as f32;
            let b = (s + 1) as f32 / parts as f32;
            let alpha = (230.0 * fade * (1.0 - a)) as u8;
            p.line_segment(
                [head - dir * (a * 70.0), head - dir * (b * 70.0)],
                Stroke::new(2.0 * (1.0 - a) + 0.4, Color32::from_white_alpha(alpha)),
            );
        }
        p.circle_filled(head, 1.6, Color32::from_white_alpha((255.0 * fade) as u8));
    }
}

// ---------------------------------------------------------------- состояние

#[derive(Clone)]
enum Confirm {
    LowRam,
    ClearLogs,
    VcRuntime,
    Reinstall,
}

#[derive(Clone)]
struct Dialog {
    title: String,
    text: String,
    confirm: Option<Confirm>,
}

/// Декодирует свою картинку фона в отдельном потоке (большие картинки уменьшаются).
fn spawn_bg_decode(shared: Arc<Mutex<Shared>>, ctx: egui::Context, path: String) {
    std::thread::spawn(move || {
        let res = image::open(&path).ok().map(|mut img| {
            if img.width() > 1600 || img.height() > 1000 {
                img = img.resize(1600, 1000, image::imageops::FilterType::Triangle);
            }
            let rgba = img.to_rgba8();
            (rgba.width() as usize, rgba.height() as usize, rgba.into_raw())
        });
        let mut sh = shared.lock().unwrap();
        match res {
            Some(v) => sh.bg_img = Some(v),
            None => sh.bg_fail = true,
        }
        drop(sh);
        ctx.request_repaint();
    });
}

/// Открывает окно выбора картинки в отдельном потоке.
fn spawn_bg_pick(shared: Arc<Mutex<Shared>>, ctx: egui::Context) {
    std::thread::spawn(move || {
        let r = sys::pick_image();
        shared.lock().unwrap().bg_pick = Some(r);
        ctx.request_repaint();
    });
}

#[derive(Clone)]
struct SettingsState {
    ram: u32,
    ram_text: String,
    close_after: bool,
    size: String,
    jvm: String,
    total: u32,
    has_ram: bool,
    lo: u32,
    top: u32,
}

#[derive(Default)]
struct Shared {
    dialogs: Vec<(String, String)>,
    versions: Option<Vec<String>>,
    avatar: Option<(String, Vec<u8>)>,
    cfg_patch: Option<engine::Config>,
    clear_pass: bool,
    quit_at: Option<Instant>,
    bg_pick: Option<Option<String>>,
    bg_img: Option<(usize, usize, Vec<u8>)>,
    bg_fail: bool,
}

enum Act {
    Main,
    Ely,
    Logout,
    Settings,
    OpenGame,
    OpenMods,
    OpenRes,
}

struct App {
    ctx: egui::Context,
    cfg: engine::Config,
    shared: Arc<Mutex<Shared>>,
    prog: Arc<engine::Progress>,
    installing: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
    cancelling: bool,
    was_busy: bool,
    mode: String,
    nick: String,
    ver: String,
    loader: String,
    ely_login: String,
    ely_pass: String,
    versions: Vec<String>,
    installed: bool,
    checked_key: (String, String),
    recheck: bool,
    ram: Option<(u64, u64)>,
    ram_at: Instant,
    logo: Option<egui::TextureHandle>,
    skin: Option<egui::TextureHandle>,
    avatar_for: String,
    avatar_req: String,
    ripple: Option<(egui::Pos2, Instant)>,
    fs: bool,
    dialog: Option<Dialog>,
    settings: Option<SettingsState>,
    custom_bg: Option<egui::TextureHandle>,
    bg_picking: bool,
    bold: egui::FontFamily,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, cfg: engine::Config) -> Self {
        let ctx = cc.egui_ctx.clone();
        let has_bold = setup_fonts(&ctx);
        setup_style(&ctx);
        let logo = load_tex(&ctx, "logo", include_bytes!("nova.png"), egui::TextureOptions::LINEAR);
        let repaint_ctx = ctx.clone();
        let prog = Arc::new(engine::Progress::new(Box::new(move || repaint_ctx.request_repaint())));
        let shared = Arc::new(Mutex::new(Shared::default()));

        // список версий
        {
            let shared = shared.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                if let Ok(v) = engine::release_versions() {
                    shared.lock().unwrap().versions = Some(v);
                    ctx.request_repaint();
                }
            });
        }
        // своя картинка фона декодируется в отдельном потоке, чтобы запуск лаунчера не замедлялся
        if cfg.bg_mode == "custom" && !cfg.bg_path.is_empty() {
            spawn_bg_decode(shared.clone(), ctx.clone(), cfg.bg_path.clone());
        }

        let mut versions = engine::local_versions();
        if !cfg.ver.is_empty() && !versions.contains(&cfg.ver) {
            versions.push(cfg.ver.clone());
        }
        App {
            ctx,
            mode: cfg.mode.clone(),
            nick: cfg.nick.clone(),
            ver: cfg.ver.clone(),
            loader: cfg.loader.clone(),
            cfg,
            shared,
            prog,
            installing: Arc::new(AtomicBool::new(false)),
            running: Arc::new(AtomicBool::new(false)),
            cancelling: false,
            was_busy: false,
            ely_login: String::new(),
            ely_pass: String::new(),
            versions,
            installed: false,
            checked_key: (String::new(), String::new()),
            recheck: true,
            ram: sys::ram_info(),
            ram_at: Instant::now(),
            logo,
            skin: None,
            avatar_for: String::new(),
            avatar_req: String::new(),
            ripple: None,
            fs: false,
            dialog: None,
            settings: None,
            custom_bg: None,
            bg_picking: false,
            bold: if has_bold { egui::FontFamily::Name("bold".into()) } else { egui::FontFamily::Proportional },
        }
    }

    fn bold_font(&self, size: f32) -> FontId {
        FontId::new(size, self.bold.clone())
    }

    fn info(&mut self, title: &str, text: &str) {
        self.dialog = Some(Dialog { title: title.to_string(), text: text.to_string(), confirm: None });
    }

    /// Открывает папку выбранной сборки.
    fn open_instance(&mut self, sub: &str) {
        if self.ver.is_empty() || self.loader.is_empty() {
            self.info("Папка сборки", "Сначала выберите версию и загрузчик: у каждой сборки свои файлы.");
            return;
        }
        let dir = engine::instance_dir(&sys::mc_dir(), &self.ver, &self.loader);
        engine::ensure_game_dir(&dir);
        sys::open_dir(&dir.join(sub));
    }

    fn toggle_fs(&mut self, ctx: &egui::Context) {
        self.fs = !self.fs;
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fs));
    }

    /// Забираем результаты фоновых потоков.
    fn pump(&mut self, ctx: &egui::Context) {
        let mut sh = self.shared.lock().unwrap();
        if let Some(v) = sh.versions.take() {
            if !v.is_empty() {
                self.versions = v;
            }
        }
        if let Some((name, rgba)) = sh.avatar.take() {
            let img = egui::ColorImage::from_rgba_unmultiplied([32, 32], &rgba);
            self.skin = Some(ctx.load_texture("skin", img, egui::TextureOptions::NEAREST));
            self.avatar_for = name;
        }
        if let Some(res) = sh.bg_pick.take() {
            self.bg_picking = false;
            if let Some(path) = res {
                self.cfg.bg_mode = "custom".to_string();
                self.cfg.bg_path = path.clone();
                engine::save_cfg(&self.cfg);
                spawn_bg_decode(self.shared.clone(), ctx.clone(), path);
            }
        }
        if let Some((w, h, rgba)) = sh.bg_img.take() {
            let img = egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba);
            self.custom_bg = Some(ctx.load_texture("custom_bg", img, egui::TextureOptions::LINEAR));
        }
        if sh.bg_fail {
            sh.bg_fail = false;
            if self.cfg.bg_mode == "custom" {
                self.cfg.bg_mode = "image".to_string();
                self.cfg.bg_path.clear();
                engine::save_cfg(&self.cfg);
            }
            self.custom_bg = None;
            sh.dialogs.push(("Фон".to_string(), "Не удалось открыть картинку. Подойдут файлы PNG и JPG.".to_string()));
        }
        if let Some(c) = sh.cfg_patch.take() {
            self.cfg.ely_token = c.ely_token;
            self.cfg.ely_name = c.ely_name;
            self.cfg.ely_uuid = c.ely_uuid;
            self.cfg.ely_client = c.ely_client;
        }
        if sh.clear_pass {
            self.ely_pass.clear();
            sh.clear_pass = false;
        }
        if self.dialog.is_none() && !sh.dialogs.is_empty() {
            let (t, x) = sh.dialogs.remove(0);
            self.dialog = Some(Dialog { title: t, text: x, confirm: None });
        }
        if let Some(t) = sh.quit_at {
            let now = Instant::now();
            if now >= t {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else {
                ctx.request_repaint_after(t - now);
            }
        }
    }

    fn ely_name(&self) -> Option<String> {
        if self.mode == "ely" && !self.cfg.ely_token.is_empty() && !self.cfg.ely_name.is_empty() {
            Some(self.cfg.ely_name.clone())
        } else {
            None
        }
    }

    fn sync_state(&mut self) {
        let busy = self.installing.load(Ordering::SeqCst) || self.running.load(Ordering::SeqCst);
        if self.was_busy && !busy {
            self.recheck = true;
            self.cancelling = false;
        }
        self.was_busy = busy;
        let key = (self.ver.clone(), self.loader.clone());
        if !busy && (self.recheck || key != self.checked_key) {
            self.installed = !key.0.is_empty() && !key.1.is_empty() && engine::is_installed(&key.0, &key.1);
            self.checked_key = key;
            self.recheck = false;
        }
        // аватар Ely.by
        match self.ely_name() {
            Some(n) => {
                if self.avatar_req != n {
                    self.avatar_req = n.clone();
                    let shared = self.shared.clone();
                    let ctx = self.ctx.clone();
                    std::thread::spawn(move || {
                        if let Some(rgba) = engine::fetch_avatar(&n) {
                            shared.lock().unwrap().avatar = Some((n, rgba));
                            ctx.request_repaint();
                        }
                    });
                }
            }
            None => {
                if self.cfg.ely_token.is_empty() {
                    self.avatar_req.clear();
                    self.skin = None;
                    self.avatar_for.clear();
                }
            }
        }
    }

    // ---------------------------------------------------------------- действия

    fn ely_logout(&mut self) {
        self.cfg.ely_token.clear();
        self.cfg.ely_name.clear();
        self.cfg.ely_uuid.clear();
        engine::save_cfg(&self.cfg);
        self.ely_pass.clear();
    }

    fn do_ely(&mut self) {
        let login = self.ely_login.trim().to_string();
        let pass = self.ely_pass.clone();
        let mut cfg = self.cfg.clone();
        let shared = self.shared.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            match engine::ely_login(&login, &pass, &mut cfg) {
                Ok(()) => {
                    let mut s = shared.lock().unwrap();
                    s.cfg_patch = Some(cfg);
                    s.clear_pass = true;
                }
                Err(e) => {
                    shared.lock().unwrap().dialogs.push(("Ely.by".to_string(), e.to_string()));
                }
            }
            ctx.request_repaint();
        });
    }

    fn on_main(&mut self) {
        if self.installing.load(Ordering::SeqCst) {
            self.prog.cancel.store(true, Ordering::SeqCst);
            self.cancelling = true;
            self.prog.say("Отмена установки...");
            return;
        }
        if self.ver.is_empty() || self.loader.is_empty() {
            self.info("Выбор", "Сначала выбери версию игры и загрузчик.");
            return;
        }
        if !self.cfg.vc_ok && engine::vc_missing() {
            self.dialog = Some(Dialog {
                title: "Visual C++ Runtime".to_string(),
                text: "Для игры нужен Visual C++ Runtime, а его в системе нет.\n\nnova скачает официальный установщик с сайта Microsoft, проверит цифровую подпись Microsoft и запустит его (Windows спросит разрешение администратора).\n\nПродолжить?"
                    .to_string(),
                confirm: Some(Confirm::VcRuntime),
            });
            return;
        }
        if self.installed {
            self.play();
        } else {
            self.install_only();
        }
    }

    pub(crate) fn install_only(&mut self) {
        let (mc, loader) = (self.ver.clone(), self.loader.clone());
        self.prog.cancel.store(false, Ordering::SeqCst);
        self.cancelling = false;
        self.installing.store(true, Ordering::SeqCst);
        let prog = self.prog.clone();
        let shared = self.shared.clone();
        let installing = self.installing.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            match engine::prepare(&mc, &loader, &prog) {
                Ok(_) => {
                    prog.say(format!("Установлено: {mc} {loader}"));
                    prog.set(0, 1);
                }
                Err(e) => {
                    if engine::is_cancel(&e) {
                        prog.say("Установка отменена");
                        prog.set(0, 1);
                    } else {
                        shared.lock().unwrap().dialogs.push(("Ошибка установки".to_string(), e.to_string()));
                        prog.say("Ошибка");
                    }
                }
            }
            installing.store(false, Ordering::SeqCst);
            ctx.request_repaint();
        });
    }

    fn play(&mut self) {
        let ram = self.cfg.ram.unwrap_or_else(engine::default_ram);
        if self.mode == "offline" && !engine::nick_ok(self.nick.trim()) {
            self.info("Ник", "Ник: от 3 до 16 символов, только английские буквы, цифры и _");
            return;
        }
        if self.mode == "ely" && self.cfg.ely_token.is_empty() {
            self.info("Ошибка", "Сначала войдите в Ely.by");
            return;
        }
        if let Some((_, avail)) = sys::ram_info() {
            if (avail as f64) < ram as f64 * 0.85 {
                self.dialog = Some(Dialog {
                    title: "Мало свободной памяти".to_string(),
                    text: format!(
                        "Свободно {} МБ, а игре отдано {} МБ.\nЗакройте браузер и лишние программы, иначе будут тормоза.\n\nВсё равно запустить?",
                        avail, ram
                    ),
                    confirm: Some(Confirm::LowRam),
                });
                return;
            }
        }
        self.start_play();
    }

    fn start_play(&mut self) {
        let ram = self.cfg.ram.unwrap_or_else(engine::default_ram);
        self.cfg.mode = self.mode.clone();
        self.cfg.nick = self.nick.trim().to_string();
        self.cfg.ver = self.ver.clone();
        self.cfg.loader = self.loader.clone();
        engine::save_cfg(&self.cfg);
        self.prog.cancel.store(false, Ordering::SeqCst);
        self.running.store(true, Ordering::SeqCst);

        let mut cfg = self.cfg.clone();
        let (mode, nick, mc, loader) =
            (self.mode.clone(), self.nick.clone(), self.ver.clone(), self.loader.clone());
        let prog = self.prog.clone();
        let shared = self.shared.clone();
        let running = self.running.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let res = engine::run_game(&mut cfg, &mode, &nick, &mc, &loader, ram, &prog);
            // новый токен Ely.by забираем при любом исходе, иначе старый затрёт его в nova.json
            shared.lock().unwrap().cfg_patch = Some(cfg.clone());
            match res {
                Ok((mut child, gdir)) => {
                    prog.say("Игра запущена");
                    if !cfg.close_after {
                        let shared = shared.clone();
                        let ctx = ctx.clone();
                        std::thread::spawn(move || {
                            if let Ok(st) = child.wait() {
                                if !st.success() {
                                    let text = engine::crash_message(&gdir, st.code());
                                    shared.lock().unwrap().dialogs.push(("Игра вылетела".to_string(), text));
                                    ctx.request_repaint();
                                }
                            }
                        });
                    }
                    let mut s = shared.lock().unwrap();
                    if cfg.close_after {
                        s.quit_at = Some(Instant::now() + Duration::from_millis(2500));
                    }
                }
                Err(e) => {
                    if engine::is_cancel(&e) {
                        prog.say("Установка отменена");
                    } else {
                        shared.lock().unwrap().dialogs.push(("Ошибка".to_string(), e.to_string()));
                        prog.say("Ошибка");
                    }
                    prog.set(0, 1);
                }
            }
            running.store(false, Ordering::SeqCst);
            ctx.request_repaint();
        });
    }


    fn column(&mut self, ui: &mut egui::Ui, act: &mut Option<Act>) {
        let inner_w = COL_W - 24.0;
        ui.set_width(COL_W);
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);

        // карточка: аккаунт, версия, кнопки
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.radio_value(&mut self.mode, "offline".to_string(), "Офлайн");
                ui.radio_value(&mut self.mode, "ely".to_string(), "Ely.by (скины)");
                if !self.cfg.ely_token.is_empty() {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(egui::Button::new("Выйти").fill(BG)).clicked() {
                            *act = Some(Act::Logout);
                        }
                    });
                }
            });
            if self.mode == "offline" {
                ui.label(muted("Ник"));
                ui.add(egui::TextEdit::singleline(&mut self.nick).desired_width(inner_w));
                if !engine::nick_ok(self.nick.trim()) {
                    ui.label(RichText::new("3–16 символов: A–Z, 0–9, _").color(AMBER).size(11.0));
                }
            } else if !self.cfg.ely_token.is_empty() && !self.cfg.ely_name.is_empty() {
                ui.label(muted(format!("Вы вошли как: {}", self.cfg.ely_name)));
            } else {
                ui.label(muted("Не авторизован"));
                ui.label(muted("Логин / Email"));
                ui.add(egui::TextEdit::singleline(&mut self.ely_login).desired_width(inner_w));
                ui.label(muted("Пароль (с 2FA: пароль:код)"));
                ui.add(egui::TextEdit::singleline(&mut self.ely_pass).password(true).desired_width(inner_w));
                if ui.add(egui::Button::new("Войти в Ely.by").fill(BG)).clicked() {
                    *act = Some(Act::Ely);
                }
            }
            ui.add_space(2.0);
            // общая высота строки, иначе правый список встаёт ниже левого
            let row_before = ui.spacing().interact_size.y;
            ui.spacing_mut().interact_size.y = 26.0;
            ui.horizontal(|ui| {
                let ver_empty = self.ver.is_empty();
                let loader_empty = self.loader.is_empty();
                if !ver_empty {
                    ui.label(muted("Версия"));
                }
                egui::ComboBox::from_id_salt("ver")
                    .width(if ver_empty { 118.0 } else { 92.0 })
                    .selected_text(picked(if ver_empty { "Выбрать версию" } else { self.ver.as_str() }))
                    .show_ui(ui, |ui| {
                        list_style(ui);
                        // Виртуальный список: рисуются только видимые строки,
                        // иначе при прокрутке рендерится больше сотни версий за кадр и FPS падает.
                        let row_h = ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
                        let total = self.versions.len();
                        egui::ScrollArea::vertical()
                            .max_height(row_h * 10.0)
                            .auto_shrink([true, true])
                            .show_rows(ui, row_h, total, |ui, range| {
                                for i in range {
                                    let selected = self.versions[i] == self.ver;
                                    if ui.selectable_label(selected, self.versions[i].as_str()).clicked() {
                                        self.ver = self.versions[i].clone();
                                    }
                                }
                            });
                    });
                // загрузчик прижат к правому краю, как кнопка "Выйти" и ряд кнопок ниже
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    egui::ComboBox::from_id_salt("loader")
                        .width(if loader_empty { 138.0 } else { 92.0 })
                        .selected_text(picked(if loader_empty { "Выбрать загрузчик" } else { self.loader.as_str() }))
                        .show_ui(ui, |ui| {
                            list_style(ui);
                            for l in ["Vanilla", "Fabric", "Forge", "NeoForge", "Quilt", "OptiFine"] {
                                ui.selectable_value(&mut self.loader, l.to_string(), l);
                            }
                        });
                    if !loader_empty {
                        ui.label(muted("Загрузчик"));
                    }
                });
            });
            ui.spacing_mut().interact_size.y = row_before;
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().button_padding = vec2(2.0, 3.0);
                let w = (ui.available_width() - 3.0 * ui.spacing().item_spacing.x) / 4.0;
                let items = [
                    ("Настройки", Act::Settings),
                    ("Файлы игры", Act::OpenGame),
                    ("Моды", Act::OpenMods),
                    ("Ресурспаки", Act::OpenRes),
                ];
                for (text, a) in items {
                    let b = egui::Button::new(RichText::new(text).size(11.0)).fill(BG);
                    if ui.add_sized([w, 24.0], b).clicked() {
                        *act = Some(a);
                    }
                }
            });
        });
        ui.add_space(6.0);

        // карточка: память
        card(ui, |ui| {
            let bw = inner_w;
            let (total, avail) = self.ram.unwrap_or((4096, 4096));
            if self.ram.is_some() {
                let used = 1.0 - avail as f32 / (total.max(1)) as f32;
                let col = if used < 0.75 {
                    Color32::from_rgb(0xd0, 0xd0, 0xd5)
                } else if used < 0.9 {
                    AMBER
                } else {
                    Color32::from_rgb(0xe0, 0x50, 0x50)
                };
                bar(ui, bw, used, col);
                ui.label(muted(format!(
                    "Занято {:.1} из {:.1} ГБ  ·  свободно {:.1}",
                    total as f32 * used / 1024.0,
                    total as f32 / 1024.0,
                    avail as f32 / 1024.0
                )));
            } else {
                bar(ui, bw, 0.0, ACCENT);
                ui.label(muted("Данные об ОЗУ недоступны"));
            }
            let ram = self.cfg.ram.unwrap_or_else(engine::default_ram);
            let frac = (ram as f32 / total.max(1) as f32).min(1.0);
            let col = if frac > 0.8 { AMBER } else { Color32::from_rgb(0x8f, 0x8f, 0x95) };
            bar(ui, bw, frac, col);
            ui.label(muted(format!(
                "Выделено игре: {} МБ ({:.1} ГБ), {:.0}% памяти",
                ram,
                ram as f32 / 1024.0,
                frac * 100.0
            )));
        });
        ui.add_space(6.0);

        // карточка: статус и кнопка
        let installing = self.installing.load(Ordering::SeqCst);
        let running = self.running.load(Ordering::SeqCst);
        let (label, enabled) = if installing {
            if self.cancelling { ("ОТМЕНА...", false) } else { ("ОТМЕНА", true) }
        } else if running {
            ("ЗАПУСК...", false)
        } else if self.ver.is_empty() || self.loader.is_empty() {
            ("ВЫБЕРИ ВЕРСИЮ", true)
        } else if self.installed {
            ("ИГРАТЬ", true)
        } else {
            ("УСТАНОВИТЬ", true)
        };
        let sub = if self.ver.is_empty() || self.loader.is_empty() {
            "Выбери версию и загрузчик".to_string()
        } else {
            format!("Minecraft {}  ·  {}", self.ver, self.loader)
        };
        let status = self.prog.status();
        let frac = self.prog.frac();
        let bold = self.bold.clone();
        let working = installing || running;
        card(ui, |ui| {
            // статус и полоска нужны только пока идёт установка или запуск
            if working {
                ui.label(muted(status));
                bar(ui, inner_w, frac, ACCENT);
                ui.add_space(4.0);
            }
            if play_button(ui, inner_w, label, &sub, enabled, &bold) {
                *act = Some(Act::Main);
            }
        });
    }


}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.pump(ctx);
        if ctx.input(|i| i.key_pressed(egui::Key::F11)) {
            self.toggle_fs(ctx);
        }
        if self.fs && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.toggle_fs(ctx);
        }
        if self.ram_at.elapsed() > Duration::from_millis(1900) {
            self.ram = sys::ram_info();
            self.ram_at = Instant::now();
        }
        ctx.request_repaint_after(Duration::from_secs(2));
        self.sync_state();

        let screen = ctx.screen_rect();
        let x0 = screen.right() - 14.0 - COL_W;
        let mut act: Option<Act> = None;

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(Color32::BLACK))
            .show(ctx, |ui| {
                let full = ui.max_rect();
                let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                // фон: "custom" ("Своё фото") - картинка пользователя на всё окно, иначе ("Авто фон") - чёрный
                let bg_mode = self.cfg.bg_mode.as_str();
                if bg_mode == "custom" {
                    if let Some(t) = &self.custom_bg {
                        let ts = t.size_vec2();
                        let k = (full.width() / ts.x).max(full.height() / ts.y);
                        let r = Rect::from_center_size(full.center(), ts * k);
                        ui.painter().with_clip_rect(full).image(t.id(), r, uv, Color32::WHITE);
                    }
                }
                // звёзды только на чёрном фоне
                if bg_mode != "custom" {
                    let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
                    draw_stars(ui.painter(), full, ctx.input(|i| i.time) as f32);
                    // анимация идёт и без курсора, стоит только в свёрнутом окне и во время запуска игры
                    if !minimized && !self.running.load(Ordering::SeqCst) {
                        ctx.request_repaint_after(Duration::from_millis(33));
                    }
                }
                // клик по свободному фону: волна
                let bg = ui.interact(full, egui::Id::new("bg"), egui::Sense::click());
                if bg.clicked() {
                    if let Some(p) = bg.interact_pointer_pos() {
                        self.ripple = Some((p, Instant::now()));
                    }
                }
                if let Some((pos, t0)) = self.ripple {
                    let t = t0.elapsed().as_secs_f32() / 0.256;
                    if t >= 1.0 {
                        self.ripple = None;
                    } else {
                        let rings = [(8.0 + 40.0 * t, Color32::from_rgb(0x8a, 0x8a, 0x90)), (3.0 + 26.0 * t, Color32::WHITE)];
                        for (k, (rad, col)) in rings.iter().enumerate() {
                            let wd = (3.0 * (1.0 - t)).floor().max(1.0) + if k == 0 { 1.0 } else { 0.0 };
                            ui.painter().circle_stroke(pos, *rad, Stroke::new(wd, mix(*col, BG_COL, t * 0.9)));
                        }
                        ctx.request_repaint_after(Duration::from_millis(16));
                    }
                }
            });

        // плашка профиля справа сверху
        let ely = self.ely_name();
        let prof_name = match &ely {
            Some(n) => n.clone(),
            None => {
                let n = self.nick.trim();
                if n.is_empty() { "Player".to_string() } else { n.to_string() }
            }
        };
        let prof_sub = if ely.is_some() { "Аккаунт Ely.by" } else { "Офлайн-режим" };
        let avatar = if ely.is_some() && self.skin.is_some() && Some(&self.avatar_for) == ely.as_ref() {
            self.skin.as_ref()
        } else {
            self.logo.as_ref()
        };
        let avatar_id = avatar.map(|t| t.id());
        let name_font = self.bold_font(14.0);
        egui::Area::new(egui::Id::new("profile"))
            .anchor(Align2::RIGHT_TOP, vec2(-14.0, 10.0))
            .order(egui::Order::Middle)
            .show(ctx, |ui| {
                egui::Frame::none().fill(PANEL).rounding(14.0).inner_margin(egui::Margin::symmetric(8.0, 5.0)).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if let Some(id) = avatar_id {
                            ui.add(egui::Image::new(egui::load::SizedTexture::new(id, vec2(32.0, 32.0))).rounding(8.0));
                        }
                        ui.add_space(4.0);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.label(RichText::new(prof_name.as_str()).font(name_font).color(FG));
                            ui.label(muted(prof_sub).size(11.0));
                        });
                        ui.add_space(6.0);
                    });
                });
            });

        // правая колонка меню
        egui::Area::new(egui::Id::new("column"))
            .fixed_pos(pos2(x0, 58.0))
            .order(egui::Order::Middle)
            .show(ctx, |ui| {
                self.column(ui, &mut act);
            });

        self.settings_ui(ctx);
        self.dialog_ui(ctx);

        match act {
            Some(Act::Main) => self.on_main(),
            Some(Act::Ely) => self.do_ely(),
            Some(Act::Logout) => self.ely_logout(),
            Some(Act::Settings) => self.open_settings(),
            Some(Act::OpenGame) => self.open_instance(""),
            Some(Act::OpenMods) => self.open_instance("mods"),
            Some(Act::OpenRes) => self.open_instance("resourcepacks"),
            None => {}
        }
    }
}

fn load_icon() -> Option<egui::IconData> {
    let img = image::load_from_memory(include_bytes!("nova.png")).ok()?.to_rgba8();
    Some(egui::IconData { rgba: img.to_vec(), width: img.width(), height: img.height() })
}

fn main() -> eframe::Result<()> {
    sys::trim_log();
    sys::install_panic_hook();
    // `nova.exe --uninstall` вызывает деинсталлятор перед удалением файлов
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--uninstall") {
        if cfg!(windows) {
            uninstall::cleanup();
        }
        return Ok(());
    }
    let mut cfg = engine::load_cfg();
    if !cfg.instances_ready {
        match engine::adopt_common_files(&sys::mc_dir(), &cfg.ver, &cfg.loader) {
            Ok(()) => {
                cfg.instances_ready = true;
                engine::save_cfg(&cfg);
            }
            Err(e) => {
                sys::log(&format!("перенос в сборку не удался: {e}"));
                sys::message_box(
                    "nova",
                    &format!("Не удалось скопировать миры и моды в отдельную сборку: {e}\n\nСтарые файлы не тронуты. Закройте игру, проверьте место на диске и запустите nova снова."),
                    sys::MB_ICONWARNING,
                );
                return Ok(());
            }
        }
    }
    let (w, h) = parse_size(&cfg.win_size)
        .map(|(w, h)| (w.max(WIN_W), h.max(WIN_H)))
        .unwrap_or((WIN_W, WIN_H));
    let mut vp = egui::ViewportBuilder::default()
        .with_title("nova")
        .with_inner_size([w as f32, h as f32])
        .with_min_inner_size([900.0, 540.0]);
    if let Some(icon) = load_icon() {
        vp = vp.with_icon(icon);
    }
    let opts = eframe::NativeOptions {
        viewport: vp,
        // с vsync окно на Windows отстаёт от мыши при перетаскивании; частоту кадров задаёт request_repaint_after
        vsync: false,
        multisampling: 0,
        depth_buffer: 0,
        stencil_buffer: 0,
        ..Default::default()
    };
    eframe::run_native("nova", opts, Box::new(|cc| Ok(Box::new(App::new(cc, cfg)))))
}

#[cfg(test)]
mod tests {
    use super::parse_size;

    #[test]
    fn parses_window_sizes() {
        assert_eq!(parse_size("1024x640"), Some((1024, 640)));
        assert_eq!(parse_size(" 1280 X 720 "), Some((1280, 720)));
        assert_eq!(parse_size("1024х640"), Some((1024, 640))); // русская «х»
        assert_eq!(parse_size("12x5"), None);
        assert_eq!(parse_size("abc"), None);
    }
}
