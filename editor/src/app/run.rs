//! 「実行」メニュー: 開いているファイルやプロジェクトを、ターミナルで実行・ビルド・テストする。
use crate::i18n::t;
use std::path::{Path, PathBuf};

use super::App;
use crate::ui::BottomTab;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum RunKind {
    Active,
    Build,
    Test,
}

/// この拡張子(小文字)のファイルは、そのまま実行できる(タブに実行ボタンを出す)。
pub(crate) fn runnable(extension: &str) -> bool {
    matches!(extension, "rs" | "py" | "pyw" | "js" | "mjs" | "cjs" | "go" | "html" | "htm")
        || if cfg!(any(target_os = "linux", target_os = "macos")) {
            extension == "sh"
        } else {
            matches!(extension, "ps1" | "bat" | "cmd")
        }
}

/// rustc derives a crate name from the filename unless one is supplied.
/// Keep ordinary names (and their crate attributes) unchanged.
fn crate_name_arg(path: &Path) -> &'static str {
    if path.file_stem().and_then(|s| s.to_str()).is_some_and(|stem|
        !stem.is_empty() && stem.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-'))
    {
        ""
    } else {
        " --crate-name rustcode_run"
    }
}

/// PowerShell の単一引用符の文字列にする。曲がった引用符も区切りとして扱われるので重ねる。
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn quote(text: &str) -> String {
    let mut quoted = String::from("'");
    for c in text.chars() {
        quoted.push(c);
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
            quoted.push(c);
        }
    }
    quoted.push('\'');
    quoted
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ProjectKind {
    Cargo,
    Npm,
    Go,
}

impl ProjectKind {
    const MANIFESTS: [(Self, &'static str); 3] = [
        (Self::Cargo, "Cargo.toml"),
        (Self::Npm, "package.json"),
        (Self::Go, "go.mod"),
    ];

    fn for_file(file: &Path) -> Option<Self> {
        match file.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "rs" => Some(Self::Cargo),
            "js" | "mjs" | "cjs" | "ts" | "tsx" | "jsx" => Some(Self::Npm),
            "go" => Some(Self::Go),
            _ => None,
        }
    }
}

/// Walk from the selected file's parent, stopping at the containing workspace.
/// An outside file is resolved independently, never against an unrelated root.
fn project_dirs(file: Option<&Path>, root: Option<&Path>) -> Vec<PathBuf> {
    use crate::plugin::inside;
    let Some(file) = file else {
        return root.into_iter().map(Path::to_path_buf).collect();
    };
    let top = root.filter(|r| inside(file, r));
    let mut dirs = Vec::new();
    for dir in file.ancestors().skip(1) {
        dirs.push(dir.to_path_buf());
        if top.is_some_and(|r| inside(dir, r) && inside(r, dir)) {
            break;
        }
    }
    dirs
}

fn find_upward(name: &str, file: Option<&Path>, root: Option<&Path>) -> Option<PathBuf> {
    project_dirs(file, root).into_iter().find(|dir| dir.join(name).is_file())
}

/// Build/Test select by proximity, not Cargo > npm > Go. A same-directory
/// tie may only be resolved by the active file's known project language.
fn nearest_project(file: Option<&Path>, root: Option<&Path>) -> Result<Option<(ProjectKind, PathBuf)>, String> {
    let preferred = file.and_then(ProjectKind::for_file);
    for dir in project_dirs(file, root) {
        let kinds: Vec<_> = ProjectKind::MANIFESTS.iter()
            .filter_map(|(kind, name)| dir.join(name).is_file().then_some(*kind))
            .collect();
        let selected = match (kinds.as_slice(), preferred) {
            ([], _) => continue,
            ([kind], None) => *kind,
            (_, Some(kind)) if kinds.contains(&kind) => kind,
            _ => return Err(format!("{}: Cargo.toml / package.json / go.mod", t("Open a project"))),
        };
        return Ok(Some((selected, dir)));
    }
    Ok(None)
}

