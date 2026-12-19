//! ファイルと言語の種類。名前から種類を決める表もここにある。
macro_rules! kinds {
    ($($variant:ident, $key:literal, $label:literal, $brand:literal;)*) => {
        /// アイコンの種類。
        #[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
        pub(crate) enum Kind {
            $($variant,)*
        }

        impl Kind {
            /// すべての種類。
            pub(crate) const ALL: &'static [Kind] = &[$(Kind::$variant,)*];

            /// プラグインの定義の `icon` に書く名前。
            pub(crate) fn key(self) -> &'static str {
                match self { $(Kind::$variant => $key,)* }
            }

            /// 画面に出す名前。
            #[cfg(test)]
            pub(crate) fn label(self) -> &'static str {
                match self { $(Kind::$variant => $label,)* }
            }

            /// 公式の色に近い基本色(0xRRGGBB)。背景に合わせた調整は `tone` で行う。
            pub(super) fn brand(self) -> u32 {
                match self { $(Kind::$variant => $brand,)* }
            }
        }
    };
}

kinds! {
    Rust, "rust", "Rust", 0xde6a3c;
    Python, "python", "Python", 0x3776ab;
    JavaScript, "javascript", "JavaScript", 0xf0db4f;
    TypeScript, "typescript", "TypeScript", 0x3178c6;
    Jsx, "jsx", "JavaScript React", 0x2fb8d9;
    Tsx, "tsx", "TypeScript React", 0x3b9ae1;
    Json, "json", "JSON", 0xeaa02d;
    Toml, "toml", "TOML", 0xa8613a;
    Yaml, "yaml", "YAML", 0xd9363e;
    Markdown, "markdown", "Markdown", 0x4f9ad1;
    Html, "html", "HTML", 0xe5532d;
    Css, "css", "CSS", 0x2f7fd0;
    Scss, "scss", "Sass / Less", 0xcf649a;
    C, "c", "C", 0x5c7cc0;
    Cpp, "cpp", "C++", 0x00599c;
    CHeader, "c-header", "C Header", 0x7e8fd0;
    CppHeader, "cpp-header", "C++ Header", 0x5b9bd5;
    CSharp, "csharp", "C#", 0x9b4f96;
    Java, "java", "Java", 0x4e86b8;
    Kotlin, "kotlin", "Kotlin", 0x7f52ff;
    Go, "go", "Go", 0x00add8;
    Ruby, "ruby", "Ruby", 0xcc342d;
    Php, "php", "PHP", 0x777bb4;
    Swift, "swift", "Swift", 0xf05138;
    Lua, "lua", "Lua", 0x2c3e9c;
    Shell, "shell", "Shell Script", 0x4eaa25;
    PowerShell, "powershell", "PowerShell", 0x3a7bd5;
    Batch, "batch", "Batch File", 0x8a9199;
    Sql, "sql", "SQL", 0xe09a1f;
    Xml, "xml", "XML", 0xe8873d;
    Svg, "svg", "SVG", 0xffb13b;
    Dockerfile, "docker", "Dockerfile", 0x2496ed;
    Makefile, "makefile", "Makefile", 0x7a8c9a;
    CMake, "cmake", "CMake", 0x3a7bc8;
    Lock, "lock", "Lock File", 0xd7a342;
    GitIgnore, "git", "Git Settings", 0xf05033;
    License, "license", "License", 0xcaa14a;
    Readme, "readme", "README", 0x42a5f5;
    Image, "image", "Image", 0xa66fd0;
    Archive, "archive", "Archive", 0xd19a3a;
    Font, "font", "Font", 0xe0605a;
    Audio, "audio", "Audio", 0xe0559c;
    Video, "video", "Video", 0xc94b6f;
    Binary, "binary", "Binary", 0x8f9bb0;
    Text, "text", "Text", 0x9aa3ad;
    Log, "log", "Log", 0x7b8ea0;
    Csv, "csv", "CSV", 0x3fa16a;
    Pdf, "pdf", "PDF", 0xe0443e;
    Diff, "diff", "Diff", 0x6ab04c;
    Config, "config", "Config File", 0xa17fd6;
    Env, "env", "Environment Variables", 0xc2b72f;
    Rhai, "rhai", "Rhai", 0x5ea04f;
    Zig, "zig", "Zig", 0xf7a41d;
    Dart, "dart", "Dart", 0x2a9fd6;
    R, "r", "R", 0x2b6fc4;
    Haskell, "haskell", "Haskell", 0x7a64b0;
    Elixir, "elixir", "Elixir", 0x8b5fbf;
    Vue, "vue", "Vue", 0x41b883;
    Svelte, "svelte", "Svelte", 0xff3e00;
    Scala, "scala", "Scala", 0xdc322f;
    Perl, "perl", "Perl", 0x6d7fc4;
    Lisp, "lisp", "Lisp", 0x3fb68b;
    Asm, "asm", "Assembly", 0x7f94a8;
    Tex, "tex", "TeX", 0x4a8a4a;
    Erlang, "erlang", "Erlang", 0xc43b4f;
    Proto, "proto", "Protocol Buffers", 0x4aa3a3;
    Groovy, "groovy", "Groovy", 0x4298b8;
    Auto, "auto", "Auto Detect", 0xb08ae0;
    Other, "file", "File", 0x8b939c;
}

