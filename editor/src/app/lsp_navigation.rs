//! VS Code-style navigation surfaces. The reference preview is a bounded,
//! read-only editor-adjacent panel; Outline and symbols never poll when hidden.
use super::*;
use crate::theme::Theme;
use crate::ui::View;
use eframe::egui::{Align, Align2, Color32, FontId, Key, Modifiers, Sense, vec2};
use std::path::Path;

const QUERY_DELAY: Duration = Duration::from_millis(250);
const OUTLINE_WAIT: Duration = Duration::from_secs(12);

#[derive(Default)]
pub(super) struct NavState {
    picker_index: usize,
    picker_due: Option<Instant>,
    picker_composing: bool,
    peek_index: usize,
    collapsed: BTreeSet<String>,
    peek_loaded: Option<usize>,
    peek: Option<Snippet>,
}
impl NavState {
    pub(super) fn select_initial_reference(&mut self, rows: &[FeatureRow], uri: &str, line: usize) {
        self.peek_index = rows
            .iter()
            .position(|row| row.uri == uri && row.line() == line)
            .unwrap_or(0);
        self.peek_loaded = None;
        self.peek = None;
    }
}
struct Snippet {
    path: PathBuf,
    target: usize,
    lines: Vec<(usize, String)>,
}
#[derive(Clone, PartialEq, Eq)]
struct OutlineKey {
    id: u64,
    revision: u64,
    path: PathBuf,
    root: PathBuf,
}
#[derive(Default)]
pub(in crate::app) struct OutlineState {
    expanded: bool,
    key: Option<OutlineKey>,
    origin: Option<Origin>,
    pending: Option<(RequestId, Instant)>,
    next_due: Option<Instant>,
    deadline: Option<Instant>,
    rows: Vec<FeatureRow>,
    collapsed: BTreeSet<usize>,
    done: bool,
}
impl OutlineState {
    pub(in crate::app) fn clear(&mut self) {
        let expanded = self.expanded;
        *self = Self {
            expanded,
            ..Default::default()
        };
    }
}

fn symbol_icon(kind: u8) -> &'static str {
    match kind {
        5 | 23 => "◇",
        6 | 9 | 12 => "ƒ",
        13 | 14 => "•",
        2..=4 => "▣",
        _ => "·",
    }
}

fn display_path(path: &Path, origin: &Origin) -> String {
    let rel = path
        .strip_prefix(&origin.root)
        .or_else(|_| path.strip_prefix(&origin.canonical_root))
        .unwrap_or(path);
    crate::i18n::sanitize(&rel.display().to_string()).replace('\n', " ")
}
fn nav_row(
    ui: &mut egui::Ui,
    theme: &Theme,
    label: &str,
    detail: &str,
    selected: bool,
    indent: f32,
    height: f32,
) -> egui::Response {
    navigation_row(ui, theme, (label, None), detail, selected, indent, height)
}

/// Reserve the same disclosure gutter for parent and leaf outline rows. The
/// file tree's chevron painter supplies the exact stroke and orientation.
fn outline_row(
    ui: &mut egui::Ui,
    theme: &Theme,
    label: &str,
    open: Option<bool>,
    selected: bool,
    indent: f32,
    height: f32,
) -> egui::Response {
    navigation_row(ui, theme, (label, Some(open)), "", selected, indent, height)
}

