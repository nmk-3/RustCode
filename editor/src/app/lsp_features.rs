//! Explicit LSP tools. UI state is transient, and source edits remain reviewable
//! unsaved buffers. All candidates are preflighted before any buffer is changed.
use super::{App, TabContent};
use crate::{
    document::Document,
    editor::EditorRequest,
    i18n::{t, tf},
    lsp::{
        FeatureEdit, FeatureKind, FeatureRow, FeatureVersion, LanguageService, Pos, RequestId, checked_position,
        checked_ranges, parse_actions, parse_edit, parse_rows, strict_local_uri,
    },
};
use eframe::egui::{self, RichText};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, channel},
    },
    time::{Duration, Instant},
};

#[path = "lsp_navigation.rs"]
mod navigation;
pub(super) use navigation::OutlineState;

const MAX_SNAPSHOT_FILES: usize = 512;
const MAX_SNAPSHOT_BYTES: u64 = 32 * 1024 * 1024;
const MAX_PREVIEW_BYTES: usize = 12 * 1024 * 1024;
const MAX_DISPLAY_BYTES: usize = 128 * 1024;

enum Stage {
    Input,
    Scan(SnapshotJob),
    Start,
    Waiting(RequestId, Instant),
    Rows(Vec<FeatureRow>),
    Actions(Vec<(String, Vec<FeatureEdit>)>),
    Preview(String, Vec<PreviewFile>),
    Failed,
}
struct SnapshotJob {
    receiver: Receiver<BTreeMap<PathBuf, [u8; 32]>>,
    cancel: Arc<AtomicBool>,
    started: Instant,
}
impl Drop for SnapshotJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}
#[derive(Clone)]
struct OpenSnapshot {
    id: u64,
    revision: u64,
    source: PathBuf,
    wire: Option<FeatureVersion>,
}
struct Origin {
    salt: u64,
    id: u64,
    revision: u64,
    path: PathBuf,
    root: PathBuf,
    canonical_root: PathBuf,
    at: Pos,
    server: FeatureVersion,
    open: Vec<OpenSnapshot>,
    disk: BTreeMap<PathBuf, [u8; 32]>,
}
pub(super) struct Panel {
    kind: FeatureKind,
    origin: Origin,
    stage: Stage,
    input: String,
    original_name: String,
    filter: String,
    focused: bool,
    rename_preview: bool,
    rename_composing: bool,
    nav: navigation::NavState,
}
struct PreviewFile {
    uri: String,
    path: PathBuf,
    before: String,
    after: String,
    open_id: Option<u64>,
    revision: Option<u64>,
    wire: Option<FeatureVersion>,
    staged: Option<Document>,
    disk: [u8; 32],
    changes: Vec<(usize, String, String)>,
}
enum Intent {
    Submit,
    RenameSubmit { preview: bool },
    Close,
    Jump(FeatureRow),
    Preview(usize),
    Apply,
}

fn rename_input_id() -> egui::Id {egui::Id::unique("lsp-inline-rename-input")}

fn rename_placement(caret:egui::Rect, viewport:egui::Rect)->(egui::Pos2,f32){
    let inner=(viewport.width()-20.0).clamp(48.0,330.0);
    let width=inner+14.0;
    let height=76.0;
    let x=caret.left().clamp(viewport.left()+2.0,(viewport.right()-width-2.0).max(viewport.left()+2.0));
    let below=caret.bottom()+3.0;
    let y=if below+height<=viewport.bottom() { below } else { caret.top()-height-3.0 };
    let y=y.clamp(viewport.top()+2.0,(viewport.bottom()-height-2.0).max(viewport.top()+2.0));
    (egui::pos2(x,y),inner)
}

// Consume a real rename submission only after the IME has finished. Enter
// associated with a Preedit or Commit event belongs to the IME, not LSP.
fn rename_enter(ctx: &egui::Context, composing: &mut bool) -> Option<bool> {
    let mut ime_event = false;
    ctx.input(|i| {
        for event in &i.events {
            match event {
                egui::Event::Ime(egui::ImeEvent::Preedit { text, .. }) => {
                    *composing = !text.is_empty();
                    ime_event = true;
                }
                egui::Event::Ime(egui::ImeEvent::Commit(_)) => {
                    *composing = false;
                    ime_event = true;
                }
                #[allow(deprecated)]
                egui::Event::Ime(egui::ImeEvent::Disabled) => {
                    *composing = false;
                    ime_event = true;
                }
                _ => {}
            }
        }
    });
    let mut submit = None;
    // Exact modifiers prevent Alt+Enter/Ctrl+Enter from submitting by accident.
    // During preedit, never interpret the same-frame Enter/Commit as acceptance.
    ctx.input_mut(|i| {
        i.events.retain(|event| {
            let egui::Event::Key { key, modifiers, pressed: true, .. } = event else { return true; };
            if *composing || ime_event {
                return !(*key == egui::Key::Enter || (*composing && *key == egui::Key::Escape));
            }
            if *key == egui::Key::Enter {
                if modifiers.matches_exact(egui::Modifiers::SHIFT) {
                    submit.get_or_insert(true);
                    return false;
                }
                if modifiers.matches_exact(egui::Modifiers::NONE) {
                    submit.get_or_insert(false);
                    return false;
                }
            }
            true
        });
    });
    submit
}

fn title(kind: FeatureKind) -> std::borrow::Cow<'static, str> {
    match kind {
        FeatureKind::References => t("Find All References"),
        FeatureKind::DocumentSymbols => t("Document Symbols / Outline"),
        FeatureKind::WorkspaceSymbols => t("Workspace Symbols"),
        FeatureKind::Rename => t("Rename Symbol"),
        FeatureKind::Actions => t("Quick Fix / Refactor"),
    }
}
// A full-width clickable result using the existing theme instead of adding
// individual framed buttons to every file and symbol.
fn result_row(
    ui: &mut egui::Ui,
    theme: &crate::theme::Theme,
    label: &str,
    detail: &str,
    depth: usize,
) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), egui::Sense::click());
    let response = response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(format!("{label}  {detail}"));
    if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, 4.0, theme.hover);
    }
    let painter = ui.painter().with_clip_rect(rect.shrink(3.0));
    let detail_font = egui::FontId::proportional(12.0);
    let width = painter
        .layout_no_wrap(detail.to_owned(), detail_font.clone(), theme.text_dim)
        .size()
        .x
        .min(rect.width() * 0.48);
    painter
        .with_clip_rect(egui::Rect::from_min_max(
            egui::pos2(rect.right() - width - 8.0, rect.top()),
            rect.right_bottom(),
        ))
        .text(
            egui::pos2(rect.right() - 6.0, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            detail,
            detail_font,
            theme.text_dim,
        );
    let left = rect.left() + 8.0 + depth.min(12) as f32 * 12.0;
    let max = (rect.right() - width - 14.0).max(left);
    painter
        .with_clip_rect(egui::Rect::from_min_max(
            egui::pos2(left, rect.top()),
            egui::pos2(max, rect.bottom()),
        ))
        .text(
            egui::pos2(left, rect.center().y),
            egui::Align2::LEFT_CENTER,
            label,
            egui::FontId::proportional(14.0),
            theme.text,
        );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::Role::Button,
            ui.is_enabled(),
            format!("{label} {detail}"),
        )
    });
    response
}

