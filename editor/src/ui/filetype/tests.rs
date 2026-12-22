use eframe::egui::{self, Color32, Context, Painter, Pos2, RawInput, Rect, Shape, pos2, vec2};

use super::canvas::{MIN_CONTRAST, background, contrast, ink_for, tone};
use super::folder::{FolderKind, folder_kind};
use super::*;
use crate::plugin::contrib::{EditorContributions, LanguageSpec};

const SIZES: [f32; 4] = [12.0, 16.0, 24.0, 48.0];

/// 図形を描いて、出てきた図形をすべて平らにして返す。
fn draw(paint: impl FnOnce(&Painter)) -> Vec<Shape> {
    fn flatten(shape: Shape, out: &mut Vec<Shape>) {
        match shape {
            Shape::Vec(shapes) => shapes.into_iter().for_each(|s| flatten(s, out)),
            Shape::Noop => {}
            other => out.push(other),
        }
    }
    thread_local! {
        static CTX: Context = Context::default();
    }
    let input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(200.0, 200.0))), ..Default::default() };
    let mut paint = Some(paint);
    let mut output = CTX.with(|ctx| {
        ctx.run_ui(input, |ui| {
            if let Some(paint) = paint.take() {
                paint(ui.painter());
            }
        })
    });
    output.textures_delta.clear();
    let mut shapes = Vec::new();
    output.shapes.into_iter().for_each(|clipped| flatten(clipped.shape, &mut shapes));
    shapes
}

fn bounds(shapes: &[Shape]) -> Rect {
    shapes.iter().map(Shape::visual_bounding_rect).filter(|r| r.is_positive()).fold(Rect::NOTHING, |a, b| a.union(b))
}

fn cell(size: f32) -> Rect {
    Rect::from_center_size(pos2(100.0, 100.0), vec2(size, size))
}

#[test]
fn file_names_are_detected() {
    let table: &[(&str, Kind)] = &[
        ("main.rs", Kind::Rust),
        ("MAIN.RS", Kind::Rust),
        ("a.py", Kind::Python),
        ("a.js", Kind::JavaScript),
        ("a.mjs", Kind::JavaScript),
        ("a.ts", Kind::TypeScript),
        ("types.d.ts", Kind::TypeScript),
        ("a.tsx", Kind::Tsx),
        ("a.jsx", Kind::Jsx),
        ("a.json", Kind::Json),
        ("Cargo.toml", Kind::Toml),
        ("a.yml", Kind::Yaml),
        ("a.yaml", Kind::Yaml),
        ("メモ.md", Kind::Markdown),
        ("index.html", Kind::Html),
        ("a.css", Kind::Css),
        ("a.scss", Kind::Scss),
        ("a.c", Kind::C),
        ("a.cpp", Kind::Cpp),
        ("a.h", Kind::CHeader),
        ("a.hpp", Kind::CppHeader),
        ("a.cs", Kind::CSharp),
        ("A.java", Kind::Java),
        ("a.kt", Kind::Kotlin),
        ("a.go", Kind::Go),
        ("go.mod", Kind::Go),
        ("go.sum", Kind::Lock),
        ("a.rb", Kind::Ruby),
        ("Gemfile", Kind::Ruby),
        ("a.php", Kind::Php),
        ("a.swift", Kind::Swift),
        ("a.lua", Kind::Lua),
        ("a.sh", Kind::Shell),
        (".bashrc", Kind::Shell),
        ("a.ps1", Kind::PowerShell),
        ("a.bat", Kind::Batch),
        ("a.sql", Kind::Sql),
        ("a.xml", Kind::Xml),
        ("a.svg", Kind::Svg),
        ("Dockerfile", Kind::Dockerfile),
        ("Dockerfile.dev", Kind::Dockerfile),
        ("Makefile", Kind::Makefile),
        ("CMakeLists.txt", Kind::CMake),
        ("a.cmake", Kind::CMake),
        ("Cargo.lock", Kind::Lock),
        ("package-lock.json", Kind::Json),
        ("yarn.lock", Kind::Lock),
        (".gitignore", Kind::GitIgnore),
        (".gitattributes", Kind::GitIgnore),
        (".dockerignore", Kind::GitIgnore),
        ("LICENSE", Kind::License),
        ("LICENSE-MIT", Kind::License),
        ("README.md", Kind::Readme),
        ("readme", Kind::Readme),
        ("a.png", Kind::Image),
        ("a.zip", Kind::Archive),
        ("a.woff2", Kind::Font),
        ("a.mp3", Kind::Audio),
        ("a.mp4", Kind::Video),
        ("a.exe", Kind::Binary),
        ("a.txt", Kind::Text),
        ("a.log", Kind::Log),
        ("a.csv", Kind::Csv),
        ("a.pdf", Kind::Pdf),
        ("a.patch", Kind::Diff),
        ("a.ini", Kind::Config),
        (".editorconfig", Kind::Config),
        (".env", Kind::Env),
        (".env.local", Kind::Env),
        ("a.rhai", Kind::Rhai),
        ("a.zig", Kind::Zig),
        ("a.dart", Kind::Dart),
        ("a.R", Kind::R),
        ("a.hs", Kind::Haskell),
        ("a.ex", Kind::Elixir),
        ("a.vue", Kind::Vue),
        ("a.svelte", Kind::Svelte),
        ("a.scala", Kind::Scala),
        ("a.pl", Kind::Perl),
        ("a.el", Kind::Lisp),
        ("a.asm", Kind::Asm),
        ("a.tex", Kind::Tex),
        ("a.erl", Kind::Erlang),
        ("a.proto", Kind::Proto),
        ("a.groovy", Kind::Groovy),
        ("拡張子なし", Kind::Other),
        ("a.unknown-ext", Kind::Other),
    ];
    for &(name, kind) in table {
        assert_eq!(kind_of_file(name), kind, "{name}");
    }
}

