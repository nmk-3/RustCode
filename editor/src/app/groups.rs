//! タブと、左右 2 つのエディターグループ(担当: design エージェント)。
use std::path::Path;

use super::{App, Dialog};
use crate::editor::{CursorInfo, EditorView};
use crate::git::DiffView;
use crate::preview::PreviewState;
use crate::ui::SettingsPage;

pub(crate) enum TabContent {
    /// テキストのドキュメント(`Document::id`)。
    Text(u64),
    /// Read-only raster file; never a text document.
    Image(std::path::PathBuf),
    Welcome,
    Settings(SettingsPage),
    Diff(DiffView),
    /// Markdown のプレビュー。`doc` は元のドキュメント。
    Preview { doc: u64, state: PreviewState },
}

impl TabContent {
    /// このタブが表示しているドキュメント。
    pub(crate) fn doc_id(&self) -> Option<u64> {
        match self {
            Self::Text(id) | Self::Preview { doc: id, .. } => Some(*id),
            Self::Image(_) | Self::Welcome | Self::Settings(_) | Self::Diff(_) => None,
        }
    }

    /// 分割で複製する。
    fn duplicate(&self) -> Self {
        match self {
            Self::Text(id) => Self::Text(*id),
            Self::Image(path) => Self::Image(path.clone()),
            Self::Welcome => Self::Welcome,
            Self::Settings(page) => Self::Settings(page.clone()),
            Self::Diff(view) => Self::Diff(view.clone()),
            Self::Preview { doc, .. } => Self::Preview { doc: *doc, state: PreviewState::default() },
        }
    }

    /// 同じものを表示しているか(同じグループに二重に開かないため)。
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Text(a), Self::Text(b)) => a == b,
            (Self::Image(a), Self::Image(b)) => a == b,
            (Self::Preview { doc: a, .. }, Self::Preview { doc: b, .. }) => a == b,
            (Self::Welcome, Self::Welcome) | (Self::Settings(_), Self::Settings(_)) => true,
            (Self::Diff(a), Self::Diff(b)) => a.path() == b.path() && a.source() == b.source(),
            _ => false,
        }
    }
}

pub(crate) struct Tab {
    /// セッション内で一意。
    pub(crate) key: u64,
    pub(crate) content: TabContent,
}

pub(crate) struct Group {
    /// egui の Id を分けるための番号。
    pub(crate) salt: u64,
    pub(crate) tabs: Vec<Tab>,
    pub(crate) active: usize,
    pub(crate) editor: EditorView,
    /// 直近に描いたエディターのカーソル。
    pub(crate) cursor: CursorInfo,
}

impl Group {
    pub(crate) fn new(salt: u64) -> Self {
        Self { salt, tabs: Vec::new(), active: 0, editor: EditorView::new(salt), cursor: CursorInfo::default() }
    }

    pub(crate) fn active_tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    /// 条件に合うタブを消す。選択中のタブは、残っていればそのまま。
    fn remove_tabs(&mut self, remove: impl Fn(&Tab) -> bool) {
        let active = self.active_tab().map(|t| t.key);
        let before = self.tabs.iter().take(self.active).filter(|t| !remove(t)).count();
        self.tabs.retain(|t| !remove(t));
        self.active = match self.tabs.iter().position(|t| Some(t.key) == active) {
            Some(i) => i,
            None => before.min(self.tabs.len().saturating_sub(1)),
        };
        if self.active_tab().map(|t| t.key) != active {
            self.cursor = CursorInfo::default();
        }
    }
}

impl App {
    pub(crate) fn group(&self) -> &Group {
        &self.groups[self.focused]
    }

    fn group_mut(&mut self) -> &mut Group {
        &mut self.groups[self.focused]
    }

    /// Tab moves never reorder this vector, and removing a document preserves its order.
    pub(super) fn push_document(&mut self, doc: crate::document::Document) {
        self.doc_ids_sorted &= self.docs.last().is_none_or(|last| last.id < doc.id);
        self.docs.push(doc);
    }