/// Don't launch a different main when the selected file is excluded from the
/// package. GOOS/GOARCH may be overridden in the terminal, so even a suffix
/// matching the editor's host is not sufficient proof.
fn unconditional_go_filename(file: &Path) -> bool {
    const PLATFORM_SUFFIXES: &[&str] = &[
        "aix", "android", "darwin", "dragonfly", "freebsd", "hurd", "illumos", "ios",
        "js", "linux", "netbsd", "openbsd", "plan9", "solaris", "wasip1", "windows",
        "zos", "nacl", "386", "amd64", "amd64p32", "arm", "armbe", "arm64", "arm64be",
        "loong64", "mips", "mipsle", "mips64", "mips64le", "mips64p32", "mips64p32le",
        "ppc", "ppc64", "ppc64le", "riscv", "riscv64", "s390", "s390x", "sparc",
        "sparc64", "wasm",
    ];
    let Some(stem) = file.file_stem().and_then(|name| name.to_str()) else {
        return false;
    };
    !stem.starts_with(['.', '_'])
        && stem.rsplit_once('_').is_none_or(|(_, suffix)| !PLATFORM_SUFFIXES.contains(&suffix))
}

/// Inspect only a bounded leading comment/header region; if the ordinary
/// package declaration cannot be established, do not guess. Build directives
/// depend on environment/toolchain flags and cannot be inferred from the host.
fn unconditional_go_header(file: &Path) -> bool {
    use std::io::Read;
    const HEADER_LIMIT: u64 = 64 * 1024;
    let Ok(input) = std::fs::File::open(file) else {
        return false;
    };
    let mut bytes = Vec::new();
    if input.take(HEADER_LIMIT).read_to_end(&mut bytes).is_err() {
        return false;
    }
    let text = match std::str::from_utf8(&bytes) {
        Ok(text) => text,
        Err(error) if error.error_len().is_none() => {
            // The bounded read may end partway through a valid UTF-8 character.
            let Ok(prefix) = std::str::from_utf8(&bytes[..error.valid_up_to()]) else {
                return false;
            };
            prefix
        }
        Err(_) => return false,
    };
    let mut rest = text.strip_prefix('\u{feff}').unwrap_or(text);
    loop {
        rest = rest.trim_start_matches([' ', '\t', '\r', '\n']);
        if let Some(comment) = rest.strip_prefix("//") {
            let Some((line, next)) = comment.split_once('\n') else {
                return false;
            };
            if line.trim_start().starts_with("go:build") || line.trim_start().starts_with("+build") {
                return false;
            }
            rest = next;
        } else if let Some(comment) = rest.strip_prefix("/*") {
            let Some((_, next)) = comment.split_once("*/") else {
                return false;
            };
            rest = next;
        } else {
            return rest.strip_prefix("package").is_some_and(|tail| {
                tail.starts_with([' ', '\t', '\r', '\n'])
            });
        }
    }
}

/// Run the selected ordinary module package from its own directory. Explicit
/// build constraints and platform-specific files require a manual terminal run.
fn go_package_run(file: &Path, root: Option<&Path>) -> Result<bool, String> {
    if file.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.ends_with("_test.go")) {
        return Err(format!("{}: go test", t("Test")));
    }
    // The Go package loader does not include files with other extension spellings.
    if file.extension().and_then(|ext| ext.to_str()) != Some("go") {
        return Ok(false);
    }
    if find_upward("go.mod", Some(file), root).is_some() {
        if !file.is_file() || !unconditional_go_filename(file) || !unconditional_go_header(file) {
            return Err(format!("{}: go run .", t("Open a project")));
        }
        return Ok(true);
    }
    // Do not silently run a single file from a module outside the workspace,
    // or guess a package context for a workspace without a containing module.
    if find_upward("go.mod", Some(file), None).is_some()
        || find_upward("go.work", Some(file), None).is_some()
    {
        return Err(format!("{}: go.mod / go.work", t("Open a project")));
    }
    Ok(false)
}

