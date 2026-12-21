use crate::correction_ui::{dark_theme, keycap, load_system_font, BG, BORDER, GREEN, MUTED, TEXT};
use crate::platform::{self, Window};
use eframe::egui::{
    self, text::LayoutJob, text::TextFormat, Color32, CornerRadius, FontId, Frame, Key, Margin, Modifiers, Stroke,
    ViewportCommand,
};
use std::time::{Duration, Instant, SystemTime};

const WIDTH: f32 = 540.0;
const MAX_LIST: f32 = 460.0;
const HOVER: Color32 = Color32::from_rgb(0x2A, 0x2A, 0x2A);

/// How long "Copied" shows on a row after a copy.
fn flash() -> Duration {
    crate::motion::scaled(crate::motion::duration::CONFIRM)
}

fn ago(secs: u64) -> String {
    match secs {
        0..5 => "just now".into(),
        5..60 => format!("{secs} s ago"),
        60..3600 => format!("{} min ago", secs / 60),
        3600..86_400 => format!("{} h ago", secs / 3600),
        _ => format!("{} d ago", secs / 86_400),
    }
}

/// Rows laid out at first, and added by each "Show more": saved history runs to thousands.
const PAGE: usize = 100;

#[derive(Default)]
struct View {
    query: String,
    original: bool,
    expanded: Option<usize>,
    confirm_clear: bool,
    removed: std::rc::Rc<std::cell::RefCell<Vec<usize>>>,
    copy_failed: bool,
    /// Pages asked for beyond the first.
    more: usize,
}

type Row = (String, String, SystemTime);

struct HistoryApp {
    view: View,
    items: Vec<Row>,
    hwnd: Window,
    frame: u32,
    was_focused: bool,
    copied: Option<(usize, Instant)>,
    /// Set once the window has been asked to close. It's drawn a few more times before it goes:
    /// those frames must show the same card, or it blinks out and back.
    closing: bool,
    height: f32,
    /// the talk key's label, for the empty state
    key: String,
}

impl eframe::App for HistoryApp {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        self.draw(ui);
    }
}

impl HistoryApp {
    /// The whole window, apart from eframe itself, so tests can drive it.
    fn draw(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.frame += 1;
        if self.frame == 2 {
            // same as the fix dialog: take focus once shown, then re-pin topmost
            platform::raise(self.hwnd);
            platform::keep_on_top(self.hwnd);
        }
        // Esc or clicking another window closes it
        let focused = ctx.input(|i| i.focused);
        self.was_focused |= focused;
        if !self.closing && (ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) || (self.was_focused && !focused)) {
            self.closing = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }

        let flashing = self.copied.filter(|(_, at)| at.elapsed() < flash());
        if let Some((_, at)) = flashing {
            // one wake-up to clear the flash; never a repaint loop (it starves the overlay and tray)
            ctx.request_repaint_after(flash().saturating_sub(at.elapsed()));
        }