fn navigation_row(
    ui: &mut egui::Ui,
    theme: &Theme,
    (label, disclosure): (&str, Option<Option<bool>>),
    detail: &str,
    selected: bool,
    indent: f32,
    height: f32,
) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width().max(1.0), height), Sense::click());
    if selected {
        ui.painter().rect_filled(rect, 2.0, theme.selection);
    } else if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, 2.0, theme.hover);
    }
    let font = FontId::proportional(13.0);
    let small = FontId::proportional(11.5);
    let painter = ui.painter().with_clip_rect(rect);
    let detail_width = painter
        .layout_no_wrap(detail.to_owned(), small.clone(), theme.text_dim)
        .size()
        .x
        .min(rect.width() * 0.42);
    let base = (rect.left() + 6.0 + indent).min(rect.right());
    if let Some(Some(open)) = disclosure {
        crate::explorer::icons::chevron(
            &painter, egui::pos2(base + 6.0, rect.center().y), open, theme.text_dim,
        );
    }
    let left = (base + if disclosure.is_some() { 18.0 } else { 0.0 }).min(rect.right());
    let right = (rect.right() - detail_width - 12.0).max(left);
    painter
        .with_clip_rect(egui::Rect::from_min_max(
            egui::pos2(left, rect.top()),
            egui::pos2(right, rect.bottom()),
        ))
        .text(
            egui::pos2(left, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            font,
            theme.text,
        );
    painter
        .with_clip_rect(egui::Rect::from_min_max(
            egui::pos2(
                (rect.right() - detail_width - 6.0).max(rect.left()),
                rect.top(),
            ),
            rect.right_bottom(),
        ))
        .text(
            egui::pos2(rect.right() - 6.0, rect.center().y),
            Align2::RIGHT_CENTER,
            detail,
            small,
            theme.text_dim,
        );
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::Role::Button,
            ui.is_enabled(),
            selected,
            // Keep the original accessible disclosure-state hint even though
            // the chevron is now a painted path instead of a visible glyph.
            match disclosure {
                Some(Some(true)) => format!("▾ {label} {detail}"),
                Some(Some(false)) => format!("▸ {label} {detail}"),
                _ => format!("{label} {detail}"),
            },
        )
    });
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn empty_outline_message(ui: &mut egui::Ui, theme: &Theme) -> egui::Response {
    egui::Frame::new()
        .inner_margin(egui::Margin { left: 10, right: 10, top: 6, bottom: 0 })
        .show(ui, |ui| {
            ui.add(egui::Label::new(
                RichText::new(t("No active document")).color(theme.text_dim),
            ).wrap())
        })
        .inner
}

fn visible_outline(rows: &[FeatureRow], collapsed: &BTreeSet<usize>) -> Vec<usize> {
    let mut hidden_depth = None;
    let mut visible = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        if let Some(depth) = hidden_depth {
            if row.depth > depth {
                continue;
            }
            hidden_depth = None;
        }
        visible.push(i);
        if collapsed.contains(&i) && rows.get(i + 1).is_some_and(|child| child.depth > row.depth) {
            hidden_depth = Some(row.depth);
        }
    }
    visible
}

impl App {
    pub(super) fn open_outline(&mut self, ctx: &egui::Context) {
        self.sidebar = Some(View::Explorer);
        self.lsp_glue.outline.expanded = true;
        self.lsp_glue.outline.clear();
        ctx.request_repaint();
    }

    fn outline_key(&self) -> Option<OutlineKey> {
        if !self.settings.lsp_enabled || self.chrome.zen || self.sidebar != Some(View::Explorer) {
            return None;
        }
        let doc = &self.docs[self.active_text_doc()?];
        Some(OutlineKey {
            id: doc.id,
            revision: doc.revision,
            path: doc.path.clone()?,
            root: self.explorer.root()?.to_owned(),
        })
    }