impl Kind {
    /// 色を大きく塗る絵か(背景との差を小さめにしてよい)。細い線の絵は、背景との差を大きく取る。
    pub(super) fn filled(self) -> bool {
        matches!(
            self,
            Self::Python
                | Self::JavaScript
                | Self::TypeScript
                | Self::Html
                | Self::Css
                | Self::Scss
                | Self::C
                | Self::Cpp
                | Self::CSharp
                | Self::Java
                | Self::Kotlin
                | Self::Ruby
                | Self::Php
                | Self::Swift
                | Self::Lua
                | Self::Shell
                | Self::PowerShell
                | Self::Sql
                | Self::Dockerfile
                | Self::Makefile
                | Self::CMake
                | Self::Lock
                | Self::GitIgnore
                | Self::License
                | Self::Readme
                | Self::Archive
                | Self::Video
                | Self::Binary
                | Self::Pdf
                | Self::Elixir
                | Self::Vue
                | Self::Scala
                | Self::Perl
                | Self::Dart
                | Self::Erlang
                | Self::Rhai
                | Self::Auto
        )
    }

    /// プラグインの `icon` に書いた名前(大文字小文字を区別しない)から。
    pub(crate) fn from_key(key: &str) -> Option<Self> {
        let key = key.trim();
        Self::ALL.iter().copied().find(|k| k.key().eq_ignore_ascii_case(key))
    }

    /// 名前や拡張子を特定できなかったときの、汎用の絵か。
    pub(crate) fn is_generic(self) -> bool {
        matches!(self, Self::Other | Self::Text)
    }
}

/// (拡張子の小文字, 種類)。同じ拡張子は 1 回だけ。
const EXTENSIONS: &[(&[&str], Kind)] = &[
    (&["rs"], Kind::Rust),
    (&["py", "pyw", "pyi", "pyx", "pyc", "ipynb"], Kind::Python),
    (&["js", "mjs", "cjs"], Kind::JavaScript),
    (&["ts", "mts", "cts"], Kind::TypeScript),
    (&["jsx"], Kind::Jsx),
    (&["tsx"], Kind::Tsx),
    (&["json", "jsonc", "json5", "jsonl", "geojson", "webmanifest"], Kind::Json),
    (&["toml"], Kind::Toml),
    (&["yaml", "yml"], Kind::Yaml),
    (&["md", "markdown", "mdx", "rst"], Kind::Markdown),
    (&["html", "htm", "xhtml", "erb"], Kind::Html),
    (&["css"], Kind::Css),
    (&["scss", "sass", "less"], Kind::Scss),
    (&["c"], Kind::C),
    (&["cpp", "cc", "cxx", "c++", "ino"], Kind::Cpp),
    (&["h"], Kind::CHeader),
    (&["hpp", "hh", "hxx", "h++"], Kind::CppHeader),
    (&["cs", "csx", "csproj", "fsproj", "vbproj", "sln"], Kind::CSharp),
    (&["java"], Kind::Java),
    (&["kt", "kts"], Kind::Kotlin),
    (&["go"], Kind::Go),
    (&["rb", "rake", "gemspec", "ru"], Kind::Ruby),
    (&["php", "phtml"], Kind::Php),
    (&["swift"], Kind::Swift),
    (&["lua"], Kind::Lua),
    (&["sh", "bash", "zsh", "fish", "ksh"], Kind::Shell),
    (&["ps1", "psm1", "psd1"], Kind::PowerShell),
    (&["bat", "cmd"], Kind::Batch),
    (&["sql"], Kind::Sql),
    (&["xml", "xaml", "xsd", "xsl", "xslt", "plist", "vcxproj", "props", "targets"], Kind::Xml),
    (&["svg"], Kind::Svg),
    (&["dockerfile"], Kind::Dockerfile),
    (&["mk", "make"], Kind::Makefile),
    (&["cmake"], Kind::CMake),
    (&["lock"], Kind::Lock),
    (&["gitignore", "gitattributes", "gitmodules", "gitkeep", "gitconfig"], Kind::GitIgnore),
    (&["png", "jpg", "jpeg", "gif", "bmp", "ico", "webp", "tif", "tiff", "avif", "heic", "psd"], Kind::Image),
    (&["zip", "tar", "gz", "tgz", "7z", "rar", "xz", "bz2", "zst", "jar", "war"], Kind::Archive),
    (&["ttf", "otf", "woff", "woff2", "eot", "ttc"], Kind::Font),
    (&["mp3", "wav", "flac", "ogg", "m4a", "aac", "opus"], Kind::Audio),
    (&["mp4", "mkv", "mov", "avi", "webm", "wmv"], Kind::Video),
    (&["exe", "dll", "so", "dylib", "bin", "pdb", "rlib", "lib", "obj", "o", "a", "wasm", "class", "dat", "iso", "msi"], Kind::Binary),
    (&["txt", "text", "rtf", "nfo"], Kind::Text),
    (&["log"], Kind::Log),
    (&["csv", "tsv"], Kind::Csv),
    (&["pdf"], Kind::Pdf),
    (&["diff", "patch"], Kind::Diff),
    (&["ini", "cfg", "conf", "properties", "editorconfig", "config", "rc"], Kind::Config),
    (&["env"], Kind::Env),
    (&["rhai"], Kind::Rhai),
    (&["zig"], Kind::Zig),
    (&["dart"], Kind::Dart),
    (&["r", "rmd"], Kind::R),
    (&["hs", "lhs"], Kind::Haskell),
    (&["ex", "exs", "eex", "heex"], Kind::Elixir),
    (&["vue"], Kind::Vue),
    (&["svelte"], Kind::Svelte),
    (&["scala", "sbt", "sc"], Kind::Scala),
    (&["pl", "pm"], Kind::Perl),
    (&["lisp", "lsp", "el", "elc", "clj", "cljs", "cljc", "edn", "scm", "rkt"], Kind::Lisp),
    (&["asm", "s", "nasm"], Kind::Asm),
    (&["tex", "sty", "bib", "cls"], Kind::Tex),
    (&["erl", "hrl"], Kind::Erlang),
    (&["proto"], Kind::Proto),
    (&["groovy", "gradle"], Kind::Groovy),
];

