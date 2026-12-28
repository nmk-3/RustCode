//! 自前で描くアイコン(画面の部品用)。ファイルの種類のアイコンは `explorer::icons`。
use eframe::egui::{self, Color32, Pos2, Rect, Shape, Stroke, StrokeKind, pos2, vec2};
use egui::epaint::{Mesh, TessellationOptions, Tessellator, Vertex};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::View;

/// 小さなアイコン。`paint` が中心の周り約 16px に描く。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum Icon {
    Explorer,
    Search,
    SourceControl,
    Extensions,
    Gear,
    Close,
    Minimize,
    Maximize,
    Restore,
    SidebarToggle,
    PanelToggle,
    Split,
    Preview,
    Plus,
    Trash,
    Play,
    Branch,
    Error,
    Warning,
    Info,
    Bell,
    ChevronUp,
    ChevronDown,
    ChevronRight,
    Menu,
    Folder,
    File,
    Puzzle,
    Star,
    Heart,
    List,
    Check,
    Clock,
    Bug,
    Database,
    Globe,
    Terminal,
    Bolt,
    Book,
    Tag,
    Pin,
    Grid,
    Chart,
    Refresh,
    Pencil,
    Chat,
    Eye,
    Flag,
    Bulb,
}

/// プラグインが指定できるアイコンの名前。
pub(crate) const NAMED: &[(&str, Icon)] = &[
    ("puzzle", Icon::Puzzle),
    ("star", Icon::Star),
    ("heart", Icon::Heart),
    ("list", Icon::List),
    ("check", Icon::Check),
    ("clock", Icon::Clock),
    ("bug", Icon::Bug),
    ("database", Icon::Database),
    ("globe", Icon::Globe),
    ("terminal", Icon::Terminal),
    ("bolt", Icon::Bolt),
    ("book", Icon::Book),
    ("tag", Icon::Tag),
    ("pin", Icon::Pin),
    ("grid", Icon::Grid),
    ("chart", Icon::Chart),
    ("refresh", Icon::Refresh),
    ("chat", Icon::Chat),
    ("eye", Icon::Eye),
    ("flag", Icon::Flag),
    ("bulb", Icon::Bulb),
    ("search", Icon::Search),
    ("branch", Icon::Branch),
    ("gear", Icon::Gear),
    ("plus", Icon::Plus),
    ("trash", Icon::Trash),
    ("play", Icon::Play),
    ("error", Icon::Error),
    ("warning", Icon::Warning),
    ("info", Icon::Info),
    ("bell", Icon::Bell),
    ("folder", Icon::Folder),
    ("file", Icon::File),
    ("preview", Icon::Preview),
];

impl Icon {
    pub(crate) fn of_view(view: View) -> Self {
        match view {
            View::Explorer => Self::Explorer,
            View::Search => Self::Search,
            View::Scm => Self::SourceControl,
            View::Extensions => Self::Extensions,
            View::Plugin(_) => Self::Puzzle,
        }
    }

    pub(crate) fn named(name: &str) -> Option<Self> {
        NAMED.iter().find(|n| n.0.eq_ignore_ascii_case(name)).map(|n| n.1)
    }
}

/// プラグインが指定したアイコンを描く。名前は `NAMED`、"file:main.rs" はファイルの種類の絵、
/// ほかの 2 文字以内は文字をそのまま出す。空や知らない名前は `fallback`。
pub(crate) fn paint_named(painter: &egui::Painter, name: &str, c: Pos2, color: Color32, scale: f32, fallback: Icon) {
    if let Some(icon) = Icon::named(name) {
        paint(painter, icon, c, color, scale);
    } else if let Some(file) = name.strip_prefix("file:") {
        crate::explorer::icons::file(painter, c, file);
    } else if !name.is_empty() && name.chars().count() <= 2 {
        let font = egui::FontId::proportional(12.5 * scale);
        painter.text(c, egui::Align2::CENTER_CENTER, name, font, color);
    } else {
        paint(painter, fallback, c, color, scale);
    }
}