    pub(super) fn outline_frame(&mut self, ctx: &egui::Context) {
        if !self.lsp_glue.outline.expanded {
            return;
        }
        let key = self.outline_key();
        let mut outline = std::mem::take(&mut self.lsp_glue.outline);
        if outline.key != key {
            outline.clear();
            outline.key = key;
            outline.next_due = Some(Instant::now() + QUERY_DELAY);
            outline.deadline = Some(Instant::now() + OUTLINE_WAIT);
            ctx.request_repaint();
        }
        if outline.key.is_none() {
            self.lsp_glue.outline = outline;
            return;
        }
        if let Some((_, sent)) = outline.pending {
            if sent.elapsed() > OUTLINE_WAIT {
                outline.pending = None;
                outline.done = true;
                ctx.request_repaint();
            } else {
                ctx.request_repaint_after(OUTLINE_WAIT.saturating_sub(sent.elapsed()));
            }
        }
        if !outline.done && outline.pending.is_none() {
            let now = Instant::now();
            if outline.next_due.is_none_or(|time| time <= now) {
                if let Some(origin) = self.feature_origin()
                    && let Some(id) =
                        self.lsp
                            .feature(&origin.path, FeatureKind::DocumentSymbols, origin.at, "")
                {
                    outline.origin = Some(origin);
                    outline.pending = Some((id, now));
                    outline.next_due = None;
                    ctx.request_repaint();
                } else if outline.deadline.is_some_and(|deadline| deadline <= now) {
                    outline.done = true;
                } else {
                    // Server discovery/indexing may not have finished. Only
                    // an explicitly expanded visible Outline has this bounded retry.
                    outline.next_due = Some(now + Duration::from_millis(500));
                }
            }
            if let Some(due) = outline.next_due {
                ctx.request_repaint_after(due.saturating_duration_since(now));
            }
        }
        self.lsp_glue.outline = outline;
    }

    pub(super) fn outline_reply(&mut self, id: RequestId, result: Option<&Value>) -> bool {
        if !self
            .lsp_glue
            .outline
            .pending
            .is_some_and(|(wanted, _)| wanted == id)
        {
            return false;
        }
        let mut outline = std::mem::take(&mut self.lsp_glue.outline);
        outline.pending = None;
        outline.done = true;
        if let Some(origin) = outline.origin.as_ref()
            && outline.expanded
            && self.feature_valid(origin)
            && outline.key == self.outline_key()
        {
            let uri = LanguageService::feature_uri(&origin.path);
            outline.rows = result
                .and_then(|value| parse_rows(FeatureKind::DocumentSymbols, value, &uri))
                .unwrap_or_default();
            // A document outline cannot navigate a different document.
            outline.rows.retain(|row| row.uri == uri);
        } else {
            outline.clear();
        }
        self.lsp_glue.outline = outline;
        true
    }

    pub(crate) fn outline_sidebar(&mut self, ui: &mut egui::Ui) {
        let mut outline = std::mem::take(&mut self.lsp_glue.outline);
        let current = if outline.expanded {
            self.outline_key()
        } else {
            None
        };
        let height = if outline.expanded {
            (ui.available_height() * 0.34)
                .clamp(90.0, 240.0)
                .min(ui.available_height().max(34.0))
        } else {
            34.0
        };
        let theme = self.theme.clone();
        let mut jump = None;
        egui::Panel::bottom("lsp-outline")
            .exact_size(height)
            .resizable(false)
            .frame(egui::Frame::new().fill(theme.side_bar))
            .show(ui, |ui| {
                ui.separator();
                if outline_row(ui, &theme, &t("Outline"), Some(outline.expanded), false, 0.0, 24.0).clicked() {
                    outline.expanded = !outline.expanded;
                    outline.clear();
                    ui.ctx().request_repaint();
                }
                if !outline.expanded {
                    return;
                }
                if current.is_none() {
                    empty_outline_message(ui, &theme);
                    return;
                }
                let fresh = outline.key == current;
                if !fresh || !outline.done {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new(t("Loading…")).color(theme.text_dim));
                    });
                    return;
                }
                if outline.rows.is_empty() {
                    ui.label(RichText::new(t("No results")).color(theme.text_dim));
                    return;
                }
                let indices = visible_outline(&outline.rows, &outline.collapsed);
                ui.spacing_mut().item_spacing.y = 0.0;
                let line = self.group().cursor.line;
                let selected = outline
                    .rows
                    .iter()
                    .enumerate()
                    .filter(|(_, row)| row.line() <= line)
                    .max_by_key(|(_, row)| row.line())
                    .map(|(i, _)| i);
                egui::ScrollArea::vertical()
                    .id_salt("outline-tree")
                    .auto_shrink(false)
                    .show_rows(ui, 22.0, indices.len(), |ui, range| {
                        for &idx in &indices[range] {
                            let row = &outline.rows[idx];
                            let has_children = outline
                                .rows
                                .get(idx + 1)
                                .is_some_and(|n| n.depth > row.depth);
                            let open = has_children.then(|| !outline.collapsed.contains(&idx));
                            let label = format!("{}  {}", symbol_icon(row.kind), row.label);
                            let indent = row.depth.min(12) as f32 * 11.0;
                            let response = outline_row(
                                ui,
                                &theme,
                                &label,
                                open,
                                selected == Some(idx),
                                indent,
                                22.0,
                            );
                            if response.clicked() {
                                if has_children
                                    && response
                                        .interact_pointer_pos()
                                        .is_some_and(|p| p.x < response.rect.left() + indent + 24.0)
                                {
                                    if !outline.collapsed.insert(idx) {
                                        outline.collapsed.remove(&idx);
                                    }
                                    ui.ctx().request_repaint();
                                } else {
                                    jump = Some(row.clone());
                                }
                            }
                        }
                    });
            });
        if let Some(row) = jump
            && let Some(origin) = outline.origin.as_ref()
            && self.feature_valid(origin)
            && let Some(i) = self.active_text_doc()
            && let Some(pos) = checked_position(&self.docs[i].text, &row.range)
        {
            self.request(EditorRequest::GotoPosition {
                line: pos.line,
                col: pos.col,
            });
            self.groups[self.focused].editor.grab_focus();
        }
        self.lsp_glue.outline = outline;
    }
}

