//! The window: buttons and method on the left, file list on the right.

use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{
    self, Align, Button, Color32, CornerRadius, Frame, Key, Layout, Margin, Modal, Modifiers,
    Panel, RichText, Sense, Stroke, Ui, Vec2,
};
use egui_extras::{Column, TableBuilder};

use crate::menu;
use crate::shred::{self, Method, Progress, Report};
use crate::theme::{self, ACCENT, DANGER};

const SIDEBAR: f32 = 204.0;
const ROW: f32 = 24.0;

struct Item {
    path: PathBuf,
    name: String,
    folder: String,
    is_dir: bool,
    /// None while a folder is still being measured.
    size: Option<u64>,
    selected: bool,
}

struct Job {
    progress: Arc<Progress>,
    done: Receiver<Report>,
}

pub struct App {
    items: Vec<Item>,
    method: Method,
    anchor: usize,
    sizes_tx: Sender<(PathBuf, u64)>,
    sizes_rx: Receiver<(PathBuf, u64)>,
    job: Option<Job>,
    confirm: bool,
    report: Option<Report>,
    status: String,
    close_when_done: bool,
    menu_on: bool,
    confirm_uninstall: bool,
}

impl App {
    pub fn new(paths: Vec<PathBuf>) -> Self {
        let (sizes_tx, sizes_rx) = channel();
        let mut app = App {
            items: Vec::new(),
            method: Method::Random,
            anchor: 0,
            sizes_tx,
            sizes_rx,
            job: None,
            confirm: false,
            report: None,
            status: String::new(),
            close_when_done: false,
            menu_on: menu::is_enabled(),
            confirm_uninstall: false,
        };
        app.add(paths, None);
        app
    }

    fn add(&mut self, paths: Vec<PathBuf>, ctx: Option<&egui::Context>) {
        for path in paths {
            let path = std::path::absolute(&path).unwrap_or(path);
            if self.items.iter().any(|i| i.path == path) {
                continue;
            }
            if let Some(why) = shred::protected_reason(&path) {
                self.status = format!("Not added: {}. {why}.", path.display());
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                self.status = format!("Not found: {}", path.display());
                continue;
            };
            let is_dir = meta.is_dir();
            if is_dir {
                // Measure big folders off the UI thread.
                let (tx, p, ctx) = (self.sizes_tx.clone(), path.clone(), ctx.cloned());
                std::thread::spawn(move || {
                    let size = shred::scan(std::slice::from_ref(&p)).size();
                    let _ = tx.send((p, size));
                    if let Some(ctx) = ctx {
                        ctx.request_repaint();
                    }
                });
            }
            self.items.push(Item {
                name: path
                    .file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy()
                    .into_owned(),
                folder: path
                    .parent()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default(),
                size: (!is_dir).then_some(meta.len()),
                is_dir,
                selected: false,
                path,
            });
            self.report = None;
        }
    }

    fn remove_selected(&mut self) {
        self.items.retain(|i| !i.selected);
        self.anchor = 0;
    }

    fn click(&mut self, index: usize, mods: Modifiers) {
        if mods.shift {
            let (a, b) = (self.anchor.min(index), self.anchor.max(index));
            for (i, item) in self.items.iter_mut().enumerate() {
                item.selected = (a..=b).contains(&i) || (mods.command && item.selected);
            }
        } else if mods.command {
            self.items[index].selected ^= true;
            self.anchor = index;
        } else {
            for (i, item) in self.items.iter_mut().enumerate() {
                item.selected = i == index;
            }
            self.anchor = index;
        }
    }

