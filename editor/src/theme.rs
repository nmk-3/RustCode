use std::sync::Arc;

use crate::platform::desktop::{self, Cjk};

use eframe::epaint::text::{Blob, VariationCoords};

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, FontTweak, Margin, Shadow, Stroke,
    TextStyle, vec2,
};

/// エディター全体の配色。全パネルはここの色だけを使う。
///
/// フィールドを足したら plugin/manifest.rs の `theme_spec!` と PLUGINS.md にも足す。
#[derive(Clone)]
pub struct Theme {
    pub name: String,
    pub dark: bool,
    // ---- 枠 -------------------------------------------------------------
    pub title_bar: Color32,
    pub title_text: Color32,
    pub activity_bar: Color32,
    pub activity_fg: Color32,
    pub activity_inactive: Color32,
    pub side_bar: Color32,
    pub side_bar_heading: Color32,
    pub editor_bg: Color32,
    pub tab_bar: Color32,
    pub tab_inactive: Color32,
    pub tab_inactive_fg: Color32,
    /// 選択中のタブの上の線。
    pub tab_active_border: Color32,
    pub panel_bg: Color32,
    pub status_bar: Color32,
    pub status_text: Color32,
    pub border: Color32,
    // ---- 文字と部品 -----------------------------------------------------
    pub text: Color32,
    pub text_dim: Color32,
    pub accent: Color32,
    pub selection: Color32,
    pub hover: Color32,
    /// 入力欄の背景と枠。
    pub widget_bg: Color32,
    pub widget_border: Color32,
    pub focus_border: Color32,
    /// 浮いて表示するもの(パレット、候補、ホバー)の背景。
    pub popup_bg: Color32,
    pub button_bg: Color32,
    pub button_fg: Color32,
    pub badge_bg: Color32,
    pub badge_fg: Color32,
    // ---- 状態 -----------------------------------------------------------
    pub git_added: Color32,
    pub git_modified: Color32,
    pub git_deleted: Color32,
    pub git_untracked: Color32,
    pub git_conflict: Color32,
    pub error: Color32,
    pub warning: Color32,
    pub info: Color32,
    // ---- エディター -----------------------------------------------------
    pub line_highlight: Color32,
    pub line_number: Color32,
    pub line_number_active: Color32,
    pub indent_guide: Color32,
    pub indent_guide_active: Color32,
    pub whitespace: Color32,
    pub bracket_match: Color32,
    pub find_match: Color32,
    pub find_match_current: Color32,
    /// コードの色分けに使う配色の名前(syntect または two-face の同梱テーマ)。
    pub syntax: String,
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// `a` に `b` を `t`(0〜1)の割合で混ぜる。
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let channel = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    Color32::from_rgba_premultiplied(
        channel(a.r(), b.r()),
        channel(a.g(), b.g()),
        channel(a.b(), b.b()),
        channel(a.a(), b.a()),
    )
}

/// 画面全体で使う寸法の基準。数字を直接書かず、ここから選ぶ。
pub mod tokens {
    /// 角丸の段階。
    pub mod radius {
        /// 小さな印やキーの枠。
        pub const XS: f32 = 3.0;
        /// ボタン、入力欄、行のホバー。
        pub const SM: f32 = 6.0;
        /// メニュー、カード、通知。
        pub const MD: f32 = 8.0;
        /// パレット、ダイアログ。
        pub const LG: f32 = 12.0;
    }
    /// 余白の段階(px)。
    pub mod space {
        pub const XS: f32 = 2.0;
        pub const SM: f32 = 4.0;
        pub const MD: f32 = 8.0;
        pub const LG: f32 = 12.0;
        pub const XL: f32 = 16.0;
        pub const XXL: f32 = 24.0;
    }
    /// 文字の大きさの段階(pt)。
    pub mod text_size {
        pub const CAPTION: f32 = 11.0;
        pub const SMALL: f32 = 12.0;
        pub const BODY: f32 = 13.0;
        pub const EMPHASIS: f32 = 13.5;
        pub const TITLE: f32 = 15.0;
        pub const HEADING: f32 = 20.0;
        pub const DISPLAY: f32 = 34.0;
    }
    /// ホバーや選択の移り変わりにかける秒数。
    pub const MOTION: f32 = 0.15;
}

/// 面の重なり。上にあるものほど明るく(暗いテーマ)、または白に近く(明るいテーマ)なる。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Layer {
    /// 枠(タイトルバー、アクティビティバー)。いちばん奥。
    Sunken,
    /// エディター本体。
    Base,
    /// カードや入力欄など、本体の上に載るもの。
    Raised,
    /// メニュー、パレット、ダイアログ。
    Overlay,
}

/// 影の強さ。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Elevation {
    /// 小さな浮き(ホバー中のカード)。
    Low,
    /// メニュー、通知。
    Medium,
    /// パレット、ダイアログ。
    High,
}

/// 文字の役割。大きさと太さをまとめて決める。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scale {
    Small,
    Body,
    Label,
    Title,
    Heading,
    Display,
}

impl Scale {
    pub fn size(self) -> f32 {
        use tokens::text_size as s;
        match self {
            Self::Small => s::SMALL,
            Self::Body => s::BODY,
            Self::Label => s::EMPHASIS,
            Self::Title => s::TITLE,
            Self::Heading => s::HEADING,
            Self::Display => s::DISPLAY,
        }
    }

    /// 見出し系は太めの書体にする。
    pub fn bold(self) -> bool {
        matches!(self, Self::Label | Self::Title | Self::Heading | Self::Display)
    }

    /// この役割の書体。
    pub fn font(self, ctx: &egui::Context) -> FontId {
        if self.bold() { semibold(ctx, self.size()) } else { FontId::proportional(self.size()) }
    }
}

/// WCAG の相対輝度(0〜1)。
pub fn luminance(c: Color32) -> f32 {
    // 半透明の色(プラグインのテーマ)は、乗算済みの値だと実際よりずっと暗く見積もってしまう。
    let c = if c.a() > 0 && c.a() < 255 {
        let [r, g, b, _] = c.to_srgba_unmultiplied();
        Color32::from_rgb(r, g, b)
    } else {
        c
    };
    let linear = |v: u8| {
        let v = f32::from(v) / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * linear(c.r()) + 0.7152 * linear(c.g()) + 0.0722 * linear(c.b())
}

/// 2 色のコントラスト比(1〜21)。本文は 4.5 以上、補助の文字は 3 以上が目安。
pub fn contrast(a: Color32, b: Color32) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    let (hi, lo) = if a > b { (a, b) } else { (b, a) };
    (hi + 0.05) / (lo + 0.05)
}

/// `color` を、`background` の上で `target` 以上のコントラストになるまで文字色の向きへ寄せる。
pub fn ensure_contrast(color: Color32, background: Color32, target: f32) -> Color32 {
    if contrast(color, background) >= target {
        return color;
    }
    // 白と黒のどちらへ寄せるほうが、高いコントラストに届くか(境目は輝度 0.179)。
    let toward = if luminance(background) > 0.179 { Color32::BLACK } else { Color32::WHITE };
    for step in 1..=20 {
        let candidate = mix(color, toward, step as f32 / 20.0);
        if contrast(candidate, background) >= target {
            return candidate;
        }
    }
    toward
}

/// 組み込みテーマを 1 つ作るのに必要な色。残りの色はここから導く。
struct Base {
    name: &'static str,
    dark: bool,
    syntax: &'static str,
    /// エディターの背景。
    editor: u32,
    /// サイドバー・タブの列・パネル。
    side: u32,
    /// タイトルバーとアクティビティバー。
    chrome: u32,
    border: u32,
    text: u32,
    dim: u32,
    accent: u32,
    selection: u32,
    hover: u32,
    widget: u32,
    status: u32,
    status_text: u32,
    line: u32,
    line_number: u32,
    added: u32,
    modified: u32,
    deleted: u32,
    warning: u32,
}

