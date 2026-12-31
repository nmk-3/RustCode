//! グループごとのタブの列。クリックで選択、中クリックや × で閉じる、ドラッグで並べ替え。
use std::borrow::Cow;
use std::path::{Path, PathBuf};

use eframe::egui::{
    self, Color32, CornerRadius, CursorIcon, FontId, Id, Order, Panel, Rect, Sense, Stroke, StrokeKind, pos2,
    vec2,
    scroll_area::ScrollBarVisibility,
};

use super::icons::{self, Icon};
use super::widgets;
use crate::app::{App, TabContent, runnable};
use crate::explorer::icons as file_icons;
use crate::i18n::{t, tf};
use crate::plugin::contrib::{MenuContext, MenuItem, MenuLocation};

pub(crate) const HEIGHT: f32 = 36.0;
const MAX_TITLE: f32 = 240.0;
const COMPACT_PADDING: f32 = 26.0;
const GIT_MARK_WIDTH: f32 = 16.0;

/// Reserve enough space for a complete compact tab, not just its title fragment.
fn tab_arrow_width(rail_width: f32, marked: bool) -> f32 {
    let ideal = if rail_width < 160.0 { 18.0_f32 } else { 26.0_f32 };
    let minimum = 2.0 * COMPACT_PADDING + if marked { GIT_MARK_WIDTH } else { 0.0 } + 1.0;
    let preferred = ideal.min(((rail_width - minimum) * 0.5).max(0.0));
    // Keep the scroll arrows usable if that requires sacrificing the Git badge.
    preferred.max(12.0_f32.min(((rail_width - 41.0) * 0.5).max(0.0)))
}

fn tab_padding(strip_width: f32) -> f32 {
    if strip_width < 140.0 {
        COMPACT_PADDING.min(((strip_width - 1.0) * 0.5).max(20.0))
    } else { 34.0 }
}

/// タブの列で行った操作。描き終えてから適用する。
pub(super) enum TabOp {
    Activate(usize, usize),
    Close(usize, usize),
    /// タブ(key)をグループの指定の位置へ移す。
    Move { key: u64, group: usize, index: usize },
    /// これらのタブを順に閉じる(未保存のものは確認する)。
    CloseMany(Vec<u64>),
    Split(usize, usize),
    NewFile(usize),
    CopyText(String),
    Reveal(PathBuf),
    RevealInWindows(PathBuf),
    Command(&'static str, usize),
    /// プラグインが `editor/title` に足した項目。
    Plugin(MenuItem, usize),
}

/// タブ 1 枚の表示内容。
struct TabView<'a> {
    title: Cow<'a, str>,
    dirty: bool,
    color: Option<Color32>,
    /// git の状態の 1 文字。
    mark: Option<crate::git::FileStatus>,
    path: Option<&'a Path>,
    icon: TabIcon<'a>,
}

enum TabIcon<'a> {
    FileTitle,
    File(Cow<'a, str>),
    Symbol(Icon),
    Logo,
}

impl<'a> TabView<'a> {
    fn document(doc: &'a crate::document::Document) -> Self {
        Self {
            title: doc.display_name(), dirty: doc.is_dirty(), color: None, mark: None,
            path: doc.path.as_deref(), icon: TabIcon::FileTitle,
        }
    }
}