        let empty = self.items.len() == self.view.removed.borrow().len();
        let card = Frame::new()
            .fill(BG)
            .stroke(Stroke::new(1.0, BORDER))
            .corner_radius(CornerRadius::same(14))
            .inner_margin(Margin::symmetric(10, 12))
            .show(ui, |ui| {
                ui.set_width(WIDTH - 22.0);
                ui.horizontal(|ui| {
                    ui.add_space(6.0);
                    let (dot, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                    ui.painter().circle_filled(dot.center(), 4.0, GREEN);
                    let head = if empty { "History" } else { "History · click to copy" };
                    ui.label(egui::RichText::new(head).size(12.0).color(MUTED));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_space(6.0);
                        keycap(ui, "Esc");
                        ui.label(egui::RichText::new("Close").size(12.0).color(MUTED));
                    });
                });
                ui.add_space(6.0);
                if !empty {
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.view.query).hint_text("Search history").desired_width(155.0));
                        if ui.selectable_label(!self.view.original, "Formatted").clicked() { self.view.original = false; self.copied = None; }
                        if ui.selectable_label(self.view.original, "Original").clicked() { self.view.original = true; self.copied = None; }
                        if ui.button(if self.view.confirm_clear { "Clear all?" } else { "Clear" }).clicked() {
                            if self.view.confirm_clear {
                                *self.view.removed.borrow_mut() = (0..self.items.len()).collect();
                            }
                            self.view.confirm_clear = !self.view.confirm_clear;
                        }
                        if self.view.confirm_clear && ui.small_button("Cancel").clicked() { self.view.confirm_clear = false; }
                    });
                    if self.view.copy_failed { ui.label("Clipboard unavailable. Try again."); }
                    ui.add_space(5.0);
                }
                if empty {
                    ui.horizontal(|ui| {
                        ui.add_space(14.0);
                        ui.label(egui::RichText::new(format!("Nothing dictated yet. Hold {} and speak.", self.key)).size(15.0).color(TEXT));
                    });
                    ui.add_space(6.0);
                }
                egui::ScrollArea::vertical().max_height(MAX_LIST).auto_shrink([false, true]).show(ui, |ui| {
                    let query = self.view.query.trim().to_lowercase();
                    let mut found = 0;
                    // again, now that "Clear all?" may have been clicked
                    let empty = self.items.len() == self.view.removed.borrow().len();
                    for (i, (cleaned, raw, at)) in self.items.iter().enumerate().filter(|_| !empty) {
                        let text = if self.view.original { raw } else { cleaned };
                        if self.view.removed.borrow().contains(&i) || (!query.is_empty() && !text.to_lowercase().contains(&query)) { continue; }
                        if found == PAGE * (self.view.more + 1) {
                            if ui.button("Show more").clicked() { self.view.more += 1; }
                            break;
                        }
                        found += 1;
                        let expanded = self.view.expanded == Some(i);
                        let id = ui.scope_id().with(("row", i));
                        let hovered = ctx.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
                        let row = Frame::new()
                            .fill(if hovered { HOVER } else { Color32::TRANSPARENT })
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(8, 6))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.label(egui::RichText::new(ago(at.elapsed().unwrap_or_default().as_secs())).size(11.0).color(MUTED));
                                    if ui.small_button(if expanded { "Collapse" } else { "Expand" }).clicked() {
                                        self.view.expanded = (!expanded).then_some(i);
                                    }
                                    if ui.small_button("Delete").clicked() {
                                        self.view.removed.borrow_mut().push(i);
                                        ctx.request_repaint();
                                    }
                                    if flashing.is_some_and(|(k, _)| k == i) {
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            ui.label(egui::RichText::new("Copied").size(11.0).color(GREEN));
                                        });
                                    }
                                });
                                let mut job = LayoutJob::single_section(
                                    text.clone(),
                                    TextFormat { font_id: FontId::proportional(15.0), color: TEXT, ..Default::default() },
                                );
                                job.wrap.max_width = ui.available_width();
                                if !expanded { job.wrap.max_rows = 3; }
                                job.wrap.overflow_character = Some('…');
                                ui.add(egui::Label::new(job).selectable(false).sense(egui::Sense::click()))
                            })
                            .inner;
                        if row.hovered() != hovered {
                            ctx.data_mut(|d| d.insert_temp(id, row.hovered()));
                            ctx.request_repaint();
                        }
                        if row.clicked() {
                            self.view.copy_failed = false;
                            match crate::inject::set_clipboard_text(text) {
                                Ok(()) => self.copied = Some((i, Instant::now())),
                                Err(e) => { self.view.copy_failed = true; log::error!("history copy: {e}"); }
                            }
                            ctx.request_repaint();
                        }
                    }
                    if found == 0 && !empty { ui.label("No matching dictations"); }
                });
            });

        // Grow or shrink the window to the card so no invisible margin swallows clicks.
        let h = card.response.rect.max.y.ceil() + 1.0;
        if (h - self.height).abs() > 0.5 {
            self.height = h;
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(WIDTH, h)));
        }
    }
}

/// Shows recent dictations, newest first, centred on screen. Blocks until closed.
pub fn show(items: Vec<Row>, key: String) -> Vec<usize> {
    #[cfg(windows)]
    { window(items, key) }
    #[cfg(target_os = "macos")]
    {
        let items = items.into_iter().map(|(t, raw, at)| (t, raw, at.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs())).collect();
        crate::child::ask(FLAG, &Request { items, key }).unwrap_or_default()
    }
}

/// The argument that starts Murmur as the history window.
#[cfg(target_os = "macos")]
pub const FLAG: &str = "--history";

/// Each dictation with when it was heard, in seconds since 1970.
#[cfg(target_os = "macos")]
#[derive(serde::Serialize, serde::Deserialize, Debug, PartialEq)]
struct Request {
    items: Vec<(String, String, u64)>,
    key: String,
}

/// The history window's process.
#[cfg(target_os = "macos")]
pub fn run_child() -> anyhow::Result<()> {
    crate::child::serve(|r: Request| {
        let items = r.items.into_iter().map(|(t, raw, secs)| (t, raw, SystemTime::UNIX_EPOCH + Duration::from_secs(secs))).collect();
        Some(window(items, r.key))
    })
}