#[test]
fn language_names_are_detected() {
    let table: &[(&str, Kind)] = &[
        ("Rust", Kind::Rust),
        ("Python", Kind::Python),
        ("JavaScript", Kind::JavaScript),
        ("JavaScript (Babel)", Kind::JavaScript),
        ("TypeScript", Kind::TypeScript),
        ("TypeScriptReact", Kind::Tsx),
        ("JSON", Kind::Json),
        ("TOML", Kind::Toml),
        ("YAML", Kind::Yaml),
        ("Markdown", Kind::Markdown),
        ("HTML", Kind::Html),
        ("HTML (Rails)", Kind::Html),
        ("CSS", Kind::Css),
        ("Sass", Kind::Scss),
        ("C", Kind::C),
        ("C++", Kind::Cpp),
        ("C#", Kind::CSharp),
        ("Java", Kind::Java),
        ("Kotlin", Kind::Kotlin),
        ("Go", Kind::Go),
        ("Ruby", Kind::Ruby),
        ("PHP", Kind::Php),
        ("Swift", Kind::Swift),
        ("Lua", Kind::Lua),
        ("Bourne Again Shell (bash)", Kind::Shell),
        ("Shell-Unix-Generic", Kind::Shell),
        ("PowerShell", Kind::PowerShell),
        ("Batch File", Kind::Batch),
        ("SQL", Kind::Sql),
        ("XML", Kind::Xml),
        ("Dockerfile", Kind::Dockerfile),
        ("Makefile", Kind::Makefile),
        ("CMake", Kind::CMake),
        ("Plain Text", Kind::Text),
        ("Zig", Kind::Zig),
        ("Dart", Kind::Dart),
        ("R", Kind::R),
        ("Haskell", Kind::Haskell),
        ("Elixir", Kind::Elixir),
        ("Vue Component", Kind::Vue),
        ("Svelte", Kind::Svelte),
        ("Scala", Kind::Scala),
        ("Perl", Kind::Perl),
        ("Lisp", Kind::Lisp),
        ("Erlang", Kind::Erlang),
        ("Diff", Kind::Diff),
        ("Git Ignore", Kind::GitIgnore),
        ("LaTeX", Kind::Tex),
        ("Protocol Buffer", Kind::Proto),
        ("Groovy", Kind::Groovy),
        // プラグインの言語に付く印は無視する。
        ("Rust (1a2b3c4d)", Kind::Rust),
        ("Nim", Kind::Other),
    ];
    for &(name, kind) in table {
        assert_eq!(kind_of_language(name), kind, "{name}");
    }
}

