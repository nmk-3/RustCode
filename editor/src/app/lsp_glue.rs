//! アプリと `LanguageService` の橋渡し(担当: lsp エージェント)。
use crate::i18n::{t, tf};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use eframe::egui;

use super::App;
use crate::editor::EditorRequest;
use crate::editor::intel::{IntelCommand, IntelRequest, ResolveToken};
use crate::lsp::{KotlinOffer, LanguageService, LspEvent, Pos, RequestId};
use std::sync::Arc;

/// これより大きい本文は言語サーバーに送らない(打鍵のたびに全文を送るため)。
const MAX_SYNC_BYTES: usize = 3 * 1024 * 1024;

fn syncable(lsp: &LanguageService, doc: &crate::document::Document) -> bool {
    doc.text.len() <= MAX_SYNC_BYTES && lsp.owns_buffer_source(doc.lsp_source.as_deref())
}

#[derive(Default)]
pub(crate) struct LspGlue {
    /// 言語サーバーに開いたと伝えたドキュメント: (パス, 伝えた版)。
    synced: HashMap<u64, (PathBuf, u64)>,
    /// 返事を待っている依頼。
    pending: HashMap<RequestId, Pending>,
    kotlin: Option<KotlinOrigin>,
    kotlin_interaction: u64,
    pub(super) feature: Option<super::lsp_features::Panel>,
    pub(super) outline: super::lsp_features::OutlineState,
}

struct KotlinOrigin {
    request: RequestId,
    salt: u64,
    doc: u64,
    revision: u64,
    interaction: u64,
    at: Pos,
    source: Arc<String>,
}

/// 依頼したエディター(salt)とドキュメント、依頼した位置。
struct Pending {
    salt: u64,
    doc: u64,
    at: Pos,
    /// 補完候補の詳しい情報を聞いた場合の宛先。
    token: ResolveToken,
    /// 依頼の種類。
    kind: std::mem::Discriminant<IntelRequest>,
    /// サーバーを止めたので、返事は空になる。
    cancelled: bool,
}

/// エディターからの依頼: (salt, ドキュメント, 内容)。
pub(crate) type IntelRequests = Vec<(u64, u64, IntelRequest)>;

fn version(revision: u64) -> i32 {
    i32::try_from(revision).unwrap_or(i32::MAX)
}