/// `c` を中心に、`scale` 倍(1.0 で約 16px)で描く。
fn emit_icon(icon: Icon, c: Pos2, color: Color32, scale: f32, emit: impl Fn(Shape)) {
    let stroke = Stroke::new(if scale >= 1.3 { 1.6 } else { 1.2 }, color);
    let at = |x: f32, y: f32| c + vec2(x, y) * scale;
    let line = |points: &[(f32, f32)]| {
        emit(Shape::line(points.iter().map(|&(x, y)| at(x, y)).collect(), stroke));
    };
    let closed = |points: &[(f32, f32)]| {
        emit(Shape::closed_line(points.iter().map(|&(x, y)| at(x, y)).collect(), stroke));
    };
    let outline = |x: f32, y: f32, w: f32, h: f32, radius: f32| {
        let rect = Rect::from_min_size(at(x, y), vec2(w, h) * scale);
        emit(Shape::rect_stroke(rect, radius * scale, stroke, StrokeKind::Middle));
    };
    let filled = |x: f32, y: f32, w: f32, h: f32| {
        emit(Shape::rect_filled(Rect::from_min_size(at(x, y), vec2(w, h) * scale), 1.0, color));
    };
    let ring = |x: f32, y: f32, r: f32| {
        emit(Shape::circle_stroke(at(x, y), r * scale, stroke));
    };
    match icon {
        Icon::Explorer => {
            // 重なった 2 枚の書類。
            line(&[(-2.0, 4.0), (-2.0, -8.0), (4.0, -8.0), (7.0, -5.0), (7.0, 4.0), (-2.0, 4.0)]);
            line(&[(4.0, -8.0), (4.0, -5.0), (7.0, -5.0)]);
            line(&[(-2.0, -4.0), (-7.0, -4.0), (-7.0, 8.0), (2.0, 8.0), (2.0, 4.0)]);
        }
        Icon::Search => {
            ring(1.5, -1.5, 5.5);
            line(&[(-2.5, 2.5), (-7.5, 7.5)]);
        }
        Icon::SourceControl => {
            ring(-4.0, -5.5, 2.2);
            ring(-4.0, 5.5, 2.2);
            ring(5.0, -3.0, 2.2);
            line(&[(-4.0, -3.3), (-4.0, 3.3)]);
            line(&[(5.0, -0.8), (5.0, 0.5), (3.0, 2.5), (-4.0, 3.0)]);
        }
        Icon::Extensions => {
            outline(-7.5, -5.0, 6.0, 6.0, 0.5);
            outline(-7.5, 1.0, 6.0, 6.0, 0.5);
            outline(-1.5, 1.0, 6.0, 6.0, 0.5);
            outline(1.5, -8.0, 6.0, 6.0, 0.5);
        }
        Icon::Gear => {
            // 歯車: 8 枚の歯を持つ輪郭と中心の穴。
            let points: Vec<Pos2> = (0..32)
                .map(|i| {
                    let angle = (i as f32 + 0.5) / 32.0 * std::f32::consts::TAU;
                    let radius = if (i / 2) % 2 == 0 { 7.5 } else { 5.4 };
                    c + vec2(angle.cos(), angle.sin()) * radius * scale
                })
                .collect();
            emit(Shape::closed_line(points, stroke));
            ring(0.0, 0.0, 2.4);
        }
        Icon::Close => {
            line(&[(-4.0, -4.0), (4.0, 4.0)]);
            line(&[(4.0, -4.0), (-4.0, 4.0)]);
        }
        Icon::Minimize => line(&[(-5.0, 0.0), (5.0, 0.0)]),
        Icon::Maximize => outline(-4.5, -4.5, 9.0, 9.0, 1.0),
        Icon::Restore => {
            outline(-5.0, -2.5, 7.5, 7.5, 1.0);
            line(&[(-2.5, -2.5), (-2.5, -5.0), (5.0, -5.0), (5.0, 2.5), (2.5, 2.5)]);
        }
        Icon::SidebarToggle => {
            outline(-7.0, -6.0, 14.0, 12.0, 1.5);
            line(&[(-2.0, -6.0), (-2.0, 6.0)]);
        }
        Icon::PanelToggle => {
            outline(-7.0, -6.0, 14.0, 12.0, 1.5);
            line(&[(-7.0, 1.5), (7.0, 1.5)]);
        }
        Icon::Split => {
            outline(-7.0, -6.0, 14.0, 12.0, 1.5);
            line(&[(0.0, -6.0), (0.0, 6.0)]);
        }
        Icon::Preview => {
            outline(-7.0, -6.0, 9.0, 12.0, 1.0);
            line(&[(-5.0, -3.0), (0.0, -3.0)]);
            line(&[(-5.0, 0.0), (-1.0, 0.0)]);
            ring(3.0, 1.5, 3.2);
            line(&[(5.3, 3.8), (7.5, 6.0)]);
        }
        Icon::Plus => {
            line(&[(-5.0, 0.0), (5.0, 0.0)]);
            line(&[(0.0, -5.0), (0.0, 5.0)]);
        }
        Icon::Trash => {
            line(&[(-6.0, -4.0), (6.0, -4.0)]);
            line(&[(-2.0, -4.0), (-2.0, -6.5), (2.0, -6.5), (2.0, -4.0)]);
            line(&[(-4.5, -4.0), (-3.5, 7.0), (3.5, 7.0), (4.5, -4.0)]);
            line(&[(-1.3, -1.0), (-1.0, 4.0)]);
            line(&[(1.3, -1.0), (1.0, 4.0)]);
        }
        Icon::Play => {
            closed(&[(-3.5, -6.0), (6.0, 0.0), (-3.5, 6.0)]);
        }
        Icon::Branch => {
            ring(-3.5, -5.0, 1.8);
            ring(-3.5, 5.0, 1.8);
            ring(4.0, -3.0, 1.8);
            line(&[(-3.5, -3.2), (-3.5, 3.2)]);
            line(&[(4.0, -1.2), (3.0, 1.5), (-3.5, 3.0)]);
        }
        Icon::Error => {
            ring(0.0, 0.0, 6.5);
            line(&[(-2.5, -2.5), (2.5, 2.5)]);
            line(&[(2.5, -2.5), (-2.5, 2.5)]);
        }
        Icon::Warning => {
            closed(&[(0.0, -6.5), (7.0, 6.0), (-7.0, 6.0)]);
            line(&[(0.0, -2.0), (0.0, 2.0)]);
            emit(Shape::circle_filled(at(0.0, 4.0), 0.9 * scale, color));
        }
        Icon::Info => {
            ring(0.0, 0.0, 6.5);
            line(&[(0.0, -0.5), (0.0, 3.5)]);
            emit(Shape::circle_filled(at(0.0, -3.0), 1.0 * scale, color));
        }
        Icon::Bell => {
            line(&[
                (-6.0, 4.0),
                (-4.5, 2.0),
                (-4.5, -2.0),
                (-3.0, -5.0),
                (0.0, -6.0),
                (3.0, -5.0),
                (4.5, -2.0),
                (4.5, 2.0),
                (6.0, 4.0),
                (-6.0, 4.0),
            ]);
            line(&[(-1.5, 6.5), (1.5, 6.5)]);
        }
        Icon::ChevronUp => line(&[(-4.5, 2.0), (0.0, -2.5), (4.5, 2.0)]),
        Icon::ChevronDown => line(&[(-4.5, -2.0), (0.0, 2.5), (4.5, -2.0)]),
        Icon::ChevronRight => line(&[(-2.0, -4.5), (2.5, 0.0), (-2.0, 4.5)]),
        Icon::Menu => {
            for y in [-4.0, 0.0, 4.0] {
                line(&[(-6.0, y), (6.0, y)]);
            }
        }
        Icon::Folder => {
            line(&[(-7.0, 5.0), (-7.0, -5.5), (-2.0, -5.5), (0.0, -3.5), (7.0, -3.5), (7.0, 5.0), (-7.0, 5.0)]);
        }
        Icon::File => {
            line(&[(-5.0, -7.0), (1.5, -7.0), (5.0, -3.5), (5.0, 7.0), (-5.0, 7.0), (-5.0, -7.0)]);
            line(&[(1.5, -7.0), (1.5, -3.5), (5.0, -3.5)]);
            filled(-2.5, 0.0, 5.0, 1.0);
            filled(-2.5, 3.0, 5.0, 1.0);
        }
        Icon::Puzzle => {
            closed(&[
                (-7.0, -3.5),
                (-3.0, -3.5),
                (-3.0, -6.0),
                (-0.5, -7.0),
                (1.5, -5.5),
                (1.5, -3.5),
                (4.0, -3.5),
                (4.0, -0.5),
                (6.5, -0.5),
                (7.5, 1.5),
                (6.0, 3.5),
                (4.0, 3.5),
                (4.0, 7.0),
                (-7.0, 7.0),
                (-7.0, 3.5),
                (-5.0, 3.5),
                (-4.0, 1.5),
                (-5.0, -0.5),
                (-7.0, -0.5),
            ]);
        }
        Icon::Star => closed(&[
            (0.0, -7.0),
            (1.8, -2.4),
            (6.7, -2.2),
            (2.9, 0.9),
            (4.1, 5.7),
            (0.0, 3.0),
            (-4.1, 5.7),
            (-2.9, 0.9),
            (-6.7, -2.2),
            (-1.8, -2.4),
        ]),
        Icon::Heart => closed(&[
            (0.0, -3.0),
            (2.5, -5.5),
            (5.5, -5.0),
            (7.0, -2.0),
            (6.0, 1.0),
            (0.0, 6.5),
            (-6.0, 1.0),
            (-7.0, -2.0),
            (-5.5, -5.0),
            (-2.5, -5.5),
        ]),
        Icon::List => {
            for y in [-4.5, 0.0, 4.5] {
                line(&[(-3.0, y), (7.0, y)]);
                filled(-7.0, y - 1.0, 2.0, 2.0);
            }
        }
        Icon::Check => line(&[(-6.0, 0.0), (-2.0, 4.5), (6.5, -4.5)]),
        Icon::Pencil => line(&[(-6.0, 6.0), (-5.0, 2.0), (3.0, -6.0), (6.0, -3.0), (-2.0, 5.0), (-6.0, 6.0)]),
        Icon::Clock => {
            ring(0.0, 0.0, 6.5);
            line(&[(0.0, -3.5), (0.0, 0.0), (3.0, 2.0)]);
        }
        Icon::Bug => {
            outline(-3.5, -3.0, 7.0, 10.0, 3.5);
            line(&[(-2.0, -3.0), (-3.5, -6.5)]);
            line(&[(2.0, -3.0), (3.5, -6.5)]);
            for y in [-0.5, 2.5, 5.0] {
                line(&[(-3.5, y), (-7.0, y + 1.0)]);
                line(&[(3.5, y), (7.0, y + 1.0)]);
            }
        }
        Icon::Database => {
            for y in [-4.5, 0.0, 4.5] {
                line(&[(-5.5, y), (-3.0, y + 1.8), (3.0, y + 1.8), (5.5, y)]);
            }
            line(&[(-5.5, -4.5), (-3.0, -6.3), (3.0, -6.3), (5.5, -4.5)]);
            line(&[(-5.5, -4.5), (-5.5, 4.5)]);
            line(&[(5.5, -4.5), (5.5, 4.5)]);
        }
        Icon::Globe => {
            ring(0.0, 0.0, 6.5);
            line(&[(-6.5, 0.0), (6.5, 0.0)]);
            line(&[(0.0, -6.5), (-3.0, -3.0), (-3.0, 3.0), (0.0, 6.5), (3.0, 3.0), (3.0, -3.0), (0.0, -6.5)]);
        }
        Icon::Terminal => {
            outline(-7.0, -6.0, 14.0, 12.0, 1.5);
            line(&[(-4.0, -2.5), (-1.0, 0.0), (-4.0, 2.5)]);
            line(&[(0.5, 3.0), (4.0, 3.0)]);
        }
        Icon::Bolt => closed(&[(1.5, -7.5), (-5.0, 1.0), (-0.5, 1.0), (-1.5, 7.5), (5.0, -1.0), (0.5, -1.0)]),
        Icon::Book => {
            closed(&[(0.0, -4.0), (-7.0, -5.5), (-7.0, 5.0), (0.0, 6.5), (7.0, 5.0), (7.0, -5.5)]);
            line(&[(0.0, -4.0), (0.0, 6.5)]);
        }
        Icon::Tag => {
            closed(&[(-6.5, -6.5), (0.0, -6.5), (7.0, 0.5), (0.5, 7.0), (-6.5, 0.0)]);
            ring(-3.0, -3.0, 1.2);
        }
        Icon::Pin => {
            line(&[(-3.0, -7.0), (3.0, -7.0), (2.0, -2.0), (5.0, 1.5), (-5.0, 1.5), (-2.0, -2.0), (-3.0, -7.0)]);
            line(&[(0.0, 1.5), (0.0, 7.5)]);
        }
        Icon::Grid => {
            for (x, y) in [(-6.5, -6.5), (1.0, -6.5), (-6.5, 1.0), (1.0, 1.0)] {
                outline(x, y, 5.5, 5.5, 0.5);
            }
        }
        Icon::Chart => {
            line(&[(-7.0, -7.0), (-7.0, 6.5), (7.0, 6.5)]);
            filled(-4.5, 1.0, 2.5, 4.0);
            filled(-0.5, -3.0, 2.5, 8.0);
            filled(3.5, -6.0, 2.5, 11.0);
        }
        Icon::Refresh => {
            line(&[(5.5, -3.0), (2.5, -5.8), (-1.5, -6.0), (-4.8, -3.8), (-6.0, 0.0), (-4.8, 3.8), (-1.5, 6.0), (2.5, 5.8), (5.5, 3.0)]);
            line(&[(6.0, -6.5), (5.5, -2.8), (2.0, -2.5)]);
        }
        Icon::Chat => {
            closed(&[(-7.0, -6.0), (7.0, -6.0), (7.0, 3.0), (-1.0, 3.0), (-5.0, 7.0), (-4.5, 3.0), (-7.0, 3.0)]);
        }
        Icon::Eye => {
            closed(&[(-7.5, 0.0), (-4.0, -3.5), (0.0, -4.8), (4.0, -3.5), (7.5, 0.0), (4.0, 3.5), (0.0, 4.8), (-4.0, 3.5)]);
            ring(0.0, 0.0, 2.2);
        }
        Icon::Flag => {
            line(&[(-5.0, 7.5), (-5.0, -6.5)]);
            line(&[(-5.0, -6.0), (-1.0, -6.0), (1.0, -4.5), (6.0, -4.5), (6.0, 2.0), (1.0, 2.0), (-1.0, 0.5), (-5.0, 0.5)]);
        }
        Icon::Bulb => {
            ring(0.0, -2.0, 4.8);
            line(&[(-2.0, 5.0), (2.0, 5.0)]);
            line(&[(-1.5, 7.0), (1.5, 7.0)]);
            line(&[(-2.0, 2.4), (-2.0, 5.0)]);
            line(&[(2.0, 2.4), (2.0, 5.0)]);
        }
    }
}

