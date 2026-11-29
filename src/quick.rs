//! The small window opened from the right-click menu: confirm, shred, done.

use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Button, Color32, CornerRadius, Frame, Key, Layout, Margin, Panel, RichText,
    Stroke, Ui, Vec2, ViewportCommand,
};

use crate::app::{duration, plural};
use crate::handoff::Inbox;
use crate::shred::{self, Method, Progress, Report};
use crate::theme::{self, ACCENT, DANGER};

/// How long the selection must stop growing before it can be confirmed.
const SETTLE: Duration = Duration::from_millis(700);
/// How long a finished, problem-free window stays up.
const LINGER: Duration = Duration::from_millis(1500);

enum State {
    /// Still receiving items from Explorer.
    Collecting {
        inbox: Inbox,
        last_arrival: Instant,
    },
    Confirm,
    Running {
        progress: Arc<Progress>,
        done: Receiver<Report>,
    },
    Finished {
        report: Report,
        at: Instant,
    },
}

struct Item {
    path: PathBuf,
    is_dir: bool,
}

pub struct Quick {
    method: Method,
    items: Vec<Item>,
    refused: Vec<(PathBuf, String)>,
    state: State,
    close_when_done: bool,
}

impl Quick {
    pub fn new(method: Method, inbox: Inbox) -> Self {
        Quick {
            method,
            items: Vec::new(),
            refused: Vec::new(),
            state: State::Collecting {
                inbox,
                last_arrival: Instant::now(),
            },
            close_when_done: false,
        }
    }

    fn add(&mut self, path: PathBuf) {
        if self.items.iter().any(|i| i.path == path) {
            return;
        }
        if let Some(why) = shred::protected_reason(&path) {
            self.refused.push((path, why.into()));
            return;
        }
        match std::fs::symlink_metadata(&path) {
            Ok(meta) => self.items.push(Item {
                is_dir: meta.is_dir(),
                path,
            }),
            Err(e) => self.refused.push((path, e.to_string())),
        }
    }

    fn start(&mut self, ctx: &egui::Context) {
        let progress = Arc::new(Progress::default());
        let (tx, done) = channel();
        // Exactly what is listed in the window, nothing that arrives later.
        let roots: Vec<PathBuf> = self.items.iter().map(|i| i.path.clone()).collect();
        let (shared, method, ctx) = (progress.clone(), self.method, ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(shred::run(&roots, method, &shared));
            ctx.request_repaint();
        });
        self.state = State::Running { progress, done };
    }

    fn advance(&mut self, ctx: &egui::Context) {
        let mut arrived = Vec::new();
        match &mut self.state {
            State::Collecting {
                inbox,
                last_arrival,
            } => {
                arrived = inbox.take();
                if !arrived.is_empty() {
                    *last_arrival = Instant::now();
                } else if last_arrival.elapsed() >= SETTLE {
                    // Dropping the inbox frees the lock for the next click.
                    self.state = State::Confirm;
                }
                ctx.request_repaint_after(Duration::from_millis(40));
            }
            State::Confirm => {}
            State::Running { done, .. } => match done.try_recv() {
                Ok(report) => {
                    self.finish(report);
                    if self.close_when_done {
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                    ctx.request_repaint();
                }
                Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(50)),
                Err(TryRecvError::Disconnected) => {
                    let mut report = Report::default();
                    let why = "Shredding stopped unexpectedly";
                    report.failed.push((PathBuf::new(), why.into()));
                    self.finish(report);
                }
            },
            State::Finished { report, at } => {
                let clean =
                    report.failed.is_empty() && report.warnings.is_empty() && !report.cancelled;
                if clean && self.refused.is_empty() {
                    match LINGER.checked_sub(at.elapsed()) {
                        Some(left) => ctx.request_repaint_after(left),
                        None => ctx.send_viewport_cmd(ViewportCommand::Close),
                    }
                }
            }
        }
        for path in arrived {
            self.add(path);
        }
    }

    fn finish(&mut self, report: Report) {
        self.state = State::Finished {
            report,
            at: Instant::now(),
        };
    }

    fn heading(&self) -> String {
        match &self.state {
            State::Collecting { .. } => "Reading your selection…".into(),
            State::Confirm if self.items.is_empty() => "Nothing can be shredded".into(),
            State::Confirm => format!("Shred {}?", plural(self.items.len(), "item")),
            State::Running { .. } => "Shredding…".into(),
            State::Finished { report, .. } => {
                let verb = if report.cancelled { "Stopped" } else { "Done" };
                format!(
                    "{verb}: {} shredded in {}",
                    plural(report.shredded, "file"),
                    duration(report.elapsed)
                )
            }
        }
    }

    fn buttons(&mut self, ui: &mut Ui) {
        let size = Vec2::new(96.0, 30.0);
        match &self.state {
            State::Collecting { .. } | State::Confirm => {
                if ui.add(Button::new("Keep files").min_size(size)).clicked() {
                    ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                }
                let ready = matches!(self.state, State::Confirm) && !self.items.is_empty();
                let go = Button::new(RichText::new("Shred").color(Color32::WHITE).strong())
                    .fill(DANGER)
                    .stroke(Stroke::NONE)
                    .min_size(size);
                if ui.add_enabled(ready, go).clicked() {
                    self.start(ui.ctx());
                }
            }
            State::Running { progress, .. } => {
                if ui.add(Button::new("Cancel").min_size(size)).clicked() {
                    progress.cancel.store(true, Relaxed);
                }
            }
            State::Finished { .. } => {
                if ui.add(Button::new("Close").min_size(size)).clicked() {
                    ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                }
            }
        }
    }

    fn body(&self, ui: &mut Ui) {
        let c = theme::palette(ui.visuals().dark_mode);
        match &self.state {
            State::Collecting { .. } | State::Confirm => {
                let rows = self.items.len() + self.refused.len();
                let height = ui.text_style_height(&egui::TextStyle::Body);
                egui::ScrollArea::vertical().auto_shrink(false).show_rows(
                    ui,
                    height,
                    rows,
                    |ui, visible| {
                        for i in visible {
                            match self.items.get(i) {
                                Some(item) => item_row(ui, item, c.muted),
                                None => {
                                    let (path, why) = &self.refused[i - self.items.len()];
                                    let text = format!("Skipped ({why}): {}", path.display());
                                    let text = RichText::new(text).color(DANGER);
                                    ui.add(egui::Label::new(text).truncate());
                                }
                            }
                        }
                    },
                );
            }
            State::Running { progress: p, .. } => {
                let (done, total) = (p.bytes_done.load(Relaxed), p.bytes_total.load(Relaxed));
                let fraction = if total == 0 {
                    0.0
                } else {
                    done as f32 / total as f32
                };
                let current = p.current.lock().map(|s| s.clone()).unwrap_or_default();
                ui.add(egui::Label::new(current).truncate());
                ui.add(
                    egui::ProgressBar::new(fraction)
                        .desired_height(8.0)
                        .fill(ACCENT),
                );
                ui.label(
                    RichText::new(if p.cancel.load(Relaxed) {
                        "Stopping…".to_owned()
                    } else {
                        format!(
                            "{:.0}%   {} of {} files",
                            fraction * 100.0,
                            p.files_done.load(Relaxed),
                            p.files_total.load(Relaxed)
                        )
                    })
                    .color(c.muted),
                );
            }
            State::Finished { report, .. } => {
                let problems = report
                    .failed
                    .iter()
                    .chain(&self.refused)
                    .chain(&report.warnings);
                if report.failed.is_empty()
                    && report.warnings.is_empty()
                    && self.refused.is_empty()
                    && !report.cancelled
                {
                    ui.label("Everything selected was overwritten and deleted.");
                }
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        for (path, why) in problems {
                            ui.label(path.display().to_string());
                            ui.label(RichText::new(why).small().color(c.muted));
                            ui.add_space(4.0);
                        }
                    });
            }
        }
    }
}

