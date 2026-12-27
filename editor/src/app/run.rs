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

/// `file` のフォルダーから上へ(`root` の中なら `root` まで)`name` を探す。
fn find_upward(name: &str, file: Option<&Path>, root: Option<&Path>) -> Option<PathBuf> {
    if let Some(file) = file {
        use crate::plugin::inside;
        // Windows では、大文字と小文字が違っても同じ場所。
        let top = root.filter(|r| inside(file, r));
        for dir in file.ancestors().skip(1) {
            if dir.join(name).is_file() {
                return Some(dir.to_path_buf());
            }
            if top.is_some_and(|r| inside(dir, r) && inside(r, dir)) {
                break;
            }
        }
    }
    root.filter(|r| r.join(name).is_file()).map(Path::to_path_buf)
}

/// ターミナルに入力する 1 行を作る。
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) fn command_line(kind: RunKind, file: Option<&Path>, root: Option<&Path>) -> Result<String, String> {
    let cargo = find_upward("Cargo.toml", file, root);
    let npm = find_upward("package.json", file, root);
    let go = find_upward("go.mod", file, root);
    let in_dir = |dir: &Path, command: &str| {
        format!("Set-Location -LiteralPath {} -ErrorAction Stop; {command}", quote(&dir.to_string_lossy()))
    };
    let project = |cargo_command: &str, npm_command: &str, go_command: &str| {
        cargo
            .as_deref()
            .map(|d| in_dir(d, cargo_command))
            .or_else(|| npm.as_deref().map(|d| in_dir(d, npm_command)))
            .or_else(|| go.as_deref().map(|d| in_dir(d, go_command)))
    };
    match kind {
        RunKind::Build => project("cargo build", "npm run build", "go build ./...")
            .ok_or_else(|| t("No buildable project (such as Cargo.toml) was found").into_owned()),
        RunKind::Test => project("cargo test", "npm test", "go test ./...")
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
            project("cargo run", "npm start", "go run .")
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
    let npm = find_upward("package.json", file, root);
    let go = find_upward("go.mod", file, root);
    let in_dir = |dir: &Path, command: &str| {
        Ok(format!("CDPATH='' cd -- {} && {command}", posix_path(dir)?))
    };
    let project = |cargo_command: &str, npm_command: &str, go_command: &str| {
        cargo.as_deref().map(|d| in_dir(d, cargo_command))
            .or_else(|| npm.as_deref().map(|d| in_dir(d, npm_command)))
            .or_else(|| go.as_deref().map(|d| in_dir(d, go_command)))
    };
    match kind {
        RunKind::Build => project("cargo build", "npm run build", "go build ./...")
            .unwrap_or_else(|| Err(t("No buildable project (such as Cargo.toml) was found").into_owned())),
        RunKind::Test => project("cargo test", "npm test", "go test ./...")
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
            project("cargo run", "npm start", "go run .")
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