    pub(crate) fn index_of(&self, id: u64) -> Option<usize> {
        if self.doc_ids_sorted {
            self.docs.binary_search_by_key(&id, |doc| doc.id).ok()
        } else {
            self.docs.iter().position(|doc| doc.id == id)
        }
    }

    /// 本文を編集中のドキュメントの番号(表示中のタブがテキストのとき)。
    pub(crate) fn active_text_doc(&self) -> Option<usize> {
        match &self.group().active_tab()?.content {
            TabContent::Text(id) => self.index_of(*id),
            _ => None,
        }
    }

    /// 保存などの対象になるドキュメント(プレビューを含む)。
    pub(crate) fn active_file_doc(&self) -> Option<usize> {
        self.index_of(self.group().active_tab()?.content.doc_id()?)
    }

    /// 表示中のタブが指しているファイル。
    pub(crate) fn active_path(&self) -> Option<&Path> {
        match &self.group().active_tab()?.content {
            TabContent::Diff(view) => Some(view.path()),
            TabContent::Image(path) => Some(path),
            content => self.docs[self.index_of(content.doc_id()?)?].path.as_deref(),
        }
    }

    /// 操作中のグループの、選択中のタブの右にタブを足して選ぶ。
    pub(crate) fn add_tab(&mut self, content: TabContent) {
        // 広げたパネルに隠れないようにする。
        self.chrome.panel_maximized = false;
        self.next_tab += 1;
        let tab = Tab { key: self.next_tab, content };
        let group = self.group_mut();
        let at = if group.tabs.is_empty() { 0 } else { group.active + 1 };
        group.tabs.insert(at, tab);
        group.active = at;
        group.cursor = CursorInfo::default();
    }

    /// 同じ内容のタブが操作中のグループにあれば選び、なければ足す。
    pub(crate) fn show_tab(&mut self, content: TabContent) {
        match self.group().tabs.iter().position(|t| t.content.same(&content)) {
            Some(i) => self.activate_tab(self.focused, i),
            None => self.add_tab(content),
        }
    }

    pub(crate) fn activate_tab(&mut self, group: usize, index: usize) {
        let Some(target) = self.groups.get_mut(group) else { return };
        if index >= target.tabs.len() {
            return;
        }
        self.chrome.panel_maximized = false;
        let target = &mut self.groups[group];
        if target.active != index {
            target.active = index;
            target.cursor = CursorInfo::default();
        }
        self.groups[group].editor.focus_if_free();
        self.focus_group(group);
    }

    pub(crate) fn focus_group(&mut self, group: usize) {
        if group >= self.groups.len() || group == self.focused {
            return;
        }
        self.focused = group;
        self.groups[group].editor.grab_focus();
    }

    /// ドキュメントを表示する。開いているタブがあればそれを(操作中のグループを優先して)選ぶ。
    pub(crate) fn activate_doc(&mut self, id: u64) {
        let order = [self.focused, 1 - self.focused.min(1)];
        for g in order {
            let Some(group) = self.groups.get(g) else { continue };
            if let Some(i) = group.tabs.iter().position(|t| matches!(t.content, TabContent::Text(d) if d == id)) {
                self.activate_tab(g, i);
                return;
            }
        }
        self.add_tab(TabContent::Text(id));
    }

    /// そのドキュメントを本文として開いているタブの数。
    fn text_tabs(&self, id: u64) -> usize {
        self.groups
            .iter()
            .flat_map(|g| &g.tabs)
            .filter(|t| matches!(t.content, TabContent::Text(d) if d == id))
            .count()
    }

    /// 閉じる。未保存の内容が失われる場合は確認する。
    pub(crate) fn request_close_tab(&mut self, group: usize, index: usize) {
        let Some(tab) = self.groups.get(group).and_then(|g| g.tabs.get(index)) else { return };
        if let TabContent::Text(id) = tab.content
            && self.text_tabs(id) == 1
            && let Some(i) = self.index_of(id)
        {
            self.docs[i].protect_before_close();
            if self.changed_after_save(i) {
                self.dialog = Some(Dialog::CloseDirty(id));
                return;
            }
        }
        self.close_tab(group, index);
    }

