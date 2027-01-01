//! 疑似コンソール(ConPTY)上のシェル 1 つ分(egui に依存しない部分)。
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
use std::io::{Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
use std::sync::Condvar;

use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
use portable_pty::ChildKiller;
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "session/linux.rs"]
mod posix;


const SCROLLBACK_LINES: usize = 3000;

pub type Parser = vt100::Parser<Responder>;

/// 端末への問い合わせに対する返事をためる。
#[derive(Default)]
pub struct Responder {
    replies: Vec<u8>,
}

impl vt100::Callbacks for Responder {
    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        i1: Option<u8>,
        _i2: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        let first = params.first().and_then(|p| p.first()).copied().unwrap_or(0);
        match (c, i1, first) {
            // カーソル位置の問い合わせ。ConPTY は起動時に返事を待つ。
            ('n', None | Some(b'?'), 6) => {
                let (row, col) = screen.cursor_position();
                let col = col.min(screen.size().1.saturating_sub(1));
                let mark = if i1.is_some() { "?" } else { "" };
                let reply = format!("\x1b[{mark}{};{}R", row + 1, col + 1);
                self.replies.extend_from_slice(reply.as_bytes());
            }
            ('n', None, 5) => self.replies.extend_from_slice(b"\x1b[0n"),
            // 端末の種類の問い合わせ。
            ('c', None, 0) => self.replies.extend_from_slice(b"\x1b[?1;2c"),
            ('c', Some(b'>'), 0) => self.replies.extend_from_slice(b"\x1b[>0;10;1c"),
            _ => {}
        }
    }
}

pub fn new_parser(rows: u16, cols: u16) -> Parser {
    vt100::Parser::new_with_callbacks(rows, cols, SCROLLBACK_LINES, Responder::default())
}

/// 出力を解釈して、シェルへ返すべきバイト列を返す。
pub fn feed(parser: &mut Parser, bytes: &[u8]) -> Vec<u8> {
    // vt100 が想定外の入力で panic しても、画面を作り直して続ける。
    if catch_unwind(AssertUnwindSafe(|| parser.process(bytes))).is_err() {
        let (rows, cols) = parser.screen().size();
        *parser = new_parser(rows, cols);
    }
    std::mem::take(&mut parser.callbacks_mut().replies)
}

/// 画面の大きさを変える。行が減るときは、カーソル行が残るように上へ送る
/// (ConPTY は自分では描き直さないので、同じ動きをする必要がある)。
pub fn resize_screen(parser: &mut Parser, rows: u16, cols: u16) {
    // Reflow the rendered grid directly, with no replay or injected control
    // sequences (a PTY escape/UTF-8 sequence may be in flight).
    parser.screen_mut().set_size(rows, cols);
}
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 親から「Ctrl+C を無視する」設定を引き継いでいると、子のシェルでも Ctrl+C が
/// 効かなくなるので、起動前に通常の状態へ戻す。
#[cfg(windows)]
fn restore_ctrl_c() {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn SetConsoleCtrlHandler(
                handler: Option<unsafe extern "system" fn(u32) -> i32>,
                add: i32,
            ) -> i32;
        }
        // SAFETY: ハンドラーに NULL、add に FALSE を渡すのは、属性を解除するだけの呼び出し。
        unsafe { SetConsoleCtrlHandler(None, 0) };
    }
}

/// 起動するシェル。
pub fn shell_command(cwd: Option<&Path>, runner: bool) -> CommandBuilder {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let mut command = posix::shell(runner);
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let mut command = {
        let _ = runner;
        let mut command = CommandBuilder::new("powershell.exe");
        command.arg("-NoLogo");
        command
    };
    if let Some(cwd) = cwd.filter(|p| p.is_dir()) {
        command.cwd(cwd);
    }
    command.env("TERM_PROGRAM", "RustCode");
    command.env("COLORTERM", "truecolor");
    #[cfg(windows)]
    add_bundled_toolchain(&mut command, &crate::paths::app_root());
    command
}

/// A runner invokes one command in a new shell, never as terminal input.
pub fn runner_command(cwd: Option<&Path>, line: String) -> CommandBuilder {
    let mut command = shell_command(cwd, true);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    command.arg("-c");
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    command.arg("-Command");
    command.arg(line);
    command
}