/// 拡張子の小文字から。
pub(crate) fn kind_of_extension(extension: &str) -> Option<Kind> {
    EXTENSIONS.iter().find(|(list, _)| list.contains(&extension)).map(|&(_, kind)| kind)
}

/// ファイル名(場所を含まない)から種類を決める。特別な名前、拡張子の順に見る。
pub(crate) fn kind_of_file(name: &str) -> Kind {
    let lower = name.trim().to_lowercase();
    let lower = lower.as_str();
    if let Some(kind) = special_name(lower) {
        return kind;
    }
    // ".gitignore" のように先頭だけに点があるときの、点の後ろ全体が拡張子。
    let extension = lower.rsplit_once('.').map_or("", |(_, e)| e);
    kind_of_extension(extension).unwrap_or(Kind::Other)
}

fn special_name(lower: &str) -> Option<Kind> {
    if lower.ends_with("ignore") && lower.starts_with('.') {
        return Some(Kind::GitIgnore);
    }
    if lower == ".env" || lower.starts_with(".env.") {
        return Some(Kind::Env);
    }
    if lower.starts_with("dockerfile") || lower.starts_with("containerfile") || lower.ends_with(".dockerfile") {
        return Some(Kind::Dockerfile);
    }
    if lower.starts_with("readme") {
        return Some(Kind::Readme);
    }
    if ["license", "licence", "copying", "unlicense", "notice", "authors", "copyright"]
        .iter()
        .any(|n| lower == *n || lower.starts_with(&format!("{n}.")) || lower.starts_with(&format!("{n}-")))
    {
        return Some(Kind::License);
    }
    Some(match lower {
        "makefile" | "gnumakefile" | "justfile" | "makefile.am" | "makefile.in" => Kind::Makefile,
        "cmakelists.txt" | "cmakecache.txt" => Kind::CMake,
        "go.sum" | "go.work.sum" => Kind::Lock,
        "go.mod" | "go.work" => Kind::Go,
        "gemfile" | "rakefile" | "guardfile" | "podfile" | "vagrantfile" | "brewfile" => Kind::Ruby,
        ".bashrc" | ".zshrc" | ".profile" | ".bash_profile" | ".bash_logout" | ".zprofile" | ".zshenv" => Kind::Shell,
        ".gitconfig" | ".mailmap" | ".gitmessage" => Kind::GitIgnore,
        ".editorconfig" | ".npmrc" | ".prettierrc" | ".eslintrc" | ".babelrc" | ".rustfmt.toml" => Kind::Config,
        "requirements.txt" | "pipfile" | "pyproject.toml" | "setup.py" => Kind::Python,
        "package.json" | "tsconfig.json" | "composer.json" => Kind::Json,
        "cargo.toml" => Kind::Toml,
        "build.gradle" | "settings.gradle" => Kind::Groovy,
        "pom.xml" => Kind::Xml,
        _ => return None,
    })
}