fn window(items: Vec<Row>, key: String) -> Vec<usize> {
    let view = View::default();
    let removed = view.removed.clone();
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Murmur — history")
            .with_decorations(false)
            .with_transparent(true)
            .with_always_on_top()
            .with_taskbar(false)
            .with_resizable(false)
            .with_inner_size([WIDTH, 200.0]),
        centered: true,
        ..Default::default()
    };
    let r = eframe::run_native(
        "murmur-history",
        opts,
        Box::new(move |cc| {
            dark_theme(&cc.egui_ctx);
            load_system_font(&cc.egui_ctx);
            let hwnd = platform::window_of(cc);
            Ok(Box::new(HistoryApp { view, items, hwnd, frame: 0, was_focused: false, copied: None, closing: false, height: 0.0, key }))
        }),
    );
    if let Err(e) = r {
        log::error!("history window: {e}");
    }
    removed.take()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn a_request_crosses_to_the_child() {
        let r = Request { items: vec![("first\nline \"quoted\"".into(), "raw".into(), 1500), ("".into(), "".into(), 0)], key: "Right Option".into() };
        assert_eq!(crate::child::round_trip(&r), Some(r));
    }

    #[test]
    fn copied_flash_lasts_the_confirm_token() {
        assert_eq!(flash(), crate::motion::scaled(crate::motion::duration::CONFIRM));
    }

    /// Past the frame that takes focus, so a test doesn't.
    fn app() -> HistoryApp {
        HistoryApp { view: View::default(), items: vec![("hello there".into(), "um hello there".into(), SystemTime::now())], hwnd: Window::default(), frame: 5, was_focused: false, copied: None, closing: false, height: 0.0, key: "Right Ctrl".into() }
    }

    /// Runs one frame, returning the text drawn and whether the window asked to close.
    fn frame(ctx: &egui::Context, app: &mut HistoryApp, events: Vec<egui::Event>) -> (Vec<String>, bool) {
        fn walk(shape: &egui::epaint::Shape, out: &mut Vec<String>) {
            match shape {
                egui::epaint::Shape::Text(t) => out.push(t.galley.text().to_string()),
                egui::epaint::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let input = egui::RawInput { events, ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| app.draw(ui));
        out.textures_delta.clear();
        let mut text = Vec::new();
        out.shapes.iter().for_each(|c| walk(&c.shape, &mut text));
        let close = out.viewport_output.values().any(|v| v.commands.contains(&ViewportCommand::Close));
        (text, close)
    }

    #[test]
    fn the_card_stays_drawn_while_it_closes() {
        let ctx = egui::Context::default();
        let mut app = app();
        frame(&ctx, &mut app, vec![]);
        let esc = egui::Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        let (text, close) = frame(&ctx, &mut app, vec![esc]);
        assert!(close);
        assert!(text.iter().any(|t| t == "hello there"), "closing frame drew {text:?}");
        // a redraw already queued, before the window goes
        let (text, close) = frame(&ctx, &mut app, vec![]);
        assert!(!close, "asks to close once");
        assert!(text.iter().any(|t| t == "hello there"), "next frame drew {text:?}");
    }

    #[test]
    fn history_filters_the_selected_version_and_hides_deleted_rows() {
        let ctx = egui::Context::default();
        let mut app = app();
        app.view.query = "UM".into();
        frame(&ctx, &mut app, vec![]);
        assert!(frame(&ctx, &mut app, vec![]).0.iter().any(|s| s == "No matching dictations"));
        app.view.original = true;
        assert!(frame(&ctx, &mut app, vec![]).0.iter().any(|s| s == "um hello there"));
        app.view.removed.borrow_mut().push(0);
        assert!(frame(&ctx, &mut app, vec![]).0.iter().all(|s| s != "um hello there"));
    }

    #[test]
    fn ago_buckets() {
        assert_eq!(ago(0), "just now");
        assert_eq!(ago(4), "just now");
        assert_eq!(ago(42), "42 s ago");
        assert_eq!(ago(60), "1 min ago");
        assert_eq!(ago(3599), "59 min ago");
        assert_eq!(ago(7200), "2 h ago");
        assert_eq!(ago(86_400 * 3), "3 d ago");
    }

    #[test]
    fn a_long_history_is_laid_out_a_page_at_a_time_and_searched_whole() {
        let ctx = egui::Context::default();
        let items = (0..PAGE + 5).map(|i| (format!("said {i}."), String::new(), SystemTime::now())).collect();
        let mut app = HistoryApp { items, ..app() };
        assert_eq!(app.items.len(), PAGE + 5);
        app.view.query = format!("said {}.", PAGE + 4);
        frame(&ctx, &mut app, vec![]);
        assert!(frame(&ctx, &mut app, vec![]).0.contains(&format!("said {}.", PAGE + 4)));
    }

    #[test]
    fn nothing_dictated_says_how_to_start() {
        let ctx = egui::Context::default();
        let mut app = HistoryApp { items: Vec::new(), key: "Right Ctrl".into(), ..app() };
        let (text, _) = frame(&ctx, &mut app, vec![]);
        assert!(text.iter().any(|t| t == "Nothing dictated yet. Hold Right Ctrl and speak."), "{text:?}");
        assert!(!text.iter().any(|t| t.contains("click to copy")), "nothing to copy: {text:?}");
    }
}
