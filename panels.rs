//! Окно настроек и диалоги. Это продолжение `impl App` из main.rs.
use crate::theme::*;
use crate::{engine, sys, App, Confirm, Dialog, SettingsState, SIZES, WIN_H, WIN_W};
use crate::{parse_size, spawn_bg_decode, spawn_bg_pick, spawn_self_install};
use eframe::egui;
use egui::{vec2, Align, Align2, Color32, FontId, Layout, RichText, Stroke};

impl App {
    pub(crate) fn open_settings(&mut self) {
        let ri = sys::ram_info();
        let total = ri.map(|r| r.0 as u32).unwrap_or(4096);
        let lo = 512;
        let top = (total.saturating_sub(256)).max(1024);
        let ram = self.cfg.ram.unwrap_or_else(engine::default_ram).clamp(lo, top);
        let size = if self.cfg.win_size.is_empty() {
            format!("{WIN_W}x{WIN_H}")
        } else {
            self.cfg.win_size.clone()
        };
        self.settings = Some(SettingsState {
            separate: self.cfg.separate,
            shared_saves: self.cfg.shared_saves,
            ram,
            ram_text: ram.to_string(),
            close_after: self.cfg.close_after,
            size,
            jvm: self.cfg.jvm_extra.clone(),
            total,
            has_ram: ri.is_some(),
            lo,
            top,
        });
    }

