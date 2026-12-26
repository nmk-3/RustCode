//! プラグインが画面に足すものの型(担当: UI)。
//!
//! どちらの実行方式でも、JSON(Rhai のマップや配列は JSON に変換する)から同じ型を作る。
//! 項目を足すときは、省略できる形(`#[serde(default)]`)にして、古いプラグインを壊さない。

use std::collections::BTreeMap;
use std::path::Path;
use std::rc::Rc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 1 つの画面に置ける部品の数。
pub const MAX_WIDGETS: usize = 500;
/// 一覧・木・表の項目の合計。
pub const MAX_ITEMS: usize = 5_000;
/// 表のセルの合計(行と列の数は `MAX_ITEMS` でも抑える)。
const MAX_CELLS: usize = 100_000;
pub const MAX_DEPTH: usize = 8;
/// ボタンなどの `arg` の合計。
pub const MAX_ARG_BYTES: usize = 1024 * 1024;
/// 1 つの画面の定義の大きさ。
pub const MAX_VIEW_BYTES: usize = 2 * 1024 * 1024;
const MAX_TEXT_CHARS: usize = 2_000;
const MAX_MARKDOWN_CHARS: usize = 20_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Tone {
    #[default]
    Normal,
    Dim,
    Info,
    Success,
    Warning,
    Error,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListItem {
    /// 省略時は `label`。
    pub id: String,
    pub label: String,
    pub detail: String,
    pub icon: String,
}

/// 文字列だけでも指定できる(`items: ["a", "b"]`)。
impl<'de> Deserialize<'de> for ListItem {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Label(String),
            #[serde(rename_all = "camelCase")]
            Full {
                #[serde(default)]
                id: String,
                #[serde(default)]
                label: String,
                #[serde(default)]
                detail: String,
                #[serde(default)]
                icon: String,
            },
        }
        Ok(match Raw::deserialize(deserializer)? {
            Raw::Label(label) => Self { label, ..Default::default() },
            Raw::Full { id, label, detail, icon } => Self { id, label, detail, icon },
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TreeNode {
    pub id: String,
    pub label: String,
    pub detail: String,
    pub icon: String,
    pub expanded: bool,
    pub children: Vec<TreeNode>,
}

/// 画面の部品。`command` があれば操作でそのコマンドを実行し、なければ `on_ui` に知らせる。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Widget {
    Label {
        #[serde(default)]
        text: String,
        #[serde(default)]
        tone: Tone,
    },
    Heading {
        #[serde(default)]
        text: String,
    },
    Separator,
    Button {
        #[serde(default)]
        id: String,
        #[serde(default)]
        text: String,
        #[serde(default)]
        command: Option<String>,
        #[serde(default)]
        arg: Value,
        #[serde(default)]
        primary: bool,
    },
    Input {
        id: String,
        #[serde(default)]
        label: String,
        /// 省略すると、利用者が入力した値を残す。
        #[serde(default)]
        value: Option<String>,
        #[serde(default)]
        placeholder: String,
        #[serde(default)]
        multiline: bool,
        #[serde(default)]
        command: Option<String>,
        #[serde(default)]
        arg: Value,
    },
    Checkbox {
        id: String,
        #[serde(default)]
        label: String,
        #[serde(default)]
        checked: Option<bool>,
        #[serde(default)]
        command: Option<String>,
        #[serde(default)]
        arg: Value,
    },
    Dropdown {
        id: String,
        #[serde(default)]
        label: String,
        #[serde(default)]
        options: Vec<String>,
        #[serde(default)]
        selected: Option<String>,
        #[serde(default)]
        command: Option<String>,
        #[serde(default)]
        arg: Value,
    },
    List {
        id: String,
        #[serde(default)]
        items: Vec<ListItem>,
        #[serde(default)]
        command: Option<String>,
        #[serde(default)]
        arg: Value,
    },
    Tree {
        id: String,
        #[serde(default)]
        nodes: Vec<TreeNode>,
        #[serde(default)]
        command: Option<String>,
        #[serde(default)]
        arg: Value,
    },
    Table {
        id: String,
        #[serde(default)]
        columns: Vec<String>,
        #[serde(default)]
        rows: Vec<Vec<String>>,
        #[serde(default)]
        command: Option<String>,
        #[serde(default)]
        arg: Value,
    },
    Progress {
        /// 0.0〜1.0。省略すると動き続ける表示。
        #[serde(default)]
        value: Option<f32>,
        #[serde(default)]
        label: String,
    },
    Markdown {
        #[serde(default)]
        text: String,
    },
    /// 横に並べる。
    Row {
        #[serde(default)]
        children: Vec<Widget>,
    },
    /// 見出しつきで折りたためるまとまり。
    Section {
        #[serde(default)]
        id: String,
        #[serde(default)]
        title: String,
        /// 省略すると開いた状態。
        #[serde(default = "yes")]
        expanded: bool,
        #[serde(default)]
        children: Vec<Widget>,
    },
    /// 数値を選ぶつまみ。操作を終えたときに知らせる。
    Slider {
        id: String,
        #[serde(default)]
        label: String,
        #[serde(default)]
        min: f64,
        #[serde(default = "hundred")]
        max: f64,
        /// 0 は刻みなし。
        #[serde(default)]
        step: f64,
        /// 省略すると、利用者が選んだ値を残す。
        #[serde(default)]
        value: Option<f64>,
        #[serde(default)]
        command: Option<String>,
        #[serde(default)]
        arg: Value,
    },
    /// 図形を自由に描く面。押すと、押した位置 {x, y} を `Select` で知らせる。
    Canvas {
        #[serde(default)]
        id: String,
        /// 省略すると幅いっぱい。指定した幅が入らないときは縮めて描く。
        #[serde(default)]
        width: Option<f32>,
        #[serde(default = "canvas_height")]
        height: f32,
        #[serde(default)]
        shapes: Vec<CanvasShape>,
        #[serde(default)]
        command: Option<String>,
        #[serde(default)]
        arg: Value,
    },
}

fn yes() -> bool {
    true
}

fn hundred() -> f64 {
    100.0
}

fn canvas_height() -> f32 {
    120.0
}

/// `canvas` の図形。座標は左上が原点。色は "#RRGGBB" "#RRGGBBAA" か、
/// "text" "dim" "accent" "error" "warning" "info" "success" "background" "border"。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CanvasShape {
    Rect {
        #[serde(default)]
        x: f32,
        #[serde(default)]
        y: f32,
        #[serde(default)]
        w: f32,
        #[serde(default)]
        h: f32,
        #[serde(default)]
        fill: String,
        #[serde(default)]
        stroke: String,
        #[serde(default)]
        width: f32,
        #[serde(default)]
        radius: f32,
    },
    Circle {
        #[serde(default)]
        x: f32,
        #[serde(default)]
        y: f32,
        #[serde(default)]
        r: f32,
        #[serde(default)]
        fill: String,
        #[serde(default)]
        stroke: String,
        #[serde(default)]
        width: f32,
    },
    Line {
        #[serde(default)]
        points: Vec<[f32; 2]>,
        #[serde(default)]
        color: String,
        #[serde(default)]
        width: f32,
    },
    /// 塗れるのは凸の多角形だけ。
    Polygon {
        #[serde(default)]
        points: Vec<[f32; 2]>,
        #[serde(default)]
        fill: String,
        #[serde(default)]
        stroke: String,
        #[serde(default)]
        width: f32,
    },
    Text {
        #[serde(default)]
        x: f32,
        #[serde(default)]
        y: f32,
        #[serde(default)]
        text: String,
        #[serde(default)]
        color: String,
        #[serde(default)]
        size: f32,
        /// "left"(既定) "center" "right"。y は文字の上端。
        #[serde(default)]
        align: String,
    },
}

impl Widget {
    /// 利用者の操作で値を持つ部品の (id, 定義で指定した値)。
    fn input(&self) -> Option<(&str, Option<Value>)> {
        match self {
            Self::Input { id, value, .. } => Some((id, value.clone().map(Value::from))),
            Self::Checkbox { id, checked, .. } => Some((id, checked.map(Value::from))),
            Self::Dropdown { id, selected, .. } => Some((id, selected.clone().map(Value::from))),
            Self::Slider { id, value, .. } => Some((id, value.map(Value::from))),
            _ => None,
        }
    }

    fn command_mut(&mut self) -> Option<&mut Option<String>> {
        match self {
            Self::Button { command, .. }
            | Self::Input { command, .. }
            | Self::Checkbox { command, .. }
            | Self::Dropdown { command, .. }
            | Self::List { command, .. }
            | Self::Tree { command, .. }
            | Self::Table { command, .. }
            | Self::Slider { command, .. }
            | Self::Canvas { command, .. } => Some(command),
            _ => None,
        }
    }
}

/// 数値や真偽値で書かれた "text" なども受け付ける。
fn stringify_texts(value: &mut Value, depth: usize) {
    match value {
        Value::Object(map) => {
            for (key, item) in map.iter_mut() {
                let textual = matches!(key.as_str(), "text" | "label" | "detail" | "title");
                if textual && (item.is_number() || item.is_boolean()) {
                    *item = Value::String(item.to_string());
                } else if matches!(key.as_str(), "rows" | "columns" | "options") {
                    stringify_cells(item, 0);
                } else if key != "arg" && depth < 32 {
                    stringify_texts(item, depth + 1);
                }
            }
        }
        Value::Array(items) if depth < 32 => items.iter_mut().for_each(|i| stringify_texts(i, depth + 1)),
        _ => {}
    }
}

/// 表の値や選択肢は、数値や真偽値でもよい。
fn stringify_cells(value: &mut Value, depth: usize) {
    match value {
        Value::Array(items) if depth < 3 => items.iter_mut().for_each(|i| stringify_cells(i, depth + 1)),
        Value::Number(_) | Value::Bool(_) => *value = Value::String(value.to_string()),
        _ => {}
    }
}

fn shorten(text: &mut String, max: usize) {
    if let Some((i, _)) = text.char_indices().nth(max) {
        text.truncate(i);
        text.push('…');
    }
}

#[derive(Default)]
struct Budget {
    cells: usize,
    widgets: usize,
    items: usize,
    arg_bytes: usize,
}

fn check_tree(nodes: &mut [TreeNode], depth: usize, budget: &mut Budget) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err(crate::tr!("Trees can be up to {max} levels deep", max = MAX_DEPTH));
    }
    for node in nodes {
        budget.items += 1;
        if budget.items > MAX_ITEMS {
            return Err(crate::tr!("There can be up to {max} items in total", max = MAX_ITEMS));
        }
        if node.id.is_empty() {
            node.id.clone_from(&node.label);
        }
        shorten(&mut node.label, MAX_TEXT_CHARS);
        shorten(&mut node.detail, MAX_TEXT_CHARS);
        check_tree(&mut node.children, depth + 1, budget)?;
    }
    Ok(())
}

