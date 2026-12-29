//! Language server setup: local status and explicit consent for managed installs.
use crate::i18n::{t, tf};
use crate::lsp::{
    ServerKind as K, managed,
    provision::{self, Offer},
};
use crate::theme::{self, Theme};
use crate::ui::widgets;
use eframe::egui::{self, RichText};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, TryRecvError},
};

struct Row {
    kind: K,
    language: &'static str,
    tool: &'static str,
    guide: &'static str,
}
const ROWS: [Row; 16] = [
    Row {
        kind: K::Rust,
        language: "Rust",
        tool: "rust-analyzer",
        guide: "https://rust-analyzer.github.io/book/installation.html",
    },
    Row {
        kind: K::Python,
        language: "Python",
        tool: "pylsp / pyright (Python / Node.js)",
        guide: "https://github.com/python-lsp/python-lsp-server",
    },
    Row {
        kind: K::TypeScript,
        language: "JavaScript / TypeScript",
        tool: "typescript-language-server (Node.js)",
        guide: "https://github.com/typescript-language-server/typescript-language-server",
    },
    Row {
        kind: K::Clang,
        language: "C / C++",
        tool: "clangd",
        guide: "https://clangd.llvm.org/installation.html",
    },
    Row {
        kind: K::Go,
        language: "Go",
        tool: "gopls (Go)",
        guide: "https://go.dev/gopls/",
    },
    Row {
        kind: K::Html,
        language: "HTML",
        tool: "vscode-html-language-server (Node.js)",
        guide: "https://github.com/hrsh7th/vscode-langservers-extracted",
    },
    Row {
        kind: K::Css,
        language: "CSS",
        tool: "vscode-css-language-server (Node.js)",
        guide: "https://github.com/hrsh7th/vscode-langservers-extracted",
    },
    Row {
        kind: K::Json,
        language: "JSON",
        tool: "vscode-json-language-server (Node.js)",
        guide: "https://github.com/hrsh7th/vscode-langservers-extracted",
    },
    Row {
        kind: K::Java,
        language: "Java",
        tool: "jdtls (Java)",
        guide: "https://github.com/eclipse-jdtls/eclipse.jdt.ls",
    },
    Row {
        kind: K::CSharp,
        language: "C#",
        tool: "csharp-ls (.NET)",
        guide: "https://github.com/razzmatazz/csharp-language-server",
    },
    Row {
        kind: K::Php,
        language: "PHP",
        tool: "PHPantom / Phpactor",
        guide: "https://phpactor.readthedocs.io/",
    },
    Row {
        kind: K::Ruby,
        language: "Ruby",
        tool: "ruby-lsp (Ruby)",
        guide: "https://github.com/Shopify/ruby-lsp",
    },
    Row {
        kind: K::Swift,
        language: "Swift",
        tool: "sourcekit-lsp (Swift)",
        guide: "https://github.com/swiftlang/sourcekit-lsp",
    },
    Row {
        kind: K::Kotlin,
        language: "Kotlin",
        tool: "kotlin-lsp / intellij-server",
        guide: "https://github.com/Kotlin/kotlin-lsp",
    },
    Row {
        kind: K::Bash,
        language: "Bash",
        tool: "bash-language-server (Node.js)",
        guide: "https://github.com/bash-lsp/bash-language-server",
    },
    Row {
        kind: K::Lua,
        language: "Lua",
        tool: "lua-language-server",
        guide: "https://luals.github.io/",
    },
];