fn symbol_picker_id() -> egui::Id {
    egui::Id::unique("workspace-symbol-query")
}
fn picker_keys(ctx: &egui::Context, composing: &mut bool) -> (bool, bool, bool, bool) {
    ctx.input_mut(|i| {
        let mut ime = *composing;
        for event in &i.events {
            if let egui::Event::Ime(event) = event {
                ime = true;
                *composing = matches!(event,egui::ImeEvent::Preedit{text,..} if !text.is_empty());
            }
        }
        if ime {
            return (false, false, false, false);
        }
        (
            i.consume_key(Modifiers::NONE, Key::ArrowUp),
            i.consume_key(Modifiers::NONE, Key::ArrowDown),
            i.consume_key(Modifiers::NONE, Key::Enter),
            i.consume_key(Modifiers::NONE, Key::Escape),
        )
    })
}

impl App {
    pub(super) fn prepare_symbol_picker(&mut self, ctx: &egui::Context) {
        self.overlay.get_or_insert(ctx.memory(|m| m.focused()));
        egui::TextEdit::store_state(
            ctx,
            symbol_picker_id(),
            egui::text_edit::TextEditState::default(),
        );
        ctx.memory_mut(|m| m.request_focus(symbol_picker_id()));
        ctx.request_repaint();
    }
    pub(super) fn finish_symbol_picker(&mut self, ctx: &egui::Context) {
        ctx.memory_mut(|m| m.surrender_focus(symbol_picker_id()));
        self.groups[self.focused].editor.grab_focus();
        ctx.request_repaint();
    }