impl Base {
    fn build(&self) -> Theme {
        let (editor, side, chrome) = (rgb(self.editor), rgb(self.side), rgb(self.chrome));
        let (text, dim, accent) = (rgb(self.text), rgb(self.dim), rgb(self.accent));
        let widget = rgb(self.widget);
        let ink = if self.dark { Color32::WHITE } else { Color32::BLACK };
        let (added, modified, deleted) = (rgb(self.added), rgb(self.modified), rgb(self.deleted));
        Theme {
            name: self.name.into(),
            dark: self.dark,
            title_bar: chrome,
            title_text: mix(text, chrome, 0.08),
            activity_bar: chrome,
            activity_fg: mix(text, ink, 0.55),
            activity_inactive: ensure_contrast(mix(dim, chrome, 0.12), chrome, 3.0),
            side_bar: side,
            side_bar_heading: mix(text, dim, 0.35),
            editor_bg: editor,
            tab_bar: side,
            tab_inactive: side,
            tab_inactive_fg: dim,
            tab_active_border: accent,
            panel_bg: if self.dark { side } else { editor },
            status_bar: rgb(self.status),
            status_text: rgb(self.status_text),
            border: rgb(self.border),
            text,
            text_dim: dim,
            accent,
            selection: rgb(self.selection),
            hover: rgb(self.hover),
            widget_bg: widget,
            widget_border: mix(widget, ink, 0.1),
            focus_border: accent,
            popup_bg: if self.dark { mix(editor, ink, 0.05) } else { mix(editor, Color32::WHITE, 0.6) },
            button_bg: accent,
            // 明るいアクセント色の上は、白より黒のほうが読める。
            button_fg: readable_on(accent),
            badge_bg: accent,
            badge_fg: readable_on(accent),
            git_added: added,
            git_modified: modified,
            git_deleted: deleted,
            git_untracked: added,
            git_conflict: deleted,
            error: deleted,
            warning: rgb(self.warning),
            info: accent,
            line_highlight: rgb(self.line),
            line_number: ensure_contrast(rgb(self.line_number), editor, 3.0),
            line_number_active: mix(text, ink, 0.25),
            indent_guide: mix(editor, ink, 0.1),
            indent_guide_active: mix(editor, ink, 0.28),
            whitespace: mix(editor, ink, 0.2),
            bracket_match: mix(editor, ink, 0.45),
            find_match: Color32::from_rgba_unmultiplied(234, 130, 20, 70),
            find_match_current: Color32::from_rgba_unmultiplied(255, 150, 50, 150),
            syntax: self.syntax.into(),
        }
    }
}

/// その色の上に置いて読める文字色(白か黒)。
pub fn readable_on(background: Color32) -> Color32 {
    let dark = rgb(0x111111);
    if contrast(dark, background) >= contrast(Color32::WHITE, background) { dark } else { Color32::WHITE }
}

const ONE_DARK: Base = Base {
    name: "One Dark",
    dark: true,
    syntax: "TwoDark",
    editor: 0x282c34,
    side: 0x21252b,
    chrome: 0x1e2227,
    border: 0x181a1f,
    text: 0xc8ccd4,
    dim: 0x7f848e,
    accent: 0x528bff,
    selection: 0x3e4451,
    hover: 0x2c313a,
    widget: 0x1b1d23,
    status: 0x1e2227,
    status_text: 0x9da5b4,
    line: 0x2c313c,
    line_number: 0x495162,
    added: 0x98c379,
    modified: 0xe5c07b,
    deleted: 0xe06c75,
    warning: 0xd19a66,
};

const DRACULA: Base = Base {
    name: "Dracula",
    dark: true,
    syntax: "Dracula",
    editor: 0x282a36,
    side: 0x21222c,
    chrome: 0x191a21,
    border: 0x191a21,
    text: 0xf8f8f2,
    dim: 0x8591b8,
    accent: 0xbd93f9,
    selection: 0x44475a,
    hover: 0x2f3140,
    widget: 0x343746,
    status: 0x191a21,
    status_text: 0xf8f8f2,
    line: 0x313342,
    line_number: 0x6272a4,
    added: 0x50fa7b,
    modified: 0xf1fa8c,
    deleted: 0xff5555,
    warning: 0xffb86c,
};

const NORD: Base = Base {
    name: "Nord",
    dark: true,
    syntax: "Nord",
    editor: 0x2e3440,
    side: 0x2b303b,
    chrome: 0x272c36,
    border: 0x3b4252,
    text: 0xd8dee9,
    dim: 0x8a93a8,
    accent: 0x88c0d0,
    selection: 0x434c5e,
    hover: 0x353c4a,
    widget: 0x3b4252,
    status: 0x3b4252,
    status_text: 0xd8dee9,
    line: 0x343b49,
    line_number: 0x4c566a,
    added: 0xa3be8c,
    modified: 0xebcb8b,
    deleted: 0xbf616a,
    warning: 0xd08770,
};

const TOKYO_NIGHT: Base = Base {
    name: "Tokyo Night",
    dark: true,
    syntax: "Catppuccin Macchiato",
    editor: 0x1a1b26,
    side: 0x16161e,
    chrome: 0x13131a,
    border: 0x101014,
    text: 0xc0caf5,
    dim: 0x6b739c,
    accent: 0x7aa2f7,
    selection: 0x2e3c64,
    hover: 0x202230,
    widget: 0x222436,
    status: 0x13131a,
    status_text: 0xa9b1d6,
    line: 0x1f2233,
    line_number: 0x3b4261,
    added: 0x9ece6a,
    modified: 0xe0af68,
    deleted: 0xf7768e,
    warning: 0xff9e64,
};

const SOLARIZED_LIGHT: Base = Base {
    name: "Solarized Light",
    dark: false,
    syntax: "Solarized (light)",
    editor: 0xfdf6e3,
    side: 0xeee8d5,
    chrome: 0xe6dfca,
    border: 0xd9d2bd,
    text: 0x475b62,
    dim: 0x657b83,
    accent: 0x268bd2,
    selection: 0xdcd6c0,
    hover: 0xe4ddc8,
    widget: 0xfdf6e3,
    status: 0x586e75,
    status_text: 0xfdf6e3,
    line: 0xf4eedb,
    line_number: 0x93a1a1,
    added: 0x5f7a00,
    modified: 0x9a6f00,
    deleted: 0xdc322f,
    warning: 0x946a00,
};

const LIGHT_MODERN: Base = Base {
    name: "Light Modern",
    dark: false,
    syntax: "OneHalfLight",
    editor: 0xffffff,
    side: 0xf8f8f8,
    chrome: 0xf8f8f8,
    border: 0xe5e5e5,
    text: 0x3b3b3b,
    dim: 0x737373,
    accent: 0x005fb8,
    selection: 0xadd6ff,
    hover: 0xededed,
    widget: 0xffffff,
    status: 0xf8f8f8,
    status_text: 0x3b3b3b,
    line: 0xf5f5f5,
    line_number: 0x8b949e,
    added: 0x2e7d32,
    modified: 0x895503,
    deleted: 0xc72e0f,
    warning: 0x9d6f00,
};

const DARK_MODERN: Base = Base {
    name: "Dark Modern",
    dark: true,
    syntax: "OneHalfDark",
    editor: 0x1f1f1f,
    side: 0x181818,
    chrome: 0x181818,
    border: 0x2b2b2b,
    text: 0xcccccc,
    dim: 0x8b8b8b,
    accent: 0x0078d4,
    selection: 0x264f78,
    hover: 0x2a2d2e,
    widget: 0x313131,
    status: 0x181818,
    status_text: 0xcccccc,
    line: 0x282828,
    line_number: 0x6e7681,
    added: 0x73c991,
    modified: 0xe2c08d,
    deleted: 0xf14c4c,
    warning: 0xcca700,
};

/// 青みの強い、深い夜の配色。
const MIDNIGHT: Base = Base {
    name: "Midnight",
    dark: true,
    syntax: "Catppuccin Mocha",
    editor: 0x0d1117,
    side: 0x0a0d12,
    chrome: 0x07090d,
    border: 0x1b2230,
    text: 0xd6dbe6,
    dim: 0x8691a8,
    accent: 0x6ea0ff,
    selection: 0x1d3557,
    hover: 0x151b27,
    widget: 0x131a26,
    status: 0x07090d,
    status_text: 0xaab4c8,
    line: 0x111722,
    line_number: 0x4a566e,
    added: 0x7ee2a0,
    modified: 0xe8c47c,
    deleted: 0xff7b8f,
    warning: 0xf2a65e,
};

/// 紙のような、あたたかい明るい配色。
const PAPER: Base = Base {
    name: "Paper",
    dark: false,
    syntax: "gruvbox-light",
    editor: 0xfaf6ee,
    side: 0xf2ede1,
    chrome: 0xebe5d6,
    border: 0xded7c5,
    text: 0x2d2a24,
    dim: 0x6b6455,
    accent: 0xb94a15,
    selection: 0xecd9b0,
    hover: 0xe9e3d3,
    widget: 0xfffcf5,
    status: 0xebe5d6,
    status_text: 0x3a362d,
    line: 0xf4efe3,
    line_number: 0x948b78,
    added: 0x4a7a10,
    modified: 0x84570a,
    deleted: 0xb3261e,
    warning: 0x92600a,
};