impl App {
    pub(crate) fn lsp_frame(&mut self, ctx: &egui::Context, requests: IntelRequests, ui_action: bool) {
        if self.lsp.configure_external(&self.settings.external_lsp_servers) {
            self.lsp_glue.synced.clear();
            self.lsp_glue.pending.values_mut().for_each(|p| p.cancelled = true);
            self.lsp_glue.feature = None;
            self.lsp_glue.outline.clear();
        }
        self.lsp.configure(self.settings.lsp_enabled, self.explorer.root(), ctx);
        if let Some(batch) = self.explorer.take_lsp_watch(ctx) {
            if batch.rescan {
                self.lsp.invalidate_watched_files();
            } else {
                self.lsp.did_change_watched_files(&batch.changes);
            }
        }
        self.lsp_sync();
        if ui_action || !Self::quiet_native_search_input(ctx) {
            // Use unconsumed raw-frame input; Escape or move-and-return may leave
            // identical source/caret. The original selection records this frame's epoch.
            self.lsp_glue.kotlin_interaction = self.lsp_glue.kotlin_interaction.wrapping_add(1);
        }
        if self.lsp_glue.kotlin.as_ref().is_some_and(|origin| !self.kotlin_origin_valid(ctx, origin)) {
            let origin = self.lsp_glue.kotlin.take().unwrap();
            self.lsp.cancel_kotlin_completion(origin.request);
        }
        for (salt, doc, request) in requests {
            if let IntelRequest::KotlinCompletion { at, offer, source } = request {
                self.lsp_select_kotlin(ctx, salt, doc, at, offer, source);
            } else {
                self.lsp_request(salt, doc, request);
            }
        }
        let other_modal = self.palette.is_open()
            || self.dialog.is_some()
            || self.git.dialog_open()
            || self.plugins.has_dialog()
            || ctx.memory(|m| m.top_modal_layer().is_some_and(|layer| layer != crate::trust::prompt_layer()));
        let prompt_theme = (!other_modal).then_some(&self.theme);
        for event in self.lsp.poll(prompt_theme) {
            match event {
                LspEvent::Completion { id, items, incomplete, source } => {
                    self.lsp_reply(id, |p| IntelCommand::Completion { at: p.at, items, incomplete, source });
                }
                LspEvent::Resolved { id, item, source } => {
                    self.lsp_reply(id, |p| IntelCommand::Resolved { token: p.token, item: item.map(Box::new), at: p.at, source });
                }
                LspEvent::Hover { id, hover } => {
                    self.lsp_reply(id, |p| IntelCommand::Hover { at: p.at, hover });
                }
                LspEvent::SignatureHelp { id, help } => {
                    self.lsp_reply(id, |p| IntelCommand::SignatureHelp { at: p.at, help });
                }
                LspEvent::Formatting { id, edits, success } => {
                    if self.server_ready(id) {
                        if !success {
                            self.notify(format!("{}: {}", t("Format Document"), t("Has problems")));
                        } else if edits.is_empty() {
                            self.notify(t("No changes"));
                        }
                    }
                    self.lsp_reply(id, |_| IntelCommand::Formatted { edits });
                }
                LspEvent::Definition { id, locations } => {
                    let ready = self.server_ready(id);
                    let Some(p) = self.lsp_glue.pending.remove(&id) else { continue };
                    if p.cancelled || !self.definition_origin_is_active(p.salt, p.doc) {
                        continue;
                    }
                    match locations.into_iter().next() {
                        Some(location) => {
                            let start = location.span.start;
                            self.show_definition(ctx, &location.path, start.line, start.col);
                        }
                        None if ready => self.notify(t("Definition not found")),
                        None => {}
                    }
                }
                LspEvent::Feature { id, kind, result } => self.feature_reply(id, kind, result),
                LspEvent::KotlinEdit { id } => self.lsp_apply_kotlin(ctx, id),
                LspEvent::KotlinDone { id } => {
                    self.lsp_glue.kotlin.take_if(|origin| origin.request == id);
                }
                LspEvent::Diagnostics => ctx.request_repaint(),
                LspEvent::Message(message) => self.notify(message),
            }
        }
    }

    fn kotlin_origin_valid(&self, ctx: &egui::Context, origin: &KotlinOrigin) -> bool {
        #[cfg(target_os = "macos")]
        if self.mac_close.parked || self.mac_close.park_approved || self.mac_close.requested.is_some()
            || self.mac_close.prompt.is_some()
            || self.native_menus.as_ref().is_some_and(|m| !m.root_is_interactive())
        { return false; }
        #[cfg(not(target_os = "macos"))]
        if self.close_input_pending || self.close_after_input { return false; }
        if origin.interaction != self.lsp_glue.kotlin_interaction
            || !self.definition_origin_is_active(origin.salt, origin.doc)
            || self.panel_covers_editor() || self.modal_open(ctx) || self.explorer.delete_dialog_open()
            || self.is_composing() || self.terminal.has_focus() || self.quit_confirmed
            || self.chrome.pending_input.is_some()
            || self.updates.changelog().is_some()
            || self.settings.auto_update && !self.settings_broken
                && (self.updates.offer().is_some() || self.plugins.runtime_update_offer().is_some())
            || ctx.input(|i| !i.focused || i.viewport().close_requested()
                || !i.raw.dropped_files.is_empty()
                || i.raw.events.iter().any(|event| matches!(event, egui::Event::Ime(_) | egui::Event::WindowFocused(false))))
        {
            return false;
        }
        self.index_of(origin.doc).is_some_and(|i| {
            let doc = &self.docs[i];
            doc.revision == origin.revision && syncable(&self.lsp, doc)
                && self.group().editor.kotlin_insertion_ready(ctx, doc, origin.at, &origin.source)
        })
    }

    fn lsp_select_kotlin(&mut self, ctx: &egui::Context, salt: u64, doc: u64, at: Pos, offer: Arc<KotlinOffer>, source: Arc<String>) {
        if self.lsp_glue.kotlin.is_some() { return; }
        let Some(i) = self.index_of(doc) else { return };
        let mut origin = KotlinOrigin { request: 0, salt, doc, revision: self.docs[i].revision, interaction:self.lsp_glue.kotlin_interaction, at, source };
        if !self.kotlin_origin_valid(ctx, &origin) { return; }
        let Some(path) = self.docs[i].path.as_deref() else { return };
        let Some(id) = self.lsp.select_kotlin_completion(path, &offer, at, origin.source.clone()) else { return };
        origin.request = id;
        self.lsp_glue.kotlin = Some(origin);
    }