/// Draw an icon using the ordinary vector path. Scrollable lists and arbitrary
/// plugin content do not retain icon meshes.
pub(crate) fn paint(painter: &egui::Painter, icon: Icon, c: Pos2, color: Color32, scale: f32) {
    emit_icon(icon, c, color, scale, |shape| { painter.add(shape); });
}

const CACHE_BYTES: usize = 256 * 1024;
const CACHE_ENTRIES: usize = 128;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct IconKey {
    icon: Icon,
    x: u32,
    y: u32,
    scale: u32,
    pixels_per_point: u32,
    color: [u8; 4],
}

#[derive(Clone)]
struct CachedIcon {
    mesh: Arc<Mesh>,
    last_used: u64,
    bytes: usize,
}

#[derive(Clone, Default)]
struct IconCache {
    // Any change to tessellation rules invalidates even otherwise identical keys.
    options: Option<TessellationOptions>,
    meshes: HashMap<IconKey, CachedIcon>,
    bytes: usize,
    stamp: u64,
    last_frame: Option<(egui::ViewportId, u64)>,
    previous_seen: HashSet<IconKey>,
    current_seen: HashSet<IconKey>,
}

enum CacheLookup {
    Hit(Arc<Mesh>),
    Admit,
    Vector,
}

impl IconCache {
    fn lookup(
        &mut self,
        options: TessellationOptions,
        frame: (egui::ViewportId, u64),
        key: IconKey,
    ) -> CacheLookup {
        if self.options != Some(options) {
            *self = Self { options: Some(options), ..Self::default() };
        }

        // Only admit a missing key observed on two successive completed frames.
        // Multiple UI passes in one frame are not successive observations.
        if self.last_frame != Some(frame) {
            if self.last_frame.is_some_and(|(viewport, nr)| {
                viewport == frame.0 && nr.checked_add(1) == Some(frame.1)
            }) {
                std::mem::swap(&mut self.previous_seen, &mut self.current_seen);
            } else {
                self.previous_seen.clear();
            }
            self.current_seen.clear();
            self.last_frame = Some(frame);
        }

        self.stamp = self.stamp.saturating_add(1);
        if let Some(entry) = self.meshes.get_mut(&key) {
            entry.last_used = self.stamp;
            return CacheLookup::Hit(Arc::clone(&entry.mesh));
        }

        let admit = self.previous_seen.contains(&key);
        if self.current_seen.len() < CACHE_ENTRIES {
            self.current_seen.insert(key);
        }
        if admit { CacheLookup::Admit } else { CacheLookup::Vector }
    }