fn check_widgets(
    widgets: &mut [Widget],
    depth: usize,
    budget: &mut Budget,
    command: &dyn Fn(&str) -> Option<String>,
) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err(crate::tr!("Widgets can be nested up to {max} levels", max = MAX_DEPTH));
    }
    for widget in widgets {
        budget.widgets += 1;
        if budget.widgets > MAX_WIDGETS {
            return Err(crate::tr!("A panel can have up to {max} widgets", max = MAX_WIDGETS));
        }
        if let Some(slot) = widget.command_mut()
            && let Some(name) = slot
        {
            *name = command(name)
                .ok_or_else(|| crate::tr!("The button command \"{name}\" is not in [[commands]] of this plugin", name = name))?;
        }
        match widget {
            Widget::Label { text, .. } | Widget::Heading { text } => shorten(text, MAX_TEXT_CHARS),
            Widget::Markdown { text } => shorten(text, MAX_MARKDOWN_CHARS),
            Widget::Button { text, arg, .. } => {
                shorten(text, MAX_TEXT_CHARS);
                budget.arg_bytes += arg.to_string().len();
            }
            Widget::Dropdown { options, arg, .. } => {
                budget.items += options.len();
                budget.arg_bytes += arg.to_string().len();
            }
            Widget::List { items, arg, .. } => {
                budget.items += items.len();
                budget.arg_bytes += arg.to_string().len();
                for item in items {
                    if item.id.is_empty() {
                        item.id.clone_from(&item.label);
                    }
                    shorten(&mut item.label, MAX_TEXT_CHARS);
                    shorten(&mut item.detail, MAX_TEXT_CHARS);
                }
            }
            Widget::Tree { nodes, arg, .. } => {
                budget.arg_bytes += arg.to_string().len();
                check_tree(nodes, 0, budget)?;
            }
            Widget::Table { columns, rows, arg, .. } => {
                budget.items += columns.len() + rows.len();
                budget.cells += rows.iter().map(Vec::len).sum::<usize>();
                if budget.cells > MAX_CELLS {
                    return Err(crate::tr!("There can be up to {max} items in total", max = MAX_CELLS));
                }
                budget.arg_bytes += arg.to_string().len();
            }
            Widget::Input { arg, .. } | Widget::Checkbox { arg, .. } => budget.arg_bytes += arg.to_string().len(),
            Widget::Progress { value, .. } => *value = value.map(|v| v.clamp(0.0, 1.0)),
            Widget::Row { children } => check_widgets(children, depth + 1, budget, command)?,
            Widget::Section { id, title, children, .. } => {
                if id.is_empty() {
                    id.clone_from(title);
                }
                shorten(title, MAX_TEXT_CHARS);
                check_widgets(children, depth + 1, budget, command)?;
            }
            Widget::Slider { min, max, step, value, arg, .. } => {
                budget.arg_bytes += arg.to_string().len();
                if !(min.is_finite() && max.is_finite() && min < max) {
                    return Err(crate::tr!("The slider min must be less than max").into_owned());
                }
                *step = step.max(0.0);
                *value = value.map(|v| v.clamp(*min, *max));
            }
            Widget::Canvas { width, height, shapes, arg, .. } => {
                budget.arg_bytes += arg.to_string().len();
                *width = width.map(|w| w.clamp(1.0, MAX_CANVAS));
                *height = height.clamp(1.0, MAX_CANVAS);
                for shape in shapes {
                    budget.items += 1 + check_shape(shape);
                }
            }
            Widget::Separator => {}
        }
        if budget.items > MAX_ITEMS {
            return Err(crate::tr!("There can be up to {max} items in total", max = MAX_ITEMS));
        }
        if budget.arg_bytes > MAX_ARG_BYTES {
            return Err(crate::tr!("The button arg is too large").into_owned());
        }
    }
    Ok(())
}