    fn lsp_apply_kotlin(&mut self, ctx: &egui::Context, id: RequestId) {
        let Some(origin) = self.lsp_glue.kotlin.take_if(|origin| origin.request == id) else {
            self.lsp.apply_selected_kotlin(id, |_| false);
            return;
        };
        if !self.kotlin_origin_valid(ctx, &origin) {
            self.lsp.apply_selected_kotlin(id, |_| false);
            return;
        }
        let i = self.index_of(origin.doc).unwrap();
        let editor = &mut self.groups[self.focused].editor;
        let doc = &mut self.docs[i];
        self.lsp.apply_selected_kotlin(id, |insert| editor.apply_kotlin_insertion(ctx, doc, origin.at, &origin.source, insert));
    }

    fn definition_origin_is_active(&self, salt: u64, doc: u64) -> bool {
        self.group().salt == salt && self.active_text_doc().is_some_and(|i| self.docs[i].id == doc)
    }

    /// 依頼先のサーバーが動いているか。停止や中断で届く空の返事は、「該当なし」と知らせない。
    fn server_ready(&self, id: RequestId) -> bool {
        let doc = self.lsp_glue.pending.get(&id).filter(|p| !p.cancelled).and_then(|p| self.index_of(p.doc));
        // フォルダーの切り替えや無効化のあとは、扱う対象でなくなっている。
        doc.and_then(|i| self.docs[i].path.as_deref()).is_some_and(|p| self.lsp.handles(p))
    }

    /// 定義の場所へ移る。返事を待つ間に別の欄へ移っていたら、移らない。
    pub(crate) fn show_definition(&mut self, ctx: &egui::Context, path: &Path, line: usize, col: usize) {
        if !self.typing_elsewhere(ctx) && self.open_file(path) {
            self.request(EditorRequest::GotoPosition { line, col });
        }
    }

    fn lsp_request(&mut self, salt: u64, doc: u64, request: IntelRequest) {
        let Some(path) = self.index_of(doc).and_then(|i| self.docs[i].path.clone()) else { return };
        // 整形の字下げは、そのエディターで実際に使っているものに合わせる。
        let indent = self
            .groups
            .iter()
            .find(|g| g.salt == salt)
            .map(|g| (g.cursor.indent_size, g.cursor.insert_spaces))
            .filter(|&(size, _)| size > 0)
            .unwrap_or((self.settings.tab_size, self.settings.insert_spaces));
        let mut token = (0, 0);
        let kind = std::mem::discriminant(&request);
        // 吹き出しや候補は最新の返事だけを使う。古い返事が後の表示を上書きしないように。
        let definition = matches!(request, IntelRequest::Definition { .. });
        if definition {
            // Navigation is window-wide: a superseded reply must never switch tabs.
            self.lsp_glue.pending.retain(|_, p| p.kind != kind);
        }
        let latest_only = matches!(
            request,
            IntelRequest::Completion { .. } | IntelRequest::Hover { .. } | IntelRequest::SignatureHelp { .. }
        );
        let empty = match request {
            IntelRequest::Completion { at, .. } => {
                Some(IntelCommand::Completion { at, items: Vec::new(), incomplete: false, source: None })
            }
            IntelRequest::Hover { at } => Some(IntelCommand::Hover { at, hover: None }),
            IntelRequest::SignatureHelp { at } => Some(IntelCommand::SignatureHelp { at, help: None }),
            IntelRequest::Resolve { at, token, .. } => Some(IntelCommand::Resolved { token, item: None, at, source: None }),
            IntelRequest::Format { .. } => Some(IntelCommand::Formatted { edits: Vec::new() }),
            _ => None,
        };
        // 利用者が自分で頼んだ操作は、できないときに理由を知らせる。
        let explicit = matches!(request, IntelRequest::Definition { .. } | IntelRequest::Format { .. });
        let (id, at) = match request {
            IntelRequest::Completion { at, trigger } => (self.lsp.completion(&path, at, trigger), at),
            IntelRequest::Hover { at } => (self.lsp.hover(&path, at), at),
            IntelRequest::Definition { at } => (self.lsp.definition(&path, at), at),
            IntelRequest::SignatureHelp { at } => (self.lsp.signature_help(&path, at), at),
            IntelRequest::Resolve { at, token: wanted, item } => {
                token = wanted;
                (self.lsp.resolve(&path, &item), at)
            }
            IntelRequest::Format { at } => (self.lsp.format(&path, indent.0, indent.1), at),
            IntelRequest::KotlinCompletion { .. } => return,
        };
        if let Some(id) = id {
            if latest_only {
                self.lsp_glue.pending.retain(|_, p| p.salt != salt || p.kind != kind);
            }
            self.lsp_glue.pending.insert(id, Pending { salt, doc, at, token, kind, cancelled: false });
            return;
        }
        // A busy Kotlin server serializes completion and resolve. Keep the
        // live editor state and retry only from a still-open completion popup.
        let busy = matches!(&empty, Some(IntelCommand::Completion { .. } | IntelCommand::Resolved { .. }))
            && self.lsp.kotlin_completion_busy(&path);
        if let Some(command) = empty {
            let command = match command {
                IntelCommand::Completion { at, .. } if busy => IntelCommand::CompletionBusy { at },
                IntelCommand::Resolved { token, .. } if busy => IntelCommand::ResolveBusy { token },
                other => other,
            };
            self.lsp_send(salt, doc, command);
        }
        if explicit {
            self.notify_lsp_unavailable();
        }
    }