    fn insert(&mut self, key: IconKey, mesh: Arc<Mesh>) {
        // Charge retained capacity, not just len. Map/Arc bookkeeping is separate
        // and bounded by the entry limit.
        let bytes = mesh_bytes(&mesh);
        if bytes > CACHE_BYTES || self.meshes.contains_key(&key) {
            return;
        }
        while self.meshes.len() >= CACHE_ENTRIES || self.bytes + bytes > CACHE_BYTES {
            let Some(oldest) = self.meshes.iter().min_by_key(|(_, entry)| entry.last_used)
                .map(|(key, _)| *key)
            else {
                return;
            };
            if let Some(entry) = self.meshes.remove(&oldest) {
                self.bytes -= entry.bytes;
            }
        }
        self.bytes += bytes;
        self.meshes.insert(key, CachedIcon { mesh, last_used: self.stamp, bytes });
    }
}

fn cache_id() -> egui::Id {
    egui::Id::unique("rustcode-fixed-icon-mesh-cache")
}

fn mesh_bytes(mesh: &Mesh) -> usize {
    std::mem::size_of::<Mesh>()
        + mesh.vertices.capacity() * std::mem::size_of::<Vertex>()
        + mesh.indices.capacity() * std::mem::size_of::<u32>()
}

fn icon_key(icon: Icon, c: Pos2, color: Color32, scale: f32, pixels_per_point: f32) -> IconKey {
    IconKey {
        icon, x: c.x.to_bits(), y: c.y.to_bits(), scale: scale.to_bits(),
        pixels_per_point: pixels_per_point.to_bits(), color: color.to_array(),
    }
}