/// エディターが色分けに使う言語の名前(`Rust`、`TypeScriptReact`、`Bourne Again Shell (bash)` など)から。
/// 判別できなければ `Other`。プラグインの言語に付く「 (a1b2c3d4)」は無視する。
pub(crate) fn kind_of_language(name: &str) -> Kind {
    let lower = name.trim().to_lowercase();
    let lower = lower.split(" (").next().unwrap_or("").trim();
    let full = name.trim().to_lowercase();
    let has = |needle: &str| full.contains(needle);
    match lower {
        "" => return Kind::Other,
        "c" => return Kind::C,
        "r" => return Kind::R,
        "go" => return Kind::Go,
        "sh" | "zsh" | "bash" => return Kind::Shell,
        "plain text" | "text" | "text (plain)" => return Kind::Text,
        "typescriptreact" | "tsx" => return Kind::Tsx,
        "javascriptreact" | "jsx" => return Kind::Jsx,
        _ => {}
    }
    // 長い名前・紛らわしい名前から順に。
    if has("typescript") {
        Kind::TypeScript
    } else if has("javascript") {
        Kind::JavaScript
    } else if has("c#") || has("csharp") {
        Kind::CSharp
    } else if has("c++") || has("objective-c++") {
        Kind::Cpp
    } else if has("objective-c") {
        Kind::C
    } else if has("rhai") {
        Kind::Rhai
    } else if has("rust") {
        Kind::Rust
    } else if has("python") {
        Kind::Python
    } else if has("json") {
        Kind::Json
    } else if has("toml") {
        Kind::Toml
    } else if has("yaml") {
        Kind::Yaml
    } else if has("markdown") || has("restructuredtext") {
        Kind::Markdown
    } else if has("vue") {
        Kind::Vue
    } else if has("svelte") {
        Kind::Svelte
    } else if has("html") {
        Kind::Html
    } else if has("scss") || has("sass") || has("less") {
        Kind::Scss
    } else if has("css") {
        Kind::Css
    } else if has("kotlin") {
        Kind::Kotlin
    } else if has("java") {
        Kind::Java
    } else if has("ruby") {
        Kind::Ruby
    } else if has("php") {
        Kind::Php
    } else if has("swift") {
        Kind::Swift
    } else if has("lua") {
        Kind::Lua
    } else if has("powershell") {
        Kind::PowerShell
    } else if has("batch") {
        Kind::Batch
    } else if has("shell") || has("bash") {
        Kind::Shell
    } else if has("sql") {
        Kind::Sql
    } else if has("svg") {
        Kind::Svg
    } else if has("xml") {
        Kind::Xml
    } else if has("docker") {
        Kind::Dockerfile
    } else if has("cmake") {
        Kind::CMake
    } else if has("makefile") {
        Kind::Makefile
    } else if has("zig") {
        Kind::Zig
    } else if has("dart") {
        Kind::Dart
    } else if has("haskell") {
        Kind::Haskell
    } else if has("elixir") {
        Kind::Elixir
    } else if has("scala") {
        Kind::Scala
    } else if has("perl") {
        Kind::Perl
    } else if has("lisp") || has("clojure") || has("scheme") || has("racket") {
        Kind::Lisp
    } else if has("assembly") || has("asm") {
        Kind::Asm
    } else if has("latex") || lower == "tex" || has("bibtex") {
        Kind::Tex
    } else if has("erlang") {
        Kind::Erlang
    } else if has("protocol buffer") || has("protobuf") {
        Kind::Proto
    } else if has("groovy") || has("gradle") {
        Kind::Groovy
    } else if has("diff") {
        Kind::Diff
    } else if has("git") {
        Kind::GitIgnore
    } else if matches!(lower, "ini" | "properties" | "conf") || has("properties") {
        Kind::Config
    } else if has("csv") {
        Kind::Csv
    } else if lower == "log" || lower == "log file" {
        Kind::Log
    } else if lower == "env" || lower == "dotenv" {
        Kind::Env
    } else {
        Kind::Other
    }
}