    fn notify_lsp_unavailable(&mut self) {
        let why = match self.lsp.status() {
            Some(status) => tf("The language server is unavailable ({status})", &[("status", &status)]),
            None => t("The language server is not available for this file").into_owned(),
        };
        self.notify(why);
    }

    fn lsp_send(&mut self, salt: u64, doc: u64, command: IntelCommand) {
        if let Some(group) = self.groups.iter_mut().find(|g| g.salt == salt) {
            group.editor.request_quietly(doc, EditorRequest::Intel(command));
        }
    }

    fn lsp_reply(&mut self, id: RequestId, command: impl FnOnce(&Pending) -> IntelCommand) {
        let Some(pending) = self.lsp_glue.pending.remove(&id) else { return };
        let command = command(&pending);
        self.lsp_send(pending.salt, pending.doc, command);
    }

    /// 開いた・変わった・閉じたドキュメントを伝える。
    fn lsp_sync(&mut self) {
        let (lsp, synced, docs) = (&mut self.lsp, &mut self.lsp_glue.synced, &self.docs);
        synced.retain(|id, (path, _)| {
            let still = docs.iter().any(|d| d.id == *id && d.path.as_ref() == Some(path) && syncable(lsp, d))
                && lsp.handles(path);
            if !still {
                lsp.did_close(path);
            }
            still
        });
        for doc in docs {
            let Some(path) = doc.path.as_ref().filter(|p| syncable(lsp, doc) && lsp.handles(p)) else { continue };
            match synced.get_mut(&doc.id) {
                None => {
                    if lsp.did_open(path, version(doc.revision), &doc.text) {
                        synced.insert(doc.id, (path.clone(), doc.revision));
                    }
                }
                Some((_, revision)) if *revision != doc.revision => {
                    if lsp.did_change(path, version(doc.revision), &doc.text) {
                        *revision = doc.revision;
                    }
                }
                Some(_) => {}
            }
        }
    }

    pub(crate) fn lsp_after_save(&mut self, id: u64) {
        let Some(i) = self.index_of(id) else { return };
        self.docs[i].sync_revision();
        self.lsp_sync();
        if let Some(path) = &self.docs[i].path
            && self.lsp.handles(path)
        {
            self.lsp.did_save(path, &self.docs[i].text);
        }
    }

    pub(crate) fn restart_lsp(&mut self) {
        self.lsp.restart();
        // 待っている依頼は残す。停止で積まれた空の返事を届けて、エディター側の待ちを終わらせる。
        self.lsp_glue.feature = None;
        self.lsp_glue.outline.clear();
        self.lsp_glue.synced.clear();
        self.lsp_glue.pending.values_mut().for_each(|p| p.cancelled = true);
    }