/// The session lives in App, not in the modal. Approved downloads can continue
/// behind the normal editor, and a single queue prevents parallel SDK installs.
#[derive(Default)]
pub(crate) struct Session {
    worker: Option<Receiver<BatchEvent>>,
    cancel: Arc<AtomicBool>,
    selected: BTreeSet<&'static str>,
    active: Option<&'static str>,
    results: BTreeMap<&'static str, Result<(), managed::Failure>>,
}
enum BatchEvent {
    Active(&'static str),
    Result(&'static str, Result<(), managed::Failure>),
    Finished,
}
pub(crate) struct BatchSummary {
    pub installed: usize,
    pub failed: usize,
}
impl Drop for Session {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

impl Session {
    fn busy(&self) -> bool {
        self.worker.is_some()
    }

    fn start(&mut self, selected: &[Offer], ctx: &egui::Context) -> bool {
        if self.busy() || selected.is_empty() || !crate::update::runtime_mutation_allowed() {
            return false;
        }
        let mut unique = BTreeSet::new();
        if selected.iter().any(|o| !unique.insert(o.id))
            || provision::download_bytes(selected).is_none()
        {
            return false;
        }
        let chosen: Vec<_> = selected.iter().map(|o| o.id).collect();
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let egui = ctx.clone();
        let spawn = std::thread::Builder::new()
            .name("lsp-provision".into())
            .spawn(move || {
                // Only explicitly consented immutable registry IDs are queued.
                // Independent providers can fail without blocking remaining ones.
                for id in chosen {
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    let _ = tx.send(BatchEvent::Active(id));
                    egui.request_repaint();
                    let result = provision::install(id, &stop);
                    let _ = tx.send(BatchEvent::Result(id, result));
                    egui.request_repaint();
                }
                let _ = tx.send(BatchEvent::Finished);
                egui.request_repaint();
            });
        if spawn.is_err() {
            return false;
        }
        self.selected = unique;
        for id in &self.selected {
            self.results.remove(id);
        }
        self.worker = Some(rx);
        self.cancel = cancel;
        self.active = None;
        true
    }

    pub(super) fn poll(&mut self) -> Option<BatchSummary> {
        let rx = self.worker.as_ref()?;
        loop {
            match rx.try_recv() {
                Ok(BatchEvent::Active(id)) => self.active = Some(id),
                Ok(BatchEvent::Result(id, result)) => {
                    self.results.insert(id, result);
                }
                Ok(BatchEvent::Finished) | Err(TryRecvError::Disconnected) => {
                    let mut installed = 0;
                    let mut failed = 0;
                    for id in &self.selected {
                        if self.results.get(id).is_some_and(Result::is_ok) {
                            installed += 1;
                        } else {
                            failed += 1;
                            self.results.entry(id).or_insert(Err(
                                if self.cancel.load(Ordering::Acquire) {
                                    managed::Failure::Cancelled
                                } else {
                                    managed::Failure::Storage
                                },
                            ));
                        }
                    }
                    self.worker = None;
                    self.active = None;
                    return Some(BatchSummary { installed, failed });
                }
                Err(TryRecvError::Empty) => return None,
            }
        }
    }
    fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }
}

enum ScanEvent {
    Scanned(Vec<(K, bool)>, Vec<Offer>),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StartupSetup {
    Normal,
    Show,
    Skip,
}

pub(crate) struct Panel {
    available: Vec<Offer>,
    found: Option<Vec<(K, bool)>>,
    worker: Option<Receiver<ScanEvent>>,
    selected: BTreeSet<&'static str>,
    confirm: Option<Offer>,
    pub(super) onboarding: bool,
    refresh_requested: bool,
    scan_failed: bool,
}

fn failure_message(error: managed::Failure) -> std::borrow::Cow<'static, str> {
    match error {
        managed::Failure::Network => t("Download failed. Check the network and retry."),
        managed::Failure::Integrity => t("Verification failed. No server was replaced."),
        managed::Failure::Storage => {
            t("Private storage is unavailable or unsafe. No server was replaced.")
        }
        managed::Failure::DiskSpace => t("Not enough free storage for this managed server."),
        managed::Failure::Cancelled => t("Operation cancelled"),
        managed::Failure::Unsupported => t("Managed install is unavailable on this system."),
        managed::Failure::Prerequisite => t("A required language server runtime is unavailable."),
    }
}
fn allow_download(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.focused && !i.viewport().close_requested() && !i.key_pressed(egui::Key::Escape))
}

impl Panel {
    pub(super) fn new(ctx: &egui::Context) -> Self {
        Self::with_onboarding(ctx, false)
    }
    pub(super) fn onboarding(ctx: &egui::Context) -> Self {
        Self::with_onboarding(ctx, true)
    }
    fn with_onboarding(ctx: &egui::Context, onboarding: bool) -> Self {
        let mut panel = Self {
            available: vec![],
            found: None,
            worker: None,
            selected: BTreeSet::new(),
            confirm: None,
            onboarding,
            refresh_requested: false,
            scan_failed: false,
        };
        panel.scan(ctx);
        panel
    }
    fn scan(&mut self, ctx: &egui::Context) {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        self.scan_failed = false;
        if std::thread::Builder::new()
            .name("lsp-install-scan".into())
            .spawn(move || {
                // Local status only; no release metadata or package downloads.
                let _ = tx.send(ScanEvent::Scanned(
                    managed::installed(),
                    provision::offers(),
                ));
                ctx.request_repaint();
            })
            .is_ok()
        {
            self.worker = Some(rx)
        } else {
            self.scan_failed = true;
        }
    }
    fn poll(&mut self, session: &mut Session) -> bool {
        let Some(rx) = &self.worker else { return false };
        match rx.try_recv() {
            Ok(ScanEvent::Scanned(found, offers)) => {
                if !session.busy() {
                    session.results.retain(|id, result| {
                        result.is_err()
                            || offers.iter().find(|o| o.id == *id).is_some_and(|o| {
                                o.kinds
                                    .iter()
                                    .all(|k| found.iter().any(|(kind, m)| kind == k && *m))
                            })
                    });
                }
                let old_selection = self.found.is_some().then(|| self.selected.clone());
                self.selected = offers
                    .iter()
                    .filter(|o| {
                        !o.kinds
                            .iter()
                            .all(|k| found.iter().any(|(kind, m)| k == kind && *m))
                    })
                    .map(|o| o.id)
                    .collect();
                if let Some(old) = old_selection {
                    self.selected.retain(|id| old.contains(id));
                }
                self.found = Some(found);
                self.available = offers;
                self.worker = None;
                std::mem::take(&mut self.refresh_requested)
            }
            Err(TryRecvError::Disconnected) => {
                self.worker = None;
                self.scan_failed = true;
                false
            }
            Err(TryRecvError::Empty) => false,
        }
    }
    fn managed_known(&self, offer: Offer, session: &Session) -> bool {
        session.results.get(offer.id).is_some_and(Result::is_ok)
            || self.found.as_ref().is_some_and(|f| {
                offer
                    .kinds
                    .iter()
                    .all(|k| f.iter().any(|(kind, m)| k == kind && *m))
            })
    }
    fn selected_offers(&self, session: &Session) -> Vec<Offer> {
        self.available
            .iter()
            .copied()
            .filter(|o| self.selected.contains(o.id) && !self.managed_known(*o, session))
            .collect()
    }