/// Name first so it is always readable, then where it is. Hover for the
/// whole path.
fn item_row(ui: &mut Ui, item: &Item, muted: Color32) {
    let mut name = item
        .path
        .file_name()
        .unwrap_or(item.path.as_os_str())
        .to_string_lossy()
        .into_owned();
    if item.is_dir {
        name.push(std::path::MAIN_SEPARATOR);
    }
    let folder = item.path.parent().unwrap_or(&item.path).display();
    ui.horizontal(|ui| {
        ui.add(egui::Label::new(name).truncate());
        let folder = RichText::new(format!("in {folder}")).color(muted);
        ui.add(egui::Label::new(folder).truncate());
    })
    .response
    .on_hover_text(item.path.display().to_string());
}

impl eframe::App for Quick {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.advance(ctx);
        if ctx.input(|i| i.viewport().close_requested()) {
            if let State::Running { progress, .. } = &self.state {
                progress.cancel.store(true, Relaxed);
                self.close_when_done = true;
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            }
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        // Escape backs out, but never confirms or stops a running job.
        if !matches!(self.state, State::Running { .. }) && ui.input(|i| i.key_pressed(Key::Escape))
        {
            ui.ctx().send_viewport_cmd(ViewportCommand::Close);
        }
        let c = theme::palette(ui.visuals().dark_mode);
        let plain = Frame::new().fill(c.window).inner_margin(Margin::same(12));

        Panel::top("heading")
            .show_separator_line(false)
            .frame(plain)
            .show(ui, |ui| {
                ui.heading(self.heading());
                let mut note = format!("Method: {}", self.method.label());
                let folders = self.items.iter().filter(|i| i.is_dir).count();
                if folders > 0 && matches!(self.state, State::Confirm) {
                    note += &format!(
                        ". Everything inside {} goes too.",
                        plural(folders, "folder")
                    );
                }
                ui.label(RichText::new(note).color(c.muted));
            });

        Panel::bottom("buttons")
            .show_separator_line(false)
            .frame(plain)
            .show(ui, |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    self.buttons(ui);
                    if matches!(self.state, State::Collecting { .. } | State::Confirm) {
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.label(RichText::new("You can't undo this.").color(DANGER));
                        });
                    }
                });
            });

        egui::CentralPanel::default()
            .frame(Frame::new().fill(c.window).inner_margin(Margin {
                left: 12,
                right: 12,
                top: 0,
                bottom: 0,
            }))
            .show(ui, |ui| {
                Frame::new()
                    .fill(c.surface)
                    .stroke(Stroke::new(1.0, c.border))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::same(10))
                    .show(ui, |ui| self.body(ui));
            });
    }
}