    /// 言語サーバーのコマンドなら実行して true。
    pub(crate) fn run_lsp_command(&mut self, id: &str, ctx: &egui::Context) -> bool {
        // 使えないファイル(無題や未対応の言語)では、黙って無視せず理由を知らせる。
        if matches!(id, "editor.showHover" | "editor.goToDefinition" | "editor.formatDocument")
            && let Some(i) = self.active_text_doc()
            && !self.docs[i].path.as_deref().is_some_and(|p| self.lsp.handles(p))
        {
            self.notify_lsp_unavailable();
            return true;
        }
        if self.run_lsp_feature_command(id, ctx) { return true; }
        match id {
            "editor.triggerSuggest" => self.request(EditorRequest::Intel(IntelCommand::TriggerSuggest)),
            "editor.showHover" => self.request(EditorRequest::Intel(IntelCommand::ShowHover)),
            "editor.goToDefinition" => self.request(EditorRequest::Intel(IntelCommand::GoToDefinition)),
            "editor.formatDocument" => self.request(EditorRequest::Intel(IntelCommand::FormatDocument)),
            "editor.nextProblem" => self.jump_to_problem(false),
            "editor.previousProblem" => self.jump_to_problem(true),
            "lsp.restart" => {
                self.restart_lsp();
                self.notify(t("Restarting the language server"));
            }
            "preferences.toggleLsp" => {
                self.settings.lsp_enabled = !self.settings.lsp_enabled;
                self.save_settings();
                self.notify(if self.settings.lsp_enabled {
                    t("Language server enabled")
                } else {
                    t("Language server disabled")
                });
            }
            _ => return false,
        }
        true
    }