// Internal cache key, not a plugin syntax-theme name.
pub(crate) const READABLE_LIGHT_SYNTAX: &str = "rustcode:light-modern-readable";

impl Theme {
    /// Only the built-in Light Modern uses the contrast-corrected syntax palette.
    pub(crate) fn syntax_key(&self) -> &str {
        if self.name == LIGHT_MODERN.name && self.syntax == LIGHT_MODERN.syntax {
            READABLE_LIGHT_SYNTAX
        } else {
            &self.syntax
        }
    }

    /// 組み込みテーマ。先頭が既定。
    pub fn builtin() -> Vec<Theme> {
        vec![
            Self::dark_modern(),
            Self::dark(),
            ONE_DARK.build(),
            DRACULA.build(),
            NORD.build(),
            TOKYO_NIGHT.build(),
            MIDNIGHT.build(),
            LIGHT_MODERN.build(),
            Self::light(),
            PAPER.build(),
            SOLARIZED_LIGHT.build(),
        ]
    }

    pub fn dark_modern() -> Self {
        DARK_MODERN.build()
    }

    pub fn dark() -> Self {
        Self {
            name: "Dark+".into(),
            dark: true,
            title_bar: rgb(0x323233),
            title_text: rgb(0xcccccc),
            activity_bar: rgb(0x333333),
            activity_fg: rgb(0xffffff),
            activity_inactive: rgb(0x858585),
            side_bar: rgb(0x252526),
            side_bar_heading: rgb(0xbbbbbb),
            editor_bg: rgb(0x1e1e1e),
            tab_bar: rgb(0x252526),
            tab_inactive: rgb(0x2d2d2d),
            tab_inactive_fg: rgb(0x969696),
            tab_active_border: rgb(0x007acc),
            panel_bg: rgb(0x1e1e1e),
            status_bar: rgb(0x007acc),
            status_text: rgb(0xffffff),
            border: rgb(0x3c3c3c),
            text: rgb(0xd4d4d4),
            text_dim: rgb(0x858585),
            accent: rgb(0x007acc),
            selection: rgb(0x264f78),
            hover: rgb(0x2a2d2e),
            widget_bg: rgb(0x3c3c3c),
            widget_border: rgb(0x454545),
            focus_border: rgb(0x007fd4),
            popup_bg: rgb(0x252526),
            button_bg: rgb(0x0e639c),
            button_fg: rgb(0xffffff),
            badge_bg: rgb(0x007acc),
            badge_fg: rgb(0xffffff),
            git_added: rgb(0x81b88b),
            git_modified: rgb(0xe2c08d),
            git_deleted: rgb(0xc74e39),
            git_untracked: rgb(0x73c991),
            git_conflict: rgb(0xe4676b),
            error: rgb(0xf14c4c),
            warning: rgb(0xcca700),
            info: rgb(0x3794ff),
            line_highlight: rgb(0x2a2a2a),
            line_number: rgb(0x858585),
            line_number_active: rgb(0xc6c6c6),
            indent_guide: rgb(0x404040),
            indent_guide_active: rgb(0x707070),
            whitespace: rgb(0x4e4e4e),
            bracket_match: rgb(0x888888),
            find_match: Color32::from_rgba_unmultiplied(234, 130, 20, 70),
            find_match_current: Color32::from_rgba_unmultiplied(255, 150, 50, 150),
            syntax: "base16-ocean.dark".into(),
        }
    }

    pub fn light() -> Self {
        Self {
            name: "Light+".into(),
            dark: false,
            title_bar: rgb(0xdddddd),
            title_text: rgb(0x333333),
            activity_bar: rgb(0x2c2c2c),
            activity_fg: rgb(0xffffff),
            activity_inactive: rgb(0x8f8f8f),
            side_bar: rgb(0xf3f3f3),
            side_bar_heading: rgb(0x6f6f6f),
            editor_bg: rgb(0xffffff),
            tab_bar: rgb(0xf3f3f3),
            tab_inactive: rgb(0xececec),
            tab_inactive_fg: rgb(0x6f6f6f),
            tab_active_border: rgb(0x007acc),
            panel_bg: rgb(0xffffff),
            status_bar: rgb(0x007acc),
            status_text: rgb(0xffffff),
            border: rgb(0xd4d4d4),
            text: rgb(0x333333),
            text_dim: rgb(0x767676),
            accent: rgb(0x007acc),
            selection: rgb(0xadd6ff),
            hover: rgb(0xe8e8e8),
            widget_bg: rgb(0xffffff),
            widget_border: rgb(0xcecece),
            focus_border: rgb(0x0090f1),
            popup_bg: rgb(0xf3f3f3),
            button_bg: rgb(0x007acc),
            button_fg: rgb(0xffffff),
            badge_bg: rgb(0x007acc),
            badge_fg: rgb(0xffffff),
            git_added: rgb(0x587c0c),
            git_modified: rgb(0x895503),
            git_deleted: rgb(0xad0707),
            git_untracked: rgb(0x007100),
            git_conflict: rgb(0xad0707),
            error: rgb(0xe51400),
            warning: rgb(0x9d7a00),
            info: rgb(0x1a85ff),
            line_highlight: rgb(0xf5f5f5),
            line_number: rgb(0x767676),
            line_number_active: rgb(0x0b216f),
            indent_guide: rgb(0xd3d3d3),
            indent_guide_active: rgb(0x939393),
            whitespace: rgb(0xc4c4c4),
            bracket_match: rgb(0x767676),
            find_match: Color32::from_rgba_unmultiplied(234, 130, 20, 70),
            find_match_current: Color32::from_rgba_unmultiplied(255, 150, 50, 150),
            syntax: "InspiredGitHub".into(),
        }
    }

    /// 背景に対して一段強い色(ホバー中の枠やキーの表示などに使う)。
    pub fn raised(&self, base: Color32, amount: f32) -> Color32 {
        mix(base, if self.dark { Color32::WHITE } else { Color32::BLACK }, amount)
    }

    /// 文字の色の向き(暗いテーマは白、明るいテーマは黒)。
    pub fn ink(&self) -> Color32 {
        if self.dark { Color32::WHITE } else { Color32::BLACK }
    }

    /// 面の色。重なりの順に、奥(Sunken)から手前(Overlay)へ。
    pub fn layer(&self, layer: Layer) -> Color32 {
        match layer {
            Layer::Sunken => self.activity_bar,
            Layer::Base => self.editor_bg,
            Layer::Raised => mix(self.editor_bg, self.ink(), if self.dark { 0.04 } else { 0.03 }),
            Layer::Overlay => self.popup_bg,
        }
    }

    /// やわらかい区切り線。面と面の境目に使う。
    pub fn border_soft(&self) -> Color32 {
        mix(self.border, self.editor_bg, 0.35)
    }

    /// 浮いた面の縁取り(背景より少し明るい線)。
    pub fn border_strong(&self) -> Color32 {
        self.raised(self.border, if self.dark { 0.12 } else { 0.0 })
    }

    /// アクセント色のホバー時の色。
    pub fn accent_hover(&self) -> Color32 {
        self.raised(self.accent, 0.12)
    }

    /// アクセント色の押している間の色。
    pub fn accent_pressed(&self) -> Color32 {
        mix(self.accent, if self.dark { Color32::BLACK } else { Color32::WHITE }, 0.14)
    }

    /// アクセント色をうっすら載せた背景(選択中の行、チップなど)。`amount` は 0〜1。
    pub fn accent_soft(&self, background: Color32, amount: f32) -> Color32 {
        mix(background, self.accent, amount)
    }

    /// 背景の上で読めるアクセント色の文字(リンク、強調)。
    pub fn accent_text(&self, background: Color32) -> Color32 {
        let lifted = if self.dark { mix(self.accent, Color32::WHITE, 0.3) } else { self.accent };
        ensure_contrast(lifted, background, 4.5)
    }

    /// キーボードフォーカスの輪(アクセント色の半透明)。
    pub fn focus_ring(&self) -> Stroke {
        // 地の色が違う場所(本文・サイドバー・ポップアップ・カード)のどこでも見える濃さにする。
        let ring = [self.editor_bg, self.side_bar, self.popup_bg, self.layer(Layer::Raised)]
            .into_iter()
            .fold(self.accent, |ring, background| ensure_contrast(ring, background, 3.0));
        Stroke::new(2.0, ring)
    }