#[test]
fn folder_names_are_detected() {
    let table = [
        ("src", FolderKind::Src),
        ("SRC", FolderKind::Src),
        ("tests", FolderKind::Test),
        ("docs", FolderKind::Docs),
        ("plugins", FolderKind::Plugins),
        ("target", FolderKind::Build),
        ("dist", FolderKind::Build),
        ("node_modules", FolderKind::Modules),
        (".git", FolderKind::Git),
        (".github", FolderKind::Github),
        (".vscode", FolderKind::Editor),
        ("assets", FolderKind::Assets),
        ("images", FolderKind::Assets),
        ("scripts", FolderKind::Scripts),
        ("config", FolderKind::Config),
        ("examples", FolderKind::Examples),
        ("components", FolderKind::Components),
        ("data", FolderKind::Data),
        ("styles", FolderKind::Styles),
        ("docker", FolderKind::Docker),
        ("tmp", FolderKind::Temp),
        (".venv", FolderKind::Venv),
        ("utils", FolderKind::Utils),
        ("my-project", FolderKind::Plain),
        ("", FolderKind::Plain),
    ];
    for (name, kind) in table {
        assert_eq!(folder_kind(name), kind, "{name}");
    }
    // 同じ名前が 2 つの種類に入っていない。
    let mut seen = std::collections::HashSet::new();
    for kind in FolderKind::ALL {
        for name in kind.names() {
            assert!(seen.insert(*name), "{name} が重複: {}", kind.label());
        }
    }
}

#[test]
fn kind_keys_are_unique_and_parse_back() {
    let mut keys = std::collections::HashSet::new();
    for &kind in Kind::ALL {
        assert!(keys.insert(kind.key()), "{}", kind.key());
        assert_eq!(Kind::from_key(kind.key()), Some(kind));
        assert_eq!(Kind::from_key(&kind.key().to_uppercase()), Some(kind));
        assert!(!kind.label().is_empty());
    }
    assert_eq!(Kind::from_key(""), None);
    assert_eq!(Kind::from_key("nothing"), None);
}

#[test]
fn every_kind_paints_something_inside_its_square_at_every_size() {
    for dark in [true, false] {
        for &kind in Kind::ALL {
            for size in SIZES {
                let rect = cell(size);
                let shapes = draw(|p| paint_kind(p, rect, kind, background(dark)));
                let found = bounds(&shapes);
                assert!(
                    !shapes.is_empty() && found.is_positive(),
                    "{kind:?} は {size}px で何も描かない(dark={dark})"
                );
                // 文字の余白を見込んで、枠から少しだけはみ出すのは許す。
                let limit = rect.expand(size * 0.12 + 1.0);
                assert!(limit.contains_rect(found), "{kind:?} は {size}px で枠から出ている: {found:?} / {rect:?}");
                // 小さすぎる絵も、枠の大半が空の絵も作らない。
                assert!(found.width() >= size * 0.4 && found.height() >= size * 0.3, "{kind:?} は {size}px で小さすぎる: {found:?}");
            }
        }
    }
}

#[test]
fn every_folder_paints_open_and_closed_at_every_size() {
    for dark in [true, false] {
        for &kind in FolderKind::ALL {
            for open in [false, true] {
                for size in SIZES {
                    let rect = cell(size);
                    let shapes = draw(|p| folder::paint(p, rect, kind, open, background(dark), true));
                    let found = bounds(&shapes);
                    assert!(found.is_positive(), "{} は {size}px で何も描かない", kind.label());
                    assert!(rect.expand(size * 0.12 + 1.0).contains_rect(found), "{} は枠から出ている: {found:?}", kind.label());
                    assert!(found.width() >= size * 0.7, "{} は {size}px で小さすぎる", kind.label());
                }
            }
        }
    }
}

#[test]
fn disabled_folder_colors_use_the_plain_base_but_keep_glyphs() {
    for dark in [true, false] {
        for open in [true, false] {
            let render = |kind, colored| draw(|p| folder::paint(p, cell(24.0), kind, open, background(dark), colored));
            let plain = render(FolderKind::Plain, false);
            for &kind in FolderKind::ALL {
                let off = render(kind, false);
                assert_eq!(&off[..plain.len()], &plain[..], "{kind:?}");
                assert_eq!(off.len(), render(kind, true).len());
            }
            assert_ne!(render(FolderKind::Src, true), render(FolderKind::Src, false));
        }
    }
}

#[test]
fn folder_glyphs_add_shapes_only_when_there_is_room() {
    let count = |kind, size| draw(|p| folder::paint(p, cell(size), kind, false, background(true), true)).len();
    assert!(count(FolderKind::Src, 24.0) > count(FolderKind::Plain, 24.0));
    assert_eq!(count(FolderKind::Src, 12.0), count(FolderKind::Plain, 12.0));
}