fn icon_mesh(
    icon: Icon, c: Pos2, color: Color32, scale: f32,
    pixels_per_point: f32, options: TessellationOptions,
) -> Mesh {
    // The emitter is shared with the ordinary vector path. Only the cache
    // miss tessellates; a hit reuses the exact already-positioned vertices.
    // These eligible shapes only sample the atlas's fixed white texel.
    let state = std::cell::RefCell::new((
        Tessellator::new(pixels_per_point, options, [0, 0], Vec::new()),
        Mesh::default(),
    ));
    emit_icon(icon, c, color, scale, |shape| {
        let (tessellator, mesh) = &mut *state.borrow_mut();
        tessellator.tessellate_shape(shape, mesh);
    });
    let (_, mut mesh) = state.into_inner();
    mesh.vertices.shrink_to_fit();
    mesh.indices.shrink_to_fit();
    mesh
}

/// Reuse exact meshes only in the title, activity and status bars. Their
/// painter's transform and tessellation options stay fixed during the pass.
pub(crate) fn paint_cached(
    painter: &egui::Painter, icon: Icon, c: Pos2, color: Color32, scale: f32,
) {
    let pixels_per_point = painter.pixels_per_point();
    // Edge clipping must preserve egui's per-shape culling. Opacity is applied
    // before tessellation. The two filled-disc icons use the mutable font atlas.
    let fully_visible = painter.clip_rect().contains_rect(Rect::from_center_size(
        c, vec2(24.0, 24.0) * scale + vec2(6.0, 6.0),
    ));
    if !painter.is_visible() || painter.opacity() != 1.0
        // Explicit fixed-bar allowlist. New icon variants stay vector-only until
        // their shapes have been checked for atlas dependence.
        || !matches!(icon,
            Icon::Explorer | Icon::Search | Icon::SourceControl | Icon::Extensions
            | Icon::Gear | Icon::Close | Icon::Minimize | Icon::Maximize
            | Icon::Restore)
        || !fully_visible || !(0.5..=3.0).contains(&scale)
        || !(0.5..=4.0).contains(&pixels_per_point)
        || !c.x.is_finite() || !c.y.is_finite()
        || painter.ctx().layer_transform_to_global(painter.layer_id())
            .is_some_and(|transform| transform != egui::emath::TSTransform::IDENTITY)
    {
        return paint(painter, icon, c, color, scale);
    }
    let ctx = painter.ctx();
    let options = ctx.tessellation_options(|o| *o);
    if options.debug_paint_clip_rects || options.debug_paint_text_rects
        || options.debug_ignore_clip_rects || !options.feathering_size_in_pixels.is_finite()
        || !options.epsilon.is_finite() || !options.bezier_tolerance.is_finite()
    {
        return paint(painter, icon, c, color, scale);
    }

    let key = icon_key(icon, c, color, scale, pixels_per_point);
    let frame = (ctx.viewport_id(), ctx.cumulative_frame_nr());
    let lookup = ctx.data_mut(|d| d.get_temp_mut_or_default::<IconCache>(cache_id())
        .lookup(options, frame, key));
    let mesh = match lookup {
        CacheLookup::Hit(mesh) => mesh,
        CacheLookup::Vector => return paint(painter, icon, c, color, scale),
        CacheLookup::Admit => {
            let mesh = Arc::new(icon_mesh(icon, c, color, scale, pixels_per_point, options));
            ctx.data_mut(|d| {
                let cache = d.get_temp_mut_or_default::<IconCache>(cache_id());
                if cache.options == Some(options) && cache.last_frame == Some(frame) {
                    cache.insert(key, Arc::clone(&mesh));
                }
            });
            mesh
        }
    };
    painter.add(Shape::Mesh(mesh));
}


// ---- アプリのマーク -------------------------------------------------------

/// マークの線分(0〜1 の座標)。「<」「/」「>」。
const MARK: [[(f32, f32); 2]; 5] = [
    [(0.33, 0.33), (0.18, 0.50)],
    [(0.18, 0.50), (0.33, 0.67)],
    [(0.67, 0.33), (0.82, 0.50)],
    [(0.82, 0.50), (0.67, 0.67)],
    [(0.56, 0.27), (0.44, 0.73)],
];
const MARK_WIDTH: f32 = 0.085;
const MARK_TOP: [f32; 3] = [242.0, 146.0, 78.0];
const MARK_BOTTOM: [f32; 3] = [181.0, 62.0, 30.0];
const MARK_RADIUS: f32 = 0.22;

/// アプリのマークを `rect` に描く。
pub(crate) fn app_logo(painter: &egui::Painter, rect: Rect) {
    let size = rect.width().min(rect.height());
    let rect = Rect::from_center_size(rect.center(), vec2(size, size));
    let [r, g, b] = MARK_TOP;
    let [r2, g2, b2] = MARK_BOTTOM;
    let fill = Color32::from_rgb(((r + r2) / 2.0) as u8, ((g + g2) / 2.0) as u8, ((b + b2) / 2.0) as u8);
    painter.rect_filled(rect, size * MARK_RADIUS, fill);
    let point = |(x, y): (f32, f32)| pos2(rect.left() + x * size, rect.top() + y * size);
    let stroke = Stroke::new(size * MARK_WIDTH, Color32::WHITE);
    for [from, to] in MARK {
        painter.line_segment([point(from), point(to)], stroke);
        for end in [from, to] {
            painter.circle_filled(point(end), stroke.width / 2.0, Color32::WHITE);
        }
    }
}