impl App {
    fn tab_view<'a>(&'a self, content: &'a TabContent) -> TabView<'a> {
        let mut view = TabView {
            title: Cow::Borrowed(""),
            dirty: false,
            color: None,
            mark: None,
            path: None,
            icon: TabIcon::Symbol(Icon::File),
        };
        let status = |path: &Path| self.git.status_of(path);
        match content {
            TabContent::Text(id) => {
                if let Some(doc) = self.index_of(*id).map(|i| &self.docs[i]) {
                    view = TabView::document(doc);
                    if let Some(git) = doc.path.as_deref().and_then(status) {
                        view.color = Some(git.color(&self.theme));
                        view.mark = Some(git);
                    }
                }
            }
            TabContent::Preview { doc, .. } => {
                let name = self.index_of(*doc).map(|i| self.docs[i].display_name()).unwrap_or_default();
                view.title = Cow::Owned(tf("Preview: {name}", &[("name", &name)]));
                view.icon = TabIcon::Symbol(Icon::Preview);
            }
            TabContent::Image(path) => {
                view.title = path.file_name().unwrap_or_default().to_string_lossy();
                view.path = Some(path);
                view.icon = TabIcon::FileTitle;
                if let Some(git) = status(path) {
                    view.color = Some(git.color(&self.theme));
                    view.mark = Some(git);
                }
            }
            TabContent::Welcome => {
                view.title = t("Welcome");
                view.icon = TabIcon::Logo;
            }
            TabContent::Settings(_) => {
                view.title = t("Settings");
                view.icon = TabIcon::Symbol(Icon::Gear);
            }
            TabContent::Diff(diff) => {
                view.title = Cow::Owned(diff.title());
                view.path = Some(diff.path());
                view.icon = TabIcon::File(diff.path().file_name().unwrap_or_default().to_string_lossy());
                view.color = status(diff.path()).map(|s| s.color(&self.theme));
            }
        }
        view
    }