const MAX_CANVAS: f32 = 4_000.0;

/// 座標を描ける範囲に収める。戻り値は頂点の数。
fn check_shape(shape: &mut CanvasShape) -> usize {
    let fit = |values: &mut [&mut f32]| {
        for v in values {
            **v = if v.is_finite() { v.clamp(-MAX_CANVAS * 4.0, MAX_CANVAS * 4.0) } else { 0.0 };
        }
    };
    let fit_points = |points: &mut Vec<[f32; 2]>| {
        points.iter_mut().flatten().for_each(|v| *v = v.clamp(-MAX_CANVAS * 4.0, MAX_CANVAS * 4.0));
        points.len()
    };
    match shape {
        CanvasShape::Rect { x, y, w, h, width, radius, .. } => {
            fit(&mut [x, y, w, h, width, radius]);
            0
        }
        CanvasShape::Circle { x, y, r, width, .. } => {
            fit(&mut [x, y, r, width]);
            0
        }
        CanvasShape::Line { points, width, .. } | CanvasShape::Polygon { points, width, .. } => {
            fit(&mut [width]);
            fit_points(points)
        }
        CanvasShape::Text { x, y, text, size, .. } => {
            fit(&mut [x, y, size]);
            shorten(text, MAX_TEXT_CHARS);
            0
        }
    }
}