    /// 選択中の行の背景。
    pub fn selected_row(&self) -> Color32 {
        self.selected_row_on(self.side_bar)
    }

    /// `background` の上に載る、選択中の行の背景。
    pub fn selected_row_on(&self, background: Color32) -> Color32 {
        self.accent_soft(background, if self.dark { 0.28 } else { 0.16 })
    }

    /// 浮いて表示する枠の影。
    pub fn shadow(&self) -> Shadow {
        self.elevation(Elevation::Medium)
    }

    /// 高さごとの影。暗いテーマは濃く、明るいテーマは薄くする。
    pub fn elevation(&self, level: Elevation) -> Shadow {
        let (offset, blur, spread, dark, light) = match level {
            Elevation::Low => (1, 4, 0, 70, 22),
            Elevation::Medium => (4, 14, 0, 105, 38),
            Elevation::High => (10, 30, 2, 150, 58),
        };
        let alpha = if self.dark { dark } else { light };
        Shadow { offset: [0, offset], blur, spread, color: Color32::from_black_alpha(alpha) }
    }

    /// All confirmation dialogs dim the workspace with the same theme-dependent opacity.
    pub(crate) fn modal_backdrop(&self) -> Color32 {
        Color32::from_black_alpha(if self.dark { 130 } else { 70 })
    }

    /// パレット・メニュー・ダイアログの枠。
    pub fn popup_frame(&self) -> egui::Frame {
        self.overlay_frame(Elevation::High, tokens::radius::LG as u8)
    }

    /// 浮かせる枠。`radius` は角丸。
    pub fn overlay_frame(&self, level: Elevation, radius: u8) -> egui::Frame {
        egui::Frame::new()
            .fill(self.popup_bg)
            .stroke(Stroke::new(1.0, self.border_strong()))
            .corner_radius(CornerRadius::same(radius))
            .shadow(self.elevation(level))
    }

    /// カード(設定の項目、プラグインの紹介など)の枠。
    pub fn card_frame(&self) -> egui::Frame {
        egui::Frame::new()
            .fill(self.layer(Layer::Raised))
            .stroke(Stroke::new(1.0, self.border_soft()))
            .corner_radius(CornerRadius::same(tokens::radius::MD as u8))
            .inner_margin(Margin::same(tokens::space::LG as i8))
    }

    pub fn apply(&self, ctx: &egui::Context) {
        ctx.set_theme(if self.dark { egui::Theme::Dark } else { egui::Theme::Light });
        // Match this window's native frame, including temporary previews. AppKit's
        // per-window appearance leaves the user's desktop and other apps untouched.
        #[cfg(target_os = "macos")]
        ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(
            if self.dark { egui::SystemTheme::Dark } else { egui::SystemTheme::Light },
        ));
        let visuals = self.visuals();
        ctx.all_styles_mut(|style| {
            style.visuals = visuals.clone();
            let spacing = &mut style.spacing;
            spacing.item_spacing = vec2(tokens::space::MD, tokens::space::SM);
            spacing.button_padding = vec2(10.0, 4.0);
            spacing.interact_size.y = 24.0;
            spacing.menu_margin = Margin::same(6);
            spacing.window_margin = Margin::same(16);
            spacing.icon_width = 16.0;
            spacing.slider_rail_height = 4.0;
            spacing.scroll = egui::style::ScrollStyle {
                bar_width: 10.0,
                floating_width: 4.0,
                handle_min_length: 32.0,
                dormant_handle_opacity: 0.0,
                active_handle_opacity: 0.4,
                interact_handle_opacity: 0.85,
                dormant_background_opacity: 0.0,
                active_background_opacity: 0.0,
                interact_background_opacity: 0.2,
                foreground_color: true,
                ..egui::style::ScrollStyle::floating()
            };
            style.interaction.selectable_labels = false;
            style.interaction.tooltip_delay = 0.35;
            style.animation_time = tokens::MOTION;
            use tokens::text_size as size;
            for (text_style, value) in [
                (TextStyle::Body, size::BODY),
                (TextStyle::Button, size::BODY),
                (TextStyle::Small, size::CAPTION + 0.5),
                (TextStyle::Heading, size::HEADING),
            ] {
                style.text_styles.insert(text_style, FontId::proportional(value));
            }
            style.text_styles.insert(TextStyle::Monospace, FontId::monospace(size::BODY));
        });
    }

    fn visuals(&self) -> egui::Visuals {
        let mut v = if self.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
        let radius = CornerRadius::same(tokens::radius::SM as u8);
        v.panel_fill = self.side_bar;
        v.window_fill = self.popup_bg;
        v.window_stroke = Stroke::new(1.0, self.border_strong());
        v.window_corner_radius = CornerRadius::same(tokens::radius::LG as u8);
        v.menu_corner_radius = CornerRadius::same(tokens::radius::MD as u8);
        v.window_shadow = self.elevation(Elevation::High);
        v.popup_shadow = self.elevation(Elevation::Medium);
        v.extreme_bg_color = self.editor_bg;
        v.faint_bg_color = self.raised(self.editor_bg, 0.04);
        v.code.bg_color = self.raised(self.editor_bg, 0.07);
        v.text_edit_bg_color = Some(self.widget_bg);
        v.override_text_color = Some(self.text);
        // 入力欄の案内文(ヒント)は、入力欄の地の上でも読める濃さにする。
        v.weak_text_color = Some(ensure_contrast(self.text_dim, self.widget_bg, 3.2));
        v.hyperlink_color = self.accent_text(self.editor_bg);
        v.selection.bg_fill = self.selection;
        v.selection.stroke = Stroke::new(1.0, if self.dark { Color32::WHITE } else { Color32::BLACK });
        v.error_fg_color = self.error;
        v.warn_fg_color = self.warning;
        v.slider_trailing_fill = true;
        v.text_cursor.stroke = Stroke::new(1.5, self.accent_text(self.widget_bg));

        let button = self.raised(self.widget_bg, if self.dark { 0.04 } else { 0.03 });
        let states = [
            (&mut v.widgets.noninteractive, self.side_bar, self.border_soft()),
            (&mut v.widgets.inactive, button, self.widget_border),
            (&mut v.widgets.hovered, self.raised(button, 0.07), self.raised(self.widget_border, 0.15)),
            (&mut v.widgets.active, self.raised(button, 0.12), self.focus_border),
            (&mut v.widgets.open, self.raised(button, 0.05), self.widget_border),
        ];
        for (visuals, fill, stroke) in states {
            visuals.bg_fill = fill;
            visuals.weak_bg_fill = fill;
            visuals.bg_stroke = Stroke::new(1.0, stroke);
            visuals.fg_stroke = Stroke::new(1.0, self.text);
            visuals.corner_radius = radius;
            visuals.expansion = 0.0;
        }
        v
    }
}

/// 見出し用の太めの書体の名前。
const SEMIBOLD: &str = "semibold";

// Reuse the immutable family name instead of allocating an Arc for every heading.
fn semibold_family() -> FontFamily {
    static FAMILY: std::sync::LazyLock<FontFamily> = std::sync::LazyLock::new(|| FontFamily::Name(SEMIBOLD.into()));
    FAMILY.clone()
}

/// 見出し用の書体。フォントを読み込んでいないとき(テストなど)は通常の書体。
pub fn semibold(ctx: &egui::Context, size: f32) -> FontId {
    let family = semibold_family();
    if ctx.fonts(|f| f.definitions().families.contains_key(&family)) {
        FontId::new(size, family)
    } else {
        FontId::proportional(size)
    }
}

/// 表示言語に対する CJK フォールバックの順。先頭がその言語の字形になる。
/// 必要なものだけを読み込むため、全部は並べない(ハングルは常に使えるよう含める)。
fn cjk_fallback_order(language: &str) -> Vec<Cjk> {
    let lower = language.to_ascii_lowercase().replace('_', "-");
    let mut parts = lower.split('-');
    match parts.next().unwrap_or("") {
        "ko" => vec![Cjk::Korean, Cjk::Japanese],
        "zh" => {
            if crate::i18n::is_traditional_chinese(&lower) {
                vec![Cjk::TraditionalChinese, Cjk::Korean, Cjk::Japanese]
            } else {
                vec![Cjk::SimplifiedChinese, Cjk::Korean, Cjk::Japanese]
            }
        }
        // ja と、CJK でない言語(英語、ロシア語など)。
        _ => vec![Cjk::Japanese, Cjk::Korean],
    }
}