fn snapshot(root: PathBuf) -> SnapshotJob {
    let (tx, receiver) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let token = cancel.clone();
    std::thread::spawn(move || {
        let walker = ignore::WalkBuilder::new(&root)
            .hidden(false)
            .require_git(false)
            .filter_entry(|e| !crate::search::is_generated(e.path()))
            .build();
        let mut out = BTreeMap::new();
        let mut total = 0u64;
        let started = Instant::now();
        for entry in walker {
            if token.load(Ordering::Relaxed)
                || started.elapsed() > Duration::from_secs(8)
                || out.len() >= MAX_SNAPSHOT_FILES
            {
                break;
            }
            let Ok(entry) = entry else { continue };
            if !entry.file_type().is_some_and(|f| f.is_file()) {
                continue;
            }
            if crate::lsp::language_id(entry.path()).is_none() {
                continue;
            }
            let Ok((_, path)) = crate::plugin::verified_under(&root, entry.path()) else {
                continue;
            };
            let Ok(meta) = path.metadata() else { continue };
            if !meta.is_file()
                || meta.len() > 3 * 1024 * 1024
                || total.saturating_add(meta.len()) > MAX_SNAPSHOT_BYTES
            {
                continue;
            }
            // Charge even a failed read. Files that change after this digest are rejected.
            total += meta.len();
            let Ok(hash) = crate::document::disk_content_digest(&path) else {
                continue;
            };
            if crate::plugin::verified_under(&root, entry.path()).is_ok_and(|(_, p)| p == path) {
                out.insert(path, hash);
            }
        }
        let _ = tx.send(out);
    });
    SnapshotJob {
        receiver,
        cancel,
        started: Instant::now(),
    }
}

impl Panel {
    pub(super) fn blocks_editor(&self)->bool {self.kind!=FeatureKind::References}
}

impl App {
    pub(crate) fn lsp_feature_blocks_editor(&self)->bool {
        self.lsp_glue.feature.as_ref().is_some_and(Panel::blocks_editor)
    }