/// 入力欄の値として許す長さ(文字数)。
const MAX_INPUT_CHARS: usize = 20_000;
/// 部品の `id` として許す長さ(文字数)。
const MAX_ID_CHARS: usize = 200;

/// 部品の中の文字列を、描ける長さに切り詰める。
///
/// 画面の定義全体の大きさには上限があるが、1 つの文字列が数 MB あると、毎フレームの文字の配置に
/// 数秒かかって UI が止まる。`arg` はそのまま返すだけなので触らない。Markdown と入力欄の値は長めに許す。
fn clip_strings(value: &mut Value, key: &str, markdown: bool, depth: usize) {
    // 入れ子は部品が 8 段、木が 8 段までなので、ふつうは 40 段に届かない。深すぎるものは、あとの検査が断る。
    if depth > 100 {
        return;
    }
    match value {
        Value::String(text) => {
            let max = match key {
                "id" | "command" | "icon" | "type" | "kind" => MAX_ID_CHARS,
                "text" if markdown => MAX_MARKDOWN_CHARS,
                "value" => MAX_INPUT_CHARS,
                _ => MAX_TEXT_CHARS,
            };
            shorten(text, max);
        }
        Value::Array(items) => items.iter_mut().for_each(|item| clip_strings(item, key, markdown, depth + 1)),
        Value::Object(map) => {
            let markdown = map.get("type").and_then(Value::as_str) == Some("markdown");
            for (name, item) in map.iter_mut().filter(|(name, _)| name.as_str() != "arg") {
                clip_strings(item, name, markdown, depth + 1);
            }
        }
        _ => {}
    }
}