/// ウィンドウとタスクバー用のアイコン(マークと同じ図形を画素ごとに塗る)。
pub(crate) fn app_icon_data(size: u32) -> egui::IconData {
    let size = size.clamp(16, 256) / 4 * 4;
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    let pixel = 1.0 / size as f32;
    for y in 0..size {
        for x in 0..size {
            let p = ((x as f32 + 0.5) * pixel, (y as f32 + 0.5) * pixel);
            // 角丸の四角の外側までの距離。
            let inner = 0.5 - MARK_RADIUS - 0.02;
            let dx = ((p.0 - 0.5).abs() - inner).max(0.0);
            let dy = ((p.1 - 0.5).abs() - inner).max(0.0);
            let outside = (dx * dx + dy * dy).sqrt() - MARK_RADIUS;
            let alpha = (0.5 - outside / pixel).clamp(0.0, 1.0);
            let mut color: [f32; 3] = std::array::from_fn(|i| MARK_TOP[i] + (MARK_BOTTOM[i] - MARK_TOP[i]) * p.1);
            let distance = MARK.iter().map(|&[a, b]| segment_distance(p, a, b)).fold(f32::MAX, f32::min);
            let ink = (0.5 - (distance - MARK_WIDTH / 2.0) / pixel).clamp(0.0, 1.0);
            color = color.map(|c| c + (255.0 - c) * ink);
            rgba.extend(color.map(|c| c.round() as u8));
            rgba.push((alpha * 255.0).round() as u8);
        }
    }
    egui::IconData { rgba, width: size, height: size }
}