    /// 確認せずに閉じる。最後の本文のタブなら、ドキュメントも閉じる。
    fn close_tab(&mut self, group: usize, index: usize) {
        let Some(target) = self.groups.get_mut(group) else { return };
        let Some(tab) = target.tabs.get(index) else { return };
        let key = tab.key;
        let image = match &tab.content { TabContent::Image(path) => Some(path.clone()), _ => None };
        let text_doc = match tab.content {
            TabContent::Text(id) => Some(id),
            _ => None,
        };
        target.remove_tabs(|t| t.key == key);
        target.editor.focus_if_free();
        if let Some(id) = text_doc {
            if !target.tabs.iter().any(|t| matches!(t.content, TabContent::Text(d) if d == id)) {
                target.editor.forget(id);
            }
            if self.text_tabs(id) == 0 {
                self.drop_doc(id);
            }
        }
        self.collapse_groups();
        if let Some(path) = image
            && !self.groups.iter().flat_map(|g| &g.tabs).any(|tab| matches!(&tab.content, TabContent::Image(p) if p == &path)) {
            self.remember_closed(path);
        }
        self.retain_visible_images();
    }

    /// ドキュメントを、表示しているタブごと閉じる。
    pub(crate) fn close_doc(&mut self, id: u64) {
        for group in &mut self.groups {
            group.editor.forget(id);
        }
        self.drop_doc(id);
        self.collapse_groups();
    }

    fn drop_doc(&mut self, id: u64) {
        for group in &mut self.groups {
            group.remove_tabs(|t| t.content.doc_id() == Some(id));
        }
        if let Some(i) = self.index_of(id) {
            let doc = self.docs.remove(i);
            self.files.forget_auto_save(id);
            // on_close は、閉じる処理が終わったあと(plugin_frame)で呼ぶ。
            self.plugin_closed.push(doc.path.clone());
            if let Some(path) = doc.path {
                self.git.forget_line_markers(&path);
                self.remember_closed(path);
            }
        }
    }

    /// タブがなくなったグループは閉じる。
    fn collapse_groups(&mut self) {
        if self.groups.len() < 2 {
            return;
        }
        let Some(empty) = self.groups.iter().position(|g| g.tabs.is_empty()) else { return };
        self.groups.remove(empty);
        self.focused = 0;
        self.groups[0].editor.focus_if_free();
    }

    /// 選択中のタブを右(2 つあるときは反対側)にも開く。
    pub(crate) fn split_editor(&mut self) {
        let Some(tab) = self.group().active_tab() else { return };
        let content = tab.content.duplicate();
        // 分けた先でも、同じ位置を表示する。
        let position = match content {
            TabContent::Text(doc) => self.group().editor.position_of(doc).map(|at| (doc, at)),
            _ => None,
        };
        let other = self.groups.get(1 - self.focused.min(1)).filter(|_| self.groups.len() > 1);
        let shown = position.is_some_and(|(doc, _)| {
            other.is_some_and(|g| g.tabs.iter().any(|t| matches!(t.content, TabContent::Text(d) if d == doc)))
        });
        self.open_to_side(content);
        if let Some((doc, at)) = position.filter(|_| !shown) {
            self.group_mut().editor.set_position(doc, at);
        }
    }

    /// 反対側のグループにタブを開き、そちらを操作する。
    pub(crate) fn open_to_side(&mut self, content: TabContent) {
        if self.groups.len() < 2 {
            let salt = self.next_salt;
            self.next_salt += 1;
            self.groups.push(Group::new(salt));
        }
        self.focused = 1 - self.focused.min(1);
        self.show_tab(content);
        self.group_mut().editor.grab_focus();
    }