    pub(super) fn symbol_picker_frame(&mut self, ctx: &egui::Context, mut panel: Panel) {
        let (up, down, enter, escape) = picker_keys(ctx, &mut panel.nav.picker_composing);
        if escape || !ctx.input(|i| i.focused) {
            self.finish_symbol_picker(ctx);
            return;
        }
        if panel
            .nav
            .picker_due
            .is_some_and(|due| due <= Instant::now())
        {
            panel.nav.picker_due = None;
            if !panel.input.trim().is_empty() {
                self.feature_send(&mut panel);
            }
        }
        if let Some(due) = panel.nav.picker_due {
            ctx.request_repaint_after(due.saturating_duration_since(Instant::now()));
        }
        let theme = self.theme.clone();
        let mut chosen = None;
        let mut submit = false;
        let area = egui::Area::new(egui::Id::unique("workspace-symbol-picker"))
            .order(egui::Order::Foreground)
            .anchor(Align2::CENTER_TOP, [0.0, 42.0])
            .interactable(true)
            .show(ctx, |ui| {
                theme.popup_frame().inner_margin(8.0).show(ui, |ui| {
                    ui.set_width((ctx.content_rect().width() - 38.0).clamp(180.0, 600.0));
                    let edit = ui.add(
                        egui::TextEdit::singleline(&mut panel.input)
                            .id(symbol_picker_id())
                            .font(FontId::proportional(15.0))
                            .margin(vec2(12.0, 9.0))
                            .desired_width(f32::INFINITY)
                            .char_limit(256)
                            .return_key(None)
                            .hint_text(t("Search workspace symbols")),
                    );
                    edit.request_focus();
                    if edit.changed() {
                        panel.stage = Stage::Input;
                        panel.nav.picker_index = 0;
                        panel.nav.picker_due = Some(Instant::now() + QUERY_DELAY);
                        ctx.request_repaint_after(QUERY_DELAY);
                    }
                    ui.add_space(4.0);
                    if let Stage::Rows(rows) = &panel.stage {
                        if rows.is_empty() {
                            ui.label(RichText::new(t("No results")).color(theme.text_dim));
                        } else {
                            let last = rows.len() - 1;
                            if up {
                                panel.nav.picker_index = if panel.nav.picker_index == 0 {
                                    last
                                } else {
                                    panel.nav.picker_index - 1
                                };
                            }
                            if down {
                                panel.nav.picker_index = if panel.nav.picker_index >= last {
                                    0
                                } else {
                                    panel.nav.picker_index + 1
                                };
                            }
                            panel.nav.picker_index = panel.nav.picker_index.min(last);
                            if enter {
                                chosen = rows.get(panel.nav.picker_index).cloned();
                            }
                            let height = (ctx.content_rect().height() * 0.50).clamp(80.0, 320.0);
                            ui.spacing_mut().item_spacing.y = 0.0;
                            let mut scroll = egui::ScrollArea::vertical()
                                .id_salt("workspace-symbol-rows")
                                .max_height(height);
                            if up || down {
                                scroll = scroll.vertical_scroll_offset(
                                    (panel.nav.picker_index as f32 * 28.0 - height / 2.0).max(0.0),
                                );
                            }
                            scroll.show_rows(ui, 28.0, rows.len(), |ui, range| {
                                for idx in range {
                                    let row = &rows[idx];
                                    let path = strict_local_uri(&row.uri).unwrap_or_default();
                                    let detail = format!(
                                        "{}:{}",
                                        display_path(&path, &panel.origin),
                                        row.line()
                                    );
                                    let label =
                                        format!("{}   {}", symbol_icon(row.kind), row.label);
                                    let response = nav_row(
                                        ui,
                                        &theme,
                                        &label,
                                        &detail,
                                        idx == panel.nav.picker_index,
                                        0.0,
                                        28.0,
                                    );
                                    if response.clicked() {
                                        chosen = Some(row.clone());
                                    }
                                    if idx == panel.nav.picker_index && (up || down) {
                                        response.scroll_to_me(Some(Align::Center));
                                    }
                                }
                            });
                        }
                    } else if matches!(panel.stage, Stage::Failed) {
                        ui.label(RichText::new(t("No results")).color(theme.text_dim));
                    } else if panel.input.trim().is_empty() {
                        ui.label(RichText::new(t("Type a symbol name")).color(theme.text_dim));
                    } else {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(RichText::new(t("Loading…")).color(theme.text_dim));
                        });
                        if enter && matches!(panel.stage, Stage::Input) {
                            submit = true;
                        }
                    }
                    ui.separator();
                    ui.label(
                        RichText::new(t("↑↓ to navigate · Enter to open · Esc to close"))
                            .size(11.0)
                            .color(theme.text_dim),
                    );
                });
            });
        if let Some(row) = chosen {
            self.finish_symbol_picker(ctx);
            self.feature_jump(row);
            return;
        }
        if area.response.clicked_elsewhere() {
            self.finish_symbol_picker(ctx);
            return;
        }
        if submit {
            panel.nav.picker_due = None;
            self.feature_send(&mut panel);
        }
        self.lsp_glue.feature = Some(panel);
    }
}