fn segment_distance(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (abx, aby) = (b.0 - a.0, b.1 - a.1);
    let length = abx * abx + aby * aby;
    let t = if length > 0.0 { (((p.0 - a.0) * abx + (p.1 - a.1) * aby) / length).clamp(0.0, 1.0) } else { 0.0 };
    let (dx, dy) = (p.0 - a.0 - abx * t, p.1 - a.1 - aby * t);
    (dx * dx + dy * dy).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_ICONS: &[Icon] = &[
        Icon::Explorer, Icon::Search, Icon::SourceControl, Icon::Extensions,
        Icon::Gear, Icon::Close, Icon::Minimize, Icon::Maximize, Icon::Restore,
        Icon::SidebarToggle, Icon::PanelToggle, Icon::Split, Icon::Preview,
        Icon::Plus, Icon::Trash, Icon::Play, Icon::Branch, Icon::Error,
        Icon::Warning, Icon::Info, Icon::Bell, Icon::ChevronUp, Icon::ChevronDown,
        Icon::ChevronRight, Icon::Menu, Icon::Folder, Icon::File, Icon::Puzzle,
        Icon::Star, Icon::Heart, Icon::List, Icon::Check, Icon::Clock, Icon::Bug,
        Icon::Database, Icon::Globe, Icon::Terminal, Icon::Bolt, Icon::Book,
        Icon::Tag, Icon::Pin, Icon::Grid, Icon::Chart, Icon::Refresh,
        Icon::Pencil, Icon::Chat, Icon::Eye, Icon::Flag, Icon::Bulb,
    ];

    #[derive(Clone, Copy, Debug, Default)]
    enum PaintMode {
        #[default]
        Plain,
        Clipped,
        Faded,
        Hidden,
        Transformed,
    }

    #[derive(Clone, Copy, Debug)]
    struct Fixture {
        ppp: f32,
        scale: f32,
        offset: f32,
        color: Color32,
        mode: PaintMode,
    }

    impl Default for Fixture {
        fn default() -> Self {
            Self { ppp: 1.0, scale: 1.0, offset: 0.0, color: Color32::WHITE,
                mode: PaintMode::Plain }
        }
    }

    fn render(ctx: &egui::Context, icons: &[Icon], cached: bool, f: Fixture) -> Vec<(Rect, Mesh)> {
        let mut raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 700.0))),
            ..Default::default()
        };
        raw.viewports.get_mut(&egui::ViewportId::ROOT).unwrap().native_pixels_per_point = Some(f.ppp);
        let mut output = ctx.run_pass(raw, |ctx| {
            let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("icon-test"));
            if matches!(f.mode, PaintMode::Transformed) {
                ctx.set_transform_layer(layer, egui::emath::TSTransform::from_translation(vec2(2.25, 7.5))
                    * egui::emath::TSTransform::from_scaling(1.2));
            }
            let mut painter = ctx.layer_painter(layer);
            match f.mode {
                PaintMode::Clipped => {
                    painter = painter.with_clip_rect(Rect::from_min_size(pos2(46.0, 46.0), vec2(900.0, 630.0)));
                }
                PaintMode::Faded => painter.multiply_opacity(0.58),
                PaintMode::Hidden => painter.set_invisible(),
                PaintMode::Plain | PaintMode::Transformed => {}
            }
            // Ordinary shapes on both sides must batch exactly as before.
            painter.line_segment([pos2(55.0, 60.0), pos2(70.0, 60.0)], Stroke::new(1.0, f.color));
            for (n, &icon) in icons.iter().enumerate() {
                let c = pos2(42.0 + (n % 9) as f32 * 85.0 + f.offset,
                             42.0 + (n / 9) as f32 * 80.0 + f.offset);
                if cached {
                    paint_cached(&painter, icon, c, f.color, f.scale);
                } else {
                    paint(&painter, icon, c, f.color, f.scale);
                }
            }
            painter.rect_filled(Rect::from_min_size(pos2(80.0, 75.0), vec2(5.0, 9.0)), 1.0, f.color);
        });
        // The headless test has no renderer to consume texture uploads.
        output.textures_delta.clear();
        ctx.tessellate(output.shapes, output.pixels_per_point).into_iter().map(|p| {
            match p.primitive {
                egui::epaint::Primitive::Mesh(mesh) => (p.clip_rect, mesh),
                _ => panic!("unexpected primitive in icon test"),
            }
        }).collect()
    }

    fn cache_stats(ctx: &egui::Context) -> (usize, usize, u64) {
        ctx.data(|d| d.get_temp::<IconCache>(cache_id()))
            .map_or((0, 0, 0), |c| (c.meshes.len(), c.bytes, c.stamp))
    }

    #[test]
    fn fixed_icon_cache_mesh_parity_at_fractional_positions_and_scales() {
        let control = egui::Context::default();
        let candidate = egui::Context::default();
        for ppp in [1.0, 1.25, 1.5, 2.0] {
            // Actual command-center, status bell, activity and window control scales.
            for scale in [0.75, 0.8, 0.85, 1.0, 1.45] {
                for offset in [0.0, 0.25, 0.61] {
                    for color in [Color32::from_rgb(204,204,204), Color32::from_rgb(59,59,59),
                        Color32::from_rgba_unmultiplied(70,140,210,145)] {
                        let f = Fixture { ppp, scale, offset, color, mode: PaintMode::Plain };
                        for _ in 0..3 {
                            assert_eq!(render(&control, ALL_ICONS, false, f),
                                       render(&candidate, ALL_ICONS, true, f), "{f:?}");
                        }
                        let (entries, bytes, _) = cache_stats(&candidate);
                        assert!(entries > 0 && entries <= CACHE_ENTRIES && bytes <= CACHE_BYTES);
                    }
                }
            }
        }
        for (ppp, scale) in [(0.5, 0.5), (4.0, 3.0)] {
            let f = Fixture { ppp, scale, ..Default::default() };
            for _ in 0..3 {
                assert_eq!(render(&control, ALL_ICONS, false, f),
                           render(&candidate, ALL_ICONS, true, f), "{f:?}");
            }
        }
    }

    #[test]
    fn fixed_icon_cache_requires_two_frames_and_invalidates_on_options_or_key_change() {
        let candidate = egui::Context::default();
        let control = egui::Context::default();
        let icon = [Icon::Gear];
        let f = Fixture::default();
        assert_eq!(render(&control, &icon, false, f), render(&candidate, &icon, true, f));
        assert_eq!(cache_stats(&candidate).0, 0, "first frame vector");
        assert_eq!(render(&control, &icon, false, f), render(&candidate, &icon, true, f));
        assert_eq!(cache_stats(&candidate).0, 1, "second frame admitted");
        let key = icon_key(icon[0], pos2(42.0, 42.0), f.color, f.scale, f.ppp);
        let retained = |ctx: &egui::Context| ctx.data(|d| {
            d.get_temp::<IconCache>(cache_id()).unwrap().meshes[&key].mesh.clone()
        });
        let original = retained(&candidate);
        assert_eq!(render(&control, &icon, false, f), render(&candidate, &icon, true, f));
        assert!(Arc::ptr_eq(&original, &retained(&candidate)), "warm reuse must actually hit");

        // Different colors, positions, actual DPI and icon scale each get a new key.
        for f in [
            Fixture { color: Color32::RED, ..f },
            Fixture { offset: 0.37, ..f },
            Fixture { ppp: 1.25, ..f },
            Fixture { scale: 1.45, ..f },
        ] {
            assert_eq!(render(&control, &icon, false, f), render(&candidate, &icon, true, f));
            assert_eq!(render(&control, &icon, false, f), render(&candidate, &icon, true, f));
        }
        assert_eq!(cache_stats(&candidate).0, 5);
        for ctx in [&control, &candidate] {
            ctx.tessellation_options_mut(|o| {
                o.round_line_segments_to_pixels = false;
                o.round_rects_to_pixels = false;
                o.feathering = false;
            });
        }
        assert_eq!(render(&control, &icon, false, f), render(&candidate, &icon, true, f));
        assert_eq!(cache_stats(&candidate).0, 0, "new options invalidate");
        assert_eq!(render(&control, &icon, false, f), render(&candidate, &icon, true, f));
        assert!(!Arc::ptr_eq(&original, &retained(&candidate)));
    }

    #[test]
    fn fixed_icon_cache_preserves_clip_opacity_transforms_and_debug_paths() {
        for mode in [PaintMode::Clipped, PaintMode::Faded, PaintMode::Hidden, PaintMode::Transformed] {
            let control = egui::Context::default();
            let candidate = egui::Context::default();
            let f = Fixture { mode, ..Default::default() };
            for _ in 0..3 {
                assert_eq!(render(&control, &[Icon::Gear], false, f),
                           render(&candidate, &[Icon::Gear], true, f), "{f:?}");
            }
            assert_eq!(cache_stats(&candidate).0, 0, "fallback {mode:?}");
        }
        // Atlas-filled discs must retain their original vector path.
        for flag in 0..4 {
            let control = egui::Context::default();
            let candidate = egui::Context::default();
            let icons = if flag == 0 { &[Icon::Warning, Icon::Info][..] } else { &[Icon::Gear][..] };
            for ctx in [&control, &candidate] {
                ctx.tessellation_options_mut(|o| match flag {
                    1 => o.debug_paint_clip_rects = true,
                    2 => o.debug_paint_text_rects = true,
                    3 => o.debug_ignore_clip_rects = true,
                    _ => {}
                });
            }
            for _ in 0..3 {
                assert_eq!(render(&control, icons, false, Fixture::default()),
                           render(&candidate, icons, true, Fixture::default()));
            }
            assert_eq!(cache_stats(&candidate).0, 0, "atlas/debug flag {flag}");
        }
    }

    #[test]
    fn fixed_icon_cache_bounds_and_admission() {
        let mut cache = IconCache::default();
        let opt = TessellationOptions::default();
        let first = icon_key(Icon::Gear, pos2(10.0, 20.0), Color32::WHITE, 1.0, 1.0);
        let root = egui::ViewportId::ROOT;
        assert!(matches!(cache.lookup(opt, (root, 1), first), CacheLookup::Vector));
        assert!(matches!(cache.lookup(opt, (root, 1), first), CacheLookup::Vector));
        assert!(matches!(cache.lookup(opt, (root, 3), first), CacheLookup::Vector));
        assert!(matches!(cache.lookup(opt, (root, 4), first), CacheLookup::Admit));
        let other = egui::ViewportId::from_hash_of("other-viewport");
        assert!(matches!(cache.lookup(opt, (other, 5), first), CacheLookup::Vector));
        for i in 0..(CACHE_ENTRIES + 50) {
            let key = icon_key(Icon::Search, pos2(i as f32, 0.0), Color32::WHITE, 1.0, 1.0);
            let mesh = Mesh { vertices: Vec::with_capacity(4), ..Default::default() };
            cache.insert(key, Arc::new(mesh));
        }
        assert_eq!(cache.meshes.len(), CACHE_ENTRIES);
        assert!(cache.bytes <= CACHE_BYTES);
        assert_eq!(cache.bytes, cache.meshes.values().map(|v| v.bytes).sum::<usize>());
        for i in 0..32 {
            let key = icon_key(Icon::Gear, pos2(i as f32, 0.0), Color32::WHITE, 1.0, 1.0);
            let mesh = Mesh { vertices: Vec::with_capacity(4096), ..Default::default() };
            cache.insert(key, Arc::new(mesh));
        }
        assert!(cache.meshes.len() < CACHE_ENTRIES);
        assert!(cache.bytes <= CACHE_BYTES);
        assert_eq!(cache.bytes, cache.meshes.values().map(|v| v.bytes).sum::<usize>());
        let oversized = Mesh { vertices: Vec::with_capacity(CACHE_BYTES / std::mem::size_of::<Vertex>() + 1), ..Default::default() };
        let before = cache.meshes.len();
        cache.insert(first, Arc::new(oversized));
        assert_eq!(cache.meshes.len(), before);
        assert!(!cache.meshes.contains_key(&first));
        let empty = egui::Context::default();
        assert_eq!(cache_stats(&empty), (0, 0, 0), "context-owned cache");
    }

    #[test]
    fn plugin_icon_names_are_unique_and_drawable() {
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            for (name, icon) in NAMED {
                assert_eq!(Icon::named(&name.to_uppercase()), Some(*icon));
                assert_eq!(NAMED.iter().filter(|n| n.0 == *name).count(), 1, "{name}");
                paint_named(ui.painter(), name, pos2(20.0, 20.0), Color32::WHITE, 1.0, Icon::Puzzle);
            }
            for other in ["", "★", "file:main.rs", "unknown-name"] {
                assert_eq!(Icon::named(other), None);
                paint_named(ui.painter(), other, pos2(20.0, 20.0), Color32::WHITE, 1.0, Icon::Puzzle);
            }
        });
        output.textures_delta.clear();
    }

    #[test]
    fn window_icon_is_a_square_rgba_image_with_transparent_corners() {
        let icon = app_icon_data(64);
        assert_eq!((icon.width, icon.height, icon.rgba.len()), (64, 64, 64 * 64 * 4));
        assert_eq!(icon.rgba[3], 0, "角は透明");
        let center = (32 * 64 + 32) * 4;
        assert_eq!(icon.rgba[center + 3], 255);
        assert_eq!(&icon.rgba[center..center + 3], [255, 255, 255], "中央は「/」の白");
    }
}

