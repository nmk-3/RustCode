//! ファイルと言語の種類。名前から種類を決める表もここにある。
macro_rules! kinds {
    ($($variant:ident, $key:literal, $label:literal, $brand:literal, [$($ext:literal),* $(,)?];)*) => {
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

        /// 拡張子は小文字で受け取る。重複はコンパイル時に検出する。
        #[deny(unreachable_patterns)]
        pub(crate) fn kind_of_extension(extension: &str) -> Option<Kind> {
            match extension {
                $($($ext => Some(Kind::$variant),)*)*
                _ => None,
            }
        }
    };
}

// 種類、プラグイン用の名前、表示名、基本色、拡張子。特別なファイル名は special_name を先に見る。
kinds! {
    Rust, "rust", "Rust", 0xde6a3c, ["rs"];
    Python, "python", "Python", 0x3776ab, ["py", "pyw", "pyi", "pyx", "pyc", "ipynb"];
    JavaScript, "javascript", "JavaScript", 0xf0db4f, ["js", "mjs", "cjs"];
    TypeScript, "typescript", "TypeScript", 0x3178c6, ["ts", "mts", "cts"];
    Jsx, "jsx", "JavaScript React", 0x2fb8d9, ["jsx"];
    Tsx, "tsx", "TypeScript React", 0x3b9ae1, ["tsx"];
    Json, "json", "JSON", 0xeaa02d, ["json", "jsonc", "json5", "jsonl", "geojson", "webmanifest"];
    Toml, "toml", "TOML", 0xa8613a, ["toml"];
    Yaml, "yaml", "YAML", 0xd9363e, ["yaml", "yml"];
    Markdown, "markdown", "Markdown", 0x4f9ad1, ["md", "markdown", "mdx", "rst"];
    Html, "html", "HTML", 0xe5532d, ["html", "htm", "xhtml", "erb"];
    Css, "css", "CSS", 0x2f7fd0, ["css"];
    Scss, "scss", "Sass / Less", 0xcf649a, ["scss", "sass", "less"];
    C, "c", "C", 0x5c7cc0, ["c"];
    Cpp, "cpp", "C++", 0x00599c, ["cpp", "cc", "cxx", "c++", "ino"];
    CHeader, "c-header", "C Header", 0x7e8fd0, ["h"];
    CppHeader, "cpp-header", "C++ Header", 0x5b9bd5, ["hpp", "hh", "hxx", "h++"];
    CSharp, "csharp", "C#", 0x9b4f96, ["cs", "csx", "csproj", "fsproj", "vbproj", "sln"];
    Java, "java", "Java", 0x4e86b8, ["java"];
    Kotlin, "kotlin", "Kotlin", 0x7f52ff, ["kt", "kts"];
    Go, "go", "Go", 0x00add8, ["go"];
    Ruby, "ruby", "Ruby", 0xcc342d, ["rb", "rake", "gemspec", "ru"];
    Php, "php", "PHP", 0x777bb4, ["php", "phtml"];
    Swift, "swift", "Swift", 0xf05138, ["swift"];
    Lua, "lua", "Lua", 0x2c3e9c, ["lua"];
    Shell, "shell", "Shell Script", 0x4eaa25, ["sh", "bash", "zsh", "fish", "ksh"];
    PowerShell, "powershell", "PowerShell", 0x3a7bd5, ["ps1", "psm1", "psd1"];
    Batch, "batch", "Batch File", 0x8a9199, ["bat", "cmd"];
    Sql, "sql", "SQL", 0xe09a1f, ["sql"];
    Xml, "xml", "XML", 0xe8873d, ["xml", "xaml", "xsd", "xsl", "xslt", "plist", "vcxproj", "props", "targets"];
    Svg, "svg", "SVG", 0xffb13b, ["svg"];
    Dockerfile, "docker", "Dockerfile", 0x2496ed, ["dockerfile"];
    Makefile, "makefile", "Makefile", 0x7a8c9a, ["mk", "make"];
    CMake, "cmake", "CMake", 0x3a7bc8, ["cmake"];
    Lock, "lock", "Lock File", 0xd7a342, ["lock"];
    GitIgnore, "git", "Git Settings", 0xf05033, ["gitignore", "gitattributes", "gitmodules", "gitkeep", "gitconfig"];
    License, "license", "License", 0xcaa14a, [];
    Readme, "readme", "README", 0x42a5f5, [];
    Image, "image", "Image", 0xa66fd0, [
        "png", "jpg", "jpeg", "gif", "bmp", "ico", "webp", "tif", "tiff",
        "avif", "heic", "psd",
    ];
    Archive, "archive", "Archive", 0xd19a3a, ["zip", "tar", "gz", "tgz", "7z", "rar", "xz", "bz2", "zst", "jar", "war"];
    Font, "font", "Font", 0xe0605a, ["ttf", "otf", "woff", "woff2", "eot", "ttc"];
    Audio, "audio", "Audio", 0xe0559c, ["mp3", "wav", "flac", "ogg", "m4a", "aac", "opus"];
    Video, "video", "Video", 0xc94b6f, ["mp4", "mkv", "mov", "avi", "webm", "wmv"];
    Binary, "binary", "Binary", 0x8f9bb0, [
        "exe", "dll", "so", "dylib", "bin", "pdb", "rlib", "lib", "obj",
        "o", "a", "wasm", "class", "dat", "iso", "msi",
    ];
    Text, "text", "Text", 0x9aa3ad, ["txt", "text", "rtf", "nfo"];
    Log, "log", "Log", 0x7b8ea0, ["log"];
    Csv, "csv", "CSV", 0x3fa16a, ["csv", "tsv"];
    Pdf, "pdf", "PDF", 0xe0443e, ["pdf"];
    Diff, "diff", "Diff", 0x6ab04c, ["diff", "patch"];
    Config, "config", "Config File", 0xa17fd6, ["ini", "cfg", "conf", "properties", "editorconfig", "config", "rc"];
    Env, "env", "Environment Variables", 0xc2b72f, ["env"];
    Rhai, "rhai", "Rhai", 0x5ea04f, ["rhai"];
    Zig, "zig", "Zig", 0xf7a41d, ["zig"];
    Dart, "dart", "Dart", 0x2a9fd6, ["dart"];
    R, "r", "R", 0x2b6fc4, ["r", "rmd"];
    Haskell, "haskell", "Haskell", 0x7a64b0, ["hs", "lhs"];
    Elixir, "elixir", "Elixir", 0x8b5fbf, ["ex", "exs", "eex", "heex"];
    Vue, "vue", "Vue", 0x41b883, ["vue"];
    Svelte, "svelte", "Svelte", 0xff3e00, ["svelte"];
    Scala, "scala", "Scala", 0xdc322f, ["scala", "sbt", "sc"];
    Perl, "perl", "Perl", 0x6d7fc4, ["pl", "pm"];
    Lisp, "lisp", "Lisp", 0x3fb68b, ["lisp", "lsp", "el", "elc", "clj", "cljs", "cljc", "edn", "scm", "rkt"];
    Asm, "asm", "Assembly", 0x7f94a8, ["asm", "s", "nasm"];
    Tex, "tex", "TeX", 0x4a8a4a, ["tex", "sty", "bib", "cls"];
    Erlang, "erlang", "Erlang", 0xc43b4f, ["erl", "hrl"];
    Proto, "proto", "Protocol Buffers", 0x4aa3a3, ["proto"];
    Groovy, "groovy", "Groovy", 0x4298b8, ["groovy", "gradle"];
    Auto, "auto", "Auto Detect", 0xb08ae0, [];
    Other, "file", "File", 0x8b939c, [];
}