    pub(crate) fn save_settings(&mut self, ctx: &egui::Context, s: &SettingsState) {
        let (w, h) = match parse_size(&s.size) {
            Some(x) => x,
            None => {
                self.info("Размер окна", "Впишите размер так: 1024x640");
                return;
            }
        };
        let (w, h) = (w.max(WIN_W), h.max(WIN_H));
        self.cfg.win_size = format!("{w}x{h}");
        self.cfg.ram = Some(s.ram.clamp(s.lo, s.top));
        self.cfg.close_after = s.close_after;
        self.cfg.separate = s.separate;
        self.cfg.shared_saves = s.shared_saves;
        self.cfg.jvm_extra = s.jvm.trim().to_string();
        engine::save_cfg(&self.cfg);
        if !self.fs {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(vec2(w as f32, h as f32)));
        }
        self.settings = None;
    }

    pub(crate) fn ask_clear_logs(&mut self) {
        let size = engine::dir_size("logs") + engine::dir_size("crash-reports");
        self.dialog = Some(Dialog {
            title: "Очистка".to_string(),
            text: format!("Удалить логи и краш-репорты ({:.1} МБ)?", size as f64 / 1_048_576.0),
            confirm: Some(Confirm::ClearLogs),
        });
    }

    // ---------------------------------------------------------------- интерфейс
    pub(crate) fn settings_ui(&mut self, ctx: &egui::Context) {
        let mut s = match self.settings.clone() {
            Some(s) => s,
            None => return,
        };
        let bold = self.bold.clone();
        let fb = move |sz: f32| FontId::new(sz, bold.clone());
        let (mut save, mut close, mut reset, mut clear, mut logs) = (false, false, false, false, false);
        let (mut shortcut, mut launcher_log, mut uninstall) = (false, false, false);
        let cur_bg = match self.cfg.bg_mode.as_str() {
            "none" => "none",
            "custom" => "custom",
            _ => "image",
        }
        .to_string();
        let mut bg_pick: Option<&'static str> = None;
        let mut bg_choose = false;
        let has_path = !self.cfg.bg_path.is_empty();
        let picking = self.bg_picking;
        let path_name = {
            let n = std::path::Path::new(&self.cfg.bg_path)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            if n.chars().count() > 24 {
                let head: String = n.chars().take(22).collect();
                format!("{head}…")
            } else {
                n
            }
        };

        egui::Window::new("settings")
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .order(egui::Order::Foreground)
            .frame(egui::Frame::none().fill(PANEL).inner_margin(egui::Margin::same(16.0)))
            .show(ctx, |ui| {
                ui.set_width(820.0);
                ui.label(RichText::new("НАСТРОЙКИ").font(fb(11.0)).color(ACCENT_H));
                ui.add_space(6.0);
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(410.0);
                        ui.set_max_width(410.0);
                        ui.label(RichText::new("Оперативная память для игры").font(fb(13.0)));
                        ui.label(
                            RichText::new(format!("{} МБ  ({:.1} ГБ)", s.ram, s.ram as f32 / 1024.0))
                                .font(fb(20.0))
                                .color(ACCENT_H),
                        );
                        ui.spacing_mut().slider_width = 380.0;
                        let before = s.ram;
                        let (lo, top) = (s.lo, s.top);
                        ui.add(egui::Slider::new(&mut s.ram, lo..=top).step_by(128.0).show_value(false));
                        if s.ram != before {
                            s.ram_text = s.ram.to_string();
                        }
                        ui.horizontal(|ui| {
                            ui.label(muted("Или впишите число сами:"));
                            let r = ui.add(
                                egui::TextEdit::singleline(&mut s.ram_text)
                                    .desired_width(60.0)
                                    .horizontal_align(Align::Center),
                            );
                            ui.label(muted("МБ"));
                            if r.changed() {
                                if let Ok(n) = s.ram_text.trim().parse::<u32>() {
                                    s.ram = n.clamp(lo, top);
                                }
                            }
                            if r.lost_focus() {
                                s.ram_text = s.ram.to_string();
                            }
                        });
                        let (rlo, rhi, _) = engine::ram_advice();
                        if s.has_ram && s.ram as f32 > s.total as f32 * 0.8 {
                            ui.label(
                                RichText::new("Много: Windows и другим программам останется мало памяти, возможны тормоза.")
                                    .color(AMBER),
                            );
                        } else {
                            ui.label(muted(format!(
                                "Всего в компьютере {:.1} ГБ. Разумно выделить {}-{} МБ.",
                                s.total as f32 / 1024.0,
                                rlo,
                                rhi
                            )));
                        }
                        ui.add_space(12.0);
                        ui.label(RichText::new("Фон лаунчера").font(fb(12.0)));
                        ui.horizontal(|ui| {
                            for (key, text) in [("image", "Авто фон"), ("custom", "Свой фон"), ("none", "Без фона")] {
                                let on = cur_bg == key;
                                let label = RichText::new(text).color(if on { Color32::WHITE } else { FG });
                                let b = egui::Button::new(label)
                                    .fill(if on { ACCENT } else { BG })
                                    .min_size(vec2(104.0, 26.0));
                                if ui.add_enabled(!picking, b).clicked() {
                                    if key == "custom" && !has_path {
                                        bg_choose = true;
                                    } else {
                                        bg_pick = Some(key);
                                    }
                                }
                            }
                        });
                        if cur_bg == "custom" {
                            ui.horizontal(|ui| {
                                let txt = if picking { "Выбираю файл..." } else { "Выбрать другую картинку..." };
                                if ui.add_enabled(!picking, egui::Button::new(txt).fill(BG)).clicked() {
                                    bg_choose = true;
                                }
                                if !path_name.is_empty() {
                                    ui.label(muted(path_name.as_str()).size(12.0));
                                }
                            });
                            ui.label(muted("Подойдут PNG и JPG. Картинка растягивается на всё окно.").size(12.0));
                        }
                    });
                    ui.add_space(28.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new("Лаунчер").font(fb(12.0)));
                        ui.checkbox(&mut s.close_after, "Закрывать лаунчер после запуска игры");
                        ui.checkbox(&mut s.separate, "Отдельная папка для каждой версии и загрузчика");
                        ui.label(muted("Моды и конфиги не смешиваются между версиями.").size(12.0));
                        ui.checkbox(&mut s.shared_saves, "Общие миры для всех версий и загрузчиков");
                        ui.label(muted("Миры остаются при смене версии или загрузчика. Перед открытием в более старой версии сделайте копию.").size(12.0));
                        ui.add_space(8.0);
                        ui.label(RichText::new("Размер окна лаунчера").font(fb(12.0)));
                        ui.horizontal(|ui| {
                            ui.add(egui::TextEdit::singleline(&mut s.size).desired_width(90.0));
                            egui::ComboBox::from_id_salt("sizes")
                                .selected_text("▾")
                                .width(24.0)
                                .show_ui(ui, |ui| {
                                    for z in SIZES {
                                        if ui.selectable_label(false, z).clicked() {
                                            s.size = z.to_string();
                                        }
                                    }
                                });
                            ui.label(muted(format!("или свой (минимум {}x{})", WIN_W, WIN_H)));
                        });
                        ui.add_space(8.0);
                        ui.label(RichText::new("Дополнительные аргументы Java").font(fb(12.0)));
                        ui.add(egui::TextEdit::singleline(&mut s.jvm).desired_width(340.0));
                        ui.add_space(8.0);
                        ui.label(RichText::new("Обслуживание").font(fb(12.0)));
                        ui.horizontal(|ui| {
                            if ui.add(egui::Button::new("Очистить логи и краш-репорты").fill(BG)).clicked() {
                                clear = true;
                            }
                            if ui.add(egui::Button::new("Папка логов").fill(BG)).clicked() {
                                logs = true;
                            }
                        });
                        ui.horizontal(|ui| {
                            if ui.add(egui::Button::new("Ярлык на рабочем столе").fill(BG)).clicked() {
                                shortcut = true;
                            }
                            if ui.add(egui::Button::new("Лог лаунчера").fill(BG)).clicked() {
                                launcher_log = true;
                            }
                        });
                        if cfg!(windows) && ui.add(egui::Button::new("Удалить nova...").fill(BG)).clicked() {
                            uninstall = true;
                        }
                    });
                });
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    let b = egui::Button::new(RichText::new("Сохранить").color(Color32::WHITE))
                        .fill(ACCENT)
                        .min_size(vec2(110.0, 26.0));
                    if ui.add(b).clicked() {
                        save = true;
                    }
                    if ui.add(egui::Button::new("По умолчанию").fill(BG)).clicked() {
                        reset = true;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(egui::Button::new("Закрыть").fill(BG)).clicked() {
                            close = true;
                        }
                    });
                });
            });

        if let Some(b) = bg_pick {
            self.cfg.bg_mode = b.to_string();
            engine::save_cfg(&self.cfg);
            if b == "custom" {
                if self.custom_bg.is_none() && !self.cfg.bg_path.is_empty() {
                    spawn_bg_decode(self.shared.clone(), ctx.clone(), self.cfg.bg_path.clone());
                }
            } else {
                self.custom_bg = None; // освобождаем память
            }
        }
        if bg_choose && !self.bg_picking {
            self.bg_picking = true;
            spawn_bg_pick(self.shared.clone(), ctx.clone());
        }
        if reset {
            s.size = format!("{WIN_W}x{WIN_H}");
            s.ram = engine::default_ram().clamp(s.lo, s.top);
            s.ram_text = s.ram.to_string();
        }
        if save {
            self.save_settings(ctx, &s);
            return;
        }
        if close {
            self.settings = None;
            return;
        }
        self.settings = Some(s);
        if clear {
            self.ask_clear_logs();
        }
        if logs {
            let gd = engine::game_dir(&self.cfg, &self.ver, &self.loader);
            sys::open_dir(&gd.join("logs"));
        }
        if launcher_log {
            sys::open_dir(&sys::app_dir());
        }
        if uninstall {
            // то же, что кнопка «Удалить» в «Программы и компоненты»: сам спросит про данные игры
            if let Ok(exe) = std::env::current_exe() {
                let _ = std::process::Command::new(exe).arg("--uninstall").spawn();
            }
        }
        if shortcut {
            spawn_self_install(self.shared.clone(), self.ctx.clone(), self.cfg.shortcut_ver, true);
        }
    }

    pub(crate) fn dialog_ui(&mut self, ctx: &egui::Context) {
        let d = match self.dialog.clone() {
            Some(d) => d,
            None => return,
        };
        let title_font = self.bold_font(14.0);
        let (mut yes, mut no) = (false, false);
        egui::Window::new("dialog")
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .order(egui::Order::Foreground)
            .frame(
                egui::Frame::none()
                    .fill(PANEL)
                    .rounding(16.0)
                    .inner_margin(egui::Margin::same(16.0))
                    .stroke(Stroke::new(1.0, ACCENT)),
            )
            .show(ctx, |ui| {
                ui.set_width(380.0);
                ui.set_max_width(380.0);
                ui.label(RichText::new(d.title.as_str()).font(title_font).color(ACCENT_H));
                ui.add_space(6.0);
                ui.label(d.text.as_str());
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if d.confirm.is_some() {
                        if ui.add(egui::Button::new("Да").fill(ACCENT).min_size(vec2(70.0, 24.0))).clicked() {
                            yes = true;
                        }
                        if ui.add(egui::Button::new("Нет").fill(BG).min_size(vec2(70.0, 24.0))).clicked() {
                            no = true;
                        }
                    } else if ui.add(egui::Button::new("OK").fill(ACCENT).min_size(vec2(70.0, 24.0))).clicked() {
                        no = true;
                    }
                });
            });
        if yes || no {
            self.dialog = None;
        }
        if no {
            if let Some(Confirm::SelfInstall) = d.confirm {
                self.cfg.install_asked = true;
                self.cfg.self_install = false;
                engine::save_cfg(&self.cfg);
            }
        }
        if yes {
            match d.confirm {
                Some(Confirm::SelfInstall) => {
                    self.cfg.install_asked = true;
                    self.cfg.self_install = true;
                    engine::save_cfg(&self.cfg);
                    spawn_self_install(self.shared.clone(), self.ctx.clone(), self.cfg.shortcut_ver, false);
                }
                Some(Confirm::VcRuntime) => {
                    self.cfg.vc_ok = true;
                    engine::save_cfg(&self.cfg);
                    self.on_main();
                }
                Some(Confirm::LowRam) => self.start_play(),
                Some(Confirm::ClearLogs) => {
                    let size = engine::dir_size("logs") + engine::dir_size("crash-reports");
                    engine::clear_logs();
                    self.info("Очистка", &format!("Освобождено {:.1} МБ", size as f64 / 1_048_576.0));
                }
                None => {}
            }
        }
    }
}