/// exe に埋め込むアイコン(`assets/rustcode.ico`)を、画面のロゴと同じ図形から作る。
/// ロゴを変えたら `RUSTCODE_DUMP_ICON=1 cargo test dump_exe_icon` で作り直す。
#[cfg(test)]
mod exe_icon {
    use super::app_icon_data;

    const SIZES: [u32; 9] = [16, 20, 24, 32, 40, 48, 64, 128, 256];

    /// 32bit の BMP 形式の項目を並べた ICO。
    fn ico() -> Vec<u8> {
        let images: Vec<Vec<u8>> = SIZES.iter().map(|&size| bitmap(size)).collect();
        let mut out = Vec::new();
        out.extend([0u16, 1, SIZES.len() as u16].iter().flat_map(|v| v.to_le_bytes()));
        let mut offset = 6 + 16 * SIZES.len();
        for (size, image) in SIZES.iter().zip(&images) {
            // 256 は 0 と書く。
            out.extend([*size as u8, *size as u8, 0, 0]);
            out.extend([1u16, 32].iter().flat_map(|v| v.to_le_bytes()));
            out.extend((image.len() as u32).to_le_bytes());
            out.extend((offset as u32).to_le_bytes());
            offset += image.len();
        }
        out.extend(images.concat());
        out
    }

    fn bitmap(size: u32) -> Vec<u8> {
        let rgba = app_icon_data(size).rgba;
        let mut out = Vec::new();
        // BITMAPINFOHEADER。高さは、色と透過マスクの 2 枚ぶん。
        out.extend([40u32, size, size * 2].iter().flat_map(|v| v.to_le_bytes()));
        out.extend([1u16, 32].iter().flat_map(|v| v.to_le_bytes()));
        out.extend([0u8; 24]);
        for row in rgba.chunks(size as usize * 4).rev() {
            for p in row.chunks(4) {
                out.extend([p[2], p[1], p[0], p[3]]);
            }
        }
        // 透過は色の α で決まるので、マスクはすべて 0(行は 4 バイト境界)。
        out.resize(out.len() + (size.div_ceil(32) * 4 * size) as usize, 0);
        out
    }

    #[test]
    fn dump_exe_icon_and_check_it_is_up_to_date() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/rustcode.ico");
        let expected = ico();
        if std::env::var_os("RUSTCODE_DUMP_ICON").is_some() {
            std::fs::write(path, &expected).unwrap();
        }
        let saved = std::fs::read(path).expect("assets/rustcode.ico");
        assert!(saved == expected, "icon bytes differ: run with RUSTCODE_DUMP_ICON=1");
    }
}