/// プラグインから受け取った部品の配列を検査して型にする。
/// `command` は短いコマンド ID を完全な ID にする(自分のコマンドでなければ None)。
pub fn parse_widgets(mut value: Value, command: &dyn Fn(&str) -> Option<String>) -> Result<Vec<Widget>, String> {
    if value.to_string().len() > MAX_VIEW_BYTES {
        return Err(crate::tr!("The view definition is too large").into_owned());
    }
    stringify_texts(&mut value, 0);
    clip_strings(&mut value, "", false, 0);
    let mut widgets: Vec<Widget> =
        serde_json::from_value(value).map_err(|e| crate::tr!("Invalid panel widget: {error}", error = e))?;
    check_widgets(&mut widgets, 0, &mut Budget::default(), command)?;
    Ok(widgets)
}

/// 1 つの画面の現在の内容。
#[derive(Clone, Default)]
pub struct ViewState {
    /// 毎フレーム描くので、複製せず共有する。
    pub widgets: Rc<Vec<Widget>>,
    /// 入力欄などの現在の値(部品の id ごと)。利用者の操作で書き換わる。
    pub values: BTreeMap<String, Value>,
    /// 内容が差し替わるたびに増える。
    pub revision: u64,
}

impl ViewState {
    /// 部品を差し替える。値を指定しない入力欄は、利用者が入力した値を残す。
    pub fn set_widgets(&mut self, widgets: Vec<Widget>) {
        fn collect(widgets: &[Widget], old: &BTreeMap<String, Value>, new: &mut BTreeMap<String, Value>) {
            for widget in widgets {
                if let Widget::Row { children } | Widget::Section { children, .. } = widget {
                    collect(children, old, new);
                } else if let Some((id, value)) = widget.input()
                    && let Some(value) = value.or_else(|| old.get(id).cloned())
                {
                    new.insert(id.to_owned(), value);
                }
            }
        }
        let mut values = BTreeMap::new();
        collect(&widgets, &self.values, &mut values);
        self.values = values;
        self.widgets = Rc::new(widgets);
        self.revision += 1;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UiEventKind {
    /// ボタンを押した。
    Click,
    /// 入力欄・チェックボックス・選択の値が変わった。
    Change,
    /// 入力欄で Enter を押した。
    Submit,
    /// 一覧・木・表の項目を選んだ。
    Select,
    /// 画面が初めて表示された。
    Open,
}

/// 画面での操作。UI が作り、`PluginHost::ui_event` に渡す。
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UiEvent {
    pub plugin: String,
    /// 画面の id。拡張機能のカードのパネルは ""。
    pub view: String,
    /// 部品の id(ボタンは省略できる)。
    pub widget: String,
    pub kind: UiEventKind,
    /// 入力した値や、選んだ項目の id(表は行番号)。
    pub value: Value,
    /// 部品の `command`(完全な ID)。
    pub command: Option<String>,
    /// 部品の `arg`。
    pub arg: Value,
}

/// クイックピックの項目。文字列だけでも指定できる。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PickItem {
    pub label: String,
    pub description: String,
    pub detail: String,
    /// 選んだときに返す値。省略時は `label`。
    pub value: Value,
}

impl<'de> Deserialize<'de> for PickItem {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Label(String),
            Full {
                label: String,
                #[serde(default)]
                description: String,
                #[serde(default)]
                detail: String,
                #[serde(default)]
                value: Value,
            },
        }
        let (label, description, detail, value) = match Raw::deserialize(deserializer)? {
            Raw::Label(label) => (label, String::new(), String::new(), Value::Null),
            Raw::Full { label, description, detail, value } => (label, description, detail, value),
        };
        let value = if value.is_null() { Value::from(label.clone()) } else { value };
        Ok(Self { label, description, detail, value })
    }
}

/// 利用者の回答を待つ画面。
#[derive(Clone, Debug, PartialEq)]
pub enum DialogRequest {
    /// 回答: 項目の value(`multiple` なら配列)。取り消しは null。
    QuickPick { title: String, placeholder: String, items: Vec<PickItem>, multiple: bool },
    /// 回答: 入力した文字列。取り消しは null。
    InputBox { title: String, prompt: String, value: String, placeholder: String, password: bool },
    /// 回答: 押したボタンの文字列。取り消しは null。
    Confirm { title: String, message: String, buttons: Vec<String>, default_ok: bool },
}