#[test]
fn letter_badges_paint_at_every_size() {
    for text in ["A", "Zz", "ABC"] {
        for size in SIZES {
            let shapes = draw(|p| paint_letters(p, cell(size), text, Color32::from_rgb(0x30, 0x90, 0x60), background(true)));
            assert!(bounds(&shapes).is_positive(), "{text} {size}");
        }
    }
}

#[test]
fn colors_keep_enough_contrast_on_dark_and_light_backgrounds() {
    for &kind in Kind::ALL {
        for dark in [true, false] {
            let background = background(dark);
            let color = if kind.filled() {
                canvas::tone_min(canvas::rgb(kind.brand()), background, canvas::MIN_FILL_CONTRAST)
            } else {
                tone(canvas::rgb(kind.brand()), dark)
            };
            let wanted = if kind.filled() { canvas::MIN_FILL_CONTRAST } else { MIN_CONTRAST };
            assert!(
                contrast(color, background) >= wanted - 0.05,
                "{kind:?} dark={dark}: {:.2}",
                contrast(color, background)
            );
            // 塗りの上の文字も読める。
            assert!(contrast(color, ink_for(color)) >= 3.0, "{kind:?} dark={dark} の文字");
        }
    }
    for &kind in FolderKind::ALL {
        for dark in [true, false] {
            let color = canvas::tone_min(canvas::rgb(kind.base()), background(dark), canvas::MIN_FILL_CONTRAST);
            assert!(contrast(color, background(dark)) >= canvas::MIN_FILL_CONTRAST - 0.05, "{} dark={dark}", kind.label());
        }
    }
}

#[test]
fn icon_lines_remain_visible_on_mid_tone_backgrounds() {
    for gray in 0..=255 {
        let bg = Color32::from_gray(gray);
        assert!(contrast(canvas::tone_on(bg, bg), bg) >= MIN_CONTRAST, "gray={gray}");
    }
}

#[test]
fn tone_only_changes_colors_that_need_it() {
    // 十分なコントラストがあれば、そのまま。
    let blue = Color32::from_rgb(0x3b, 0x9a, 0xe1);
    assert_eq!(tone(blue, true), blue);
    // 暗い背景では明るく、明るい背景では暗くなる。
    let yellow = Color32::from_rgb(0xf0, 0xdb, 0x4f);
    assert_eq!(tone(yellow, true), yellow);
    assert!(canvas::luminance(tone(yellow, false)) < canvas::luminance(yellow));
    let navy = Color32::from_rgb(0x20, 0x30, 0x80);
    assert!(canvas::luminance(tone(navy, true)) > canvas::luminance(navy));
}

#[test]
fn every_extension_in_the_syntax_mapping_has_a_real_icon() {
    let keys = crate::editor::mapped_extensions();
    assert!(keys.len() > 60, "{}", keys.len());
    for key in keys {
        let by_extension = kind_of_file(&format!("a.{key}"));
        let by_name = kind_of_file(key);
        assert!(
            !by_extension.is_generic() || !by_name.is_generic(),
            "{key} には専用の絵がない(拡張子 → {by_extension:?}、名前 → {by_name:?})"
        );
    }
}

#[test]
fn every_selectable_language_name_gets_an_icon_or_a_letter_badge() {
    for name in crate::editor::language_names() {
        match emblem_of_language(name) {
            Emblem::Kind(_) => {}
            Emblem::Letters { text, .. } => assert!(!text.is_empty() && text.chars().count() <= 2, "{name}"),
        }
    }
    // 主な言語は、文字ではなく専用の絵になる。
    for name in ["Rust", "Python", "JavaScript", "TypeScript", "C", "C++", "Java", "Go", "Ruby", "PHP", "SQL", "XML"] {
        assert!(matches!(emblem_of_language(name), Emblem::Kind(k) if !k.is_generic()), "{name}");
    }
}

#[test]
fn colors_are_parsed_from_hex() {
    assert_eq!(parse_color("#ff8000"), Some(Color32::from_rgb(255, 128, 0)));
    assert_eq!(parse_color("ff8000"), Some(Color32::from_rgb(255, 128, 0)));
    assert_eq!(parse_color(" #f80 "), Some(Color32::from_rgb(255, 136, 0)));
    for bad in ["", "#", "#12", "#12345", "#gggggg", "red", "#1234567"] {
        assert_eq!(parse_color(bad), None, "{bad}");
    }
}

