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
mod macos_documents;
#[cfg(target_os = "macos")]
mod macos_quit;
#[cfg(target_os = "macos")]
mod macos_menu;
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

// On macOS the real title bar owns the traffic lights, outer corners and fullscreen.
const NATIVE_WINDOW_FRAME: bool = cfg!(target_os = "macos");

fn window_viewport() -> egui::ViewportBuilder {
    egui::ViewportBuilder::default()
        .with_title("RustCode")
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([640.0, 400.0])
        .with_decorations(NATIVE_WINDOW_FRAME)
        .with_icon(ui::icons::app_icon_data(64))
}

fn main() -> eframe::Result {
    #[cfg(windows)]
    if let Some(code) = update::archive_helper_entry() {
        std::process::exit(code);
    }
    if !update::preflight() {
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    if let Err(message) = linux_startup::check() {
        eprintln!("RustCode: {message}");
        std::process::exit(1);
    }

    // 引数にフォルダーやファイルを渡すと、それを開いて起動する。
    let arguments: Vec<_> = std::env::args_os().skip(1).take(2).collect();
    let setup_mode = match arguments.as_slice() {
        [arg] if arg == "--setup-language-servers" => app::StartupSetup::Show,
        [arg] if arg == "--skip-language-server-setup" => app::StartupSetup::Skip,
        _ => app::StartupSetup::Normal,
    };
    let initial: Option<std::path::PathBuf> = if setup_mode == app::StartupSetup::Normal {
        arguments.into_iter().next().map(Into::into)
    } else { None };
    let options = eframe::NativeOptions {
        viewport: window_viewport(),
        centered: true,
        ..Default::default()
    };
    #[cfg(target_os = "macos")]
    let documents = macos_documents::Documents::observe_launch();
    eframe::run_native(
        "RustCode",
        options,
        Box::new(move |cc| {
            #[cfg(target_os = "macos")]
            let quit = macos_quit::QuitTarget::install(cc)?;
            #[cfg(target_os = "macos")]
            let restore_workspace = !documents.has_pending();
            #[cfg(not(target_os = "macos"))]
            let restore_workspace = true;
            let mut app = app::App::new(cc, initial, restore_workspace && setup_mode == app::StartupSetup::Normal);
            if restore_workspace || setup_mode != app::StartupSetup::Normal {
                app.setup_language_servers_at_launch(&cc.egui_ctx, setup_mode);
            }
            #[cfg(target_os = "macos")]
            let app = {
                documents.connect(cc);
                app.with_native_targets(quit, documents)
            };
            Ok(Box::new(app))
        }),
    )
}