#[derive(Clone, Debug)]
pub struct PendingDialog {
    pub instance: u64,
    pub plugin_name: String,
    /// 作者が決められる名前と違い、変えられない ID(画面に添えて、アプリの画面と見間違えさせない)。
    pub plugin_id: String,
    pub task: u64,
    pub request: DialogRequest,
}

/// ステータスバーの区画。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StatusItem {
    pub text: String,
    pub tooltip: String,
    /// 押したときに実行するコマンド(完全な ID)。
    pub command: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DecorationKind {
    /// 範囲の背景を塗る。
    #[default]
    Highlight,
    Underline,
    /// 行全体の背景。
    Line,
    /// 行番号の横の印。
    Gutter,
    /// 行末に文字を出す(`text`)。
    After,
}

/// 本文の飾り。行と列は 1 始まり(列は文字数)。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Decoration {
    pub line: usize,
    #[serde(default)]
    pub col: usize,
    #[serde(default)]
    pub end_line: usize,
    #[serde(default)]
    pub end_col: usize,
    #[serde(default)]
    pub kind: DecorationKind,
    /// "#RRGGBB" か "error" "warning" "info" "success" "accent"。
    #[serde(default)]
    pub color: String,
    #[serde(default)]
    pub hover: String,
    #[serde(default)]
    pub text: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Severity {
    #[default]
    Error,
    Warning,
    Info,
    Hint,
}

/// 「問題」に出す指摘。行と列は 1 始まり。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginDiagnostic {
    pub line: usize,
    #[serde(default)]
    pub col: usize,
    #[serde(default)]
    pub end_line: usize,
    #[serde(default)]
    pub end_col: usize,
    #[serde(default)]
    pub severity: Severity,
    pub message: String,
}

// ---- plugin.toml の [contributes] ------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ViewLocation {
    /// アクティビティバーのアイコンと、サイドバー。
    #[default]
    Sidebar,
    /// 下部パネルのタブ。
    Panel,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ViewSpec {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub location: ViewLocation,
}

/// 画面を区別する番号。再読み込みしても変わらないので、開いたままにできる。
pub fn view_key(plugin: &str, view: &str) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    (plugin, view).hash(&mut hasher);
    hasher.finish()
}

/// 登録されている画面。
#[derive(Clone, Debug)]
pub struct ViewInfo {
    pub key: u64,
    pub plugin: String,
    pub spec: ViewSpec,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
pub enum MenuLocation {
    #[serde(rename = "editor/context")]
    EditorContext,
    #[serde(rename = "explorer/context")]
    ExplorerContext,
    /// エディターのタブの右側。
    #[serde(rename = "editor/title")]
    EditorTitle,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Resource {
    #[default]
    Any,
    File,
    Folder,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MenuSpec {
    pub location: MenuLocation,
    pub command: String,
    /// 省略時はコマンドの title。
    #[serde(default)]
    pub title: String,
    /// この拡張子のファイルだけ(空ならすべて)。
    #[serde(default)]
    pub extensions: Vec<String>,
    /// 選択があるときだけ(エディター)。
    #[serde(default)]
    pub selection: bool,
    #[serde(default)]
    pub resource: Resource,
}

/// メニューを出そうとしている対象。
#[derive(Clone, Copy, Default)]
pub struct MenuContext<'a> {
    pub path: Option<&'a Path>,
    pub is_dir: bool,
    pub has_selection: bool,
}

/// 押すとコマンドを `arg` つきで実行する項目。
#[derive(Clone, Debug, PartialEq)]
pub struct MenuItem {
    pub title: String,
    pub command: String,
    pub arg: Value,
}

/// 登録されたすべてのメニュー項目。`command` は完全な ID、`title` は補ってある。
#[derive(Clone, Default)]
pub struct Menus(pub Rc<Vec<MenuSpec>>);

impl Menus {
    pub fn items(&self, location: MenuLocation, context: &MenuContext) -> Vec<MenuItem> {
        self.items_limited(location, context, usize::MAX)
    }