/// 入っている言語パックの名前を描くために、表示言語のほかに必要な CJK フォント。
fn pack_name_fonts() -> Vec<Cjk> {
    let mut out = Vec::new();
    for info in crate::i18n::available_languages() {
        let lower = info.id.to_ascii_lowercase().replace('_', "-");
        let mut parts = lower.split('-');
        let kind = match parts.next().unwrap_or("") {
            "zh" if crate::i18n::is_traditional_chinese(&lower) => Cjk::TraditionalChinese,
            "zh" => Cjk::SimplifiedChinese,
            "ko" => Cjk::Korean,
            "ja" => Cjk::Japanese,
            _ => continue,
        };
        if !out.contains(&kind) {
            out.push(kind);
        }
    }
    out.sort_by_key(|k| k.name());
    out
}

/// フォントを作り直す必要があるかを決める鍵(表示言語と、名前を描くための追加)。
fn font_key(language: &str, extras: &[Cjk]) -> String {
    let names: Vec<&str> = extras.iter().map(|k| k.name()).collect();
    format!("{language}|{}", names.join(","))
}

/// 読み込んだフォントの置き場。同時に使用する書体はファイルの内容を共有する。
struct FontCache {
    dir: std::path::PathBuf,
    loaded: std::collections::HashMap<String, Option<Arc<FontData>>>,
    // Different face or weight definitions may refer to the same font file.
    files: std::collections::HashMap<String, Blob>,
    duplicate_mono: bool,
}

impl FontCache {
    fn new(dir: std::path::PathBuf) -> Self {
        Self { dir, loaded: Default::default(), files: Default::default(), duplicate_mono: false }
    }

    /// 候補から最初に読めたものを返す。読めなければ None(黙って飛ばす)。
    fn load(&mut self, name: &str, candidates: &[(&str, u32)], tweak: &FontTweak) -> Option<Arc<FontData>> {
        let dir = &self.dir;
        let files = &mut self.files;
        self.loaded
            .entry(name.to_owned())
            .or_insert_with(|| {
                candidates.iter().find_map(|(file, index)| {
                    let blob = if let Some(blob) = files.get(*file) {
                        if !has_face(blob.as_ref().as_ref(), *index) { return None }
                        Arc::clone(blob)
                    } else {
                        let blob = desktop::font_blob(&dir.join(file))?;
                        if !has_face(blob.as_ref().as_ref(), *index) { return None }
                        files.insert((*file).to_owned(), Arc::clone(&blob));
                        blob
                    };
                    Some(Arc::new(FontData::from_blob(blob, *index).tweak(tweak.clone())))
                })
            })
            .clone()
    }

    // Only retain the current definitions. Older egui font definitions own their
    // own Arcs, so evicting an unused face never invalidates an in-flight frame.
    // Keep negative lookups to avoid repeatedly probing absent OS fonts.
    fn retain_current(&mut self, fonts: &FontDefinitions) {
        self.loaded.retain(|name, data| data.is_none() || fonts.font_data.contains_key(name));
        self.files.retain(|_, blob| {
            self.loaded.values().flatten().any(|data| Arc::ptr_eq(&data.font, blob))
        });
    }

    /// 読めたら `fonts` に `name` で登録して true。
    fn add(&mut self, fonts: &mut FontDefinitions, name: &str, candidates: &[(&str, u32)], tweak: &FontTweak) -> bool {
        match self.load(name, candidates, tweak) {
            Some(data) => {
                fonts.font_data.insert(name.into(), data);
                true
            }
            None => false,
        }
    }
}

// The same original open-source faces are embedded in every platform build.
// FontData::from_static wraps the read-only executable bytes without copying
// the font; rebuilding definitions after switching language clones only Arcs.
static UI_REGULAR_BYTES: &[u8] = include_bytes!("../assets/fonts/selawk.ttf");
static UI_SEMIBOLD_BYTES: &[u8] = include_bytes!("../assets/fonts/selawksb.ttf");
static MONO_BYTES: &[u8] = include_bytes!("../assets/fonts/CascadiaCode.ttf");

fn primary_fonts() -> [(&'static str, Arc<FontData>); 3] {
    use std::sync::LazyLock;
    static UI: LazyLock<Arc<FontData>> = LazyLock::new(|| Arc::new(FontData::from_static(UI_REGULAR_BYTES)));
    static HEADING: LazyLock<Arc<FontData>> = LazyLock::new(|| Arc::new(FontData::from_static(UI_SEMIBOLD_BYTES)));
    static MONO: LazyLock<Arc<FontData>> = LazyLock::new(|| Arc::new(FontData::from_static(MONO_BYTES)));
    [("ui", Arc::clone(&UI)), ("ui-semibold", Arc::clone(&HEADING)), ("mono", Arc::clone(&MONO))]
}

/// `language` 向けのフォント定義を作る。
fn build_fonts(cache: &mut FontCache, language: &str, extras: &[Cjk]) -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    // 可変フォントは太さ(wght)と光学サイズ(opsz)を指定して使う。
    let variable = |weight: f32| FontTweak {
        coords: VariationCoords::new([(b"wght", weight), (b"opsz", 10.0)]),
        ..FontTweak::default()
    };
    let plain = FontTweak::default();
    for (name, data) in primary_fonts() {
        fonts.font_data.insert(name.into(), data);
    }
    // Selawik's glyph repertoire is intentionally small. Retain the old
    // native UI, heading and editor faces *after* the common primary faces
    // so Cyrillic/Greek and other scripts do not lose existing glyphs.
    let ui = cache.add(&mut fonts, "ui-system", desktop::UI, &variable(400.0));
    let semibold = cache.add(&mut fonts, "ui-semibold-system", desktop::SEMIBOLD, &variable(620.0));
    let mono = if let Some(data) = cache.load("mono-system", desktop::MONO, &plain) {
        if data.index == 0 && data.bytes() == MONO_BYTES {
            // An installed byte-identical Cascadia contributes no new glyphs.
            // Release this temporary OS snapshot and remember the redundant probe.
            cache.loaded.insert("mono-system".into(), None);
            cache.duplicate_mono = true;
            false
        } else {
            fonts.font_data.insert("mono-system".into(), data);
            true
        }
    } else { false };

    // CJK の字は、欧文の x 高さの中心より少し上に乗るので、わずかに下げて行の中で揃える。
    let cjk_tweak = |weight| {
        let mut tweak = if cfg!(target_os = "linux") { variable(weight) } else { FontTweak::default() };
        tweak.y_offset_factor = 0.025;
        tweak
    };
    let mut order = cjk_fallback_order(language);
    // 言語の選択肢には、各パックの自分の言語の名前(簡体字の「简体中文」など)が並ぶ。その字が出るように、後ろに足す。
    for kind in extras {
        if !order.contains(kind) {
            order.push(*kind);
        }
    }
    let mut fallbacks: Vec<String> = Vec::new();
    for kind in &order {
        if cache.add(&mut fonts, kind.name(), desktop::cjk(*kind, false), &cjk_tweak(400.0)) {
            fallbacks.push(kind.name().to_owned());
        }
    }
    // 記号(あれば)。最後の砦。
    if cache.add(&mut fonts, "symbols", desktop::SYMBOLS, &plain) {
        fallbacks.push("symbols".to_owned());
    }
    let bold = order.first().and_then(|kind| {
        let name = format!("{}-semibold", kind.name());
        cache.add(&mut fonts, &name, desktop::cjk(*kind, true), &cjk_tweak(700.0)).then_some(name)
    });

    let proportional = fonts.families.entry(FontFamily::Proportional).or_default();
    if ui { proportional.insert(0, "ui-system".into()); }
    proportional.insert(0, "ui".into());
    let monospace = fonts.families.entry(FontFamily::Monospace).or_default();
    if mono { monospace.insert(0, "mono-system".into()); }
    monospace.insert(0, "mono".into());
    for family in [FontFamily::Proportional, FontFamily::Monospace] {
        fonts.families.entry(family).or_default().extend(fallbacks.iter().cloned());
    }
    let mut heading = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    if let Some(name) = bold {
        heading.insert(0, name);
    }
    if semibold {
        heading.insert(0, "ui-semibold-system".into());
    }
    heading.insert(0, "ui-semibold".into());
    fonts.families.insert(semibold_family(), heading);
    cache.retain_current(&fonts);
    fonts
}

struct FontState {
    cache: FontCache,
    language: String,
    revision: u64,
}