    fn start(&mut self, ctx: &egui::Context) {
        let progress = Arc::new(Progress::default());
        let (tx, done) = channel();
        let roots: Vec<PathBuf> = self.items.iter().map(|i| i.path.clone()).collect();
        let (shared, method, ctx) = (progress.clone(), self.method, ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(shred::run(&roots, method, &shared));
            ctx.request_repaint();
        });
        self.report = None;
        self.status.clear();
        self.job = Some(Job { progress, done });
    }

    fn poll(&mut self, ctx: &egui::Context) {
        while let Ok((path, size)) = self.sizes_rx.try_recv() {
            if let Some(item) = self.items.iter_mut().find(|i| i.path == path) {
                item.size = Some(size);
            }
        }
        let Some(job) = &self.job else { return };
        match job.done.try_recv() {
            Ok(report) => {
                self.items
                    .retain(|i| std::fs::symlink_metadata(&i.path).is_ok());
                let verb = if report.cancelled { "Stopped" } else { "Done" };
                self.status = format!(
                    "{verb}: {} shredded in {}",
                    plural(report.shredded, "file"),
                    duration(report.elapsed)
                );
                if !report.failed.is_empty() {
                    self.status += &format!(", {} not completed", report.failed.len());
                }
                self.report =
                    (!report.failed.is_empty() || !report.warnings.is_empty()).then_some(report);
                self.job = None;
                if self.close_when_done {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(50));
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.status = "Shredding stopped unexpectedly".into();
                self.job = None;
            }
        }
    }

    fn sidebar(&mut self, ui: &mut Ui, frame: &eframe::Frame) {
        let idle = self.job.is_none();
        let wide = Vec2::new(ui.available_width(), 30.0);
        let button = |ui: &mut Ui, on: bool, text: &str| {
            ui.add_enabled(on, Button::new(text).min_size(wide))
                .clicked()
        };

        if button(ui, idle, "Add File") {
            if let Some(files) = rfd::FileDialog::new().set_parent(frame).pick_files() {
                self.add(files, Some(ui.ctx()));
            }
        }
        if button(ui, idle, "Add Folder") {
            if let Some(dirs) = rfd::FileDialog::new().set_parent(frame).pick_folders() {
                self.add(dirs, Some(ui.ctx()));
            }
        }
        let any_selected = self.items.iter().any(|i| i.selected);
        if button(ui, idle && any_selected, "Remove Item") {
            self.remove_selected();
        }
        if button(ui, idle && !self.items.is_empty(), "Clear List") {
            self.items.clear();
            self.report = None;
            self.status.clear();
        }

        ui.add_space(8.0);
        let c = theme::palette(ui.visuals().dark_mode);
        ui.label(RichText::new("Overwrite Method").color(c.muted).small());
        Frame::new()
            .fill(c.surface)
            .stroke(Stroke::new(1.0, c.border))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    if !idle {
                        ui.disable();
                    }
                    for m in Method::ALL {
                        if radio(ui, self.method == m, m.label()).clicked() {
                            self.method = m;
                        }
                    }
                });
            });

        ui.with_layout(Layout::bottom_up(Align::Center), |ui| {
            if ui.add(Button::new("Cancel").min_size(wide)).clicked() {
                match &self.job {
                    Some(job) => job.progress.cancel.store(true, Relaxed),
                    None => ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close),
                }
            }
            let ready = idle && !self.items.is_empty();
            let shred = Button::new(RichText::new("Shred Files").color(Color32::WHITE).strong())
                .fill(DANGER)
                .stroke(Stroke::NONE)
                .min_size(Vec2::new(wide.x, 34.0));
            if ui.add_enabled(ready, shred).clicked() {
                self.confirm = true;
            }
        });
    }

    fn table(&mut self, ui: &mut Ui) {
        let c = theme::palette(ui.visuals().dark_mode);
        let area = ui.available_rect_before_wrap();
        let mut clicked = None;
        let mods = ui.input(|i| i.modifiers);
        ui.spacing_mut().item_spacing.y = 0.0;

        let name_width = (area.width() * 0.30).max(120.0);
        TableBuilder::new(ui)
            .sense(Sense::click())
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(
                Column::initial(name_width)
                    .at_least(80.0)
                    .clip(true)
                    .resizable(true),
            )
            .column(Column::remainder().at_least(80.0).clip(true))
            .column(Column::exact(84.0))
            .auto_shrink(false)
            .header(28.0, |mut header| {
                for title in ["Name", "Path", "Size"] {
                    header.col(|ui| {
                        ui.add_space(4.0);
                        ui.label(RichText::new(title).color(c.muted));
                    });
                }
            })
            .body(|body| {
                // Only visible rows are built, so huge lists stay smooth.
                body.rows(ROW, self.items.len(), |mut row| {
                    let index = row.index();
                    let item = &self.items[index];
                    row.set_selected(item.selected);
                    row.col(|ui| {
                        ui.add_space(4.0);
                        let name = if item.is_dir {
                            format!("{}{}", item.name, std::path::MAIN_SEPARATOR)
                        } else {
                            item.name.clone()
                        };
                        ui.add(egui::Label::new(name).truncate());
                    });
                    row.col(|ui| {
                        ui.add(
                            egui::Label::new(RichText::new(&item.folder).color(c.muted)).truncate(),
                        )
                        .on_hover_text(item.path.display().to_string());
                    });
                    row.col(|ui| {
                        ui.label(item.size.map_or_else(|| "…".into(), human_size));
                    });
                    if row.response().clicked() {
                        clicked = Some(index);
                    }
                });
            });

        if let Some(index) = clicked {
            if self.job.is_none() {
                self.click(index, mods);
            }
        }

        if self.items.is_empty() {
            let text = ui.painter().layout_no_wrap(
                "Drop files or folders here".into(),
                egui::FontId::proportional(15.0),
                c.muted,
            );
            let at = area.center() - text.size() / 2.0;
            // Keeps the column divider from running through the words.
            let backing = egui::Rect::from_min_size(at, text.size()).expand(10.0);
            ui.painter().rect_filled(backing, 0.0, c.surface);
            ui.painter().galley(at, text, c.muted);
        }
    }

    fn set_menu(&mut self, on: bool) {
        self.status = match menu::set_enabled(on) {
            Ok(()) if on => "Added to the right-click menu".into(),
            Ok(()) => "Removed from the right-click menu".into(),
            Err(e) => format!("Could not change the menu: {e}"),
        };
        self.menu_on = menu::is_enabled();
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        let c = theme::palette(ui.visuals().dark_mode);
        if let Some(job) = &self.job {
            let p = &job.progress;
            let (done, total) = (p.bytes_done.load(Relaxed), p.bytes_total.load(Relaxed));
            let fraction = if total == 0 {
                0.0
            } else {
                done as f32 / total as f32
            };
            let current = p.current.lock().map(|s| s.clone()).unwrap_or_default();
            let text = if p.cancel.load(Relaxed) {
                "Stopping…".to_owned()
            } else {
                format!(
                    "{:.0}%   {} of {} files   {current}",
                    fraction * 100.0,
                    p.files_done.load(Relaxed),
                    p.files_total.load(Relaxed),
                )
            };
            ui.add(egui::Label::new(RichText::new(text).small()).truncate());
            ui.add(
                egui::ProgressBar::new(fraction)
                    .desired_height(6.0)
                    .fill(ACCENT),
            );
            return;
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if menu::SUPPORTED {
                let mut on = self.menu_on;
                let label = RichText::new("Explorer right-click menu").small();
                if ui.checkbox(&mut on, label).changed() {
                    self.set_menu(on);
                }
                if ui.small_button("Uninstall").clicked() {
                    self.confirm_uninstall = true;
                }
            }
            let total: u64 = self.items.iter().filter_map(|i| i.size).sum();
            let text = if !self.status.is_empty() {
                self.status.clone()
            } else if self.items.is_empty() {
                "Ready".into()
            } else {
                format!(
                    "{}, {}",
                    plural(self.items.len(), "item"),
                    human_size(total)
                )
            };
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(text).small().color(c.muted)).truncate());
            });
        });
    }

    fn confirm_dialog(&mut self, ctx: &egui::Context) {
        let mut start = false;
        let modal = Modal::new(egui::Id::unique("confirm")).show(ctx, |ui| {
            ui.set_width(340.0);
            ui.heading(format!("Shred {}?", plural(self.items.len(), "item")));
            ui.add_space(4.0);
            let folders = self.items.iter().filter(|i| i.is_dir).count();
            if folders > 0 {
                ui.label(format!(
                    "Everything inside {} will be destroyed too.",
                    plural(folders, "folder")
                ));
            }
            ui.label("The data is overwritten and deleted. You can't undo this.");
            ui.add_space(10.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Keep files").clicked() {
                    ui.close();
                }
                let go = Button::new(RichText::new("Shred").color(Color32::WHITE).strong())
                    .fill(DANGER)
                    .stroke(Stroke::NONE);
                if ui.add(go).clicked() {
                    start = true;
                }
            });
        });
        if start {
            self.confirm = false;
            self.start(ctx);
        } else if modal.should_close() {
            self.confirm = false;
        }
    }

    fn uninstall_dialog(&mut self, ctx: &egui::Context) {
        let mut go_ahead = false;
        let modal = Modal::new(egui::Id::unique("uninstall")).show(ctx, |ui| {
            ui.set_width(340.0);
            ui.heading("Uninstall CinderShred?");
            ui.add_space(4.0);
            ui.label("This removes the right-click menu and deletes this .exe.");
            ui.add_space(10.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Keep it").clicked() {
                    ui.close();
                }
                if ui.button("Uninstall").clicked() {
                    go_ahead = true;
                }
            });
        });
        if go_ahead {
            self.confirm_uninstall = false;
            match menu::uninstall() {
                Ok(()) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                Err(e) => {
                    self.status = format!("Could not uninstall: {e}");
                    self.menu_on = menu::is_enabled();
                }
            }
        } else if modal.should_close() {
            self.confirm_uninstall = false;
        }
    }

    fn report_dialog(&mut self, ctx: &egui::Context) {
        let Some(report) = &self.report else { return };
        let modal = Modal::new(egui::Id::unique("report")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.heading(if report.failed.is_empty() {
                "Shredded, with warnings"
            } else {
                "Some items were not completed"
            });
            ui.label(&self.status);
            ui.add_space(6.0);
            let lines: Vec<_> = report.failed.iter().chain(&report.warnings).collect();
            let muted = theme::palette(ui.visuals().dark_mode).muted;
            egui::ScrollArea::vertical()
                .max_height(220.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for (path, why) in lines {
                        ui.label(path.display().to_string());
                        ui.label(RichText::new(why).small().color(muted));
                        ui.add_space(4.0);
                    }
                });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Close").clicked() {
                    ui.close();
                }
            });
        });
        if modal.should_close() {
            self.report = None;
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll(ctx);
        // Closing mid-job stops cleanly first.
        if ctx.input(|i| i.viewport().close_requested()) {
            if let Some(job) = &self.job {
                job.progress.cancel.store(true, Relaxed);
                self.close_when_done = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
        }
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let idle = self.job.is_none();
        if idle && !self.confirm && !self.confirm_uninstall && self.report.is_none() {
            let dropped: Vec<PathBuf> = ctx.input(|i| {
                i.raw
                    .dropped_files
                    .iter()
                    .map(|f| f.path().to_path_buf())
                    .collect()
            });
            self.add(dropped, Some(&ctx));
            if ctx.input(|i| i.key_pressed(Key::Delete)) {
                self.remove_selected();
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::A)) {
                self.items.iter_mut().for_each(|i| i.selected = true);
            }
        }

        let c = theme::palette(ui.visuals().dark_mode);
        let pad = Frame::new().fill(c.window).inner_margin(Margin::same(12));

        Panel::left("sidebar")
            .exact_size(SIDEBAR + 24.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(pad)
            .show(ui, |ui| {
                ui.with_layout(Layout::top_down(Align::Center), |ui| {
                    self.sidebar(ui, frame)
                });
            });

        let right = Frame::new().fill(c.window).inner_margin(Margin {
            left: 0,
            right: 12,
            top: 12,
            bottom: 12,
        });
        egui::CentralPanel::default().frame(right).show(ui, |ui| {
            Panel::bottom("status")
                .exact_size(30.0)
                .show_separator_line(false)
                .frame(Frame::new().inner_margin(Margin {
                    top: 6,
                    ..Margin::ZERO
                }))
                .show(ui, |ui| self.status_bar(ui));

            let hovering = idle && ctx.input(|i| !i.raw.hovered_files.is_empty());
            egui::CentralPanel::default()
                .frame(
                    Frame::new()
                        .fill(c.surface)
                        .stroke(Stroke::new(1.0, if hovering { ACCENT } else { c.border }))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::same(6)),
                )
                .show(ui, |ui| self.table(ui));
        });

        if self.confirm {
            self.confirm_dialog(&ctx);
        } else if self.confirm_uninstall {
            self.uninstall_dialog(&ctx);
        } else {
            self.report_dialog(&ctx);
        }
    }
}

/// A radio button with a filled accent dot, like the Windows one.
fn radio(ui: &mut Ui, selected: bool, label: &str) -> egui::Response {
    let response = ui.radio(selected, label);
    if selected && ui.is_rect_visible(response.rect) {
        let width = ui.spacing().icon_width;
        let center = egui::pos2(response.rect.left() + width / 2.0, response.rect.center().y);
        let fill = if ui.is_enabled() {
            ACCENT
        } else {
            ui.visuals().weak_text_color()
        };
        ui.painter().circle_filled(center, width / 2.0, fill);
        ui.painter()
            .circle_filled(center, width / 5.0, Color32::WHITE);
    }
    response
}

pub fn plural(n: usize, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

fn human_size(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut units = ["KB", "MB", "GB", "TB"].into_iter();
    let mut unit = units.next().unwrap();
    while value >= 1024.0 {
        let Some(next) = units.next() else { break };
        value /= 1024.0;
        unit = next;
    }
    format!("{value:.1} {unit}")
}

pub fn duration(d: Duration) -> String {
    let s = d.as_secs_f64();
    if s < 60.0 {
        format!("{s:.2} s")
    } else {
        format!("{} min {} s", d.as_secs() / 60, d.as_secs() % 60)
    }
}