/// PATH に cargo がなければ、アプリと同じ場所にある Rust の環境を使えるようにする。
#[cfg(windows)]
fn add_bundled_toolchain(command: &mut CommandBuilder, app_root: &Path) {
    // portable-pty's Windows command builder reconstructs its environment
    // from the registry. Preserve the launching shell's actual environment
    // before looking for an optional bundled toolchain.
    let inherited_path = std::env::var_os("PATH");
    if let Some(path) = &inherited_path {
        command.env("PATH", path);
    }
    for key in ["RUSTUP_HOME", "CARGO_HOME"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    let path = inherited_path.unwrap_or_default();
    if std::env::split_paths(&path).any(|dir| dir.join("cargo.exe").is_file()) {
        return;
    }
    let rustup = app_root.join("rustup");
    let bin = rustup.join("toolchains\\stable-x86_64-pc-windows-msvc\\bin");
    if !bin.join("cargo.exe").is_file() {
        return;
    }
    if let Ok(joined) = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&path))) {
        command.env("PATH", joined);
    }
    command.env("RUSTUP_HOME", rustup);
    if std::env::var_os("CARGO_HOME").is_none() {
        command.env("CARGO_HOME", app_root.join("cargo"));
    }
}

pub fn shell_label() -> &'static str {
    if cfg!(any(target_os = "linux", target_os = "macos")) { "Shell" } else { "PowerShell" }
}

pub struct Session {
    parser: Arc<Mutex<Parser>>,
    input: Sender<Vec<u8>>,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    master: Option<Box<dyn MasterPty + Send>>,
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    master: Arc<Mutex<Option<Box<dyn MasterPty + Send>>>>,
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    drained: Arc<(Mutex<bool>, Condvar)>,
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    killer: Box<dyn ChildKiller + Send + Sync>,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    control: Option<posix::Control>,
    exit: Arc<Mutex<Option<u32>>>,
    size: (u16, u16),
}

impl Session {
    /// `wake` は画面や状態が変わったときに別スレッドから呼ばれる。
    pub fn spawn(
        command: CommandBuilder,
        rows: u16,
        cols: u16,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self, String> {
        let text = |e: &dyn std::fmt::Display| e.to_string();
        let size = PtySize { rows, cols, pixel_width: 0, pixel_height: 0 };
        let pair = native_pty_system().openpty(size).map_err(|e| text(&e))?;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let fd = posix::nonblocking(pair.master.as_ref()).map_err(|e| text(&e))?;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let (control, listener) = posix::control().map_err(|e| text(&e))?;
        let reader = pair.master.try_clone_reader().map_err(|e| text(&e))?;
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let writer = pair.master.take_writer().map_err(|e| text(&e))?;
        #[cfg(windows)]
        restore_ctrl_c();
        let child = pair.slave.spawn_command(command).map_err(|e| text(&e))?;
        drop(pair.slave);

        let parser = Arc::new(Mutex::new(new_parser(rows, cols)));
        let exit = Arc::new(Mutex::new(None));
        let wake = Arc::new(wake);
        let (input, queue) = channel::<Vec<u8>>();

        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            let worker = posix::Worker {
                reader, child, queue, parser: parser.clone(), exit: exit.clone(),
                closing: control.closing(), fd, listener,
            };
            std::thread::spawn(move || worker.run(wake.as_ref()));
            Ok(Self { parser, input, master: Some(pair.master), exit, control: Some(control), size: (rows, cols) })
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            let (mut reader, mut writer, mut child) = (reader, writer, child);
            let killer = child.clone_killer();
            let master = Arc::new(Mutex::new(Some(pair.master)));
            let drained = Arc::new((Mutex::new(false), Condvar::new()));

            // 書き込みはパイプが詰まると止まるので、専用のスレッドで行う。
            std::thread::spawn(move || {
                for bytes in queue {
                    if writer.write_all(&bytes).and_then(|()| writer.flush()).is_err() {
                        break;
                    }
                }
            });

            let (shared, replies, notify) = (parser.clone(), input.clone(), wake.clone());
            let reader_drained = drained.clone();
            std::thread::spawn(move || {
                let mut buffer = [0u8; 8192];
                loop {
                    match reader.read(&mut buffer) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            let reply = feed(&mut lock(&shared), &buffer[..n]);
                            if !reply.is_empty() {
                                let _ = replies.send(reply);
                            }
                            notify();
                        }
                    }
                }
                // Parser updates precede completion publication.
                *lock(&reader_drained.0) = true;
                reader_drained.1.notify_all();
                notify();
            });

            let status = exit.clone();
            let exit_master = master.clone();
            let exit_drained = drained.clone();
            std::thread::spawn(move || {
                let code = child.wait().map_or(1, |s| s.exit_code());
                // ConPTY may not close its output pipe until the master is
                // closed. Close off-thread with the reader still draining.
                // Never hold the master mutex while ClosePseudoConsole runs.
                close_master(&exit_master);
                // A descendant may keep the output pipe active indefinitely.
                // Publish the exit within a bounded interval, but don't
                // recycle the old tab until the reader has actually finished.
                wait_for_drain(&exit_drained, std::time::Duration::from_secs(2));
                *lock(&status) = Some(code);
                wake();
            });