    pub(super) fn run_lsp_feature_command(&mut self, id: &str, ctx: &egui::Context) -> bool {
        let kind = match id {
            "editor.findReferences" => FeatureKind::References,
            "editor.documentSymbols" => FeatureKind::DocumentSymbols,
            "editor.workspaceSymbols" => FeatureKind::WorkspaceSymbols,
            "editor.renameSymbol" => FeatureKind::Rename,
            "editor.quickFix" => FeatureKind::Actions,
            _ => return false,
        };
        if self.is_composing()
            || self.dialog.is_some()
            || self.git.dialog_open()
            || self.plugins.has_dialog()
        {
            return true;
        }
        if kind==FeatureKind::DocumentSymbols {
            self.open_outline(ctx);
            return true;
        }
        let Some(origin) = self.feature_origin() else {
            self.notify(t("The language server is not available for this file"));
            return true;
        };
        let input = if matches!(kind,FeatureKind::Rename|FeatureKind::References) {
            let doc = &self.docs[self.index_of(origin.id).unwrap()];
            let index = crate::editor::index_of_line_col(&doc.text, origin.at.line, origin.at.col);
            let chars: Vec<_> = doc.text.chars().collect();
            let word = |c: char| c.is_alphanumeric() || c == '_';
            let start = chars[..index.min(chars.len())]
                .iter()
                .rev()
                .take_while(|&&c| word(c))
                .count();
            let end = chars[index.min(chars.len())..]
                .iter()
                .take_while(|&&c| word(c))
                .count();
            if start + end <= 256 {
                chars[index - start..index + end].iter().collect()
            } else {
                String::new()
            }
        } else {
            String::new()
        };
        let stage = if matches!(kind, FeatureKind::Rename | FeatureKind::WorkspaceSymbols) {
            Stage::Input
        } else {
            Stage::Start
        };
        if kind==FeatureKind::Rename {
            // F2 can be pressed in a frame containing typing. Hand input to
            // the inline field immediately, before the editor is painted.
            self.overlay.get_or_insert(ctx.memory(|m|m.focused()));
            ctx.memory_mut(|m|m.request_focus(rename_input_id()));
            let end=egui::text::CCursor::new(input.chars().count());
            let mut state=egui::text_edit::TextEditState::default();
            state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0),end)));
            egui::TextEdit::store_state(ctx,rename_input_id(),state);
            self.groups[self.focused].editor.reveal_rename_caret(origin.id);
            ctx.request_repaint();
        }
        if kind==FeatureKind::WorkspaceSymbols {
            self.prepare_symbol_picker(ctx);
        }
        self.lsp_glue.feature = Some(Panel {
            kind,
            origin,
            stage,
            original_name: input.clone(),
            input,
            filter: String::new(),
            focused: false,
            rename_preview: false,
            rename_composing: false,
            nav: navigation::NavState::default(),
        });
        true
    }

    fn feature_origin(&self) -> Option<Origin> {
        let i = self.active_text_doc()?;
        let doc = &self.docs[i];
        let path = doc.path.clone()?;
        let root = self.explorer.root()?.to_owned();
        if !self.trust.trusted_now(&root) || !self.settings.lsp_enabled {
            return None;
        }
        let canonical_root = root.canonicalize().ok()?;
        let server = self.lsp.feature_origin(&path, &doc.text)?;
        let (line, col, _) = self.group().editor.saved_cursor(doc);
        let open = self
            .docs
            .iter()
            .filter_map(|d| {
                Some(OpenSnapshot {
                    id: d.id,
                    revision: d.revision,
                    source: d.lsp_source.clone()?,
                    wire: d.path.as_ref().and_then(|p| self.lsp.feature_origin(p, &d.text)),
                })
            })
            .collect();
        Some(Origin {
            salt: self.group().salt,
            id: doc.id,
            revision: doc.revision,
            path,
            root,
            canonical_root,
            at: Pos { line, col },
            server,
            open,
            disk: BTreeMap::new(),
        })
    }

    fn feature_valid(&self, o: &Origin) -> bool {
        self.settings.lsp_enabled
            && !self.is_composing()
            && self.explorer.root() == Some(o.root.as_path())
            && o.root.canonicalize().is_ok_and(|r| r == o.canonical_root)
            && self.trust.trusted_now(&o.root)
            && self.group().salt == o.salt
            && self.active_text_doc().is_some_and(|i| {
                self.docs[i].id == o.id
                    && self.docs[i].revision == o.revision
                    && self.docs[i].path.as_deref() == Some(o.path.as_path())
                    && self.lsp.feature_origin(&o.path, &self.docs[i].text).as_ref() == Some(&o.server)
            })
    }

    fn feature_send(&mut self, p: &mut Panel) {
        if !self.feature_valid(&p.origin) {
            p.stage = Stage::Failed;
            return;
        }
        p.stage = match self
            .lsp
            .feature(&p.origin.path, p.kind, p.origin.at, &p.input)
        {
            Some(id) => Stage::Waiting(id, Instant::now()),
            None => Stage::Failed,
        };
    }

    pub(super) fn feature_reply(
        &mut self,
        id: RequestId,
        kind: FeatureKind,
        result: Option<Value>,
    ) {
        if kind==FeatureKind::DocumentSymbols && self.outline_reply(id,result.as_ref()) {return;}
        let Some(mut p) = self.lsp_glue.feature.take() else {
            return;
        };
        if p.kind != kind || !matches!(p.stage,Stage::Waiting(wanted,_) if wanted==id) {
            self.lsp_glue.feature = Some(p);
            return;
        }
        p.stage = if !self.feature_valid(&p.origin) {
            Stage::Failed
        } else if let Some(value) = result {
            match kind {
                FeatureKind::References
                | FeatureKind::DocumentSymbols
                | FeatureKind::WorkspaceSymbols => {
                    let uri = LanguageService::feature_uri(&p.origin.path);
                    parse_rows(kind, &value, &uri)
                        .map(|mut rows| {
                            // Filter lexical scope before drawing; physical scope is checked on click.
                            rows.retain(|r| {
                                strict_local_uri(&r.uri).is_some_and(|path| {
                                    path.starts_with(&p.origin.root)
                                        || path.starts_with(&p.origin.canonical_root)
                                })
                            });
                            if kind==FeatureKind::References {
                                rows.sort_by(|a,b|a.uri.cmp(&b.uri).then_with(||a.line().cmp(&b.line()))
                                    .then_with(||a.range["start"]["character"].as_u64().cmp(&b.range["start"]["character"].as_u64())));
                                p.nav.select_initial_reference(&rows,&uri,p.origin.at.line);
                            }
                            Stage::Rows(rows)
                        })
                        .unwrap_or(Stage::Failed)
                }
                FeatureKind::Rename => parse_edit(&value)
                    .and_then(|edits| self.feature_preview(&p.origin, edits))
                    .map(|files| {
                        Stage::Preview(format!("{} → {}", p.original_name, p.input), files)
                    })
                    .unwrap_or(Stage::Failed),
                FeatureKind::Actions => parse_actions(&value)
                    .map(Stage::Actions)
                    .unwrap_or(Stage::Failed),
            }
        } else {
            Stage::Failed
        };
        self.lsp_glue.feature = Some(p);
    }

    fn feature_preview(&self, o: &Origin, edits: Vec<FeatureEdit>) -> Option<Vec<PreviewFile>> {
        let mut paths = BTreeSet::new();
        let mut total = 0usize;
        let mut files = Vec::new();
        let mut display_bytes = 0usize;
        for edit in edits {
            let path = self.lsp.feature_path(&edit.uri)?;
            if !paths.insert(path.clone()) {
                return None;
            }
            let mut matching = self.docs.iter().filter(|d| {
                d.lsp_source.as_deref() == Some(path.as_path())
                    || d.path
                        .as_ref()
                        .filter(|p| p.starts_with(&o.root) || p.starts_with(&o.canonical_root))
                        .and_then(|p| p.canonicalize().ok())
                        .as_ref()
                        == Some(&path)
            });
            let open = matching.next();
            if matching.next().is_some()
                || open.is_some_and(|d| d.lsp_source.as_deref() != Some(path.as_path()))
            {
                return None;
            }
            let (staged, id, revision, wire, before) = if let Some(doc) = open {
                let captured = o
                    .open
                    .iter()
                    .find(|s| s.id == doc.id && s.source == path && s.revision == doc.revision)?;
                if doc.conflict_before_save()
                    || doc.undo.has_preedit()
                    || doc
                        .path
                        .as_ref()
                        .and_then(|p| p.canonicalize().ok())
                        .as_ref()
                        != Some(&path)
                {
                    return None;
                }
                let wire = if let Some(version) = edit.version {
                    let captured = captured.wire.as_ref()?;
                    let current = self.lsp.feature_origin(doc.path.as_ref()?, &doc.text)?;
                    if !captured.matches_edit(&o.server, &current, version) {
                        return None;
                    }
                    Some(captured.clone())
                } else {
                    None
                };
                (None, Some(doc.id), Some(doc.revision), wire, doc.text.clone())
            } else {
                if edit.version.is_some() {
                    return None;
                }
                let digest = o.disk.get(&path)?;
                if crate::document::disk_content_digest(&path).ok().as_ref() != Some(digest) {
                    return None;
                }
                let staged = Document::open(0, &path).ok()?;
                if staged.lsp_source.as_deref() != Some(path.as_path())
                    || staged.conflict_before_save()
                    || crate::document::disk_content_digest(&path).ok().as_ref() != Some(digest)
                {
                    return None;
                }
                let before = staged.text.clone();
                (Some(staged), None, None, None, before)
            };
            if before.len() > 3 * 1024 * 1024 {
                return None;
            }
            total = total.checked_add(before.len())?;
            let ranges = checked_ranges(&before, &edit.edits)?;
            let mut patches: Vec<_> = ranges
                .into_iter()
                .zip(edit.edits.into_iter().map(|(_, s)| s))
                .collect();
            patches.sort_by_key(|(r, _)| (r.start, r.end));
            // Build the new buffer in one pass, avoiding repeated shifts of
            // the tail of a large file for thousands of small rename edits.
            let line_starts: Vec<_> = std::iter::once(0)
                .chain(before.match_indices('\n').map(|(i, _)| i + 1))
                .collect();
            let mut after = String::with_capacity(before.len());
            let mut changes = Vec::new();
            let mut cursor = 0;
            for (range, new) in patches {
                let old = &before[range.clone()];
                if old != new {
                    if old.len() > 4096 || new.len() > 4096 {
                        return None;
                    }
                    display_bytes = display_bytes
                        .checked_add(old.len())?
                        .checked_add(new.len())?;
                    if display_bytes > MAX_DISPLAY_BYTES {
                        return None;
                    }
                    let line = line_starts.partition_point(|&start| start <= range.start);
                    changes.push((line, old.to_owned(), new.clone()));
                }
                after.push_str(&before[cursor..range.start]);
                after.push_str(&new);
                cursor = range.end;
            }
            after.push_str(&before[cursor..]);
            if before == after {
                continue;
            }
            total = total.checked_add(after.len())?;
            if total > MAX_PREVIEW_BYTES || after.len() > crate::document::MAX_FILE_BYTES as usize {
                return None;
            }
            let disk = crate::document::disk_content_digest(&path).ok()?;
            if let Some(doc) = open {
                if doc.conflict_before_save() {
                    return None;
                }
            } else if o.disk.get(&path) != Some(&disk) {
                return None;
            }
            files.push(PreviewFile {
                uri: edit.uri,
                path,
                before,
                after,
                open_id: id,
                revision,
                wire,
                staged,
                disk,
                changes,
            });
        }
        Some(files)
    }

    fn feature_apply(
        &mut self,
        o: &Origin,
        mut files: Vec<PreviewFile>,
        ctx: &egui::Context,
    ) -> bool {
        if !self.feature_valid(o) || files.is_empty() {
            return false;
        }
        // No buffer mutation until *every* reviewed source, version and disk
        // digest has been revalidated. No resource operations nor disk writes.
        let all_valid = files.iter().all(|f| {
            if self.lsp.feature_path(&f.uri).as_ref() != Some(&f.path)
                || crate::document::disk_content_digest(&f.path).ok() != Some(f.disk)
            {
                return false;
            }
            match f.open_id {
                Some(id) => self.index_of(id).is_some_and(|i| {
                    let d = &self.docs[i];
                    Some(d.revision) == f.revision
                        && d.text == f.before
                        && f.wire.as_ref().is_none_or(|wire| {
                            d.path.as_ref().and_then(|p| self.lsp.feature_origin(p, &d.text)).as_ref() == Some(wire)
                        })
                        && !d.undo.has_preedit()
                        && !d.conflict_before_save()
                        && d.lsp_source.as_deref() == Some(f.path.as_path())
                        && d.path.as_ref().and_then(|p| p.canonicalize().ok()).as_ref()
                            == Some(&f.path)
                }),
                None => {
                    f.staged.as_ref().is_some_and(|d| !d.conflict_before_save())
                        && !self.docs.iter().any(|d| {
                            d.lsp_source.as_deref() == Some(f.path.as_path())
                                || d.path.as_ref().and_then(|p| p.canonicalize().ok()).as_ref()
                                    == Some(&f.path)
                        })
                }
            }
        });
        if !all_valid {
            return false;
        }
        let time = ctx.input(|i| i.time);
        for f in &mut files {
            let id = if let Some(id) = f.open_id {
                id
            } else {
                let Some(mut doc) = f.staged.take() else {
                    unreachable!()
                };
                doc.id = self.next_id;
                self.next_id += 1;
                let id = doc.id;
                self.push_document(doc);
                self.add_tab(TabContent::Text(id));
                id
            };
            let i = self.index_of(id).unwrap();
            let d = &mut self.docs[i];
            d.apply_workspace_edit(std::mem::take(&mut f.after), time);
            self.files.feature_edit_unsaved(id, d.revision);
        }
        self.activate_doc(o.id);
        self.notify(t(
            "Changes applied to open editors. Save to write them to disk.",
        ));
        true
    }

    fn feature_jump(&mut self, row: FeatureRow) {
        let Some(path) = self.lsp.feature_path(&row.uri) else {
            self.notify(t("The result is no longer available"));
            return;
        };
        // Open only the verified workspace file; convert the range against
        // actual current text before moving the caret.
        if self.open_file(&path)
            && let Some(i) = self.active_text_doc()
            && let Some(pos) = checked_position(&self.docs[i].text, &row.range)
        {
            self.request(EditorRequest::GotoPosition {
                line: pos.line,
                col: pos.col,
            });
        }
    }

    fn rename_inline(&self,ctx:&egui::Context,panel:&mut Panel)->Option<Intent>{
        if self.panel_covers_editor() || !ctx.input(|i|i.focused) {return Some(Intent::Close);}
        let cursor=&self.group().cursor;
        let Some((caret,clip))=cursor.rename_anchor.filter(|_| cursor.line==panel.origin.at.line && cursor.col==panel.origin.at.col) else {
            // No trustworthy caret geometry: never put the control over unrelated text.
            return Some(Intent::Close);
        };
        let viewport=clip.intersect(ctx.content_rect());
        if viewport.width()<80.0 || viewport.height()<60.0 {return Some(Intent::Close);}
        let (position,width)=rename_placement(caret,viewport);
        let layer_id=egui::Id::unique("lsp-inline-rename");
        let area=egui::Area::new(layer_id).kind(egui::UiKind::Modal)
            .order(egui::Order::Foreground).sense(egui::Sense::hover())
            .interactable(true).fixed_pos(position).constrain_to(viewport);
        let theme=&self.theme;
        let input=matches!(panel.stage,Stage::Input);
        let submission=if input && ctx.memory(|m|m.has_focus(rename_input_id())) {
            rename_enter(ctx,&mut panel.rename_composing)
        }else{None};
        let mut intent=None;
        let modal=egui::Modal::new(layer_id).area(area)
            .frame(theme.overlay_frame(crate::theme::Elevation::High,5).inner_margin(6.0))
            .backdrop_color(egui::Color32::TRANSPARENT)
            .show(ctx,|ui|{
                ui.set_width(width);
                ui.spacing_mut().item_spacing.y=4.0;
                if input {
                    let field=ui.add(egui::TextEdit::singleline(&mut panel.input)
                        .id(rename_input_id()).font(egui::FontId::monospace(self.settings.font_size))
                        .desired_width(f32::INFINITY).char_limit(256).return_key(None).hint_text(t("New name")));
                    if !panel.focused {field.request_focus();panel.focused=true;}
                    if let Some(preview)=submission {
                        if panel.input==panel.original_name {intent=Some(Intent::Close);}
                        else if !panel.input.trim().is_empty() && panel.input.len()<=1024 {
                            intent=Some(Intent::RenameSubmit{preview});
                        }
                    }
                    ui.add(egui::Label::new(RichText::new(t("Enter to rename · Shift+Enter to preview")).size(11.5).color(theme.text_dim)).wrap());
                } else {
                    ui.horizontal(|ui|{
                        ui.spinner();
                        ui.label(RichText::new(t("Loading…")).color(theme.text_dim));
                    });
                }
            });
        if modal.should_close() {intent=Some(Intent::Close);}
        intent
    }

    fn finish_rename_focus(&mut self,ctx:&egui::Context){
        ctx.memory_mut(|m|m.surrender_focus(rename_input_id()));
        self.groups[self.focused].editor.grab_focus();
        ctx.request_repaint();
    }

    pub(super) fn lsp_features_ui(&mut self, ctx: &egui::Context) {
        self.outline_frame(ctx);
        let Some(mut panel) = self.lsp_glue.feature.take() else {
            return;
        };
        if self.dialog.is_some()
            || self.git.dialog_open()
            || self.plugins.has_dialog()
            || !self.feature_valid(&panel.origin)
        {
            self.notify(t("The result is no longer available"));
            if panel.kind==FeatureKind::Rename {self.finish_rename_focus(ctx);}
            if panel.kind==FeatureKind::WorkspaceSymbols {self.finish_symbol_picker(ctx);}
            return;
        }
        if matches!(panel.stage, Stage::Start) {
            if matches!(panel.kind, FeatureKind::Rename | FeatureKind::Actions) {
                panel.stage = Stage::Scan(snapshot(panel.origin.canonical_root.clone()));
            } else {
                self.feature_send(&mut panel);
            }
        }
        if let Stage::Scan(job) = &panel.stage {
            match job.receiver.try_recv() {
                Ok(disk) => {
                    panel.origin.disk = disk;
                    self.feature_send(&mut panel);
                }
                Err(_) if job.started.elapsed() > Duration::from_secs(12) => {
                    panel.stage = Stage::Failed
                }
                Err(_) => ctx.request_repaint_after(Duration::from_millis(100)),
            }
        }
        if let Stage::Waiting(_, started) = &panel.stage {
            if started.elapsed() > Duration::from_secs(30) {
                panel.stage = Stage::Failed;
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        if panel.kind==FeatureKind::References {
            self.lsp_glue.feature=Some(panel);
            return;
        }
        self.palette.close();
        if panel.kind==FeatureKind::WorkspaceSymbols {
            self.symbol_picker_frame(ctx,panel);
            return;
        }
        if panel.kind==FeatureKind::Rename {
            if matches!(panel.stage, Stage::Input|Stage::Start|Stage::Scan(_)|Stage::Waiting(_, _)) {
                match self.rename_inline(ctx,&mut panel) {
                    Some(Intent::Close)=>{self.finish_rename_focus(ctx); return;}
                    Some(Intent::RenameSubmit{preview})=>{
                        panel.rename_preview=preview;
                        panel.stage=Stage::Start;
                        ctx.memory_mut(|m|m.surrender_focus(rename_input_id()));
                        ctx.request_repaint();
                    }
                    _=>{}
                }
                self.lsp_glue.feature=Some(panel);
                return;
            }
            ctx.memory_mut(|m|m.surrender_focus(rename_input_id()));
            // Only the original open buffer may be applied directly. Even a
            // one-file result targeting a different file requires confirmation.
            let direct=!panel.rename_preview && matches!(&panel.stage,
                Stage::Preview(_,files) if files.len()==1 && files[0].open_id==Some(panel.origin.id));
            if direct {
                // A cancellation landing in the same frame as the reply wins
                // over automatic application of the explicit single-file rename.
                if ctx.input(|i|!i.focused || i.key_pressed(egui::Key::Escape) || i.pointer.any_pressed()) {
                    self.finish_rename_focus(ctx);
                    return;
                }
                let Stage::Preview(_,files)=std::mem::replace(&mut panel.stage,Stage::Failed) else {unreachable!()};
                if self.feature_apply(&panel.origin,files,ctx){
                    self.finish_rename_focus(ctx);
                    return;
                }
            }
        }
        let theme = self.theme.clone();
        let mut intent = None;
        let heading = title(panel.kind);
        let modal=egui::Modal::new(egui::Id::unique("lsp-feature"))
            .frame(theme.popup_frame().inner_margin(18.0)).backdrop_color(theme.modal_backdrop())
            .show(ctx,|ui|{
                ui.set_width((ctx.content_rect().width()-76.0).clamp(160.0,520.0));
                ui.heading(RichText::new(heading.as_ref()).color(theme.text));
                ui.add_space(5.0);
                let height=(ctx.content_rect().height()-230.0).clamp(80.0,360.0);
                match &mut panel.stage {
                    Stage::Input=>{
                        let field=ui.add(egui::TextEdit::singleline(&mut panel.input).desired_width(f32::INFINITY)
                            .hint_text(if panel.kind==FeatureKind::Rename {t("New name")} else {t("Search")}));
                        if !panel.focused {field.request_focus();panel.focused=true;}
                        let enabled=!panel.input.trim().is_empty() && panel.input.len()<=1024;
                        if enabled && (field.lost_focus() && ui.input(|i|i.key_pressed(egui::Key::Enter))) {intent=Some(Intent::Submit);}
                        ui.horizontal(|ui|{
                            if ui.add_enabled_ui(enabled,|ui| crate::ui::widgets::button(ui,&theme,&if panel.kind==FeatureKind::Rename {t("Preview Changes")} else {t("Search")},true)).inner.clicked(){intent=Some(Intent::Submit);}
                            if crate::ui::widgets::button(ui,&theme,&t("Cancel"),false).clicked(){intent=Some(Intent::Close);}
                        });
                    }
                    Stage::Scan(_) | Stage::Start | Stage::Waiting(_,_)=>{
                        ui.horizontal(|ui|{ui.spinner();ui.label(t("Loading…"));});
                        if ui.button(t("Cancel")).clicked(){intent=Some(Intent::Close);}
                    }
                    Stage::Rows(rows)=>{
                        if panel.kind==FeatureKind::WorkspaceSymbols {
                            ui.horizontal(|ui|{
                                let w=(ui.available_width()-80.0).max(50.0);
                                let field=ui.add(egui::TextEdit::singleline(&mut panel.input).desired_width(w).hint_text(t("Search")));
                                if panel.input.len()<=1024 && !panel.input.trim().is_empty() &&
                                    (crate::ui::widgets::button(ui,&theme,&t("Search"),true).clicked()
                                        || field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
                                    intent=Some(Intent::Submit);
                                }
                            });
                        } else if panel.kind==FeatureKind::DocumentSymbols || rows.len()>15 {
                            ui.add(egui::TextEdit::singleline(&mut panel.filter).desired_width(f32::INFINITY).hint_text(t("Search")));
                        }
                        let terms=panel.filter.to_lowercase();
                        let visible:Vec<_>=rows.iter().filter_map(|row|{
                            let path=strict_local_uri(&row.uri)?;
                            let rel=path.strip_prefix(&panel.origin.root).or_else(|_|path.strip_prefix(&panel.origin.canonical_root)).unwrap_or(&path);
                            let rel=crate::i18n::sanitize(&rel.display().to_string()).replace('\n'," ");
                            (terms.is_empty() || row.label.to_lowercase().contains(&terms) || rel.to_lowercase().contains(&terms))
                                .then_some((row,rel))
                        }).collect();
                        ui.label(RichText::new(tf("{count} results",&[("count",&visible.len())])).color(theme.text_dim));
                        ui.separator();
                        if visible.is_empty(){ui.label(t("No results"));}
                        egui::ScrollArea::vertical().max_height(height).show_rows(ui,28.0,visible.len(),|ui,range|{
                            for (row,rel) in &visible[range] {
                                let (label,detail)=if row.label.is_empty(){
                                    (rel.clone(),format!("L{}",row.line()))
                                }else{
                                    let symbol=match row.kind {5|23=>"◇",6|9|12=>"ƒ",13|14=>"•",_=>"·"};
                                    (format!("{symbol}  {}",row.label),format!("{rel}:{}",row.line()))
                                };
                                if result_row(ui,&theme,&label,&detail,row.depth).clicked(){intent=Some(Intent::Jump((*row).clone()));}
                            }
                        });
                        ui.separator();
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|{
                            if crate::ui::widgets::button(ui,&theme,&t("Close"),false).clicked(){intent=Some(Intent::Close);}
                        });
                    }
                    Stage::Actions(actions)=>{
                        ui.label(t("Choose a code action"));
                        ui.separator();
                        if actions.is_empty(){ui.label(t("No safe edits available"));}
                        egui::ScrollArea::vertical().max_height(height).show(ui,|ui|{
                            for (i,(label,_)) in actions.iter().enumerate(){
                                if result_row(ui,&theme,label,"",0).clicked(){intent=Some(Intent::Preview(i));}
                            }
                        });
                        if ui.button(t("Close")).clicked(){intent=Some(Intent::Close);}
                    }
                    Stage::Preview(label,files)=>{
                        ui.label(RichText::new(label.as_str()).strong());
                        ui.label(t("Review all changes. Files stay unsaved until you save them."));
                        ui.label(RichText::new(tf("{count} files",&[("count",&files.len())])).color(theme.text_dim));
                        ui.separator();
                        egui::ScrollArea::vertical().max_height(height).show(ui,|ui|{
                            for f in files.iter(){
                                let rel=f.path.strip_prefix(&panel.origin.canonical_root).unwrap_or(&f.path);
                                egui::CollapsingHeader::new(RichText::new(rel.display().to_string()).strong()).id_salt(&f.path).default_open(f.changes.len()<=12).show(ui,|ui|{
                                    for (line,before,after) in &f.changes {
                                        ui.label(RichText::new(format!("L{line}")).color(theme.text_dim));
                                        ui.add(egui::Label::new(RichText::new(format!("− {before}")).monospace().color(theme.error)).wrap());
                                        ui.add(egui::Label::new(RichText::new(format!("+ {after}")).monospace().color(theme.git_added)).wrap());
                                    }
                                }).header_response.on_hover_text(f.path.display().to_string());
                            }
                        });
                        ui.separator();
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|{
                            if ui.add_enabled_ui(!files.is_empty(),|ui|crate::ui::widgets::button(ui,&theme,&t("Apply"),true)).inner.clicked(){intent=Some(Intent::Apply);}
                            if crate::ui::widgets::button(ui,&theme,&t("Cancel"),false).clicked(){intent=Some(Intent::Close);}
                        });
                    }
                    Stage::Failed=>{
                        ui.label(t("The language server did not return a safe current result. Open affected files and try again."));
                        if ui.button(t("Close")).clicked(){intent=Some(Intent::Close);}
                    }
                }
            });
        if modal.should_close() {
            intent = Some(Intent::Close);
        }
        match intent {
            Some(Intent::Close) => {
                if panel.kind==FeatureKind::Rename {self.finish_rename_focus(ctx);}
                return;
            }
            Some(Intent::RenameSubmit{..})=>unreachable!("rename is handled by its inline field"),
            Some(Intent::Submit) => {
                panel.stage = Stage::Start;
                panel.focused = false;
                ctx.request_repaint();
            }
            Some(Intent::Jump(row)) => {
                self.feature_jump(row);
                return;
            }
            Some(Intent::Preview(i)) => {
                if let Stage::Actions(mut actions) =
                    std::mem::replace(&mut panel.stage, Stage::Failed)
                    && i < actions.len()
                {
                    let (label, edits) = actions.swap_remove(i);
                    panel.stage = self
                        .feature_preview(&panel.origin, edits)
                        .map(|f| Stage::Preview(label, f))
                        .unwrap_or(Stage::Failed);
                }
            }
            Some(Intent::Apply) => {
                if let Stage::Preview(_, files) = std::mem::replace(&mut panel.stage, Stage::Failed)
                    && self.feature_apply(&panel.origin, files, ctx)
                {
                    if panel.kind==FeatureKind::Rename {self.finish_rename_focus(ctx);}
                    return;
                }
            }
            None => {}
        }
        self.lsp_glue.feature = Some(panel);
    }
}