    fn jump_to_problem(&mut self, back: bool) {
        let Some(path) = self.active_text_doc().and_then(|i| self.docs[i].path.clone()) else { return };
        let cursor = &self.group().cursor;
        let here = Pos { line: cursor.line, col: cursor.col };
        let mut starts: Vec<Pos> = self.lsp.diagnostics(&path).iter().map(|d| d.span.start).collect();
        starts.sort_unstable();
        starts.dedup();
        let target = if back {
            starts.iter().rev().find(|&&p| p < here).or(starts.last())
        } else {
            starts.iter().find(|&&p| p > here).or(starts.first())
        };
        if let Some(&Pos { line, col }) = target {
            self.request(EditorRequest::GotoPosition { line, col });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use eframe::egui::{Key, Modifiers};

    use crate::app::tests::Harness;
    use crate::editor::EditorRequest;
    #[cfg(unix)]
    use crate::lsp::LanguageService;

    #[test]
    fn selected_kotlin_input_epoch_detects_escape_and_roundtrip_keys() {
        let mut h=Harness::new();
        h.idle();
        let before=h.app.lsp_glue.kotlin_interaction;
        h.press(Key::Escape,Modifiers::NONE);
        let after=h.app.lsp_glue.kotlin_interaction;
        assert_ne!(before,after,"Escape can leave the source and caret unchanged");
        h.idle();
        assert_eq!(h.app.lsp_glue.kotlin_interaction,after,"passive frames do not cancel");
        h.frame(vec![crate::app::tests::key_event(Key::ArrowLeft,Modifiers::NONE),
            crate::app::tests::key_event(Key::ArrowRight,Modifiers::NONE)]);
        assert_ne!(h.app.lsp_glue.kotlin_interaction,after,"round trip interaction is still input");
    }

    #[cfg(unix)]
    #[test]
    fn external_buffer_does_not_become_syncable_when_its_link_moves_inside() {
        use std::os::unix::fs::symlink;
        use crate::document::Document;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let external = temp.path().join("one.rs");
        let local = root.join("two.rs");
        std::fs::write(&external, "external text").unwrap();
        std::fs::write(&local, "local text").unwrap();
        let alias = root.join("alias.rs");
        symlink(&external, &alias).unwrap();
        let mut doc = Document::open(1, &alias).unwrap();
        let mut service = LanguageService::default();
        service.configure(true, Some(&root), &eframe::egui::Context::default());
        assert!(!super::syncable(&service, &doc));
        std::fs::remove_file(&alias).unwrap();
        symlink(&local, &alias).unwrap();
        assert!(!super::syncable(&service, &doc)); // the buffer still contains the external bytes
        doc.reload().unwrap();
        assert_eq!(doc.text, "local text");
        assert!(super::syncable(&service, &doc));
    }

    #[test]
    fn definition_reply_requires_the_original_active_text_tab_and_group() {
        let mut h = Harness::new();
        let salt = h.app.group().salt;
        let original = h.app.docs[h.app.active_text_doc().unwrap()].id;
        assert!(h.app.definition_origin_is_active(salt, original));
        assert!(!h.app.definition_origin_is_active(salt.wrapping_add(1), original));
        h.app.new_file();
        assert!(!h.app.definition_origin_is_active(salt, original));
    }

    /// `done` になるまで、実時間を進めながらフレームを回す。
    fn until(h: &mut Harness, seconds: u64, mut done: impl FnMut(&mut Harness) -> bool) -> bool {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(seconds) {
            h.frame(Vec::new());
            if done(h) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    fn settle(h: &mut Harness) {
        assert!(until(h, 30, |h| h.app.lsp_glue.pending.is_empty()));
        h.idle();
    }

    /// Exercise the actual bundled server through the editor using a built
    /// application binary. The test harness itself is not the packaged binary.
    #[test]
    fn completion_and_definition_work_through_the_editor() {
        let Some(exe) = std::env::var_os("RUSTCODE_RX_SMOKE_EXE").map(PathBuf::from) else {
            eprintln!("RUSTCODE_RX_SMOKE_EXE not supplied; packaged rx-lsp smoke runs separately");
            return;
        };
        assert!(exe.is_absolute() && exe.is_file(), "{exe:?}");
        let project = crate::paths::TempDir::new("rx-glue");
        let root = project.0.canonicalize().unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        let helper = root.join("src/helper.rs");
        std::fs::write(&helper, "pub fn add(a: i32, b: i32) -> i32 { a + b }\n").unwrap();
        let main = root.join("src/main.rs");
        let text = "mod helper;\n\nfn main() {\n    let answer = 42;\n    let copied = ans;\n    helper::add(1, 2);\n}\n";
        std::fs::write(&main, text).unwrap();

        let mut h = Harness::new();
        h.app.lsp.use_test_rx_executable(&exe);
        h.app.explorer.set_root(root.clone());
        assert!(h.app.open_file(&main));
        h.idle();
        assert!(until(&mut h, 30, |h| h.app.lsp.is_ready(&main)), "{:?}", h.app.lsp.status());

        // Complete a statically declared local rather than compiler-provided
        // methods such as String.len(), which rx-lsp does not infer.
        let col = text.lines().nth(4).unwrap().find("ans;").unwrap() + 4;
        h.app.request(EditorRequest::GotoPosition { line: 5, col });
        h.idle();
        h.app.run_command("editor.triggerSuggest", Some(&h.ctx.clone()));
        assert!(until(&mut h, 15, |h| h.app.group().editor.selected_completion() == Some("answer")));
        h.press(Key::Enter, Modifiers::NONE);
        let active = h.app.active_text_doc().unwrap();
        assert!(until(&mut h, 10, |h| h.doc(active).contains("let copied = answer;")), "{}", h.doc(active));

        // Closed-file external rewrite must be visible to navigation without
        // opening that file first or invoking an installation/refresh screen.
        // Allow registration and the bounded native watcher debounce to settle.
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(2) {
            h.idle();
            std::thread::sleep(Duration::from_millis(20));
        }
        std::fs::write(&helper, "\n\npub fn add(a: i32, b: i32) -> i32 { a + b }\n").unwrap();
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(3) {
            h.idle();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(until(&mut h, 20, |h| h.app.lsp.is_ready(&main)));
        h.app.request(EditorRequest::GotoPosition { line: 6, col: 13 });
        h.idle();
        h.app.run_command("editor.showHover", Some(&h.ctx.clone()));
        h.idle();
        settle(&mut h);
        h.app.run_command("editor.goToDefinition", Some(&h.ctx.clone()));
        h.idle();
        assert!(until(&mut h, 30, |h| {
            h.app.active_file_doc().is_some_and(|i| h.app.docs[i].name() == "helper.rs")
        }), "{:?}", h.app.toasts);
        h.idle();
        let cursor = &h.app.group().cursor;
        assert_eq!((cursor.line, cursor.col), (3, 8));
        h.app.run_command("view.problems", Some(&h.ctx.clone()));
        h.idle();
    }
}
