use crate::{
    audio,
    config::{self, Config},
    correction_ui::{dark_theme, load_system_font, GREEN, MUTED},
};
use crossbeam_channel::Receiver;
use eframe::egui::{self, RichText};
use std::{cell::RefCell, rc::Rc, time::Duration};

#[cfg(target_os = "macos")]
pub const FLAG: &str = "--settings";

pub fn show(cfg: &Config) -> Option<Config> {
    #[cfg(target_os = "macos")]
    return crate::child::ask(FLAG, cfg);
    #[cfg(windows)]
    window(cfg.clone())
}

#[cfg(target_os = "macos")]
pub fn run_child() -> anyhow::Result<()> {
    crate::child::serve(window)
}

// Only touch options edited here. Config can contain comments, unknown fields and
// custom tables, and some defaults are intentionally absent from older files.
fn edited(text: &str, before: &Config, after: &Config) -> anyhow::Result<String> {
    let mut doc = text.parse::<toml_edit::DocumentMut>()?;
    let on_disk: Config = toml::from_str(text)?;
    macro_rules! setting {
        ($field:ident, $value:expr) => {
            if before.$field != after.$field {
                let key = stringify!($field);
                anyhow::ensure!(
                    on_disk.$field == before.$field || on_disk.$field == after.$field,
                    "{key} changed on disk. Restart Murmur to load the new value."
                );
                let mut value = toml_edit::Value::from($value);
                if let Some(old) = doc.get(key).and_then(toml_edit::Item::as_value) {
                    *value.decor_mut() = old.decor().clone();
                }
                doc[key] = toml_edit::Item::Value(value);
            }
        };
    }
    setting!(live_preview, after.live_preview);
    setting!(message_bubbles, after.message_bubbles);
    setting!(keep_history, after.keep_history);
    setting!(spoken_lists, after.spoken_lists);
    setting!(spoken_commands, after.spoken_commands);
    setting!(drop_stutters, after.drop_stutters);
    setting!(self_corrections, after.self_corrections);
    setting!(small_numbers_as_digits, after.small_numbers_as_digits);
    setting!(format_by_context, after.format_by_context);
    setting!(screen_words, after.screen_words);
    setting!(mic_always_on, after.mic_always_on);
    setting!(mute_output, after.mute_output);
    setting!(microphone, after.microphone.clone());
    setting!(
        hands_free_max_minutes,
        i64::try_from(after.hands_free_max_minutes)?
    );
    setting!(
        idle_unload_minutes,
        i64::try_from(after.idle_unload_minutes)?
    );
    let result = doc.to_string();
    toml::from_str::<Config>(&result)?;
    Ok(result)
}

pub fn save(before: &Config, after: &Config) -> anyhow::Result<()> {
    let path = config::config_dir().join("config.toml");
    let stamp = config::file_stamp(&path);
    let original = std::fs::read_to_string(&path)?;
    let new = edited(&original, before, after)?;
    if new != original
        && matches!(
            config::write_if_unchanged(&path, stamp, &new)?,
            config::SaveOutcome::Conflict
        )
    {
        anyhow::bail!("Settings changed on disk. Please reopen Settings.")
    }
    Ok(())
}

struct Test {
    _stream: audio::Capture,
    rx: Receiver<Vec<f32>>,
    lost: Receiver<()>,
    level: f32,
    heard: bool,
}
impl Test {
    fn start(id: &str) -> anyhow::Result<Self> {
        let (tx, rx) = crossbeam_channel::bounded(24);
        let (signal, lost) = crossbeam_channel::bounded(1);
        Ok(Self {
            _stream: audio::Capture::start_on(tx, signal, id)?,
            rx,
            lost,
            level: 0.,
            heard: false,
        })
    }
}