#[cfg(test)]
mod rename_ui_tests {
    use super::*;
    use eframe::egui::{Event, ImeEvent, Key, Modifiers, RawInput};

    fn enter(modifiers: Modifiers) -> Event {
        Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers }
    }

    fn frame(ctx: &egui::Context, composing: &mut bool, events: Vec<Event>) -> Option<bool> {
        let mut result = None;
        let mut had_value = false;
        let mut output = ctx.run_ui(RawInput { events, ..RawInput::default() }, |ui| {
            // Egui may repeat a layout pass after a repaint. Check the first
            // pass with input, not a later pass that has already consumed keys.
            if !had_value {
                result = rename_enter(ui.ctx(), composing);
                had_value = true;
            }
        });
        output.textures_delta.clear();
        result
    }

    #[test]
    fn rename_enter_distinguishes_apply_preview_and_ime_commit() {
        let ctx = egui::Context::default();
        let mut composing = false;
        assert_eq!(frame(&ctx, &mut composing, vec![enter(Modifiers::NONE)]), Some(false));
        assert_eq!(frame(&ctx, &mut composing, vec![enter(Modifiers::SHIFT)]), Some(true));
        assert_eq!(frame(&ctx, &mut composing, vec![enter(Modifiers::ALT)]), None);
        assert_eq!(frame(&ctx, &mut composing, vec![enter(Modifiers::CTRL)]), None);
        assert_eq!(frame(&ctx, &mut composing, vec![
            Event::Ime(ImeEvent::Preedit { text: "名前".into(), active_range_chars: None }),
            enter(Modifiers::NONE),
        ]), None);
        assert!(composing);
        assert_eq!(frame(&ctx, &mut composing, vec![enter(Modifiers::SHIFT)]), None);
        assert_eq!(frame(&ctx, &mut composing, vec![
            Event::Ime(ImeEvent::Commit("名前".into())), enter(Modifiers::NONE),
        ]), None);
        assert!(!composing);
        assert_eq!(frame(&ctx, &mut composing, vec![enter(Modifiers::NONE)]), Some(false));
    }

    const BROKEN_JSON: &str = r#"{"a":1 "b":2}"#;

    struct EditFixture {
        // Drop the app/server links before its temporary workspace.
        app: App,
        ctx: egui::Context,
        _root: crate::paths::TempDir,
        main: PathBuf,
        peer: PathBuf,
        closed: PathBuf,
        output: Receiver<Value>,
        _other: Option<Receiver<Value>>,
    }

    impl EditFixture {
        fn new(separate: bool) -> Self {
            Self::with_root_spelling(separate, false)
        }

        fn with_root_spelling(separate: bool, ordinary: bool) -> Self {
            let root = crate::paths::TempDir::new("feature-wire-version");
            let spelling = |path: PathBuf| {
                let canonical = path.canonicalize().unwrap();
                if ordinary { crate::lsp::normalize_path(&canonical) } else { canonical }
            };
            let directory = spelling(root.0.clone());
            let main = spelling(root.file("main.json", BROKEN_JSON));
            let peer = spelling(root.file("peer.py", "old\n"));
            let closed = spelling(root.file("closed.py", "old\n"));
            let mut app = App::with_settings(crate::settings::Settings::default());
            let ctx = egui::Context::default();
            app.explorer.set_root(directory.clone());
            // The request origin stays the active main tab.
            assert!(app.open_file(&peer));
            assert!(app.open_file(&main));
            let i = app.active_text_doc().unwrap();
            let peer_i = app.docs.iter().position(|doc| doc.path.as_ref() == Some(&peer)).unwrap();
            app.docs[i].revision = 80_001;
            app.docs[peer_i].revision = 80_002;
            app.lsp.configure(true, Some(&directory), &ctx);
            assert!(app.lsp.did_open(&peer, 80_002, "old\n"));
            let other = separate.then(|| app.lsp.test_feature_link(&peer, true));
            assert!(app.lsp.did_open(&main, 80_001, BROKEN_JSON));
            let output = app.lsp.test_feature_link(&main, false);
            assert!(output.try_iter().any(|message| {
                message["method"] == "textDocument/didOpen"
                    && message["params"]["textDocument"]["version"] == 1
                    && message["params"]["textDocument"]["text"] == BROKEN_JSON
            }));
            Self { app, ctx, _root: root, main, peer, closed, output, _other: other }
        }

        fn origin(&self) -> Origin {
            self.app.feature_origin().expect("synchronized origin")
        }
    }

    fn replacement(path: &std::path::Path, version: Option<i32>) -> FeatureEdit {
        FeatureEdit {
            uri: LanguageService::feature_uri(path), version,
            edits: vec![(serde_json::json!({"start":{"line":0,"character":0},"end":{"line":0,"character":3}}), "new".into())],
        }
    }

    #[cfg(windows)]
    #[test]
    fn versioned_feature_paths_accept_both_windows_root_spellings() {
        let outside = crate::paths::TempDir::new("feature-outside-root");
        let foreign = outside.file("other.py", "old\n");
        for ordinary in [false, true] {
            let f = EditFixture::with_root_spelling(false, ordinary);
            let root = f.app.explorer.root().unwrap();
            let canonical = root.canonicalize().unwrap();
            let normalized = crate::lsp::normalize_path(&canonical);
            assert_ne!(canonical, normalized, "fixture needs distinct Windows spellings");
            assert_eq!(root, if ordinary { normalized.as_path() } else { canonical.as_path() });

            let origin = f.origin();
            for path in [&f.main, &f.peer, &f.closed] {
                assert_eq!(f.app.lsp.feature_path(&LanguageService::feature_uri(path)),
                    Some(path.canonicalize().unwrap()));
            }
            assert!(f.app.feature_preview(&origin, vec![replacement(&f.peer, Some(1))]).is_some());
            assert!(f.app.lsp.feature_path(&LanguageService::feature_uri(&foreign)).is_none());
            assert!(f.app.feature_preview(&origin, vec![replacement(&foreign, None)]).is_none());
        }
    }

    #[test]
    fn versioned_code_action_uses_lsp_version_not_editor_revision() {
        let mut f = EditFixture::new(false);
        assert!(f.app.run_lsp_feature_command("editor.quickFix", &f.ctx));
        let mut panel = f.app.lsp_glue.feature.take().unwrap();
        assert_eq!(panel.origin.revision, 80_001);
        f.app.feature_send(&mut panel);
        let id = match &panel.stage { Stage::Waiting(id, _) => *id, _ => panic!("code action not sent") };
        assert!(f.output.try_iter().any(|message| message["method"] == "textDocument/codeAction"));
        f.app.lsp_glue.feature = Some(panel);
        // A real bundled rx-lsp JSON action has this versioned documentChanges shape.
        let action = serde_json::json!([{"title":"Insert missing comma","kind":"quickfix","edit":{"documentChanges":[{
            "textDocument":{"uri":LanguageService::feature_uri(&f.main),"version":1},
            "edits":[{"range":{"start":{"line":0,"character":6},"end":{"line":0,"character":6}},"newText":","}]
        }]}}]);
        f.app.feature_reply(id, FeatureKind::Actions, Some(action));
        let panel = f.app.lsp_glue.feature.take().unwrap();
        let Stage::Actions(mut actions) = panel.stage else { panic!("action not received") };
        let (_, edits) = actions.pop().unwrap();
        let preview = f.app.feature_preview(&panel.origin, edits).expect("wire version one is current");
        assert_eq!(preview[0].after, r#"{"a":1, "b":2}"#);
        let mut applied = false;
        let mut pending = Some(preview);
        let mut output = f.ctx.run_ui(RawInput::default(), |ui| {
            // A repeated layout pass must not try to apply the same edit twice.
            if let Some(files) = pending.take() {
                applied = f.app.feature_apply(&panel.origin, files, ui.ctx());
            }
        });
        output.textures_delta.clear();
        assert!(applied);
        let i = f.app.active_text_doc().unwrap();
        assert_eq!(f.app.docs[i].text, r#"{"a":1, "b":2}"#);
        assert_eq!(std::fs::read_to_string(&f.main).unwrap(), BROKEN_JSON);
    }

    #[test]
    fn versioned_edits_validate_target_provider_and_captured_wire_state() {
        let mut f = EditFixture::new(false);
        let origin = f.origin();
        assert!(f.app.feature_preview(&origin, vec![replacement(&f.peer, Some(1))]).is_some());
        assert!(f.app.feature_preview(&origin, vec![replacement(&f.peer, Some(80_002))]).is_none());
        assert!(f.app.feature_preview(&origin, vec![replacement(&f.peer, Some(0))]).is_none());
        assert!(f.app.feature_preview(&origin, vec![replacement(&f.peer, None)]).is_some());
        let peer_i = f.app.docs.iter().position(|doc| doc.path.as_ref() == Some(&f.peer)).unwrap();
        f.app.docs[peer_i].text.push('x');
        assert!(f.app.docs[peer_i].sync_revision());
        assert!(f.app.feature_preview(&origin, vec![replacement(&f.peer, Some(1))]).is_none());

        let separate = EditFixture::new(true);
        let origin = separate.origin();
        assert!(separate.app.feature_preview(&origin, vec![replacement(&separate.peer, Some(1))]).is_none());
        // Unversioned edits retain the existing all-source local revision/disk guards.
        assert!(separate.app.feature_preview(&origin, vec![replacement(&separate.peer, None)]).is_some());
    }

    #[test]
    fn versioned_edits_recheck_reopened_target_and_reject_closed_files() {
        let mut f = EditFixture::new(false);
        let mut origin = f.origin();
        origin.disk.insert(f.closed.clone(), crate::document::disk_content_digest(&f.closed).unwrap());
        assert!(f.app.feature_preview(&origin, vec![replacement(&f.closed, Some(1))]).is_none());
        assert!(f.app.feature_preview(&origin, vec![replacement(&f.closed, None)]).is_some());
        let preview = f.app.feature_preview(&origin, vec![replacement(&f.peer, Some(1))]).unwrap();
        // Reopening within a live provider restarts wire version one. Keep
        // the app text and local revision unchanged to isolate wire identity.
        f.app.lsp.did_close(&f.peer);
        assert!(f.app.lsp.did_open(&f.peer, 80_002, "old\n"));
        assert!(f.app.feature_preview(&origin, vec![replacement(&f.peer, Some(1))]).is_none());
        let mut pending = Some(preview);
        let mut applied = true;
        let mut output = f.ctx.run_ui(RawInput::default(), |ui| {
            if let Some(files) = pending.take() {
                applied = f.app.feature_apply(&origin, files, ui.ctx());
            }
        });
        output.textures_delta.clear();
        assert!(!applied);
        assert_eq!(std::fs::read_to_string(&f.peer).unwrap(), "old\n");
        let peer_i = f.app.docs.iter().position(|doc| doc.path.as_ref() == Some(&f.peer)).unwrap();
        assert_eq!(f.app.docs[peer_i].text, "old\n");
    }

    #[test]
    fn closed_utf8_bom_edit_preserves_encoding_and_raw_disk_until_save() {
        for bom in [false, true] {
            let mut f = EditFixture::new(false);
            let marker = if bom { "\u{feff}" } else { "" };
            let raw = format!("{marker}old\n");
            std::fs::write(&f.closed, &raw).unwrap();
            let mut origin = f.origin();
            origin.disk.insert(f.closed.clone(), crate::document::disk_content_digest(&f.closed).unwrap());
            let mut pending = Some(f.app.feature_preview(&origin, vec![replacement(&f.closed, None)]).unwrap());
            assert_eq!(pending.as_ref().unwrap()[0].before, "old\n");
            assert_eq!(pending.as_ref().unwrap()[0].after, "new\n");
            let mut applied = false;
            let mut output = f.ctx.run_ui(RawInput::default(), |ui| {
                if let Some(files) = pending.take() {
                    applied = f.app.feature_apply(&origin, files, ui.ctx());
                }
            });
            output.textures_delta.clear();
            assert!(applied);
            assert_eq!(std::fs::read(&f.closed).unwrap(), raw.as_bytes());
            let i = f.app.docs.iter().position(|doc| doc.path.as_ref() == Some(&f.closed)).unwrap();
            assert_eq!(f.app.docs[i].text, "new\n");
            assert_eq!(f.app.docs[i].encoding, if bom { crate::document::Encoding::Utf8Bom } else { crate::document::Encoding::Utf8 });
            assert!(f.app.docs[i].is_dirty());
            assert!(f.app.save(i, false, false));
            assert_eq!(std::fs::read(&f.closed).unwrap(), format!("{marker}new\n").as_bytes());
        }
    }

    #[test]
    fn rename_anchor_stays_near_visible_caret_and_inside_resized_viewport() {
        let viewport=egui::Rect::from_min_max(egui::pos2(300.0,80.0),egui::pos2(1180.0,760.0));
        let caret=egui::Rect::from_min_max(egui::pos2(542.0,184.0),egui::pos2(543.0,204.0));
        let (position,width)=rename_placement(caret, viewport);
        assert_eq!(position,egui::pos2(542.0,207.0));
        assert!(position.x+width+14.0<=viewport.right());
        let resized=egui::Rect::from_min_max(egui::pos2(300.0,80.0),egui::pos2(620.0,350.0));
        let caret=egui::Rect::from_min_max(egui::pos2(600.0,326.0),egui::pos2(601.0,344.0));
        let (position,width)=rename_placement(caret,resized);
        assert!(position.y<caret.top());
        assert!(position.x>=resized.left() && position.y>=resized.top());
        assert!(position.x+width+14.0<=resized.right() && position.y+76.0<=resized.bottom());
    }
}