fn spec(name: &str, extensions: &[&str], icon: &str, color: &str) -> LanguageSpec {
    LanguageSpec {
        id: name.to_lowercase(),
        name: name.into(),
        extensions: extensions.iter().map(|s| (*s).into()).collect(),
        filenames: vec!["DemoFile".into()],
        icon: icon.into(),
        color: color.into(),
        ..Default::default()
    }
}

#[test]
fn plugin_languages_use_their_icon_or_fall_back_to_a_letter_badge() {
    sync_plugin_languages(&EditorContributions {
        revision: 7,
        languages: vec![
            spec("Foo Lang", &[".foo"], "", ""),
            spec("Bar", &["bar"], "BR", "#c04040"),
            spec("Baz", &["baz"], "rust", ""),
            spec("日本語", &["nh"], "", ""),
        ],
        ..Default::default()
    });
    // 何も指定しなければ、名前の頭文字と、名前から決めた色。
    let Emblem::Letters { text, color } = emblem_of_file("a.foo") else { panic!("文字のバッジのはず") };
    assert_eq!(text, "FL");
    assert_eq!(color, registry::color_of("Foo Lang"));
    // 文字と色を指定した。
    assert_eq!(emblem_of_file("x.BAR"), Emblem::Letters { text: "BR".into(), color: Color32::from_rgb(0xc0, 0x40, 0x40) });
    // 組み込みの絵の名前。
    assert_eq!(emblem_of_file("x.baz"), Emblem::Kind(Kind::Rust));
    // ファイル名での指定。
    assert!(matches!(emblem_of_file("DemoFile"), Emblem::Letters { .. }));
    assert!(matches!(emblem_of_file("demofile"), Emblem::Letters { .. }));
    // 日本語の名前は 1 文字。
    assert!(matches!(emblem_of_file("a.nh"), Emblem::Letters { text, .. } if text == "日"));
    // プラグインの言語は、組み込みの判定より先。
    sync_plugin_languages(&EditorContributions {
        revision: 8,
        languages: vec![spec("My Rust", &["rs"], "", "#336699")],
        ..Default::default()
    });
    assert!(matches!(emblem_of_file("main.rs"), Emblem::Letters { .. }));
    assert!(plugin_emblem_of_file("main.rs").is_some());
    // 無効にする(一覧が空になる)と、組み込みに戻る。
    sync_plugin_languages(&EditorContributions { revision: 9, ..Default::default() });
    assert_eq!(emblem_of_file("main.rs"), Emblem::Kind(Kind::Rust));
    assert!(plugin_emblem_of_file("main.rs").is_none());
    // 描ける。
    for emblem in [emblem_of_file("a.foo"), Emblem::Kind(Kind::Rust)] {
        let shapes = draw(|p| paint_emblem(p, cell(16.0), &emblem, background(true)));
        assert!(bounds(&shapes).is_positive());
    }
}

#[test]
fn initials_are_short_and_stable() {
    assert_eq!(registry::initials("Nim"), "N");
    assert_eq!(registry::initials("Foo Lang"), "FL");
    assert_eq!(registry::initials("foo-bar-baz"), "FB");
    assert_eq!(registry::initials("日本語 言語"), "日");
    assert_eq!(registry::initials(""), "?");
    assert_eq!(registry::initials("***"), "?");
}

#[test]
fn painting_follows_the_theme_of_the_context() {
    let dark = draw(|p| paint_file(p, pos2(50.0, 50.0), 16.0, "main.rs"));
    assert!(bounds(&dark).is_positive());
    // 明るいテーマの描画でも、同じ図形の数で描ける。
    let ctx = Context::default();
    ctx.set_visuals(egui::Visuals::light());
    let input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(100.0, 100.0))), ..Default::default() };
    let mut dark_mode = true;
    let mut output = ctx.run_ui(input, |ui| {
        dark_mode = is_dark(ui.painter());
        paint_file(ui.painter(), pos2(50.0, 50.0), 16.0, "main.rs");
    });
    output.textures_delta.clear();
    assert!(!dark_mode);
    assert!(!output.shapes.is_empty());
}

#[test]
fn generated_syntax_names_are_shown_without_their_hash() {
    assert_eq!(display_language("デモ言語 (a1b2c3d4)"), "デモ言語");
    assert_eq!(display_language("Bourne Again Shell (bash)"), "Bourne Again Shell (bash)");
    assert_eq!(display_language("Rust"), "Rust");
    assert_eq!(display_language("X (1234567g)"), "X (1234567g)");
}
