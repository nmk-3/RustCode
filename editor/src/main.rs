#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod commands;
mod document;
mod editor;
mod explorer;
mod git;
// 公開する API の一部は、画面を英語の原文に置き換えていく途中のため、まだ使われていない。
#[allow(dead_code)]
mod i18n;
mod job;
#[cfg(any(target_os = "linux", test))]
mod linux_startup;
mod lsp;
#[cfg(target_os = "macos")]
mod macos_quit;
mod palette;
mod paths;
mod platform;
mod plugin;
mod preview;
mod search;
mod settings;
mod shortcuts;
mod terminal;
mod theme;
mod trust;
mod ui;
mod update;

use eframe::egui;

fn main() -> eframe::Result {
    #[cfg(target_os = "linux")]
    if let Err(message) = linux_startup::check() {
        eprintln!("RustCode: {message}");
        std::process::exit(1);
    }

    // 引数にフォルダーやファイルを渡すと、それを開いて起動する。
    let initial: Option<std::path::PathBuf> = std::env::args_os().nth(1).map(Into::into);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("RustCode")
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([640.0, 400.0])
            // タイトルバーとメニューは自前で描く(ui/titlebar.rs)。
            .with_decorations(false)
            .with_icon(ui::icons::app_icon_data(64)),
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        "RustCode",
        options,
        Box::new(move |cc| {
            #[cfg(target_os = "macos")]
            let quit = macos_quit::QuitTarget::install(&cc.egui_ctx)?;
            let app = app::App::new(cc, initial);
            #[cfg(target_os = "macos")]
            let app = app.with_quit_target(quit);
            Ok(Box::new(app))
        }),
    )
}