struct Settings {
    window: crate::platform::Window,
    raised: bool,
    cfg: Config,
    tab: usize,
    inputs: Vec<(String, String)>,
    test: Option<Test>,
    error: String,
    /// The Claude Code command is on the clipboard.
    copied: bool,
    result: Rc<RefCell<Option<Config>>>,
}
impl Settings {
    fn audio(&mut self, ui: &mut egui::Ui) {
        ui.label("Microphone");
        let old = self.cfg.microphone.clone();
        let label = self
            .inputs
            .iter()
            .find(|(id, _)| *id == old)
            .map_or("Unavailable — choose another input", |(_, name)| {
                name.as_str()
            })
            .to_owned();
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("microphone")
                .width(322.)
                .selected_text(label)
                .show_ui(ui, |ui| {
                    for (id, name) in &self.inputs {
                        ui.selectable_value(&mut self.cfg.microphone, id.clone(), name);
                    }
                });
            if ui.button("Refresh").clicked() {
                self.inputs = audio::inputs();
            }
        });
        if old != self.cfg.microphone {
            self.test = None;
            self.error.clear();
        }
        ui.add_space(10.);
        if ui
            .button(if self.test.is_some() {
                "Stop test"
            } else {
                "Test microphone"
            })
            .clicked()
        {
            self.error.clear();
            if self.test.take().is_none() {
                match Test::start(&self.cfg.microphone) {
                    Ok(t) => self.test = Some(t),
                    Err(e) => self.error = e.to_string(),
                }
            }
        }
        if self
            .test
            .as_ref()
            .is_some_and(|t| t.lost.try_recv().is_ok())
        {
            self.error = "Microphone disconnected. Refresh and choose an input.".into();
            self.test = None;
        }
        if let Some(t) = &mut self.test {
            t.level *= 0.72;
            #[cfg(target_os = "macos")]
            const GAIN: f32 = 40.;
            #[cfg(not(target_os = "macos"))]
            const GAIN: f32 = 12.;
            for chunk in t.rx.try_iter() {
                t.level = t.level.max((audio::rms(&chunk) * GAIN).min(1.));
            }
            t.heard |= t.level > 0.03;
            ui.add(egui::ProgressBar::new(t.level).fill(GREEN));
            ui.label(if t.heard {
                "Signal detected. No audio is saved."
            } else {
                "Speak to check the input level."
            });
            ui.ctx().request_repaint_after(Duration::from_millis(50));
        } else {
            ui.label(RichText::new("Testing only measures the input level.").color(MUTED));
        }
        if !self.error.is_empty() {
            ui.colored_label(egui::Color32::LIGHT_RED, &self.error);
        }
        ui.add_space(12.);
        ui.checkbox(&mut self.cfg.mute_output, "Mute speakers while recording");
        ui.checkbox(
            &mut self.cfg.mic_always_on,
            "Keep the mic open between dictations",
        );
    }

    fn panel(&mut self, ui: &mut egui::Ui) {
        let c = &mut self.cfg;
        match self.tab {
            0 => {
                ui.checkbox(&mut c.live_preview, "Show live captions as I speak");
                ui.label(
                    RichText::new("Downloads a separate preview model the first time.")
                        .color(MUTED),
                );
                ui.checkbox(&mut c.message_bubbles, "Show messages near the cursor");
                ui.checkbox(&mut c.keep_history, "Keep history after Murmur quits");
                ui.label(
                    RichText::new("Saved on this computer. Turning it off deletes what was saved.")
                        .color(MUTED),
                );
                if c.keep_history {
                    ui.horizontal(|ui| {
                        if ui.button("Copy Claude Code command").clicked() {
                            self.copied = crate::mcp::claude_code_command()
                                .is_some_and(|cmd| crate::inject::set_clipboard_text(&cmd).is_ok());
                        }
                        let hint = if self.copied {
                            "Copied. Paste it in a terminal."
                        } else {
                            "Lets Claude read your history."
                        };
                        ui.label(RichText::new(hint).color(MUTED));
                    });
                }
                ui.separator();
                ui.label(format!(
                    "Hold {} to dictate. Double-tap for hands-free.",
                    c.ptt_key_label()
                ));
                ui.label("Press Esc to cancel. Change the talk key in the Murmur menu.");
                ui.label("Dictation resumes after you close Settings.");
            }
            1 => {
                ui.checkbox(
                    &mut c.spoken_commands,
                    "Recognize spoken punctuation and commands",
                );
                ui.checkbox(&mut c.drop_stutters, "Remove stutters and false starts");
                ui.checkbox(
                    &mut c.self_corrections,
                    "Use the corrected phrase when I change my mind",
                );
                ui.checkbox(
                    &mut c.small_numbers_as_digits,
                    "Write small numbers as digits",
                );
                ui.checkbox(
                    &mut c.format_by_context,
                    "Format for email, chat and code apps",
                );
                ui.checkbox(&mut c.spoken_lists, "Turn spoken lists into bullets and numbers");
                ui.checkbox(&mut c.screen_words, "Use names from the focused text field");
            }
            2 => self.audio(ui),
            _ => {
                ui.horizontal(|ui| {
                    ui.label("Hands-free limit");
                    ui.add(
                        egui::DragValue::new(&mut c.hands_free_max_minutes)
                            .range(1..=1440)
                            .clamp_existing_to_range(false)
                            .suffix(" min"),
                    );
                });
                ui.horizontal(|ui| {
                    ui.label("Unload idle models and close mic after");
                    ui.add(
                        egui::DragValue::new(&mut c.idle_unload_minutes)
                            .range(0..=1440)
                            .clamp_existing_to_range(false)
                            .suffix(" min"),
                    );
                });
                ui.label(RichText::new("Set idle time to 0 to keep models loaded. A longer idle time reduces reloads but keeps memory in use.").color(MUTED));
                ui.label("For custom symbols, model paths and local AI options, use Open config folder in the Murmur menu.");
            }
        }
    }

    fn draw(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        egui::Frame::new()
            .fill(crate::correction_ui::BG)
            .inner_margin(20)
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                ui.spacing_mut().item_spacing = egui::vec2(10., 9.);
                ui.heading("Settings");
                ui.horizontal(|ui| {
                    for (idx, name) in ["General", "Dictation", "Audio", "Advanced"]
                        .iter()
                        .enumerate()
                    {
                        if ui.selectable_value(&mut self.tab, idx, *name).changed() {
                            self.test = None;
                        }
                    }
                });
                ui.separator();
                ui.add_space(4.);
                ui.allocate_ui(egui::vec2(ui.available_width(), 290.), |ui| {
                    ui.set_min_height(290.);
                    egui::ScrollArea::vertical()
                        .id_salt(self.tab)
                        .show(ui, |ui| {
                            self.panel(ui);
                        });
                });
                ui.separator();
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Save changes").color(egui::Color32::BLACK),
                            )
                            .fill(GREEN),
                        )
                        .clicked()
                    {
                        *self.result.borrow_mut() = Some(self.cfg.clone());
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    if ui.button("Cancel").clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
            });
        // Check Escape after widgets so an open ComboBox popup consumes it first.
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}
impl eframe::App for Settings {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        if !self.raised && ui.ctx().cumulative_frame_nr() > 0 {
            crate::platform::raise(self.window);
            crate::platform::keep_on_top(self.window);
            self.raised = true;
        }
        self.draw(ui);
    }
}
fn window(cfg: Config) -> Option<Config> {
    let result = Rc::new(RefCell::new(None));
    let output = result.clone();
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Murmur — Settings")
            .with_inner_size([500., 490.])
            .with_resizable(false)
            .with_always_on_top(),
        centered: true,
        ..Default::default()
    };
    if let Err(e) = eframe::run_native(
        "murmur-settings",
        opts,
        Box::new(move |cc| {
            dark_theme(&cc.egui_ctx);
            load_system_font(&cc.egui_ctx);
            Ok(Box::new(Settings {
                window: crate::platform::window_of(cc),
                raised: false,
                cfg,
                tab: 0,
                inputs: audio::inputs(),
                test: None,
                error: String::new(),
                copied: false,
                result: output,
            }))
        }),
    ) {
        log::error!("settings: {e}");
    }
    result.take()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_settings_tabs_draw_with_save_visible_and_the_microphone_off() {
        let ctx = egui::Context::default();
        dark_theme(&ctx);
        let mut settings = Settings {
            window: Default::default(),
            raised: false,
            cfg: Config { keep_history: true, ..Config::default() },
            tab: 0,
            inputs: vec![(String::new(), "System default".into())],
            test: None,
            error: String::new(),
            copied: false,
            result: Default::default(),
        };
        for tab in 0..4 {
            settings.tab = tab;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(500., 490.),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| settings.draw(ui));
            output.textures_delta.clear();
            assert!(output.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text()=="Save changes" && t.pos.y < 467.)), "tab {tab}");
            assert!(settings.test.is_none());
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn settings_cross_the_child_process_boundary() {
        let cfg = Config::default();
        let out = crate::child::round_trip(&cfg).unwrap();
        assert_eq!(out.symbols, cfg.symbols);
        assert_eq!(out.microphone, cfg.microphone);
    }

    #[test]
    fn changes_only_selected_values() {
        let input = "# keep\nmute_output = true # sound\nunknown = 42\n[symbols]\ndot = '.'\n";
        let cfg = Config::default();
        let next = Config {
            mute_output: false,
            keep_history: true,
            microphone: "CoreAudio:usb".into(),
            ..cfg.clone()
        };
        let output = edited(input, &cfg, &next).unwrap();
        assert!(output.contains("mute_output = false # sound"));
        assert!(output.contains("unknown = 42"));
        let parsed: Config = toml::from_str(&output).unwrap();
        assert_eq!(parsed.microphone, next.microphone);
        assert!(parsed.keep_history);
        assert_eq!(parsed.symbols.get("dot").unwrap(), ".");
        assert!(edited("microphone = 'elsewhere'", &cfg, &next).is_err());
    }
}
