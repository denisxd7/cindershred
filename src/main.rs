// No console window behind the app on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod handoff;
mod icon;
mod menu;
mod platform;
mod quick;
mod shred;
mod theme;

use std::path::PathBuf;

use eframe::egui;

fn main() -> eframe::Result {
    let mut args: Vec<_> = std::env::args_os().skip(1).collect();

    // `--shred <method> <paths>` is what the right-click menu runs.
    let mut method = None;
    if args.first().is_some_and(|a| a == "--shred") {
        method = args.get(1).and_then(|a| a.to_str()).and_then(menu::from_id);
        args.drain(..args.len().min(2));
    }
    // Otherwise these are files dropped onto the .exe.
    let paths: Vec<PathBuf> = args
        .into_iter()
        .map(|a| std::path::absolute(&a).unwrap_or_else(|_| a.into()))
        .collect();

    // Explorer starts us inside the folder being worked on, and a folder in
    // use can't be renamed or deleted.
    let temp = std::env::temp_dir();
    let _ = std::env::set_current_dir(&temp);

    let Some(method) = method else {
        return window([700.0, 450.0], [580.0, 430.0], move || {
            Box::new(app::App::new(paths))
        });
    };
    match handoff::submit(&temp.join(handoff::FOLDER), menu::id(method), &paths) {
        Ok(Some(inbox)) => window([520.0, 340.0], [440.0, 280.0], move || {
            Box::new(quick::Quick::new(method, inbox))
        }),
        // Another copy is showing the window and has our path.
        Ok(None) => Ok(()),
        // Without the shared folder, still work: confirm in the main window.
        Err(_) => window([700.0, 450.0], [580.0, 430.0], move || {
            Box::new(app::App::new(paths))
        }),
    }
}

fn window(
    size: [f32; 2],
    min: [f32; 2],
    app: impl FnOnce() -> Box<dyn eframe::App> + 'static,
) -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("CinderShred")
            .with_inner_size(size)
            .with_min_inner_size(min)
            .with_icon(theme::icon())
            .with_drag_and_drop(true),
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        "CinderShred",
        options,
        Box::new(|cc| {
            theme::apply(&cc.egui_ctx);
            Ok(app())
        }),
    )
}