    /// Return (keep panel open, refresh normal LSP discovery, setup decision resolved).
    pub(super) fn show(
        &mut self,
        session: &mut Session,
        ui: &mut egui::Ui,
        theme: &Theme,
        ctx: &egui::Context,
    ) -> (bool, bool, bool) {
        let refresh = self.poll(session);
        let mut resolved = false;
        ui.label(RichText::new(t("Language Server Setup")).font(theme::semibold(ctx, 19.0)));
        ui.label(
            RichText::new(t("Install a verified server or configure an existing one."))
                .color(theme.text_dim),
        );
        ui.add_space(8.0);
        if let Some(offer) = self.confirm
            && !session.busy()
        {
            ui.label(RichText::new(offer.name).font(theme::semibold(ctx, 16.0)));
            ui.label(format!("{} · {}", offer.publisher, offer.version));
            ui.hyperlink_to(t("Official release"), offer.release_page);
            if !offer.prerequisite.is_empty() {
                ui.label(
                    RichText::new(offer.prerequisite)
                        .small()
                        .color(theme.text_dim),
                );
            }
            ui.label(t("Download and verify this exact release in your private RustCode data folder? No system tools are installed."));
            if offer.id == "rust-analyzer" {
                ui.label(RichText::new(t("Only trusted workspaces may start language servers. Rust and its standard library are still required.")).color(theme.text_dim));
            } else {
                ui.label(
                    RichText::new(t("Only trusted workspaces may start language servers."))
                        .color(theme.text_dim),
                );
            }
            egui::ScrollArea::vertical()
                .max_height((ctx.content_rect().height() - 310.0).clamp(80.0, 250.0))
                .show(ui, |ui| {
                    for asset in offer.assets {
                        ui.label(format!(
                            "{} · {:.1} MiB",
                            asset.name,
                            asset.bytes as f64 / 1048576.0
                        ));
                        ui.label(RichText::new("SHA-256").small().color(theme.text_dim));
                        ui.add(
                            egui::Label::new(RichText::new(asset.sha256).monospace().small())
                                .wrap(),
                        );
                    }
                });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if widgets::button(ui, theme, &t("Cancel"), false).clicked() {
                    self.confirm = None;
                }
                if widgets::button(ui, theme, &t("Install server"), true).clicked()
                    && allow_download(ctx)
                    && session.start(&[offer], ctx)
                {
                    self.confirm = None;
                    self.onboarding = false;
                    resolved = true;
                }
            });
            return (true, refresh, resolved);
        }
        if self.onboarding {
            ui.label(t("Choose the language servers you want RustCode to manage. Downloads stay in private application storage; existing system tools are not changed."));
        }
        ui.horizontal(|ui| {
            if session.busy() {
                ui.spinner();
                let active = session
                    .active
                    .and_then(|id| self.available.iter().find(|o| o.id == id))
                    .map(|o| o.name)
                    .unwrap_or("");
                ui.label(format!("{} {active}", t("Downloading and verifying…")));
                let done = session
                    .selected
                    .iter()
                    .filter(|id| session.results.contains_key(**id))
                    .count();
                ui.label(format!("{done}/{}", session.selected.len()));
                if widgets::compact_button_variant(
                    ui,
                    theme,
                    &t("Cancel"),
                    widgets::Variant::Secondary,
                )
                .clicked()
                {
                    session.cancel();
                }
            } else if self.worker.is_some() {
                ui.spinner();
                ui.label(t("Checking installed servers…"));
            } else if widgets::compact_button_variant(
                ui,
                theme,
                &t("Refresh"),
                widgets::Variant::Secondary,
            )
            .clicked()
            {
                self.refresh_requested = true;
                self.scan(ctx);
            }
        });
        if self.scan_failed {
            ui.label(
                RichText::new(t(
                    "Private storage is unavailable or unsafe. No server was replaced.",
                ))
                .color(theme.warning),
            );
        }
        let selected = self.selected_offers(session);
        let estimate = provision::download_bytes(&selected);
        let disk = provision::disk_bytes(&selected);
        if !session.busy() && self.found.is_some() {
            ui.horizontal_wrapped(|ui| {
                if let Some(bytes) = estimate {
                    ui.label(tf(
                        "Selected downloads: {count} providers · up to {size} MiB",
                        &[
                            ("count", &selected.len()),
                            ("size", &format!("{:.1}", bytes as f64 / 1048576.0)),
                        ],
                    ));
                }
                ui.add_enabled_ui(
                    !selected.is_empty() && estimate.is_some() && disk.is_some() && self.worker.is_none(),
                    |ui| {
                        if widgets::button(ui, theme, &t("Install selected"), true).clicked()
                            && allow_download(ctx)
                            && session.start(&selected, ctx)
                        {
                            self.onboarding = false;
                            resolved = true;
                        }
                    },
                );
            });
            if let Some(bytes) = disk {
                ui.label(RichText::new(tf("Estimated disk space during setup: {size} GiB",
                    &[("size", &format!("{:.1}", bytes as f64 / 1073741824.0))]))
                    .small().color(theme.text_dim));
            }
        }
        ui.separator();
        let max_height = (ctx.content_rect().height() - 320.0).clamp(65.0, 440.0);
        egui::ScrollArea::vertical()
            .id_salt("managed-lsp-list")
            .max_height(max_height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin {
                        right: 12,
                        ..egui::Margin::ZERO
                    })
                    .show(ui, |ui| {
                        for row in ROWS {
                            let available = self
                                .available
                                .iter()
                                .find(|o| o.kinds.contains(&row.kind))
                                .copied();
                            let known = self
                                .found
                                .as_ref()
                                .and_then(|f| f.iter().find(|(k, _)| *k == row.kind))
                                .copied();
                            let completed =
                                available.and_then(|o| session.results.get(o.id)).copied();
                            let is_managed = known.is_some_and(|(_, m)| m)
                                || completed.is_some_and(|r| r.is_ok());
                            let active = available
                                .is_some_and(|o| session.active == Some(o.id) && session.busy());
                            let queued = available.is_some_and(|o| {
                                session.busy()
                                    && session.selected.contains(o.id)
                                    && !session.results.contains_key(o.id)
                            });
                            let status = if active {
                                t("Downloading and verifying…")
                            } else if queued {
                                t("Waiting to install")
                            } else if is_managed {
                                t("Managed · verified on launch")
                            } else if completed.is_some_and(|r| r.is_err()) {
                                t("Setup incomplete")
                            } else if known.is_some() {
                                t("Found on system")
                            } else if self.found.is_none() && self.worker.is_some() {
                                t("Checking installed servers…")
                            } else if available.is_some() {
                                t("Managed install available")
                            } else {
                                t("Manual setup")
                            };
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.set_width((ui.available_width() - 145.0).max(125.0));
                                    ui.label(
                                        RichText::new(row.language)
                                            .font(theme::semibold(ctx, 14.0)),
                                    );
                                    ui.label(RichText::new(row.tool).small().color(theme.text_dim));
                                    let status = if is_managed {
                                        if let Some(o) = available {
                                            format!("{status} · {}", o.version).into()
                                        } else {
                                            status
                                        }
                                    } else {
                                        status
                                    };
                                    ui.label(RichText::new(status).small().color(
                                        if is_managed || known.is_some() {
                                            theme.text
                                        } else {
                                            theme.text_dim
                                        },
                                    ));
                                    if let Some(Err(error)) = completed {
                                        ui.label(
                                            RichText::new(failure_message(error))
                                                .small()
                                                .color(theme.warning),
                                        );
                                    }
                                    if let Some(o) = available {
                                        if !is_managed {
                                            ui.label(
                                                RichText::new(format!(
                                                    "{} · {}",
                                                    o.publisher, o.version
                                                ))
                                                .small()
                                                .color(theme.text_dim),
                                            );
                                            ui.label(
                                                RichText::new(o.prerequisite)
                                                    .small()
                                                    .color(theme.text_dim),
                                            );
                                        }
                                    } else if let Some(required) = provision::prerequisite(row.kind)
                                    {
                                        ui.label(
                                            RichText::new(required).small().color(theme.text_dim),
                                        );
                                    }
                                });
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if let Some(offer) =
                                            available.filter(|o| !self.managed_known(*o, session))
                                        {
                                            ui.add_enabled_ui(
                                                !session.busy() && self.worker.is_none(),
                                                |ui| {
                                                    if widgets::compact_button_variant(
                                                        ui,
                                                        theme,
                                                        &t("Install server"),
                                                        widgets::Variant::Primary,
                                                    )
                                                    .clicked()
                                                    {
                                                        self.confirm = Some(offer);
                                                    }
                                                    if offer.kinds.first() == Some(&row.kind) {
                                                        let mut checked =
                                                            self.selected.contains(offer.id);
                                                        if ui
                                                            .checkbox(&mut checked, "")
                                                            .on_hover_text(t(
                                                                "Include in selected setup",
                                                            ))
                                                            .changed()
                                                        {
                                                            if checked {
                                                                self.selected.insert(offer.id);
                                                            } else {
                                                                self.selected.remove(offer.id);
                                                            }
                                                        }
                                                    }
                                                },
                                            );
                                        } else {
                                            ui.hyperlink_to(t("Setup guide"), row.guide);
                                        }
                                    },
                                );
                            });
                            ui.add_space(2.0);
                            ui.separator();
                        }
                    });
            });
        ui.label(
            RichText::new(t("Only trusted workspaces may start language servers."))
                .small()
                .color(theme.text_dim),
        );
        if session.results.values().any(Result::is_ok) {
            ui.label(
                RichText::new(t("Managed server installed."))
                    .small()
                    .color(theme.text_dim),
            );
        }
        let close = ui
            .with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                widgets::button(
                    ui,
                    theme,
                    &if session.busy() {
                        t("Continue editing")
                    } else if self.onboarding {
                        t("Skip for now")
                    } else {
                        t("Close")
                    },
                    false,
                )
                .clicked()
            })
            .inner;
        (!close, refresh, resolved || close && self.onboarding)
    }
}