/// ターミナルに入力する 1 行を作る。
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) fn command_line(kind: RunKind, file: Option<&Path>, root: Option<&Path>) -> Result<String, String> {
    let cargo = find_upward("Cargo.toml", file, root);
    let in_dir = |dir: &Path, command: &str| {
        format!("Set-Location -LiteralPath {} -ErrorAction Stop; {command}", quote(&dir.to_string_lossy()))
    };
    let project = |cargo_command: &str, npm_command: &str, go_command: &str| {
        nearest_project(file, root).map(|project| project.map(|(kind, dir)| {
            in_dir(&dir, match kind {
                ProjectKind::Cargo => cargo_command,
                ProjectKind::Npm => npm_command,
                ProjectKind::Go => go_command,
            })
        }))
    };
    match kind {
        RunKind::Build => project("cargo build", "npm run build", "go build ./...")?
            .ok_or_else(|| t("No buildable project (such as Cargo.toml) was found").into_owned()),
        RunKind::Test => project("cargo test", "npm test", "go test ./...")?
            .ok_or_else(|| t("No testable project (such as Cargo.toml) was found").into_owned()),
        RunKind::Active => {
            let extension = file
                .and_then(Path::extension)
                .map(|e| e.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            if let Some(file) = file {
                let dir = file.parent().unwrap_or(file);
                let path = quote(&file.to_string_lossy());
                let command = match extension.as_str() {
                    "py" | "pyw" => Some(format!("python {path}")),
                    "js" | "mjs" | "cjs" => Some(format!("node {path}")),
                    "ps1" | "bat" | "cmd" => Some(format!("& {path}")),
                    "go" if go_package_run(file, root)? => Some("go run .".to_owned()),
                    "go" => Some(format!("go run {path}")),
                    "html" | "htm" => Some(format!("Start-Process {path}")),
                    // プロジェクトに属さない Rust のファイルは、一時フォルダーにコンパイルする。
                    "rs" if cargo.is_none() => Some(format!(
                        "& {{ $exe = Join-Path ([IO.Path]::GetTempPath()) ('rustcode-run-' + [Guid]::NewGuid().ToString('N') + '.exe'); \
                         $code = 1; try {{ $global:LASTEXITCODE = 1; rustc{crate_name} {path} -o $exe; \
                         $code = $LASTEXITCODE; if ($code -eq 0) {{ $global:LASTEXITCODE = 1; & $exe; $code = $LASTEXITCODE }} }} \
                         catch {{ Write-Error $_ -ErrorAction Continue; $code = 1 }} \
                         finally {{ Remove-Item -LiteralPath $exe -ErrorAction SilentlyContinue }}; exit $code }}", crate_name = crate_name_arg(file)
                    )),
                    _ => None,
                };
                if let Some(command) = command {
                    return Ok(in_dir(dir, &command));
                }
            }
            project("cargo run", "npm start", "go run .")?
                .ok_or_else(|| t("Open a runnable file (.py, .js, .ps1, .rs, etc.)").into_owned())
        }
    }
}

// POSIX の実行タブは /bin/sh を使う。PTY が制御キーと解釈するパスは入力しない。
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn posix_path(path: &Path) -> Result<String, String> {
    let path = path.to_str().filter(|p| p.starts_with('/') && !p.chars().any(char::is_control))
        .ok_or_else(|| t("This path cannot be entered in the terminal").into_owned())?;
    Ok(format!("'{}'", path.replace('\'', "'\\''")))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn command_line(kind: RunKind, file: Option<&Path>, root: Option<&Path>) -> Result<String, String> {
    let cargo = find_upward("Cargo.toml", file, root);
    let in_dir = |dir: &Path, command: &str| {
        Ok(format!("CDPATH='' cd -- {} && {command}", posix_path(dir)?))
    };
    let project = |cargo_command: &str, npm_command: &str, go_command: &str| {
        nearest_project(file, root).map(|project| project.map(|(kind, dir)| {
            in_dir(&dir, match kind {
                ProjectKind::Cargo => cargo_command,
                ProjectKind::Npm => npm_command,
                ProjectKind::Go => go_command,
            })
        }))
    };
    match kind {
        RunKind::Build => project("cargo build", "npm run build", "go build ./...")?
            .unwrap_or_else(|| Err(t("No buildable project (such as Cargo.toml) was found").into_owned())),
        RunKind::Test => project("cargo test", "npm test", "go test ./...")?
            .unwrap_or_else(|| Err(t("No testable project (such as Cargo.toml) was found").into_owned())),
        RunKind::Active => {
            if let Some(file) = file {
                let extension = file.extension().and_then(|ext| ext.to_str()).unwrap_or_default().to_ascii_lowercase();
                if runnable(&extension) && (extension != "rs" || cargo.is_none()) {
                    let path = posix_path(file)?;
                    let command = match extension.as_str() {
                        "py" | "pyw" => format!("python3 {path}"),
                        "js" | "mjs" | "cjs" => format!("node {path}"),
                        // Let the kernel honor the shebang of an executable script. Keep the
                        // documented /bin/sh fallback for ordinary, non-executable source files.
                        "sh" => format!("if [ -x {path} ]; then {path}; else /bin/sh {path}; fi"),
                        "go" if go_package_run(file, root)? => "go run .".to_owned(),
                        "go" => format!("go run {path}"),
                        "html" | "htm" => if cfg!(target_os = "macos") { format!("/usr/bin/open {path}") } else { format!("xdg-open {path}") },
                        // 一時ディレクトリ内の、このコマンドだけが作る実行ファイルを片付ける。
                        // 終了・中断は subshell 内で処理して、実行タブ自体は使い回す。
                        "rs" => format!(
                            r#"( d=''; trap 'if [ -n "$d" ]; then rm -f -- "$d/run"; rmdir -- "$d"; fi' 0; trap 'exit 129' HUP; trap 'exit 130' INT; trap 'exit 143' TERM; d=$(umask 077; mktemp -d -- "${{TMPDIR:-/tmp}}/rustcode-run.XXXXXXXX") && rustc{crate_name} {path} -o "$d/run" && "$d/run" )"#, crate_name = crate_name_arg(file)
                        ),
                        _ => unreachable!(),
                    };
                    return in_dir(file.parent().unwrap_or(file), &command);
                }
            }
            project("cargo run", "npm start", "go run .")?
                .unwrap_or_else(|| Err(t("Open a runnable file (.py, .js, .sh, .rs, etc.)").into_owned()))
        }
    }
}

impl App {
    pub(crate) fn run_project(&mut self, kind: RunKind) {
        let file = self.active_path().map(Path::to_path_buf);
        let line = match command_line(kind, file.as_deref(), self.explorer.root()) {
            Ok(line) => line,
            Err(message) => {
                self.notify(message);
                return;
            }
        };
        // 保存してから実行する(無題のものは、保存先を聞かずに残す。削除されたファイルは作り直さない)。
        let dirty: Vec<u64> = self
            .docs
            .iter()
            .filter(|d| d.path.as_deref().is_some_and(Path::is_file) && d.is_dirty())
            .map(|d| d.id)
            .collect();
        for id in dirty {
            let Some(i) = self.index_of(id) else { continue };
            if !self.save(i, false, false) {
                // 外で変更されたなどで保存できないときは、古い内容を実行しない。
                return;
            }
        }
        // Saving or an outside change may have removed the selected file or
        // changed the nearest manifest. Never execute a newly selected project.
        match command_line(kind, file.as_deref(), self.explorer.root()) {
            Ok(after_save) if after_save == line => {}
            Ok(_) => {
                self.notify(t("Open a project").into_owned());
                return;
            }
            Err(message) => {
                self.notify(message);
                return;
            }
        }
        self.bottom_open = true;
        self.bottom_tab = BottomTab::Terminal;
        self.terminal.run_line(line);
    }
}

#[cfg(all(test, not(any(target_os = "linux", target_os = "macos"))))]
mod tests {
    use super::*;

    #[test]
    fn quoting_neutralizes_every_single_quote_form() {
        assert_eq!(quote("a b"), "'a b'");
        assert_eq!(quote("it's"), "'it''s'");
        assert_eq!(quote("x\u{2019};calc;\u{2018}"), "'x\u{2019}\u{2019};calc;\u{2018}\u{2018}'");
    }

    #[test]
    fn picks_a_command_from_the_file_and_project() {
        let dir = std::env::temp_dir().join(format!("rustcode-run-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("crate").join("src")).unwrap();
        std::fs::write(dir.join("crate").join("Cargo.toml"), "").unwrap();
        let rs = dir.join("crate").join("src").join("main.rs");

        let line = command_line(RunKind::Active, Some(&rs), Some(&dir)).unwrap();
        assert!(line.ends_with("; cargo run") && line.contains("crate'"), "{line}");
        assert!(command_line(RunKind::Test, Some(&rs), Some(&dir)).unwrap().ends_with("cargo test"));
        // ルートにはないので、ファイルがなければビルドできない。
        assert!(command_line(RunKind::Build, None, Some(&dir)).is_err());

        let script = dir.join("テスト.py");
        let line = command_line(RunKind::Active, Some(&script), Some(&dir)).unwrap();
        assert!(line.contains("python '") && line.contains("テスト.py'"), "{line}");
        let single = dir.join("one.rs");
        let line = command_line(RunKind::Active, Some(&single), Some(&dir)).unwrap();
        assert!(line.contains("rustc ") && line.contains("[Guid]::NewGuid()"), "{line}");
        assert!(line.contains("-o $exe;"), "{line}");
        assert!(line.contains("$code = $LASTEXITCODE; if ($code -eq 0) { $global:LASTEXITCODE = 1; & $exe; $code = $LASTEXITCODE }"), "{line}");
        assert!(line.contains("exit $code"), "{line}");
        assert!(line.contains("-ErrorAction Stop;"), "{line}");
        assert!(line.contains("finally { Remove-Item -LiteralPath $exe"), "{line}");
        assert!(command_line(RunKind::Active, Some(&dir.join("memo.txt")), Some(&dir)).is_err());
        assert!(command_line(RunKind::Active, None, None).is_err());
        // 実行ボタンを出す拡張子は、どれも実行できる。
        for extension in ["rs", "py", "pyw", "js", "mjs", "cjs", "ps1", "bat", "cmd", "go", "html", "htm"] {
            let file = dir.join(format!("a.{extension}"));
            assert!(runnable(extension) && command_line(RunKind::Active, Some(&file), None).is_ok(), "{extension}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod posix_tests {
    use super::*;

    #[test]
    fn quotes_a_utf8_filename_and_rejects_pty_controls() {
        assert_eq!(posix_path(Path::new("/tmp/a' 日本.sh")).unwrap(), "'/tmp/a'\\'' 日本.sh'");
        assert!(posix_path(Path::new("/tmp/a\r.sh")).is_err());
        assert!(posix_path(Path::new("/tmp/a\x1b.sh")).is_err());
        assert!(posix_path(Path::new("relative.sh")).is_err());
    }

    #[test]
    fn selects_commands_for_the_posix_runner() {
        let line = command_line(RunKind::Active, Some(Path::new("/tmp/テスト's.sh")), None).unwrap();
        let quoted = posix_path(Path::new("/tmp/テスト's.sh")).unwrap();
        assert_eq!(line, format!("CDPATH='' cd -- '/tmp' && if [ -x {quoted} ]; then {quoted}; else /bin/sh {quoted}; fi"));
        let line = command_line(RunKind::Active, Some(Path::new("/not-a-project/one.rs")), None).unwrap();
        assert!(line.contains("mktemp -d --"));
        assert!(line.contains("rm -f -- \"$d/run\"; rmdir -- \"$d\""));
        assert!(!runnable("bat") && !runnable("ps1"));
    }
}

#[cfg(test)]
#[test]
fn standalone_rust_names_with_whitespace_get_a_valid_crate_name() {
    assert_eq!(crate_name_arg(Path::new("a.rs")), "");
    assert_eq!(crate_name_arg(Path::new("hello-world.rs")), "");
    assert_eq!(crate_name_arg(Path::new("test 1.rs")), " --crate-name rustcode_run");
    assert_eq!(crate_name_arg(Path::new("main (copy).rs")), " --crate-name rustcode_run");
}

#[cfg(test)]
mod project_selection_tests {
    use super::*;

    fn write(root: &Path, relative: &str, contents: &str) -> PathBuf {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, contents).unwrap();
        path
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn in_dir(dir: &Path, command: &str) -> String {
        format!("CDPATH='' cd -- {} && {command}", posix_path(dir).unwrap())
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fn in_dir(dir: &Path, command: &str) -> String {
        format!("Set-Location -LiteralPath {} -ErrorAction Stop; {command}", quote(&dir.to_string_lossy()))
    }

    #[test]
    fn active_go_runs_the_selected_module_package() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(root, "Cargo.toml", "[package]\nname = \"outer\"\nversion = \"0.1.0\"");
        write(root, "service/go.mod", "module example.test/service\ngo 1.22\n");
        let module_main = write(root, "service/main.go", "package main\nfunc main() { println(answer()) }");
        write(root, "service/helper.go", "package main\nfunc answer() int { return 42 }");
        let nested = write(root, "service/cmd/日本 語/main.go", "package main\nfunc main() { println(answer()) }");
        write(root, "service/cmd/日本 語/helper.go", "package main\nfunc answer() int { return 7 }");
        let nonmain = write(root, "service/lib/lib.go", "package lib");
        for file in [module_main, nested, nonmain] {
            assert_eq!(command_line(RunKind::Active, Some(&file), Some(root)).unwrap(), in_dir(file.parent().unwrap(), "go run ."));
        }
        let test = write(root, "service/main_test.go", "package main");
        assert!(command_line(RunKind::Active, Some(&test), Some(root)).is_err());
        let absent = root.join("service/absent.go");
        assert!(command_line(RunKind::Active, Some(&absent), Some(root)).is_err());
        let standalone = write(root, "standalone/one.go", "package main\nfunc main() {}");
        let expected = {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            { format!("go run {}", posix_path(&standalone).unwrap()) }
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            { format!("go run {}", quote(&standalone.to_string_lossy())) }
        };
        assert_eq!(command_line(RunKind::Active, Some(&standalone), Some(root)).unwrap(), in_dir(standalone.parent().unwrap(), &expected));
        assert!(command_line(RunKind::Active, Some(&root.join("service/cmd/日本 語/main.go")), Some(&root.join("service/cmd"))).is_err());
        write(root, "standalone/go.work", "go 1.22\n");
        assert!(command_line(RunKind::Active, Some(&standalone), Some(root)).is_err());
    }

    #[test]
    fn active_go_rejects_excluded_or_uncertain_selected_package_files() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(root, "go.mod", "module example.test/controls");
        let ordinary = write(root, "main.go", "package main\nfunc main() {}");
        let ordinary_helper = write(root, "my_helper.go", "/* copyright */\n// ordinary comment\npackage main\n");
        let tagged = write(root, "tool.go", "//go:build tools\n\npackage main");
        let legacy = write(root, "legacy.go", "// +build tools\n\npackage main");
        let foreign = write(root, "main_windows_amd64.go", "package main");
        let host_too = write(root, "platform_linux.go", "package main");
        let hidden = write(root, "_ignored.go", "package main");
        let no_header = write(root, "unknown.go", "/* not closed");
        let long = write(root, "long.go", &format!("//{}\npackage main", "x".repeat(64 * 1024)));
        for file in [tagged, legacy, foreign, host_too, hidden, no_header, long] {
            assert!(command_line(RunKind::Active, Some(&file), Some(root)).is_err(), "{file:?}");
        }
        for file in [ordinary, ordinary_helper] {
            assert_eq!(command_line(RunKind::Active, Some(&file), Some(root)).unwrap(), in_dir(root, "go run ."));
        }
    }

    #[test]
    fn build_and_test_use_nearest_project_not_language_priority() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(root, "Cargo.toml", "");
        let rust = write(root, "src/main.rs", "fn main() {}");
        write(root, "web/package.json", "{}");
        let js = write(root, "web/src/main.js", "");
        write(root, "service/go.mod", "module example.test/service");
        let go = write(root, "service/cmd/main.go", "package main");
        for (file, dir, build, test) in [
            (rust, root.to_path_buf(), "cargo build", "cargo test"),
            (js, root.join("web"), "npm run build", "npm test"),
            (go, root.join("service"), "go build ./...", "go test ./..."),
        ] {
            assert_eq!(command_line(RunKind::Build, Some(&file), Some(root)).unwrap(), in_dir(&dir, build));
            assert_eq!(command_line(RunKind::Test, Some(&file), Some(root)).unwrap(), in_dir(&dir, test));
        }
        write(root, "web/native/Cargo.toml", "");
        let inner = write(root, "web/native/src/lib.rs", "");
        assert_eq!(command_line(RunKind::Build, Some(&inner), Some(root)).unwrap(), in_dir(&root.join("web/native"), "cargo build"));
        let readme = write(root, "web/README.md", "");
        assert_eq!(command_line(RunKind::Build, Some(&readme), Some(root)).unwrap(), in_dir(&root.join("web"), "npm run build"));
        assert_eq!(command_line(RunKind::Build, None, Some(root)).unwrap(), in_dir(root, "cargo build"));
        assert_eq!(command_line(RunKind::Active, None, Some(root)).unwrap(), in_dir(root, "cargo run"));
        let python = write(root, "web/script.py", "print(1)");
        assert!(command_line(RunKind::Active, Some(&python), Some(root)).unwrap().contains("python"));
        let js = write(root, "web/src/main.js", "");
        assert!(command_line(RunKind::Active, Some(&js), Some(root)).unwrap().contains("node "));
        // A Rust source under a closer npm project with an outer Cargo
        // manifest is ambiguous; do not choose either project automatically.
        let conflicting = write(root, "web/src/other.rs", "");
        assert!(command_line(RunKind::Build, Some(&conflicting), Some(root)).is_err());
        assert!(command_line(RunKind::Active, Some(&conflicting), Some(root)).is_err());
    }

    #[test]
    fn mixed_same_directory_matches_language_and_never_falls_back_to_unrelated_root() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("workspace");
        write(&root, "Cargo.toml", "");
        write(&root, "package.json", "{}");
        write(&root, "go.mod", "module example.test/mixed");
        let rs = write(&root, "main.rs", "fn main() {}");
        let js = write(&root, "main.js", "");
        let go = write(&root, "main.go", "package main");
        let md = write(&root, "README.md", "");
        for (file, command) in [(rs, "cargo build"), (js, "npm run build"), (go, "go build ./...")] {
            assert_eq!(command_line(RunKind::Build, Some(&file), Some(&root)).unwrap(), in_dir(&root, command));
        }
        assert!(command_line(RunKind::Build, Some(&md), Some(&root)).is_err());
        assert!(command_line(RunKind::Test, None, Some(&root)).is_err());
        let unrelated = write(tmp.path(), "outside/README.md", "");
        assert!(command_line(RunKind::Build, Some(&unrelated), Some(&root)).is_err());
        assert!(command_line(RunKind::Active, Some(&unrelated), Some(&root)).is_err());
        write(tmp.path(), "outside/package.json", "{}");
        assert_eq!(command_line(RunKind::Build, Some(&unrelated), Some(&root)).unwrap(), in_dir(&tmp.path().join("outside"), "npm run build"));
    }
}