    /// 表示する個数を先に絞る。採用しない項目の文字列や JSON は作らない。
    pub(crate) fn items_limited(&self, location: MenuLocation, context: &MenuContext, limit: usize) -> Vec<MenuItem> {
        let extension = std::cell::OnceCell::new();
        let path = std::cell::OnceCell::new();
        self.0
            .iter()
            .filter(|m| m.location == location)
            .filter(|m| !m.selection || context.has_selection)
            .filter(|m| match m.resource {
                Resource::Any => true,
                Resource::File => !context.is_dir,
                Resource::Folder => context.is_dir,
            })
            .filter(|m| {
                m.extensions.is_empty()
                    || extension.get_or_init(|| context.path.and_then(Path::extension)
                        .map(|e| e.to_string_lossy().to_lowercase())).as_ref().is_some_and(|e| {
                        m.extensions.iter().any(|wanted| wanted.trim_start_matches('.').eq_ignore_ascii_case(e))
                    })
            })
            .take(limit)
            .map(|m| MenuItem {
                title: m.title.clone(),
                command: m.command.clone(),
                arg: serde_json::json!({ "path": path.get_or_init(|| context.path.map(Path::to_string_lossy)), "isDir": context.is_dir }),
            })
            .collect()
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeybindingSpec {
    pub command: String,
    pub key: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnippetSpec {
    /// 拡張子(例: "rs")。"*" はすべて。
    pub language: String,
    pub prefix: String,
    /// `$0` はキャレット、`${名前}` は選択する場所。`\t` は 1 段の字下げ。
    pub body: String,
    #[serde(default)]
    pub description: String,
}

/// `[[contributes.translations]]`: 表示言語の言語パック。コードを実行しないので、権限も承認も要らない。
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TranslationSpec {
    /// 言語の ID(`ja`、`zh-CN`)。`en` は組み込みなので使えない。
    pub language: String,
    /// その言語での名前(「日本語」)。言語の選択に出す。
    pub name: String,
    /// プラグインのフォルダー内の JSON(`{"英語の原文": "訳文"}`)。
    pub file: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LanguageSpec {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub extensions: Vec<String>,
    #[serde(default)]
    pub filenames: Vec<String>,
    /// 色分けを借りる言語の名前か拡張子。
    #[serde(default)]
    pub syntax: String,
    #[serde(default)]
    pub line_comment: String,
    /// [開き, 閉じ]。
    #[serde(default)]
    pub block_comment: Vec<String>,
    #[serde(default)]
    pub keywords: Vec<String>,
    /// アイコン。組み込みの名前("rust"、"python" など。`filetype::Kind::key`)か、バッジに入れる 3 文字まで。
    /// 省略すると、名前の頭文字のバッジ。
    #[serde(default)]
    pub icon: String,
    /// バッジの色("#rrggbb")。省略すると名前から決める。
    #[serde(default)]
    pub color: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CompletionItem {
    pub label: String,
    /// 省略時は `label`。
    pub insert: String,
    pub detail: String,
}

/// エディターが使う、プラグインが足した言語の情報。
#[derive(Default)]
pub struct EditorContributions {
    /// 内容が変わるたびに増える。エディターは、これが変わったら言語の判定をやり直す。
    pub revision: u64,
    pub languages: Vec<LanguageSpec>,
    pub snippets: Vec<SnippetSpec>,
    /// (拡張子か "*", 候補)。実行中に `languages.setCompletions` で登録されたもの。
    pub completions: Vec<(String, Vec<CompletionItem>)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SettingKind {
    Boolean,
    Number,
    String,
    /// 複数行の文字列。
    Text,
    Select,
}

/// plugin.toml の `[[settings]]`。
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingSpec {
    pub key: std::string::String,
    #[serde(rename = "type")]
    pub kind: SettingKind,
    pub title: std::string::String,
    #[serde(default)]
    pub description: std::string::String,
    #[serde(default)]
    pub default: Option<toml::Value>,
    #[serde(default)]
    pub options: Vec<std::string::String>,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

impl SettingSpec {
    pub fn default_value(&self) -> Value {
        if let Some(default) = &self.default {
            return serde_json::to_value(default).unwrap_or_default();
        }
        match self.kind {
            SettingKind::Boolean => Value::from(false),
            SettingKind::Number => Value::from(self.min.unwrap_or(0.0)),
            SettingKind::String | SettingKind::Text => Value::from(""),
            SettingKind::Select => Value::from(self.options.first().cloned().unwrap_or_default()),
        }
    }
}