            Ok(Self { parser, input, master, drained, killer, exit, size: (rows, cols) })
        }
    }

    pub fn send(&self, bytes: impl Into<Vec<u8>>) {
        let _ = self.input.send(bytes.into());
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if let Some(control) = &self.control {
            control.wake();
        }
    }

    pub fn parser(&self) -> MutexGuard<'_, Parser> {
        lock(&self.parser)
    }

    pub fn size(&self) -> (u16, u16) {
        self.size
    }

    pub fn resize(&mut self, rows: u16, cols: u16) {
        if self.size == (rows, cols) {
            return;
        }
        self.size = (rows, cols);
        resize_screen(&mut lock(&self.parser), rows, cols);
        // シェルの終了直後などは失敗するが、画面側の大きさは合わせてある。
        let size = PtySize { rows, cols, pixel_width: 0, pixel_height: 0 };
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if let Some(master) = &self.master {
            let _ = master.resize(size);
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        if let Some(master) = lock(&self.master).as_ref() {
            let _ = master.resize(size);
        }
    }

    /// シェルが終了していれば終了コード。
    pub fn exit_code(&self) -> Option<u32> {
        *lock(&self.exit)
    }

    /// Only recycle an exited runner after its parser no longer receives bytes.
    pub fn can_reuse(&self) -> bool {
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        { self.exit_code().is_some() && *lock(&self.drained.0) }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        { self.exit_code().is_some() }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        if self.exit_code().is_none() {
            let _ = self.killer.kill();
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            drop(self.master.take());
            if let Some(control) = &self.control {
                control.close();
            }
        }
        // ClosePseudoConsole は出力が読み切られるまで戻らないことがあるので、UI では待たない。
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        close_master(&self.master);
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn close_master(master: &Mutex<Option<Box<dyn MasterPty + Send>>>) {
    let owned = lock(master).take();
    if let Some(master) = owned {
        std::thread::spawn(move || drop(master));
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn wait_for_drain(drained: &(Mutex<bool>, Condvar), timeout: std::time::Duration) {
    drop(drained.1.wait_timeout_while(lock(&drained.0), timeout, |done| !*done)
        .unwrap_or_else(PoisonError::into_inner));
}

#[cfg(test)]
impl Session {
    /// 疑似コンソールを起動せず、プロンプトを表示した状態の画面を使う。
    pub(super) fn idle_for_test() -> Self {
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        #[derive(Debug)]
        struct NoChild;
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        impl ChildKiller for NoChild {
            fn kill(&mut self) -> std::io::Result<()> {
                Ok(())
            }

            fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
                Box::new(NoChild)
            }
        }

        let size = (24, 80);
        let mut parser = new_parser(size.0, size.1);
        feed(&mut parser, b"PS > ");
        Self {
            parser: Arc::new(Mutex::new(parser)),
            input: channel().0,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            master: None,
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            master: Arc::new(Mutex::new(None)),
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            drained: Arc::new((Mutex::new(true), Condvar::new())),
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            killer: Box::new(NoChild),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            control: None,
            exit: Arc::new(Mutex::new(None)),
            size,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn runner_is_a_single_command_argument() {
        let line = "echo hello; echo world";
        let command = runner_command(None, line.to_owned());
        let args = command.get_argv();
        assert_eq!(args[args.len() - 1], line);
        assert_eq!(args[args.len() - 2], if cfg!(windows) { "-Command" } else { "-c" });
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn posix_login_flags_are_only_for_known_macos_interactive_shells() {
        use std::path::PathBuf;
        for shell in ["/bin/zsh", "/bin/bash", "/bin/sh", "/bin/ksh", "/bin/csh", "/bin/tcsh", "/opt/homebrew/bin/fish"] {
            let command = posix::shell_for_path(PathBuf::from(shell), false);
            let argv = command.get_argv();
            assert_eq!(argv[0], shell);
            if cfg!(target_os = "macos") {
                assert_eq!(argv.len(), 2);
                assert_eq!(argv[1], "-l");
            } else {
                assert_eq!(argv.len(), 1);
            }
        }
        let custom = posix::shell_for_path(PathBuf::from("/path/to/custom-shell"), false);
        assert_eq!(custom.get_argv().len(), 1);
        let runner = runner_command(None, "printf hello".into());
        assert_eq!(runner.get_argv(), &["/bin/sh", "-c", "printf hello"].map(std::ffi::OsString::from));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_interactive_zsh_reads_login_profile_but_runner_does_not() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join(".zprofile"),
            "export RUSTCODE_TEST_LOGIN_PROFILE=loaded\nprintf 'RC-LOGIN-PROFILE-READY\\n'\n").unwrap();
        std::fs::write(home.path().join(".zshrc"),
            "PS1='RC-ZSH> '\nprintf 'RC-INTERACTIVE-READY\\n'\n").unwrap();
        let mut command = posix::shell_for_path("/bin/zsh".into(), false);
        command.env("HOME", home.path());
        command.env("ZDOTDIR", home.path());
        command.env_remove("RUSTCODE_TEST_LOGIN_PROFILE");
        let session = Session::spawn(command, 20, 100, || {}).expect("isolated login zsh");
        wait_for(&session, "login profile", |s| screen_contains(s, "RC-LOGIN-PROFILE-READY"));
        wait_for(&session, "interactive profile", |s| screen_contains(s, "RC-INTERACTIVE-READY"));
        session.send("printf 'RC-%s\\n' \"$RUSTCODE_TEST_LOGIN_PROFILE\"\r".as_bytes());
        wait_for(&session, "login environment", |s| screen_contains(s, "RC-loaded"));
        session.send("exit 0\r".as_bytes());
        wait_for(&session, "login zsh exit", |s| s.exit_code().is_some());
        assert_eq!(session.exit_code(), Some(0));

        let mut command = runner_command(None,
            "test -z \"${RUSTCODE_TEST_LOGIN_PROFILE-}\" && printf 'RC-RUNNER-NO-PROFILE\\n'".into());
        command.env("HOME", home.path());
        command.env("ZDOTDIR", home.path());
        command.env_remove("RUSTCODE_TEST_LOGIN_PROFILE");
        let runner = Session::spawn(command, 20, 100, || {}).expect("isolated non-login runner");
        wait_for(&runner, "runner exit", |s| s.exit_code().is_some());
        wait_for(&runner, "runner drain", Session::can_reuse);
        assert_eq!(runner.exit_code(), Some(0));
        assert!(screen_contains(&runner, "RC-RUNNER-NO-PROFILE"));
        assert!(!screen_contains(&runner, "RC-LOGIN-PROFILE-READY"));
    }

    #[cfg(windows)]
    #[test]
    fn terminal_keeps_parent_path_even_without_a_bundled_toolchain() {
        if let Some(path) = std::env::var_os("PATH") {
            let command = shell_command(None, false);
            let actual: Vec<_> = std::env::split_paths(command.get_env("PATH").unwrap()).collect();
            let inherited: Vec<_> = std::env::split_paths(&path).collect();
            assert!(actual.ends_with(&inherited));
        }
    }

    #[test]
    fn insert_counts_respect_row_and_scroll_margins() {
        let mut parser = vt100::Parser::new(4, 5, 10);
        parser.process(b"top\r\nabc\r\nDEF\r\nend\x1b[2;3r\x1b[1;1H\x1b[100L");
        assert_eq!(parser.screen().contents(), "top\nabc\nDEF\nend");
        parser.process(b"\x1b[2;2H\x1b[100@");
        assert_eq!(parser.screen().contents(), "top\na\nDEF\nend");
        parser.process(b"\x1b[100L");
        assert_eq!(parser.screen().contents(), "top\n\n\nend");
        parser.process(b"\x1b[100T");
        assert_eq!(parser.screen().contents(), "top\n\n\nend");
    }

    #[test]
    fn insertion_does_not_leave_half_of_a_wide_cell() {
        let mut parser = vt100::Parser::new(2, 5, 10);
        parser.process("日ab\x1b[1;2H\x1b[2@".as_bytes());
        for col in 0..5 {
            let cell = parser.screen().cell(0, col).unwrap();
            if cell.is_wide() {
                assert!(col < 4 && parser.screen().cell(0, col + 1).unwrap().is_wide_continuation());
            }
            if cell.is_wide_continuation() {
                assert!(col > 0 && parser.screen().cell(0, col - 1).unwrap().is_wide());
            }
        }
    }

    #[test]
    fn ed3_clears_only_history_and_ed2_keeps_it() {
        let mut parser = vt100::Parser::new(2, 10, 10);
        parser.process(b"a\r\nb\r\nc\x1b[2J");
        parser.screen_mut().set_scrollback(usize::MAX);
        assert_eq!(parser.screen().scrollback(), 1);
        parser.screen_mut().set_scrollback(0);
        parser.process(b"\x1b[1;1Hlive");
        let revision = parser.screen().selection_revision();
        let before = parser.screen().contents();
        parser.process(b"\x1b[3J");
        parser.screen_mut().set_scrollback(usize::MAX);
        assert_eq!(parser.screen().scrollback(), 0);
        assert_eq!(parser.screen().contents(), before);
        assert_ne!(parser.screen().selection_revision(), revision);
    }

    #[test]
    fn replies_to_cursor_and_device_queries() {
        let mut parser = new_parser(24, 80);
        assert_eq!(feed(&mut parser, b"\x1b[6n"), b"\x1b[1;1R");
        assert_eq!(feed(&mut parser, "ab\r\n日本\x1b[6n".as_bytes()), b"\x1b[2;5R");
        assert_eq!(feed(&mut parser, b"\x1b[5n\x1b[c"), b"\x1b[0n\x1b[?1;2c");
        assert!(feed(&mut parser, b"plain text").is_empty());
    }

    #[test]
    fn shrinking_keeps_the_cursor_line() {
        let mut parser = new_parser(10, 20);
        for i in 0..9 {
            feed(&mut parser, format!("line{i}\r\n").as_bytes());
        }
        feed(&mut parser, b"prompt>");
        resize_screen(&mut parser, 4, 20);
        assert_eq!(parser.screen().cursor_position(), (3, 7));
        assert_eq!(parser.screen().contents(), "line6\nline7\nline8\nprompt>");
        // 押し出された行はスクロールバックに残る。
        parser.screen_mut().set_scrollback(usize::MAX);
        assert_eq!(parser.screen().scrollback(), 6);
        parser.screen_mut().set_scrollback(0);
        resize_screen(&mut parser, 8, 30);
        assert_eq!(parser.screen().cursor_position(), (3, 7));
    }

    #[test]
    fn narrowing_does_not_paint_with_the_current_color() {
        let mut parser = new_parser(3, 10);
        feed(&mut parser, "abcd日\x1b[41m".as_bytes());
        resize_screen(&mut parser, 3, 5);
        assert_eq!(parser.screen().cell(0, 4).unwrap().bgcolor(), vt100::Color::Default);
        // 指定していた色は残る。
        feed(&mut parser, b"\r\nx");
        assert_eq!(parser.screen().cell(2, 0).unwrap().bgcolor(), vt100::Color::Idx(1));
    }

    #[test]
    fn narrowing_through_a_wide_char_stays_usable() {
        for alternate in [false, true] {
            let mut parser = new_parser(3, 10);
            feed(&mut parser, "abcd日\r\nkeep".as_bytes());
            if alternate {
                feed(&mut parser, "\x1b[?47habcd日".as_bytes());
            }
            resize_screen(&mut parser, 3, 5);
            if alternate {
                feed(&mut parser, b"\x1b[1;5Hy\x1b[?47l");
            }
            // 切れた位置へ書いても画面が作り直されない(= panic していない)。
            feed(&mut parser, b"\x1b[1;5Hx");
            assert!(parser.screen().contents().contains("abcdx"));
            assert!(parser.screen().contents().contains("keep"));
        }
    }


    #[test]
    fn width_resize_reflows_history_without_replaying_output() {
        let mut parser = new_parser(4, 12);
        feed(&mut parser, b"prefix-1234567890-suffix\r\nprompt>");
        resize_screen(&mut parser, 4, 6);
        // The long logical line can span the live/scrollback boundary.
        feed(&mut parser, b"new");
        resize_screen(&mut parser, 6, 20);
        let screen = parser.screen_mut();
        screen.set_scrollback(usize::MAX);
        let text = screen.contents();
        assert!(text.contains("prefix-1234567890-suffix"), "{text:?}");
        screen.set_scrollback(0);
        assert!(screen.contents().contains("prompt>new"), "{:?}", screen.contents());
    }

    #[test]
    fn repeated_reflow_preserves_wide_combining_attributes_and_wrap() {
        let mut parser = new_parser(12, 14);
        feed(&mut parser, "head\r\n\x1b[31mabcdef日本e\u{301}XYZ\x1b[m\r\nlast>".as_bytes());
        let expected = "head\nabcdef日本e\u{301}XYZ\nlast>";
        assert_eq!(parser.screen().contents(), expected);
        for width in [7, 5, 18, 9, 14] {
            resize_screen(&mut parser, 12, width);
            assert_eq!(parser.screen().contents(), expected, "width={width}");
            let screen = parser.screen();
            let (rows, cols) = screen.size();
            for row in 0..rows {
                for col in 0..cols {
                    let cell = screen.cell(row, col).unwrap();
                    if cell.is_wide() {
                        assert!(col + 1 < cols);
                        assert!(screen.cell(row, col + 1).unwrap().is_wide_continuation());
                        assert_eq!(cell.fgcolor(), vt100::Color::Idx(1));
                    }
                    if cell.is_wide_continuation() {
                        assert!(col > 0);
                        assert!(screen.cell(row, col - 1).unwrap().is_wide());
                    }
                }
            }
        }
        feed(&mut parser, b"next");
        assert!(parser.screen().contents().ends_with("last>next"));
    }
    #[test]
    fn resize_preserves_utf8_and_pending_escape_sequences() {
        let mut parser = new_parser(5, 12);
        feed(&mut parser, b"abc\x1b[3");
        resize_screen(&mut parser, 5, 8);
        feed(&mut parser, b"1m");
        let bytes = "日本".as_bytes();
        feed(&mut parser, &bytes[..2]);
        resize_screen(&mut parser, 5, 12);
        feed(&mut parser, &bytes[2..]);
        assert_eq!(parser.screen().contents(), "abc日本");
        assert_eq!(parser.screen().cell(0, 3).unwrap().fgcolor(), vt100::Color::Idx(1));
        assert!(parser.screen().cell(0, 4).unwrap().is_wide_continuation());
    }

    #[test]
    fn audit_rep_repeats_graphics_and_defaults() {
        let mut parser = new_parser(6, 40);
        for byte in b"\x1b[b=\x1b[4b\x1b[b\x1b[0b\r\n\x1b(0q\x1b(B\x1b[3b" {
            feed(&mut parser, &[*byte]);
        }
        assert_eq!(parser.screen().contents(), "=======\n────");
    }

    #[test]
    fn audit_rep_is_bounded_and_hard_reset_clears_last_graphic() {
        let mut parser = new_parser(2, 10);
        feed(&mut parser, b"Z\x1b[65535b");
        parser.screen_mut().set_scrollback(usize::MAX);
        assert!(parser.screen().scrollback() <= 2);
        feed(&mut parser, b"\x1bc\x1b[9b");
        assert!(parser.screen().contents().is_empty());
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn audit_rep_and_hvp_cross_the_real_posix_pty() {
        let line = "printf '\\033[3;5fA\\033[4b\\033[s\\033[1;1H!\\033[uB'".to_owned();
        let session = Session::spawn(runner_command(None, line), 10, 80, || {}).expect("isolated PTY runner");
        wait_for(&session, "PTY exit", |s| s.exit_code().is_some());
        wait_for(&session, "PTY drain", Session::can_reuse);
        assert_eq!(session.exit_code(), Some(0));
        let parser = session.parser();
        let screen = parser.screen();
        assert_eq!(screen.cell(0, 0).unwrap().contents(), "!");
        for col in 4..=8 {
            assert_eq!(screen.cell(2, col).unwrap().contents(), "A");
        }
        assert_eq!(screen.cell(2, 9).unwrap().contents(), "B");
    }

    #[test]
    fn audit_cursor_aliases_and_save_restore() {
        let mut parser = new_parser(6, 40);
        feed(&mut parser, b"\x1b[3;5fA\x1b[s\x1b[1;1H!\x1b[uB\x1b[15\x60C\x1b[2aD\x1b[2eE");
        assert_eq!(parser.screen().cell(0, 0).unwrap().contents(), "!");
        assert_eq!(parser.screen().cell(2, 4).unwrap().contents(), "A");
        assert_eq!(parser.screen().cell(2, 5).unwrap().contents(), "B");
        assert_eq!(parser.screen().cell(2, 14).unwrap().contents(), "C");
        assert_eq!(parser.screen().cell(2, 17).unwrap().contents(), "D");
        assert_eq!(parser.screen().cell(4, 18).unwrap().contents(), "E");
        // Parameterized CSI s belongs to a different control; do not clobber SCOSC.
        feed(&mut parser, b"\x1b[2;3H\x1b[s\x1b[5;5H\x1b[2;3s\x1b[u");
        assert_eq!(parser.screen().cursor_position(), (1, 2));
    }

    #[test]
    fn dec_graphics_designation_shift_reset_and_chunk_boundaries() {
        let mut parser = new_parser(6, 40);
        for byte in b"\x1b(0lqqqk\x1b(B ascii\r\n\x1b)0\x0exq\x0f abc" {
            feed(&mut parser, &[*byte]);
        }
        assert_eq!(parser.screen().contents(), "┌───┐ ascii\n│─ abc");
        feed(&mut parser, b"\r\n\x1b(0\x1b7\x1b(B\x1b8x");
        assert!(parser.screen().contents().ends_with('│'));
        feed(&mut parser, b"\x1bcq");
        assert_eq!(parser.screen().contents(), "q");
        feed(&mut parser, b"\r\n\x1b(0\x1b[!pq");
        assert!(parser.screen().contents().ends_with('q'));
    }

    #[test]
    fn scrollback_reflow_is_bounded_and_keeps_tail() {
        let mut parser = new_parser(8, 50);
        for i in 0..3400 {
            feed(&mut parser, format!("line-{i:04}-0123456789abcdefghijklmnop\r\n").as_bytes());
        }
        resize_screen(&mut parser, 8, 10);
        parser.screen_mut().set_scrollback(usize::MAX);
        assert!(parser.screen().scrollback() <= SCROLLBACK_LINES);
        parser.screen_mut().set_scrollback(0);
        resize_screen(&mut parser, 8, 80);
        assert!(parser.screen().contents().contains("line-3399"), "{:?}", parser.screen().contents());
    }

    #[test]
    fn alternate_width_resize_clamps_cursor_and_saved_cursor_at_visible_edge() {
        let mut parser = new_parser(5, 10);
        feed(&mut parser, b"\x1b[?1049h\x1b[1;10H\x1b7");
        resize_screen(&mut parser, 5, 5);
        assert_eq!(parser.screen().cursor_position(), (0, 4));
        feed(&mut parser, b"X\x1b[2;1H\x1b8Y");
        assert_eq!(parser.screen().cell(0, 4).unwrap().contents(), "Y");
        assert!(!parser.screen().cell(1, 0).unwrap().has_contents());
        // After actually filling the right edge, height-only resize must
        // retain delayed autowrap, rather than creating a fresh clamp.
        assert_eq!(parser.screen().cursor_position(), (0, 5));
        resize_screen(&mut parser, 6, 5);
        assert_eq!(parser.screen().cursor_position(), (0, 5));
        feed(&mut parser, b"Z");
        assert_eq!(parser.screen().cell(1, 0).unwrap().contents(), "Z");
    }
    #[test]
    fn alternate_resize_does_not_destroy_primary_history_or_modes() {
        let mut parser = new_parser(6, 16);
        feed(&mut parser, b"primary-1234567890\r\n\x1b[?1049h\x1b[?25lalt");
        resize_screen(&mut parser, 6, 8);
        assert!(parser.screen().alternate_screen());
        assert!(parser.screen().hide_cursor());
        feed(&mut parser, b"\x1b[?1049l");
        resize_screen(&mut parser, 8, 20);
        assert!(!parser.screen().alternate_screen());
        let s = parser.screen_mut();
        s.set_scrollback(usize::MAX);
        assert!(s.contents().contains("primary-1234567890"), "{:?}", s.contents());
    }
    fn wait_for(session: &Session, what: &str, mut done: impl FnMut(&Session) -> bool) {
        let start = Instant::now();
        while !done(session) {
            assert!(
                start.elapsed() < Duration::from_secs(90),
                "タイムアウト: {what}\n画面:\n{}",
                session.parser().screen().contents()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn screen_contains(session: &Session, needle: &str) -> bool {
        session.parser().screen().contents().contains(needle)
    }

    #[test]
    #[cfg(windows)]
    fn powershell_starts_and_echoes_japanese() {
        let mut command = shell_command(Some(&std::env::temp_dir()), false);
        command.arg("-NoProfile");
        let mut session = Session::spawn(command, 30, 100, || {}).expect("シェルを起動できません");
        wait_for(&session, "プロンプト", |s| screen_contains(s, "PS "));

        // 入力した行には連結前の形しか現れないので、出力だけに一致する。
        session.send("Write-Output ('RC-' + '日本語テスト' + '-OK')\r".as_bytes());
        wait_for(&session, "日本語の出力", |s| screen_contains(s, "RC-日本語テスト-OK"));

        session.resize(20, 70);
        session.send("Write-Output ('SIZE=' + $Host.UI.RawUI.WindowSize.Width)\r".as_bytes());
        wait_for(&session, "サイズ変更", |s| screen_contains(s, "SIZE=70"));

        assert_eq!(session.exit_code(), None);
        session.send("exit 7\r".as_bytes());
        wait_for(&session, "終了", |s| s.exit_code().is_some());
        assert_eq!(session.exit_code(), Some(7));
    }

    #[cfg(windows)]
    #[test]
    fn drain_timeout_does_not_mark_reader_complete() {
        let drained = (Mutex::new(false), Condvar::new());
        wait_for_drain(&drained, Duration::from_millis(10));
        assert!(!*lock(&drained.0));
        *lock(&drained.0) = true;
        wait_for_drain(&drained, Duration::from_secs(2));
        assert!(*lock(&drained.0));
    }

    #[cfg(windows)]
    #[test]
    fn windows_runner_drains_tail_before_reuse() {
        let line = "1..200 | ForEach-Object { Write-Output ('line-' + $_) }; Write-Output 'TAIL-RECEIVED'; exit 9";
        let mut command = runner_command(None, line.to_owned());
        command.get_argv_mut().insert(1, "-NoProfile".into());
        let session = Session::spawn(command, 10, 80, || {}).expect("start isolated runner");
        wait_for(&session, "runner exit", |s| s.exit_code().is_some());
        wait_for(&session, "reader drain", Session::can_reuse);
        assert_eq!(session.exit_code(), Some(9));
        assert!(screen_contains(&session, "TAIL-RECEIVED"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_runner_uses_a_fresh_pty_command_and_exits() {
        let mut command = runner_command(None, "Write-Output ('RC-' + 'OWN-RUNNER'); exit 7".to_owned());
        command.get_argv_mut().insert(1, "-NoProfile".into());
        let session = Session::spawn(command, 10, 80, || {}).expect("start isolated runner");
        wait_for(&session, "runner output", |s| screen_contains(s, "RC-OWN-RUNNER"));
        wait_for(&session, "runner exit", |s| s.exit_code().is_some());
        assert_eq!(session.exit_code(), Some(7));
    }

    #[test]
    #[cfg(windows)]
    fn ctrl_c_interrupts_a_running_command() {
        let mut command = shell_command(None, false);
        command.arg("-NoProfile");
        let session = Session::spawn(command, 30, 100, || {}).expect("シェルを起動できません");
        wait_for(&session, "プロンプト", |s| screen_contains(s, "PS "));
        session.send("Write-Output ('SLEEP' + 'ING'); Start-Sleep 300\r".as_bytes());
        wait_for(&session, "開始", |s| screen_contains(s, "SLEEPING"));
        session.send(vec![0x03]);
        // 中断で入力バッファが捨てられるので、次のプロンプトを待ってから入力する。
        wait_for(&session, "中断", |s| {
            s.parser().screen().contents().matches("PS ").count() >= 2
        });
        session.send("Write-Output ('BACK' + 'AGAIN')\r".as_bytes());
        wait_for(&session, "中断", |s| screen_contains(s, "BACKAGAIN"));
    }

    #[test]
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn posix_terminal_echoes_utf8_resizes_interrupts_and_exits() {
        let mut command = shell_command(Some(&std::env::temp_dir()), true);
        assert_eq!(command.get_argv()[0], "/bin/sh");
        command.env("PS1", "RUN> ");
        let mut session = Session::spawn(command, 30, 100, || {}).expect("シェルを起動できません");
        wait_for(&session, "プロンプト", |s| screen_contains(s, "RUN>"));
        session.send("printf 'RC%sOK\\n' '日本語'\r".as_bytes());
        wait_for(&session, "日本語の出力", |s| screen_contains(s, "RC日本語OK"));
        session.resize(20, 70);
        session.send("stty size\r".as_bytes());
        wait_for(&session, "サイズ変更", |s| screen_contains(s, "20 70"));
        session.send("sh -c 'printf \"TEST%s\\\\n\" RUNNING; exec sleep 5' && printf 'MISSED%s\\n' INT\r".as_bytes());
        wait_for(&session, "開始", |s| screen_contains(s, "TESTRUNNING"));
        session.send(vec![0x03]);
        wait_for(&session, "中断", |s| {
            let screen = s.parser().screen().contents();
            // Linux の PTY は Ctrl+C を ^C として同一行に出すため、末尾一致でプロンプト復帰を見る。
            screen.lines().last().is_some_and(|line| line.trim_end().ends_with("RUN>"))
        });
        assert!(!screen_contains(&session, "MISSEDINT"));
        session.send("exit 7\r".as_bytes());
        wait_for(&session, "終了", |s| s.exit_code().is_some());
        assert_eq!(session.exit_code(), Some(7));
    }

    #[test]
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn posix_terminal_keeps_the_tail_of_a_command_that_exits() {
        let mut command = shell_command(None, true);
        command.args(["-c", "i=0; while [ \"$i\" -lt 800 ]; do printf '%0128d' 0; i=$((i + 1)); done; printf '\\nTAIL%s\\n' RECEIVED; exit 3"]);
        let session = Session::spawn(command, 30, 100, || {}).expect("シェルを起動できません");
        wait_for(&session, "終了", |s| s.exit_code().is_some());
        assert_eq!(session.exit_code(), Some(3));
        assert!(screen_contains(&session, "TAILRECEIVED"));
    }
}