impl App {
    fn snippet_for(&self, origin: &Origin, row: &FeatureRow) -> Option<Snippet> {
        let path = self.lsp.feature_path(&row.uri)?;
        let loaded;
        let text = if let Some(doc) = self
            .docs
            .iter()
            .find(|d| d.lsp_source.as_deref() == Some(path.as_path()))
        {
            origin
                .open
                .iter()
                .find(|s| s.id == doc.id && s.revision == doc.revision && s.source == path)?;
            doc.text.as_str()
        } else {
            if path.metadata().ok()?.len() > 3 * 1024 * 1024 {
                return None;
            }
            let bytes = crate::document::read_regular(&path, || false).ok()?;
            if self.lsp.feature_path(&row.uri).as_ref() != Some(&path) {
                return None;
            }
            loaded = crate::document::decode_lf(&bytes)?;
            loaded.as_str()
        };
        let target = checked_position(text, &row.range)?.line;
        let first = target.saturating_sub(4).max(1);
        let lines = text
            .lines()
            .enumerate()
            .skip(first - 1)
            .take(9)
            .map(|(i, line)| {
                (
                    i + 1,
                    crate::i18n::sanitize(&line.chars().take(240).collect::<String>()),
                )
            })
            .collect();
        Some(Snippet {
            path,
            target,
            lines,
        })
    }