    pub(super) fn tab_bar(&mut self, ui: &mut egui::Ui, g: usize, ops: &mut Vec<TabOp>) {
        let group = &self.groups[g];
        if group.tabs.is_empty() {
            return;
        }
        let salt = group.salt;
        let active_key = group.active_tab().map(|t| t.key);
        // 選択かタブの列の幅が変わったときだけ、選択中のタブが見える位置へ送る。
        let shown = (active_key, ui.available_width().round() as i32);
        let scroll_to_active = self.chrome.shown_tab.insert(salt, shown) != Some(shown);
        let views: Vec<_> =
            group.tabs.iter().map(|t| (t.key, self.tab_view(&t.content))).collect();
        // ドラッグ中に閉じられたタブは、落とせない。
        let dragging =
            self.chrome.dragged_tab.filter(|k| self.groups.iter().any(|g| g.tabs.iter().any(|t| t.key == *k)));
        let mut new_drag = None;
        let focused_group = g == self.focused;
        let theme = &self.theme;
        let group = &self.groups[g];
        let root = self.explorer.root();

        Panel::top(("tabs", salt))
            .exact_size(HEIGHT)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(theme.tab_bar))
            .show(ui, |ui| {
                let bar = ui.max_rect();
                ui.painter().hline(bar.x_range(), bar.bottom() - 0.5, Stroke::new(1.0, theme.border));

                // 右端の操作ボタン。
                // 本文を開いているときの、そのファイルの拡張子。
                let extension = match group.active_tab().map(|t| &t.content) {
                    Some(TabContent::Text(_)) => views[group.active.min(views.len() - 1)]
                        .1
                        .path
                        .and_then(Path::extension)
                        .map(|e| e.to_string_lossy().to_ascii_lowercase()),
                    _ => None,
                }
                .unwrap_or_default();
                let markdown = matches!(extension.as_str(), "md" | "markdown");
                let run = runnable(&extension);
                // プラグインが足した項目(エディターのタブの右側)。
                let title_items: Vec<MenuItem> = match group.active_tab().map(|t| &t.content) {
                    Some(TabContent::Text(_)) => {
                        let path = views[group.active.min(views.len() - 1)].1.path;
                        let has_selection = group.active_tab().and_then(|t| t.content.doc_id())
                            .is_some_and(|doc| group.editor.has_selection(doc));
                        let context = MenuContext { path, is_dir: false, has_selection };
                        self.plugins.menus().items_limited(MenuLocation::EditorTitle, &context, 4)
                    }
                    _ => Vec::new(),
                };
                let item_font = FontId::proportional(12.0);
                let item_widths: Vec<f32> = title_items
                    .iter()
                    .map(|item| {
                        let width = ui.painter().layout_no_wrap(item.title.clone(), item_font.clone(), theme.text).size().x;
                        width.min(120.0) + 16.0
                    })
                    .collect();
                let buttons = 1 + usize::from(markdown) + usize::from(run);
                let fixed = buttons as f32 * 30.0 + 4.0;
                let plugins = item_widths.iter().map(|w| w + 4.0).sum::<f32>();
                let menu = !title_items.is_empty() && bar.width() - fixed - plugins < 150.0;
                let actions_width = fixed + if menu { 30.0 } else { plugins };
                let rail = bar.with_max_x((bar.right() - actions_width).max(bar.left()));
                let actions = bar.with_min_x(rail.right());
                ui.scope_builder(egui::UiBuilder::new().max_rect(actions), |ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        ui.add_space(4.0);
                        if widgets::icon_button(ui, theme, Icon::Split, &crate::shortcuts::tip(&self.settings.shortcut_overrides, "view.splitEditor", t("Split Editor (Ctrl+\\)"))).clicked() {
                            ops.push(TabOp::Command("view.splitEditor", g));
                        }
                        if markdown
                            && widgets::icon_button(ui, theme, Icon::Preview, &crate::shortcuts::tip(&self.settings.shortcut_overrides, "markdown.preview", t("Open Preview to the Side (Ctrl+Shift+V)")))
                                .clicked()
                        {
                            ops.push(TabOp::Command("markdown.preview", g));
                        }
                        if run && widgets::icon_button(ui, theme, Icon::Play, &crate::shortcuts::tip(&self.settings.shortcut_overrides, "run.start", t("Run This File (F5)"))).clicked() {
                            ops.push(TabOp::Command("run.start", g));
                        }
                        if menu {
                            let button = widgets::icon_button(ui, theme, Icon::Menu, &t("Extensions"));
                            egui::Popup::menu(&button).show(|ui| {
                                for item in &title_items {
                                    if ui.button(&item.title).clicked() {
                                        ops.push(TabOp::Plugin(item.clone(), g));
                                        ui.close();
                                    }
                                }
                            });
                            return;
                        }
                        for (item, width) in title_items.iter().zip(&item_widths).rev() {
                            let (rect, response) = ui.allocate_exact_size(vec2(*width, 22.0), Sense::click());
                            if response.hovered() {
                                ui.painter().rect_filled(rect.shrink(1.0), 4.0, theme.raised(theme.hover, 0.08));
                            }
                            let color = if response.hovered() { theme.text } else { theme.text_dim };
                            let clip = rect.shrink2(vec2(4.0, 0.0)).intersect(ui.clip_rect());
                            let painter = ui.painter().with_clip_rect(clip);
                            let galley = widgets::fit(&painter, &item.title, item_font.clone(), color, rect.width() - 8.0);
                            let response = if galley.elided { response.on_hover_text(&item.title) } else { response };
                            painter.galley(rect.center() - galley.size() / 2.0, galley, color);
                            if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                                ops.push(TabOp::Plugin(item.clone(), g));
                            }
                        }
                    });
                });

                // 送りボタンをスクロール範囲の外へ置く。1 枚なら名前を省略すれば × まで収まる。
                let mut left = rail.width();
                let overflow = views.len() > 1 && views.iter().any(|(_, view)| {
                    let name = widgets::fit(ui.painter(), &view.title, FontId::proportional(13.0), theme.text, MAX_TITLE);
                    left -= name.size().x + 68.0 + if view.mark.is_some() { 16.0 } else { 0.0 };
                    left < 0.0
                });
                let marked = views.iter().any(|(_, view)| view.mark.is_some());
                let arrow = tab_arrow_width(rail.width(), marked);
                let strip = if overflow { rail.shrink2(vec2(arrow, 0.0)) } else { rail };
                let padding = tab_padding(strip.width());
                let output = ui.scope_builder(egui::UiBuilder::new().max_rect(strip), |ui| {
                    ui.shrink_clip_rect(strip);
                    // 縦のホイールでも横に送る。
                    ui.style_mut().always_scroll_the_only_direction = true;
                    let mut rects = Vec::new();
                    let request = Id::unique(("tab-scroll-request", salt));
                    let mut area = egui::ScrollArea::horizontal()
                        .id_salt(("tab-scroll", salt))
                        .min_scrolled_width(0.0)
                        .scroll_bar_visibility(ScrollBarVisibility::AlwaysHidden)
                        .auto_shrink(false);
                    if let Some(x) = ui.ctx().data_mut(|d| d.remove_temp::<f32>(request)) {
                        area = area.horizontal_scroll_offset(x);
                    }
                    let output = area.show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                for (i, (key, view)) in views.iter().enumerate() {
                                    let selected = group.active == i;
                                    let font = FontId::proportional(13.0);
                                    let title_color = view.color.unwrap_or(if selected {
                                        theme.text
                                    } else {
                                        theme.tab_inactive_fg
                                    });
                                    // In a severely constrained split, preserve the close button
                                    // and icon before reserving room for a status badge.
                                    let show_mark = view.mark.is_some() && strip.width() >= padding * 2.0 + GIT_MARK_WIDTH + 1.0;
                                    let mark_width = if show_mark { GIT_MARK_WIDTH } else { 0.0 };
                                    let limit = (strip.width() - padding * 2.0 - mark_width).clamp(1.0, MAX_TITLE);
                                    let galley = widgets::fit(ui.painter(), &view.title, font, title_color, limit);
                                    let shortened = galley.elided;
                                    let text_width = galley.size().x.min(limit);
                                    let width = padding * 2.0 + text_width + mark_width;
                                    let (_, rect) = ui.allocate_space(vec2(width, HEIGHT));
                                    rects.push(rect);
                                    // 見えていないタブは、幅だけ確保して描かない(タブが何十枚あっても重くならない)。
                                    if !ui.is_rect_visible(rect) && !(selected && scroll_to_active) {
                                        continue;
                                    }
                                    let response =
                                        ui.interact(rect, Id::unique(("tab", *key)), Sense::click_and_drag());
                                    let close_rect =
                                        Rect::from_center_size(pos2(rect.right() - padding / 2.0, rect.center().y), vec2(20.0, 20.0));
                                    let close = ui.interact(close_rect, Id::unique(("tab-close", *key)), Sense::click());
                                    let hovered = response.hovered() || close.hovered();

                                    let painter = ui.painter();
                                    let hover_t = widgets::ease(ui.ctx(), response.id.with("hover"), hovered && !selected);
                                    let select_t = widgets::ease(ui.ctx(), response.id.with("select"), selected);
                                    // 浮いたタブ。選択中は本文と同じ色で下の線とつながる。
                                    let body = Rect::from_min_max(
                                        pos2(rect.left() + 2.0, rect.top() + 5.0),
                                        pos2(rect.right() - 2.0, rect.bottom()),
                                    );
                                    let top_round = CornerRadius { nw: 8, ne: 8, sw: 0, se: 0 };
                                    if hover_t > 0.0 {
                                        let hover_fill = theme.raised(theme.tab_bar, 0.07).gamma_multiply(hover_t);
                                        painter.rect_filled(body.with_max_y(body.bottom() - 4.0), CornerRadius::same(7), hover_fill);
                                    }
                                    let fill = theme.editor_bg;
                                    if select_t > 0.0 {
                                        painter.rect_filled(body, top_round, fill.gamma_multiply(select_t));
                                        let color = if focused_group { theme.tab_active_border } else { theme.text_dim };
                                        let line = Rect::from_min_max(
                                            pos2(body.left() + 10.0, body.top()),
                                            pos2(body.right() - 10.0, body.top() + 2.0),
                                        );
                                        painter.rect_filled(
                                            line,
                                            CornerRadius { nw: 0, ne: 0, sw: 2, se: 2 },
                                            color.gamma_multiply(select_t),
                                        );
                                    }
                                    let center = pos2(rect.left() + padding / 2.0, rect.center().y + 1.0);
                                    match &view.icon {
                                        TabIcon::FileTitle => file_icons::file(painter, center, &view.title),
                                        TabIcon::File(name) => file_icons::file(painter, center, name),
                                        TabIcon::Symbol(icon) => {
                                            icons::paint(painter, *icon, center, theme.text_dim, 1.0);
                                        }
                                        TabIcon::Logo => icons::app_logo(
                                            painter,
                                            Rect::from_center_size(center, vec2(14.0, 14.0)),
                                        ),
                                    }
                                    let text_at = pos2(rect.left() + padding - 2.0, rect.center().y + 1.0 - galley.size().y / 2.0);
                                    let clip = Rect::from_min_size(
                                        pos2(text_at.x, rect.top()),
                                        vec2(text_width, rect.height()),
                                    );
                                    painter
                                        .with_clip_rect(clip.intersect(painter.clip_rect()))
                                        .galley(text_at, galley, title_color);
                                    let mut mark_drawn = false;
                                    if show_mark && let Some(mark) = view.mark {
                                        let galley = painter.layout_no_wrap(mark.letter().to_owned(), FontId::proportional(11.0), title_color);
                                        let at = pos2(text_at.x + text_width + 6.0, rect.center().y + 1.0 - galley.size().y * 0.5);
                                        // A partially visible tab can straddle the scroll clip.
                                        // Show the full badge or leave its status to the tooltip.
                                        if painter.clip_rect().contains_rect(Rect::from_min_size(at, galley.size())) {
                                            painter.galley(at, galley, title_color);
                                            mark_drawn = true;
                                        }
                                    }

                                    // ×。出入りはなめらかに、ホバーで丸い背景が付く。
                                    let close_center = pos2(close_rect.center().x, close_rect.center().y + 1.0);
                                    let close_t = widgets::ease(ui.ctx(), response.id.with("close"), selected || hovered);
                                    let close_hover = widgets::ease(ui.ctx(), close.id.with("hover"), close.hovered());
                                    let painter = ui.painter();
                                    if close_hover > 0.0 {
                                        painter.circle_filled(
                                            close_center,
                                            10.0,
                                            theme.raised(theme.tab_bar, 0.16).gamma_multiply(close_hover),
                                        );
                                    }
                                    if view.dirty && !close.hovered() {
                                        painter.circle_filled(close_center, 4.0, theme.text);
                                    } else if close_t > 0.0 {
                                        icons::paint(
                                            painter,
                                            Icon::Close,
                                            close_center,
                                            theme.text.gamma_multiply(close_t),
                                            0.9,
                                        );
                                    }

                                    if close.clicked() || response.middle_clicked() {
                                        ops.push(TabOp::Close(g, i));
                                    } else if response.clicked() {
                                        ops.push(TabOp::Activate(g, i));
                                    }
                                    if response.drag_started_by(egui::PointerButton::Primary) {
                                        new_drag = Some(*key);
                                        ops.push(TabOp::Activate(g, i));
                                    }
                                    if selected && scroll_to_active {
                                        response.scroll_to_me(None);
                                    }
                                    let close = close.on_hover_text(crate::shortcuts::tip(&self.settings.shortcut_overrides, "file.close", t("Close (Ctrl+W)")));
                                    drop(close);
                                    let response = match view.path {
                                        Some(path) if dragging.is_none() => {
                                            if !mark_drawn && let Some(mark) = view.mark {
                                                response.on_hover_ui(|ui| {
                                                    ui.label(path.display().to_string());
                                                    ui.label(format!("Git: {}", mark.describe()));
                                                })
                                            } else {
                                                response.on_hover_text(path.display().to_string())
                                            }
                                        }
                                        None if shortened && dragging.is_none() => response.on_hover_text(view.title.as_ref()),
                                        _ => response,
                                    };
                                    response.context_menu(|ui| {
                                        tab_menu(ui, g, i, *key, view, &views, root, &self.settings.shortcut_overrides, ops);
                                    });
                                }
                            });
                            // 余った所のダブルクリックで新しいファイル。
                            let rest = ui.available_rect_before_wrap();
                            let used = rects.last().map_or(strip.left(), |r| r.right());
                            let empty = Rect::from_min_max(pos2(used, strip.top()), pos2(strip.right(), strip.bottom()));
                            if empty.width() > 0.0 && rest.height() >= 0.0 {
                                let response = ui.interact(empty, Id::unique(("tab-empty", salt)), Sense::click());
                                if response.double_clicked() {
                                    ops.push(TabOp::NewFile(g));
                                }
                            }
                        });
                    // ドラッグ中は、落とす位置に線を出す。
                    let dragged = dragging.or(new_drag);
                    if let Some(key) = dragged
                        && let Some(pointer) = ui.input(|i| i.pointer.interact_pos())
                        && bar.contains(pointer)
                        // 上にモーダルなどが重なっている所では落とさない。
                        && ui.ctx().layer_id_at(pointer) == Some(ui.layer_id())
                    {
                        let index = rects.iter().position(|r| pointer.x < r.center().x).unwrap_or(rects.len());
                        let x = rects
                            .get(index)
                            .map(|r| r.left())
                            .or_else(|| rects.last().map(|r| r.right()))
                            .unwrap_or(strip.left());
                        ui.painter().vline(x, strip.y_range(), Stroke::new(2.0, theme.accent));
                        if ui.input(|i| i.pointer.primary_released()) {
                            ops.push(TabOp::Move { key, group: g, index });
                        }
                    }
                    output
                }).inner;
                if overflow && arrow > 1.0 {
                    tab_scroll_buttons(ui, theme, salt, rail, &output);
                }
            });

        drop(views);
        if new_drag.is_some() {
            self.chrome.dragged_tab = new_drag;
        }
    }

    /// ドラッグ中のタブの名前をポインターの横に出し、離したら終える。
    pub(super) fn tab_drag_preview(&mut self, ctx: &egui::Context) {
        let Some(key) = self.chrome.dragged_tab else { return };
        let (down, pointer) = ctx.input(|i| (i.pointer.primary_down(), i.pointer.interact_pos()));
        let tab = self.groups.iter().flat_map(|g| &g.tabs).find(|t| t.key == key);
        let (Some(tab), true, Some(pointer)) = (tab, down, pointer) else {
            self.chrome.dragged_tab = None;
            return;
        };
        let title = self.tab_view(&tab.content).title;
        ctx.set_cursor_icon(CursorIcon::Grabbing);
        let painter = ctx.layer_painter(egui::LayerId::new(Order::Tooltip, Id::unique("tab-drag")));
        let galley = painter.layout_no_wrap(title.into_owned(), FontId::proportional(12.5), self.theme.text);
        let rect = Rect::from_min_size(pointer + vec2(12.0, 8.0), galley.size() + vec2(16.0, 8.0));
        painter.rect(
            rect,
            4.0,
            self.theme.popup_bg,
            Stroke::new(1.0, self.theme.accent),
            StrokeKind::Inside,
        );
        painter.galley(rect.min + vec2(8.0, 4.0), galley, self.theme.text);
    }
}