static FONT_STATE: std::sync::Mutex<Option<FontState>> = std::sync::Mutex::new(None);

/// OS ごとの候補から UI、等幅、記号のフォントを読み込む。
/// CJK は表示言語に合わせた順で足す。候補がなければ egui の既定のフォントを残す。
pub fn install_fonts(ctx: &egui::Context) {
    let language = crate::i18n::effective_language();
    let revision = crate::i18n::revision();
    let mut guard = FONT_STATE.lock().unwrap_or_else(|p| p.into_inner());
    let state = guard.get_or_insert_with(|| FontState {
        cache: FontCache::new(desktop::font_dir()),
        language: String::new(),
        revision: 0,
    });
    let extras = pack_name_fonts();
    ctx.set_fonts(build_fonts(&mut state.cache, &language, &extras));
    state.language = font_key(&language, &extras);
    state.revision = revision;
}

/// 表示言語が変わっていたら、フォントの順を作り直す。毎フレーム呼んでよい(変化がなければ数値の比較だけ)。
pub fn sync_fonts(ctx: &egui::Context) {
    let revision = crate::i18n::revision();
    let mut guard = FONT_STATE.lock().unwrap_or_else(|p| p.into_inner());
    let Some(state) = guard.as_mut() else { return };
    if state.revision == revision {
        return;
    }
    state.revision = revision;
    let language = crate::i18n::effective_language();
    let extras = pack_name_fonts();
    let key = font_key(&language, &extras);
    if state.language == key {
        return;
    }
    ctx.set_fonts(build_fonts(&mut state.cache, &language, &extras));
    state.language = key;
}