    pub(crate) fn reference_peek_ui(&mut self, ui: &mut egui::Ui, group: usize) {
        if self.focused != group
            || !self
                .lsp_glue
                .feature
                .as_ref()
                .is_some_and(|p| p.kind == FeatureKind::References)
        {
            return;
        }
        let mut panel = self.lsp_glue.feature.take().unwrap();
        if !self.feature_valid(&panel.origin) {
            return;
        }
        let ctx = ui.ctx().clone();
        if !self.modal_open(&ctx) && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
        {
            return;
        }
        if let Stage::Rows(rows) = &panel.stage
            && panel.nav.peek_loaded != Some(panel.nav.peek_index)
        {
            panel.nav.peek = rows
                .get(panel.nav.peek_index)
                .and_then(|row| self.snippet_for(&panel.origin, row));
            panel.nav.peek_loaded = Some(panel.nav.peek_index);
        }
        let theme = self.theme.clone();
        let available = ui.available_height();
        if available < 125.0 || ui.available_width() < 240.0 {
            self.lsp_glue.feature = Some(panel);
            return;
        }
        let height = (available * 0.46).clamp(110.0, 300.0);
        let mut close = false;
        let mut jump = None;
        egui::Panel::bottom("reference-peek")
            .exact_size(height)
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(theme.panel_bg)
                    .stroke(egui::Stroke::new(1.0, theme.border_strong())),
            )
            .show(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(8, 4))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(t("References")).strong().size(14.0));
                            if !panel.original_name.is_empty() {
                                ui.label(
                                    RichText::new(&panel.original_name)
                                        .monospace()
                                        .color(theme.text_dim),
                                );
                            }
                            if let Stage::Rows(rows) = &panel.stage {
                                ui.label(
                                    RichText::new(tf("{count} results", &[("count", &rows.len())]))
                                        .color(theme.text_dim),
                                );
                            }
                            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                                if ui.button("×").on_hover_text(t("Close")).clicked() {
                                    close = true;
                                }
                                if let Stage::Rows(rows) = &panel.stage
                                    && let Some(row) = rows.get(panel.nav.peek_index)
                                    && ui.button(t("Open")).clicked()
                                {
                                    jump = Some(row.clone());
                                }
                            });
                        });
                    });
                ui.separator();
                let Stage::Rows(rows) = &panel.stage else {
                    if matches!(panel.stage, Stage::Failed) {
                        ui.label(t("No results"));
                    } else {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(t("Loading…"));
                        });
                    }
                    return;
                };
                if rows.is_empty() {
                    ui.label(t("No results"));
                    return;
                }
                let width = ui.available_width();
                let content_height = ui.available_height();
                ui.horizontal_top(|ui| {
                    let left = (width * 0.58).max(100.0).min(width - 80.0);
                    ui.allocate_ui_with_layout(
                        vec2(left, content_height),
                        egui::Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(left);
                            if let Some(preview) = &panel.nav.peek {
                                ui.label(
                                    RichText::new(format!(
                                        "{}:{}",
                                        display_path(&preview.path, &panel.origin),
                                        preview.target
                                    ))
                                    .color(theme.text_dim)
                                    .size(11.5),
                                );
                                egui::ScrollArea::both()
                                    .id_salt("reference-preview-code")
                                    .auto_shrink(false)
                                    .show(ui, |ui| {
                                        ui.spacing_mut().item_spacing.y = 1.0;
                                        for (number, text) in &preview.lines {
                                            let selected = *number == preview.target;
                                            egui::Frame::new()
                                                .fill(if selected {
                                                    theme.selection
                                                } else {
                                                    Color32::TRANSPARENT
                                                })
                                                .inner_margin(egui::Margin::symmetric(4, 1))
                                                .show(ui, |ui| {
                                                    ui.set_min_width(ui.available_width());
                                                    ui.horizontal(|ui| {
                                                        ui.add_sized(
                                                            [35.0, 18.0],
                                                            egui::Label::new(
                                                                RichText::new(number.to_string())
                                                                    .monospace()
                                                                    .color(theme.text_dim),
                                                            ),
                                                        );
                                                        ui.label(
                                                            RichText::new(text)
                                                                .monospace()
                                                                .color(theme.text),
                                                        );
                                                    });
                                                });
                                        }
                                    });
                            } else {
                                ui.label(
                                    RichText::new(t("Reference preview unavailable"))
                                        .color(theme.text_dim),
                                );
                            }
                        },
                    );
                    ui.separator();
                    ui.vertical(|ui| {
                        ui.set_min_width((width - left - 20.0).max(60.0));
                        let mut groups: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
                        for (i, row) in rows.iter().enumerate() {
                            groups.entry(&row.uri).or_default().push(i);
                        }
                        egui::ScrollArea::vertical()
                            .id_salt("reference-tree")
                            .auto_shrink(false)
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                for (uri, indices) in groups {
                                    let path = strict_local_uri(uri).unwrap_or_default();
                                    let name = display_path(&path, &panel.origin);
                                    let closed = panel.nav.collapsed.contains(uri);
                                    let marker = if closed { "▸" } else { "▾" };
                                    if nav_row(
                                        ui,
                                        &theme,
                                        &format!("{marker}  {name}"),
                                        &indices.len().to_string(),
                                        false,
                                        0.0,
                                        24.0,
                                    )
                                    .clicked()
                                    {
                                        if closed {
                                            panel.nav.collapsed.remove(uri);
                                        } else {
                                            panel.nav.collapsed.insert(uri.into());
                                        }
                                    }
                                    if closed {
                                        continue;
                                    }
                                    for idx in indices {
                                        let row = &rows[idx];
                                        let label = format!(
                                            "{}  {}",
                                            row.line(),
                                            if panel.original_name.is_empty() {
                                                ""
                                            } else {
                                                panel.original_name.as_str()
                                            }
                                        );
                                        let response = nav_row(
                                            ui,
                                            &theme,
                                            &label,
                                            "",
                                            panel.nav.peek_index == idx,
                                            14.0,
                                            23.0,
                                        );
                                        if response.clicked() {
                                            panel.nav.peek_index = idx;
                                            ctx.request_repaint();
                                        }
                                        if response.double_clicked()
                                            || (response.has_focus()
                                                && ui.input(|i| i.key_pressed(Key::Enter)))
                                        {
                                            jump = Some(row.clone());
                                        }
                                    }
                                }
                            });
                    });
                });
            });
        if let Some(row) = jump {
            self.feature_jump(row);
            return;
        }
        if close {
            return;
        }
        self.lsp_glue.feature = Some(panel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reference_initial_selection_tracks_the_invoking_line() {
        let mut nav = NavState::default();
        let row = |uri: &str, line: usize| FeatureRow {
            label: String::new(),
            uri: uri.into(),
            range: serde_json::json!({"start":{"line":line-1,"character":0},"end":{"line":line-1,"character":1}}),
            depth: 0,
            kind: 0,
        };
        let rows = vec![
            row("file:///a", 2),
            row("file:///a", 6),
            row("file:///b", 6),
        ];
        nav.select_initial_reference(&rows, "file:///a", 6);
        assert_eq!(nav.peek_index, 1);
        nav.select_initial_reference(&rows, "file:///missing", 6);
        assert_eq!(nav.peek_index, 0);
    }

    #[test]
    fn outline_collapses_only_descendants_and_preserves_next_sibling() {
        let rows: Vec<_> = [0, 1, 2, 1, 0, 1]
            .into_iter()
            .map(|depth| FeatureRow {
                label: String::new(),
                uri: String::new(),
                range: Value::Null,
                depth,
                kind: 12,
            })
            .collect();
        assert_eq!(visible_outline(&rows, &BTreeSet::from([0])), vec![0, 4, 5]);
        assert_eq!(
            visible_outline(&rows, &BTreeSet::from([1])),
            vec![0, 1, 3, 4, 5]
        );
    }

    #[test]
    fn outline_disclosure_uses_folder_chevrons_and_reserves_leaf_gutter() {
        let theme = Theme::builtin().remove(0);
        let ctx = egui::Context::default();
        let mut rows = Vec::new();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(240.0, 180.0))),
                ..Default::default()
            },
            |ui| {
                rows.push(outline_row(ui, &theme, "Outline", Some(false), false, 0.0, 24.0).rect);
                rows.push(outline_row(ui, &theme, "Parent", Some(true), true, 11.0, 22.0).rect);
                rows.push(outline_row(ui, &theme, "Child", None, false, 22.0, 22.0).rect);
            },
        );
        output.textures_delta.clear();
        let paths: Vec<_> = output.shapes.iter().filter_map(|shape| match &shape.shape {
            egui::Shape::Path(path) if path.points.len() == 3 && path.stroke.width == 1.3 => Some(path),
            _ => None,
        }).collect();
        assert_eq!(paths.len(), 2, "only actual disclosure nodes paint chevrons");
        let closed = egui::pos2(rows[0].left() + 12.0, rows[0].center().y);
        let opened = egui::pos2(rows[1].left() + 23.0, rows[1].center().y);
        assert_eq!(paths[0].points, [closed+vec2(-2.0,-4.0),closed+vec2(2.0,0.0),closed+vec2(-2.0,4.0)]);
        assert_eq!(paths[1].points, [opened+vec2(-4.0,-2.0),opened+vec2(0.0,2.0),opened+vec2(4.0,-2.0)]);
        assert!(paths.iter().all(|p| !p.closed && p.fill == Color32::TRANSPARENT));
        assert_eq!(rows[0].height(),24.0);
        assert_eq!(rows[1].height(),22.0);
        assert_eq!(rows[2].height(),22.0);
    }

    #[test]
    fn outline_empty_message_inset_is_modest_and_wraps_at_narrow_width() {
        let theme = Theme::builtin().remove(0);
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(130.0, 160.0))),
                ..Default::default()
            },
            |ui| {
                let before = ui.next_widget_position();
                let right = ui.max_rect().right();
                let label = empty_outline_message(ui,&theme);
                assert!((label.rect.left()-before.x - 10.0).abs() <= 1.0);
                assert!((label.rect.top()-before.y - 6.0).abs() <= 1.0);
                assert!(label.rect.right() <= right - 9.0);
            },
        );
        output.textures_delta.clear();
    }

}