impl Kind {
    /// 色を大きく塗る絵か(背景との差を小さめにしてよい)。細い線の絵は、背景との差を大きく取る。
    pub(super) fn filled(self) -> bool {
        use Kind::*;
        matches!(
            self,
            Python | JavaScript | TypeScript | Html | Css | Scss | C | Cpp | CSharp | Java | Kotlin
                | Ruby | Php | Swift | Lua | Shell | PowerShell | Sql | Dockerfile | Makefile | CMake
                | Lock | GitIgnore | License | Readme | Archive | Video | Binary | Pdf
                | Elixir | Vue | Scala | Perl | Dart | Erlang | Rhai | Auto
        )
    }

    /// プラグインの `icon` に書いた名前(大文字小文字を区別しない)から。
    pub(crate) fn from_key(key: &str) -> Option<Self> {
        let key = key.trim();
        Self::ALL.iter().copied().find(|k| k.key().eq_ignore_ascii_case(key))
    }

    /// 名前や拡張子を特定できなかったときの、汎用の絵か。
    #[cfg(test)]
    pub(crate) fn is_generic(self) -> bool {
        matches!(self, Self::Other | Self::Text)
    }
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
    // LICENSE、LICENSE.txt、LICENSE-MIT など。候補ごとの文字列は組み立てない。
    if matches!(
        lower.split(['.', '-']).next(),
        Some("license" | "licence" | "copying" | "unlicense" | "notice" | "authors" | "copyright")
    ) {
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
    let full = name.trim().to_lowercase();
    let base = full.split(" (").next().unwrap_or("").trim();
    let has = |needle: &str| full.contains(needle);
    match base {
        "" => Kind::Other,
        "c" => Kind::C,
        "r" => Kind::R,
        "go" => Kind::Go,
        "sh" | "zsh" | "bash" => Kind::Shell,
        "plain text" | "text" => Kind::Text,
        "typescriptreact" | "tsx" => Kind::Tsx,
        "javascriptreact" | "jsx" => Kind::Jsx,
        // JavaScript と Java、PowerShell と Shell などは先に一致したものを採用する。
        _ if has("typescript") => Kind::TypeScript,
        _ if has("javascript") => Kind::JavaScript,
        _ if has("c#") || has("csharp") => Kind::CSharp,
        _ if has("c++") => Kind::Cpp,
        _ if has("objective-c") => Kind::C,
        _ if has("rhai") => Kind::Rhai,
        _ if has("rust") => Kind::Rust,
        _ if has("python") => Kind::Python,
        _ if has("json") => Kind::Json,
        _ if has("toml") => Kind::Toml,
        _ if has("yaml") => Kind::Yaml,
        _ if has("markdown") || has("restructuredtext") => Kind::Markdown,
        _ if has("vue") => Kind::Vue,
        _ if has("svelte") => Kind::Svelte,
        _ if has("html") => Kind::Html,
        _ if has("scss") || has("sass") || has("less") => Kind::Scss,
        _ if has("css") => Kind::Css,
        _ if has("kotlin") => Kind::Kotlin,
        _ if has("java") => Kind::Java,
        _ if has("ruby") => Kind::Ruby,
        _ if has("php") => Kind::Php,
        _ if has("swift") => Kind::Swift,
        _ if has("lua") => Kind::Lua,
        _ if has("powershell") => Kind::PowerShell,
        _ if has("batch") => Kind::Batch,
        _ if has("shell") || has("bash") => Kind::Shell,
        _ if has("sql") => Kind::Sql,
        _ if has("svg") => Kind::Svg,
        _ if has("xml") => Kind::Xml,
        _ if has("docker") => Kind::Dockerfile,
        _ if has("cmake") => Kind::CMake,
        _ if has("makefile") => Kind::Makefile,
        _ if has("zig") => Kind::Zig,
        _ if has("dart") => Kind::Dart,
        _ if has("haskell") => Kind::Haskell,
        _ if has("elixir") => Kind::Elixir,
        _ if has("scala") => Kind::Scala,
        _ if has("perl") => Kind::Perl,
        _ if has("lisp") || has("clojure") || has("scheme") || has("racket") => Kind::Lisp,
        _ if has("assembly") || has("asm") => Kind::Asm,
        "tex" => Kind::Tex,
        _ if has("latex") || has("bibtex") => Kind::Tex,
        _ if has("erlang") => Kind::Erlang,
        _ if has("protocol buffer") || has("protobuf") => Kind::Proto,
        _ if has("groovy") || has("gradle") => Kind::Groovy,
        _ if has("diff") => Kind::Diff,
        _ if has("git") => Kind::GitIgnore,
        "ini" | "conf" => Kind::Config,
        _ if has("properties") => Kind::Config,
        _ if has("csv") => Kind::Csv,
        "log" | "log file" => Kind::Log,
        "env" | "dotenv" => Kind::Env,
        _ => Kind::Other,
    }
}