    /// 操作中のグループを閉じる(中のタブは順に閉じる)。
    pub(crate) fn close_group(&mut self) {
        let keys = self.group().tabs.iter().map(|t| t.key).collect();
        self.queue_close(keys);
    }

    pub(crate) fn close_others(&mut self) {
        let group = self.group();
        let active = group.active_tab().map(|t| t.key);
        let keys = group.tabs.iter().map(|t| t.key).filter(|&k| Some(k) != active).collect();
        self.queue_close(keys);
    }

    pub(crate) fn close_all(&mut self) {
        let keys = self.groups.iter().flat_map(|g| &g.tabs).map(|t| t.key).collect();
        self.queue_close(keys);
    }

    /// 次の(`back` なら前の)タブへ移る。
    pub(crate) fn cycle_tab(&mut self, back: bool) {
        let group = self.group();
        let len = group.tabs.len();
        if len < 2 {
            return;
        }
        let next = (group.active + if back { len - 1 } else { 1 }) % len;
        self.activate_tab(self.focused, next);
    }

    /// タブをグループの `index` 番目へ移す(ドラッグでの並べ替え)。
    pub(crate) fn move_tab(&mut self, key: u64, to: usize, index: usize) {
        let Some((from, at)) = self.find_tab(key) else { return };
        if to >= self.groups.len() {
            return;
        }
        if from == to {
            let group = &mut self.groups[to];
            let active = group.active_tab().map(|t| t.key);
            let index = if index > at { index - 1 } else { index };
            let tab = group.tabs.remove(at);
            group.tabs.insert(index.min(group.tabs.len()), tab);
            group.active = group.tabs.iter().position(|t| Some(t.key) == active).unwrap_or(0);
            return;
        }
        // 移し先に同じ内容があれば、元のタブを閉じてそちらを選ぶ。
        let existing = self.groups[to].tabs.iter().position(|t| t.content.same(&self.groups[from].tabs[at].content));
        let doc = self.groups[from].tabs[at].content.doc_id();
        // カーソルとスクロール位置は、移した先に引き継ぐ。
        let position = match self.groups[from].tabs[at].content {
            TabContent::Text(id) if existing.is_none() => {
                self.groups[from].editor.position_of(id).map(|at| (id, at))
            }
            _ => None,
        };
        let target = match existing {
            Some(i) => {
                self.groups[from].remove_tabs(|t| t.key == key);
                i
            }
            None => {
                let group = &mut self.groups[from];
                let active = group.active_tab().map(|t| t.key);
                let tab = group.tabs.remove(at);
                group.active = group
                    .tabs
                    .iter()
                    .position(|t| Some(t.key) == active)
                    .unwrap_or_else(|| at.min(group.tabs.len().saturating_sub(1)));
                group.cursor = CursorInfo::default();
                let target = &mut self.groups[to];
                let index = index.min(target.tabs.len());
                target.tabs.insert(index, tab);
                index
            }
        };
        if let Some(doc) = doc
            && !self.groups[from].tabs.iter().any(|t| matches!(t.content, TabContent::Text(d) if d == doc))
        {
            self.groups[from].editor.forget(doc);
        }
        if let Some((id, at)) = position {
            self.groups[to].editor.set_position(id, at);
        }
        self.groups[to].active = target;
        self.groups[to].cursor = CursorInfo::default();
        self.focused = to;
        self.groups[to].editor.grab_focus();
        // 元のグループが空になったら閉じる。
        if self.groups[from].tabs.is_empty() {
            self.groups.remove(from);
            self.focused = 0;
            self.groups[0].editor.grab_focus();
        }
    }

    /// タブの位置を探す。
    pub(crate) fn find_tab(&self, key: u64) -> Option<(usize, usize)> {
        self.groups
            .iter()
            .enumerate()
            .find_map(|(g, group)| group.tabs.iter().position(|t| t.key == key).map(|i| (g, i)))
    }
}