/// そのファイルに `index` 番目の書体があるか。ないものを渡すと egui が停止する。
fn has_face(bytes: &[u8], index: u32) -> bool {
    match bytes.get(..4) {
        Some(b"ttcf") => bytes
            .get(8..12)
            .and_then(|n| n.try_into().ok())
            .is_some_and(|n| index < u32::from_be_bytes(n)),
        Some(_) => index == 0 && bytes.len() > 12,
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unified_font_primary_bytes_and_shaping_are_pinned() {
        let empty = crate::paths::TempDir::new("unified-font-empty-os");
        let mut cache = FontCache::new(empty.0.clone());
        let fonts = build_fonts(&mut cache, "en", &[]);
        let rebuilt = build_fonts(&mut cache, "ru", &[]);
        for (name, bytes, expected) in [
            ("ui", UI_REGULAR_BYTES, "e9d98518d8ac2817782a9a382430463a2e0793ea68350b695bb727d9a830ee1c"),
            ("ui-semibold", UI_SEMIBOLD_BYTES, "0a9e9d0549a10f24bef9b3a29e06fe6e0b5c21e7a784c503b048a307841a7783"),
            ("mono", MONO_BYTES, "54eae6e26961e980eb3e1ec4ee30f6d3ba7a932a2028832baceb91cc65844a65"),
        ] {
            let d = &fonts.font_data[name];
            assert!(std::ptr::eq(d.bytes().as_ptr(),bytes.as_ptr()), "{name}: font bytes must be static, not a copied buffer");
            let digest = ring::digest::digest(&ring::digest::SHA256,d.bytes());
            let actual: String = digest.as_ref().iter().map(|byte| format!("{byte:02x}")).collect();
            assert_eq!(actual,expected,"{name}: exact unmodified Microsoft binary");
            assert_eq!(d.index,0);
            assert!(Arc::ptr_eq(d,&rebuilt.font_data[name]));
        }
        let identification = [
            (FontId::proportional(14.0),"ui"),
            (FontId::new(16.0,semibold_family()),"ui-semibold"),
            (FontId::monospace(14.0),"mono"),
        ];
        for (id,name) in &identification {
            assert_eq!(fonts.families[&id.family].first().map(String::as_str),Some(*name));
        }
        // Restrict the families to their actual embedded faces to prove the
        // primary has Latin glyphs without any OS or built-in fallback.
        let mut fonts = fonts;
        for (id,name) in &identification {
            fonts.families.insert(id.family.clone(),vec![(*name).into()]);
        }
        let ctx=egui::Context::default();
        ctx.set_fonts(fonts);
        ctx.run_ui(egui::RawInput::default(),|ui| {
            ui.fonts_mut(|f| {
                for (id,name) in &identification {
                    let sample = "RustCode café Straße Español ação Öl 123 != ->";
                    assert!(f.has_glyphs(id,sample),"{name}");
                    assert_eq!(f.characters(&id.family)[&'A'][0],*name);
                    let g = f.layout_no_wrap(sample.into(),id.clone(),Color32::WHITE);
                    assert_eq!(g.text(),sample);
                    assert_eq!(g.end().index.0,sample.chars().count());
                    assert!(g.size().x > 0.0 && g.size().x.is_finite());
                }
                let id = FontId::monospace(14.0);
                assert_eq!(f.glyph_width(&id,'i'),f.glyph_width(&id,'W'));
                assert_eq!(f.glyph_width(&id,'0'),f.glyph_width(&id,'W'));
            });
        }).textures_delta.clear();
    }

    #[test]
    fn unified_fonts_preserve_glyph_coverage_of_official_language_packs() {
        use std::collections::{BTreeMap,BTreeSet};
        // Inspect the actual bundled pack text, not just a small English demo.
        let packs = [
            ("ja", include_str!("../../plugins/japanese-language-pack/i18n/ja.json"), "日本語の設定、保存"),
            ("ko", include_str!("../../plugins/korean-language-pack/i18n/ko.json"), "한국어 설정 저장"),
            ("zh-CN", include_str!("../../plugins/chinese-simplified-language-pack/i18n/zh-CN.json"), "简体中文设置保存"),
            ("zh-TW", include_str!("../../plugins/chinese-traditional-language-pack/i18n/zh-TW.json"), "繁體中文設定儲存"),
            ("fr", include_str!("../../plugins/french-language-pack/i18n/fr.json"), "Paramètres, édition, œuvre"),
            ("de", include_str!("../../plugins/german-language-pack/i18n/de.json"), "Einstellungen, Größe, öffnen"),
            ("es", include_str!("../../plugins/spanish-language-pack/i18n/es.json"), "Configuración, edición, español"),
            ("pt-BR", include_str!("../../plugins/portuguese-brazil-language-pack/i18n/pt-BR.json"), "Configuração, edição, português"),
            ("ru", include_str!("../../plugins/russian-language-pack/i18n/ru.json"), "Настройки, редактор, сохранить"),
        ];
        let extras = [Cjk::Japanese,Cjk::Korean,Cjk::SimplifiedChinese,Cjk::TraditionalChinese];
        let mut cache=FontCache::new(desktop::font_dir());
        let mut english=BTreeSet::new();
        let mut scenarios=Vec::new();
        for (lang,json,sample) in packs {
            let messages: BTreeMap<String,String> = serde_json::from_str(json).expect("bundled language pack");
            english.extend(messages.keys().flat_map(|s| s.chars()).filter(|c| !c.is_control() && !c.is_whitespace()));
            let mut chars: BTreeSet<char> = messages.values().flat_map(|s| s.chars()).filter(|c| !c.is_control() && !c.is_whitespace()).collect();
            chars.extend(sample.chars().filter(|c| !c.is_control() && !c.is_whitespace()));
            scenarios.push((lang,chars,sample));
        }
        scenarios.push(("en",english,"RustCode editor settings"));
        fn unsupported(f: FontDefinitions, chars:&BTreeSet<char>, sample:&str) -> Vec<(BTreeSet<char>,bool)> {
            let ctx=egui::Context::default();
            ctx.set_fonts(f);
            let mut results=Vec::new();
            ctx.run_ui(egui::RawInput::default(),|ui| {
                ui.fonts_mut(|fonts| {
                    for id in [FontId::proportional(14.0),FontId::new(16.0,semibold_family()),FontId::monospace(14.0)] {
                        let absent=chars.iter().copied().filter(|&ch| !fonts.has_glyph(&id,ch)).collect();
                        let covered=fonts.has_glyphs(&id,sample);
                        let g=fonts.layout_no_wrap(sample.into(),id,Color32::WHITE);
                        assert_eq!(g.text(),sample);
                        assert!(g.size().x.is_finite() && g.size().x>0.0);
                        results.push((absent,covered));
                    }
                });
            }).textures_delta.clear();
            results
        }
        for (lang,chars,sample) in scenarios {
            let current=build_fonts(&mut cache,lang,&extras);
            for (family,name) in [(FontFamily::Proportional,"ui"),(semibold_family(),"ui-semibold"),(FontFamily::Monospace,"mono")] {
                assert_eq!(current.families[&family].first().map(String::as_str),Some(name),"{lang}");
            }
            let mut legacy=current.clone();
            // Remove only the new faces, recovering exactly the original
            // priority chain. If an identical system Cascadia was redundant,
            // use that same embedded font for the equivalent old face.
            for chain in legacy.families.values_mut() {
                chain.retain(|name| !matches!(name.as_str(),"ui"|"ui-semibold"|"mono"));
            }
            if cache.duplicate_mono {
                legacy.families.entry(FontFamily::Monospace).or_default().insert(0,"mono".into());
            }
            let old=unsupported(legacy,&chars,sample);
            let new=unsupported(current,&chars,sample);
            for (family,((old_missing,_),(new_missing,sample_covered))) in ["UI","heading","editor"].into_iter().zip(old.iter().zip(&new)) {
                assert!(new_missing.is_subset(old_missing),"{} {lang}: new unsupported characters {:?}",family,new_missing.difference(old_missing).collect::<Vec<_>>());
                // Minimal machines without the appropriate OS CJK font cannot
                // prove native CJK glyph availability. Report baseline absence
                // and compare loss exactly rather than silently claiming coverage.
                if !matches!(lang,"ja"|"ko"|"zh-CN"|"zh-TW") {
                    assert!(*sample_covered,"{lang} UI/editor sample lacks required glyphs");
                }
                eprintln!("unified {lang} family={family} chars={} before_missing={} after_missing={} sample={sample_covered}",chars.len(),old_missing.len(),new_missing.len());
            }
        }
    }

    #[test]
    fn modal_backdrop_matches_dark_and_light_confirmation_colors() {
        assert_eq!(Theme::dark().modal_backdrop(), Color32::from_black_alpha(130));
        assert_eq!(Theme::light().modal_backdrop(), Color32::from_black_alpha(70));
    }

    #[test]
    fn builtin_themes_have_unique_names_and_readable_text() {
        let themes = Theme::builtin();
        assert_eq!(themes[0].name, "Dark Modern");
        let names: std::collections::HashSet<&str> = themes.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names.len(), themes.len());
        let luma = |c: Color32| 0.299 * f32::from(c.r()) + 0.587 * f32::from(c.g()) + 0.114 * f32::from(c.b());
        for t in &themes {
            for (fg, bg) in [
                (t.text, t.editor_bg),
                (t.text, t.side_bar),
                (t.title_text, t.title_bar),
                (t.status_text, t.status_bar),
                (t.button_fg, t.button_bg),
                (t.badge_fg, t.badge_bg),
            ] {
                assert!((luma(fg) - luma(bg)).abs() > 60.0, "{}: {fg:?} on {bg:?}", t.name);
            }
            assert_eq!(t.dark, luma(t.editor_bg) < 128.0, "{}", t.name);
        }
    }

    /// 組み込みの全テーマで、文字と面のコントラスト比を確かめる(本文 4.5 以上、補助の文字 3 以上)。
    #[test]
    fn every_builtin_theme_meets_contrast_targets() {
        let mut failures = Vec::new();
        for t in Theme::builtin() {
            let surfaces = [
                ("editor", t.editor_bg),
                ("side_bar", t.side_bar),
                ("panel", t.panel_bg),
                ("popup", t.popup_bg),
                ("raised", t.layer(Layer::Raised)),
                ("tab_bar", t.tab_bar),
                ("title_bar", t.title_bar),
                ("widget", t.widget_bg),
                ("selected row", t.selected_row()),
                ("selected row on popup", t.selected_row_on(t.popup_bg)),
                ("selected row on editor", t.selected_row_on(t.editor_bg)),
                ("hover", t.hover),
            ];
            for (name, bg) in surfaces {
                let ratio = contrast(t.text, bg);
                if ratio < 4.5 {
                    failures.push(format!("{}: text on {name} = {ratio:.2}", t.name));
                }
            }
            for (name, bg) in surfaces.iter().take(5) {
                let ratio = contrast(t.text_dim, *bg);
                if ratio < 3.0 {
                    failures.push(format!("{}: text_dim on {name} = {ratio:.2}", t.name));
                }
            }
            let pairs = [
                ("title_text on title_bar", t.title_text, t.title_bar, 4.5),
                ("status_text on status_bar", t.status_text, t.status_bar, 4.5),
                ("button_fg on button_bg", t.button_fg, t.button_bg, 4.5),
                ("badge_fg on badge_bg", t.badge_fg, t.badge_bg, 4.5),
                ("activity_inactive on activity_bar", t.activity_inactive, t.activity_bar, 3.0),
                ("activity_fg on activity_bar", t.activity_fg, t.activity_bar, 4.5),
                ("tab_inactive_fg on tab_inactive", t.tab_inactive_fg, t.tab_inactive, 3.0),
                ("side_bar_heading on side_bar", t.side_bar_heading, t.side_bar, 3.0),
                ("line_number on editor", t.line_number, t.editor_bg, 3.0),
                ("line_number_active on editor", t.line_number_active, t.editor_bg, 4.5),
                ("accent_text on editor", t.accent_text(t.editor_bg), t.editor_bg, 4.5),
                ("accent_text on popup", t.accent_text(t.popup_bg), t.popup_bg, 4.5),
                ("error on editor", t.error, t.editor_bg, 3.0),
                ("warning on editor", t.warning, t.editor_bg, 3.0),
                ("git_added on side_bar", t.git_added, t.side_bar, 3.0),
                ("git_modified on side_bar", t.git_modified, t.side_bar, 3.0),
                ("git_deleted on side_bar", t.git_deleted, t.side_bar, 3.0),
            ];
            for (name, fg, bg, target) in pairs {
                let ratio = contrast(fg, bg);
                if ratio < target {
                    failures.push(format!("{}: {name} = {ratio:.2} (< {target})", t.name));
                }
            }
        }
        assert!(failures.is_empty(), "\n{}", failures.join("\n"));
    }

    #[test]
    fn contrast_helpers_behave() {
        assert!((contrast(Color32::BLACK, Color32::WHITE) - 21.0).abs() < 0.01);
        assert!((contrast(Color32::WHITE, Color32::WHITE) - 1.0).abs() < 0.001);
        let grey = rgb(0x777777);
        assert!(contrast(ensure_contrast(grey, rgb(0x808080), 4.5), rgb(0x808080)) >= 4.5);
        assert_eq!(ensure_contrast(Color32::WHITE, Color32::BLACK, 4.5), Color32::WHITE);
    }

    #[test]
    fn new_themes_are_present_and_layers_stack() {
        let themes = Theme::builtin();
        for name in ["Midnight", "Paper"] {
            assert!(themes.iter().any(|t| t.name == name), "{name}");
        }
        for t in &themes {
            // 重なるほど、背景から離れる。
            let base = luminance(t.layer(Layer::Base));
            let raised = luminance(t.layer(Layer::Raised));
            assert!(t.layer(Layer::Raised) != t.layer(Layer::Base), "{}", t.name);
            assert_eq!(raised > base, t.dark, "{}", t.name);
            assert!(t.accent_hover() != t.accent && t.accent_pressed() != t.accent, "{}", t.name);
            assert!(t.elevation(Elevation::High).blur > t.elevation(Elevation::Low).blur);
        }
    }

    /// Segoe UI Variable があれば、太さの軸を持ち、標準と太字の指定が別々に効く。
    #[cfg(windows)]
    #[test]
    fn the_variable_ui_font_has_a_weight_axis() {
        let path = desktop::font_dir().join("SegUIVar.ttf");
        let Ok(bytes) = std::fs::read(path) else { return };
        let data = FontData::from_owned(bytes);
        let axes = data.variation_axes();
        let weight = axes.iter().find(|a| a.tag.as_ref() == b"wght").expect("wght 軸がある");
        assert!(weight.range.min <= 400.0 && weight.range.max >= 620.0, "{:?}", weight.range);
    }

    #[test]
    fn font_faces_share_file_bytes_without_sharing_indices_or_tweaks() {
        let dir = crate::paths::TempDir::new("font-sharing");
        let mut header = b"ttcf\0\x01\0\0".to_vec();
        header.extend_from_slice(&2u32.to_be_bytes());
        std::fs::write(dir.0.join("sample.ttc"), header).unwrap();
        let mut cache = FontCache::new(dir.0.clone());
        let plain = FontTweak::default();
        let other = FontTweak { y_offset_factor: 0.1, ..FontTweak::default() };
        let a = cache.load("body", &[("sample.ttc", 0)], &plain).unwrap();
        let b = cache.load("other", &[("sample.ttc", 1)], &other).unwrap();
        assert!(Arc::ptr_eq(&a.font, &b.font));
        assert_ne!(a.index, b.index);
        assert_ne!(a.tweak.y_offset_factor, b.tweak.y_offset_factor);
        assert!(cache.load("missing-face", &[("sample.ttc", 2)], &plain).is_none());
    }

    #[test]
    fn font_cache_releases_inactive_files_but_preserves_shared_faces_and_old_definitions() {
        let dir = crate::paths::TempDir::new("font-retain-current");
        let mut header = b"ttcf\0\x01\0\0".to_vec();
        header.extend_from_slice(&2u32.to_be_bytes());
        std::fs::write(dir.0.join("shared.ttc"), &header).unwrap();
        std::fs::write(dir.0.join("inactive.ttc"), &header).unwrap();
        let mut cache = FontCache::new(dir.0.clone());
        let tweak = FontTweak::default();
        let mut previous = FontDefinitions::default();
        assert!(cache.add(&mut previous, "inactive", &[("inactive.ttc", 0)], &tweak));
        let weak = Arc::downgrade(&previous.font_data["inactive"].font);
        let mut current = FontDefinitions::default();
        assert!(cache.add(&mut current, "current", &[("shared.ttc", 0)], &tweak));
        assert!(cache.add(&mut current, "current-bold", &[("shared.ttc", 1)], &tweak));
        assert!(!cache.add(&mut current, "absent", &[("absent.ttc", 0)], &tweak));
        cache.retain_current(&current);
        assert!(!cache.loaded.contains_key("inactive"));
        assert!(!cache.files.contains_key("inactive.ttc"));
        assert!(cache.loaded["absent"].is_none());
        assert_eq!(cache.files.len(), 1);
        assert!(Arc::ptr_eq(&current.font_data["current"].font, &current.font_data["current-bold"].font));
        assert!(weak.upgrade().is_some(), "older definitions still own their bytes");
        drop(previous);
        assert!(weak.upgrade().is_none(), "inactive font bytes can now be released");
        let again = cache.load("current", &[("shared.ttc", 0)], &tweak).unwrap();
        assert!(Arc::ptr_eq(&again, &current.font_data["current"]));
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn snapshot_font_parity_over_languages_and_mixed_scripts() {
        let mut cache = FontCache::new(desktop::font_dir());
        let sample = "ASCII 中文 简体 繁體 日本語 かな カナ 한글 가나다 café é Ω";
        let extras = [Cjk::Japanese, Cjk::Korean, Cjk::SimplifiedChinese, Cjk::TraditionalChinese];
        fn shape(f: FontDefinitions, sample: &str) -> Vec<(bool, Arc<eframe::epaint::Galley>)> {
            let ctx = egui::Context::default();
            ctx.set_fonts(f);
            let mut out = Vec::new();
            ctx.run_ui(egui::RawInput::default(), |ui| {
                ui.fonts_mut(|font| {
                    for id in [FontId::proportional(16.0), FontId::monospace(14.0), FontId::new(16.0, semibold_family())] {
                        let covered = font.has_glyphs(&id, sample);
                        let g = font.layout_no_wrap(sample.into(), id, Color32::WHITE);
                        out.push((covered, g));
                    }
                });
            }).textures_delta.clear();
            out
        }
        for language in ["en", "ja", "ko", "zh-CN", "zh-TW", "ja", "en"] {
            let mapped = build_fonts(&mut cache, language, &extras);
            let mut heap = mapped.clone();
            for data in heap.font_data.values_mut() {
                let inner = Arc::make_mut(data);
                inner.font = Arc::new(inner.bytes().to_vec());
            }
            let a = shape(mapped, sample);
            let b = shape(heap, sample);
            assert_eq!(a, b, "{language}: same glyph coverage, text geometry, and mesh");
            if cache.dir.join("ヒラギノ角ゴシック W3.ttc").is_file()
                && cache.dir.join("AppleSDGothicNeo.ttc").is_file() {
                assert!(a.iter().all(|(covered, _)| *covered), "installed CJK fonts should cover fixture");
            }
        }
    }


    #[test]
    fn semibold_family_reuses_the_same_name_allocation() {
        let (FontFamily::Name(a), FontFamily::Name(b)) = (semibold_family(), semibold_family()) else {
            panic!("expected a named family");
        };
        assert_eq!(a.as_ref(), SEMIBOLD);
        assert!(Arc::ptr_eq(&a, &b));
    }

    #[test]
    fn missing_font_faces_are_rejected() {
        let mut collection = b"ttcf\0\x01\0\0".to_vec();
        collection.extend_from_slice(&2u32.to_be_bytes());
        assert!(has_face(&collection, 1));
        assert!(!has_face(&collection, 2));
        assert!(!has_face(b"", 0));
        assert!(!has_face(b"ttcf", 0));
    }

    #[test]
    fn cjk_order_follows_the_display_language() {
        assert_eq!(cjk_fallback_order("ja")[0], Cjk::Japanese);
        assert_eq!(cjk_fallback_order("ko")[0], Cjk::Korean);
        assert_eq!(cjk_fallback_order("zh-CN")[0], Cjk::SimplifiedChinese);
        assert_eq!(cjk_fallback_order("zh")[0], Cjk::SimplifiedChinese);
        assert_eq!(cjk_fallback_order("zh-Hans")[0], Cjk::SimplifiedChinese);
        assert_eq!(cjk_fallback_order("zh-TW")[0], Cjk::TraditionalChinese);
        assert_eq!(cjk_fallback_order("zh_hant")[0], Cjk::TraditionalChinese);
        assert_eq!(cjk_fallback_order("zh-HK")[0], Cjk::TraditionalChinese);
        assert_eq!(cjk_fallback_order("zh-Hans-HK")[0], Cjk::SimplifiedChinese);
        assert_eq!(cjk_fallback_order("en")[0], Cjk::Japanese);
        assert_eq!(cjk_fallback_order("ru")[0], Cjk::Japanese);
        for lang in ["ja", "ko", "zh-CN", "zh-TW", "en", "fr"] {
            let order = cjk_fallback_order(lang);
            assert!(order.contains(&Cjk::Korean), "{lang}: Hangul must stay covered");
            let unique: std::collections::HashSet<_> = order.iter().collect();
            assert_eq!(unique.len(), order.len());
        }
    }

    #[test]
    fn missing_font_files_are_skipped_silently() {
        let dir = crate::paths::TempDir::new("font-not-installed");
        let mut cache = FontCache::new(dir.0.join("missing"));
        for lang in ["ja", "ko", "zh-CN", "zh-TW", "en"] {
            let fonts = build_fonts(&mut cache, lang, &[]);
            assert!(fonts.families.contains_key(&FontFamily::Name(SEMIBOLD.into())));
            for list in fonts.families.values() {
                assert!(list.iter().all(|n| fonts.font_data.contains_key(n)), "{lang}");
            }
        }
    }

    #[test]
    fn fallback_order_is_applied_to_the_families() {
        let mut cache = FontCache::new(desktop::font_dir());
        let pos = |fonts: &FontDefinitions, name: &str| {
            fonts.families[&FontFamily::Proportional].iter().position(|n| n == name)
        };
        let ja = build_fonts(&mut cache, "ja", &[]);
        let zh = build_fonts(&mut cache, "zh-CN", &[]);
        if let (Some(j), Some(k)) = (pos(&ja, "japanese"), pos(&ja, "korean")) {
            assert!(j < k);
        }
        if let (Some(z), Some(j)) = (pos(&zh, "chinese-simplified"), pos(&zh, "japanese")) {
            assert!(z < j);
        }
        assert!(pos(&ja, "chinese-simplified").is_none());
        // パックの名前を描くための追加は、後ろに足される。
        let extra = build_fonts(&mut cache, "ja", &[Cjk::SimplifiedChinese]);
        if let (Some(j), Some(z)) = (pos(&extra, "japanese"), pos(&extra, "chinese-simplified")) {
            assert!(j < z);
        }
    }

    #[test]
    fn mixing_colors_stays_in_range() {
        assert_eq!(mix(Color32::BLACK, Color32::WHITE, 0.0), Color32::BLACK);
        assert_eq!(mix(Color32::BLACK, Color32::WHITE, 2.0), Color32::WHITE);
    }
}