#[allow(clippy::too_many_arguments)]
fn tab_menu(
    ui: &mut egui::Ui,
    g: usize,
    i: usize,
    key: u64,
    view: &TabView<'_>,
    all: &[(u64, TabView<'_>)],
    root: Option<&Path>,
    overrides: &crate::shortcuts::Overrides,
    ops: &mut Vec<TabOp>,
) {
    ui.set_min_width(220.0);
    let item = |ui: &mut egui::Ui, label: &str, key: &str| {
        let clicked = ui.add(egui::Button::new(label).shortcut_text(key)).clicked();
        if clicked { ui.close(); }
        clicked
    };
    if item(ui, &t("Close"), &crate::shortcuts::shown(overrides, "file.close")) {
        ops.push(TabOp::Close(g, i));
    }
    if item(ui, &t("Close Others"), "") {
        ops.push(TabOp::CloseMany(all.iter().map(|t| t.0).filter(|&k| k != key).collect()));
    }
    if item(ui, &t("Close to the Right"), "") {
        ops.push(TabOp::CloseMany(all.iter().skip(i + 1).map(|t| t.0).collect()));
    }
    if item(ui, &t("Close Saved"), "") {
        ops.push(TabOp::CloseMany(all.iter().filter(|t| !t.1.dirty).map(|t| t.0).collect()));
    }
    if item(ui, &t("Close All"), "") {
        ops.push(TabOp::CloseMany(all.iter().map(|t| t.0).collect()));
    }
    ui.separator();
    if item(ui, &t("Split Editor"), &crate::shortcuts::shown(overrides, "view.splitEditor")) {
        ops.push(TabOp::Split(g, i));
    }
    if let Some(path) = view.path {
        ui.separator();
        if item(ui, &t("Copy Path"), "") { ops.push(TabOp::CopyText(path.display().to_string())); }
        if let Some(relative) = root.and_then(|r| crate::paths::explorer_relative(path, r)) {
            if item(ui, &t("Copy Relative Path"), "") { ops.push(TabOp::CopyText(relative.display().to_string())); }
            if item(ui, &t("Reveal in Explorer View"), "") { ops.push(TabOp::Reveal(path.to_path_buf())); }
        }
        if item(ui, &crate::explorer::reveal_label(false), "") { ops.push(TabOp::RevealInWindows(path.to_path_buf())); }
    }
}

/// タブが入りきらないとき、列の両端に出す送りボタン。
fn tab_scroll_buttons(
    ui: &mut egui::Ui,
    theme: &crate::theme::Theme,
    salt: u64,
    strip: Rect,
    output: &egui::containers::scroll_area::ScrollAreaOutput<()>,
) {
    let max = (output.content_size.x - output.inner_rect.width()).max(0.0);
    let offset = output.state.clamped_offset().x;
    if max < 1.0 {
        return;
    }
    let request = Id::unique(("tab-scroll-request", salt));
    for (left, shown) in [(true, offset > 1.0), (false, offset < max - 1.0)] {
        if !shown {
            continue;
        }
        let width = (strip.width() - output.inner_rect.width()) / 2.0;
        let rect = if left {
            Rect::from_min_size(strip.min, vec2(width, strip.height() - 1.0))
        } else {
            Rect::from_min_max(pos2(strip.right() - width, strip.top()), pos2(strip.right(), strip.bottom() - 1.0))
        };
        let response = ui.interact(rect, Id::unique(("tab-scroll-button", salt, left)), Sense::click());
        let hover = widgets::ease(ui.ctx(), response.id.with("hover"), response.hovered());
        let painter = ui.painter();
        if hover > 0.0 {
            painter.rect_filled(rect.shrink2(vec2(3.0, 6.0)), 6.0, theme.raised(theme.tab_bar, 0.12).gamma_multiply(hover));
        }
        let c = rect.center();
        let d = if left { -1.0 } else { 1.0 };
        let color = widgets::blend(theme.text_dim, theme.text, hover);
        painter.add(egui::Shape::line(
            vec![pos2(c.x - 2.0 * d, c.y - 4.0), pos2(c.x + 2.0 * d, c.y), pos2(c.x - 2.0 * d, c.y + 4.0)],
            Stroke::new(1.4, color),
        ));
        if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            let step = output.inner_rect.width().min(220.0);
            let target = if left { offset - step } else { offset + step };
            ui.ctx().data_mut(|d| d.insert_temp(request, target.clamp(0.0, max)));
            ui.ctx().request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_tab_borrows_name_and_path() {
        let mut doc = crate::document::Document::untitled(1, 1);
        doc.path = Some(PathBuf::from("workspace/日本語.rs"));
        let view = TabView::document(&doc);
        assert_eq!(view.title, doc.display_name());
        assert!(matches!(view.title, Cow::Borrowed(_)));
        assert!(std::ptr::eq(view.path.unwrap(), doc.path.as_deref().unwrap()));
        assert!(matches!(view.icon, TabIcon::FileTitle));
    }

    #[test]
    fn narrow_tab_rails_leave_room_for_close_and_scroll_controls() {
        for marked in [false, true] {
            for rail in [41.0_f32, 55.0, 65.0, 80.0, 91.0, 120.0, 140.0, 160.0, 320.0] {
                let arrow = tab_arrow_width(rail, marked);
                let strip = rail - 2.0 * arrow;
                let padding = tab_padding(strip);
                assert!(strip >= 2.0 * padding + 1.0, "rail {rail}, strip {strip}, padding {padding}");
                if rail >= 65.0 {
                    assert!(arrow >= 12.0);
                }
                if marked && strip >= 2.0 * padding + GIT_MARK_WIDTH + 1.0 {
                    assert!(strip - 2.0 * padding - GIT_MARK_WIDTH >= 1.0);
                }
            }
        }
        assert_eq!(tab_arrow_width(320.0, true), 26.0);
        assert_eq!(tab_padding(320.0), 34.0);
    }
}
