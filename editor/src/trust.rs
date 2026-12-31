//! フォルダーの信頼。
//!
//! 開いたフォルダーには、言語サーバーが動かすビルドスクリプトやマクロ、git のフックやフィルターのように、
//! 中に書かれたプログラムがある。それらは、利用者が信頼したフォルダーでだけ実行する。
//! 言語サーバーと git は、同じ一覧を共有する。
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use eframe::egui::{self, Id, RichText, vec2};

/// 実際の場所を覚えておく時間。画面は毎フレーム信頼を調べるので、そのたびにディスクを見ない。
const RESOLVE_TTL: Duration = Duration::from_secs(1);
const NETWORK_TTL: Duration = Duration::from_secs(30);

struct State {
    /// 信頼したフォルダーの一覧の保存先。テストでは保存しない。
    store: Option<PathBuf>,
    folders: Vec<String>,
    checked: Instant,
    /// テストで、確認を省く。
    assume: bool,
    /// 調べたフォルダーの実際の場所(`resolve` の結果)。
    resolved: HashMap<PathBuf, (Instant, Option<String>)>,
}

/// Directory location displayed in an explicit workspace trust confirmation.
pub(crate) struct FolderReview {
    pub(crate) requested: PathBuf,
    pub(crate) canonical: String,
}

impl FolderReview {
    pub(crate) fn capture(root: &Path) -> Result<Self, String> {
        let real = root.canonicalize().map_err(save_error)?;
        if !real.is_dir() {
            return Err(save_error(std::io::ErrorKind::NotADirectory.into()));
        }
        let canonical = trust_key(&real)
            .ok_or_else(|| save_error(std::io::ErrorKind::InvalidData.into()))?;
        Ok(Self { requested: root.to_owned(), canonical })
    }
}

/// 複製しても、同じ一覧を指す。
#[derive(Clone)]
pub struct Trust(Arc<Mutex<State>>);

impl Default for Trust {
    fn default() -> Self {
        let store = (!cfg!(test)).then(|| crate::paths::config_dir().join("trusted-folders.json"));
        let trust = Self::load(store);
        trust.state().assume = cfg!(test);
        trust
    }
}

impl Trust {
    pub fn load(store: Option<PathBuf>) -> Self {
        // 読めなければ、何も信頼していないことにする。
        let folders = store.as_deref().and_then(|p| read_store(p).ok()).unwrap_or_default();
        Self(Arc::new(Mutex::new(State { store, folders, checked: Instant::now(), assume: false, resolved: HashMap::new() })))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 信頼したフォルダーの中かどうか。
    ///
    /// 文字のままではなく、実際の場所で比べる。信頼したフォルダーに置かれたジャンクションや ".." で、
    /// 外のフォルダーが信頼を引き継がないようにするため。実際の場所が分からなければ、信頼しない。
    pub fn trusted(&self, root: &Path) -> bool {
        self.check(root, false)
    }

    /// Display-only hint for an already canonical Git snapshot. Never access
    /// the filesystem or wait for a trust worker from the painting thread.
    /// Actual ignore discovery must still call trusted_now and verify the
    /// repo identity before/after the child process. A busy lock is unknown,
    /// so the decoration is hidden for that frame.
    pub(crate) fn cached_canonical_trusted(&self, canonical: &Path) -> Option<bool> {
        let state = self.0.try_lock().ok()?;
        if state.assume { return Some(true); }
        // A non-Unicode root cannot be granted by the JSON trust store.
        // None is reserved for temporary lock contention, not permanent
        // unsupported paths that would otherwise request redraws forever.
        let Some(key) = trust_key(canonical) else { return Some(false) };
        let trusted = state.folders.iter().filter_map(|folder| trust_key(Path::new(folder))).any(|folder| {
            Path::new(&key).ancestors().filter_map(trust_key).any(|dir| dir == folder)
        });
        Some(trusted)
    }

    /// Read the authoritative store and re-resolve the path immediately before privileged work.
    pub fn trusted_now(&self, root: &Path) -> bool {
        self.check(root, true)
    }

    fn check(&self, root: &Path, fresh: bool) -> bool {
        let mut state = self.state();
        if state.assume {
            return true;
        }
        state.refresh(fresh);
        if fresh { state.resolved.remove(root); }
        if state.folders.is_empty() {
            return false;
        }
        let Some(real) = state.real_key(root) else { return false };
        // 一覧には実際の場所を保存しているので、そのまま比べる。一覧の側はディスクで調べ直さない
        // (届かない共有があると画面が止まり、あとでリンクに置き換えられると信頼が移ってしまう)。
        let trusted: Vec<String> = state.folders.iter().filter_map(|f| trust_key(Path::new(f))).collect();
        Path::new(&real).ancestors().filter_map(trust_key).any(|dir| trusted.contains(&dir))
    }

    /// The grant takes effect only after a successful write.
    /// 保存するのは実際の場所(あとでリンクの行き先が変わっても、信頼は移らない)。
    pub fn grant(&self, root: &Path) -> Result<(), String> {
        self.grant_key(FolderReview::capture(root)?.canonical)
    }

    pub(crate) fn grant_reviewed(&self, review: &FolderReview, current: Option<&Path>) -> Result<(), String> {
        if current != Some(review.requested.as_path()) {
            return Err(save_error(std::io::ErrorKind::Interrupted.into()));
        }
        let now = FolderReview::capture(&review.requested)?;
        if now.canonical != review.canonical {
            return Err(save_error(std::io::ErrorKind::Interrupted.into()));
        }
        // Store this exact reviewed location, not a fresh resolution during persistence.
        self.grant_key(now.canonical)
    }

    fn grant_key(&self, key: String) -> Result<(), String> {
        let mut state = self.state();
        state.resolved.clear();
        state.change(move |folders| {
            if !folders.iter().any(|f| trust_key(Path::new(f)).as_ref() == Some(&key)) {
                folders.push(key);
            }
        })
    }

    /// 一覧から外す。上のフォルダーの信頼が残っていれば、引き続き信頼される。
    pub fn revoke(&self, folder: &Path) -> Result<(), String> {
        let mut state = self.state();
        state.resolved.clear();
        let key = trust_key(folder);
        let real = resolve(folder).and_then(|p| trust_key(&p));
        state.change(|folders| folders.retain(|f| {
            let Some(f) = trust_key(Path::new(f)) else { return true };
            Some(&f) != key.as_ref() && Some(&f) != real.as_ref()
        }))
    }

    /// 信頼したフォルダーの一覧。
    pub fn folders(&self) -> Vec<String> {
        let mut state = self.state();
        state.refresh(true);
        state.folders.clone()
    }
}

impl State {
    fn refresh(&mut self, force: bool) {
        if let Some(store) = &self.store
            && (force || self.checked.elapsed() >= RESOLVE_TTL)
        {
            self.folders = read_store(store).unwrap_or_default();
            self.checked = Instant::now();
        }
    }

    fn change(&mut self, update: impl FnOnce(&mut Vec<String>)) -> Result<(), String> {
        let Some(store) = &self.store else {
            update(&mut self.folders);
            return Ok(());
        };
        let result = (|| -> std::io::Result<Vec<String>> {
            if let Some(dir) = store.parent() { std::fs::create_dir_all(dir)?; }
            // Keep the sidecar stable: replacing or unlinking it would split the lock domain.
            let lock = std::fs::File::options().read(true).write(true).create(true).truncate(false)
                .open(store.with_extension("json.lock"))?;
            lock.try_lock().map_err(std::io::Error::other)?;
            let mut folders = read_store(store)?;
            update(&mut folders);
            crate::document::write_encoded_file(store, &serde_json::to_vec_pretty(&folders)?, crate::document::Encoding::Utf8)?;
            Ok(folders)
        })();
        match result {
            Ok(folders) => { self.folders = folders; self.checked = Instant::now(); Ok(()) }
            Err(error) => { self.refresh(true); Err(save_error(error)) }
        }
    }

    /// 実際の場所の鍵。短い間は覚えた結果を使う。
    fn real_key(&mut self, path: &Path) -> Option<String> {
        // ネットワーク上の場所を調べるのは時間がかかるので、長く覚える。
        let ttl = if crate::plugin::probe_is_safe(path, None) { RESOLVE_TTL } else { NETWORK_TTL };
        if let Some((at, key)) = self.resolved.get(path)
            && at.elapsed() < ttl
        {
            return key.clone();
        }
        let key = resolve(path).and_then(|p| trust_key(&p));
        self.resolved.insert(path.to_path_buf(), (Instant::now(), key.clone()));
        key
    }
}

/// Linux では JSON にそのまま保存できる名前だけを比較する。文字の置換や大小文字の変換はしない。
fn trust_key(path: &Path) -> Option<String> {
    // Canonical Windows paths use the on-disk spelling. Keep it: Windows
    // supports case-sensitive directories. Non-Unicode names have no exact
    // representation in the existing JSON store and must not receive a grant.
    let path = path.to_str()?;
    #[cfg(windows)]
    {
        // Older stores used display (non-verbatim) drive and UNC paths.
        if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
            return Some(format!(r"\\{unc}"));
        }
        if let Some(drive) = path.strip_prefix(r"\\?\")
            && drive.as_bytes().get(1..3) == Some(b":\\".as_slice())
            && drive.as_bytes()[0].is_ascii_alphabetic()
        {
            return Some(drive.to_owned());
        }
    }
    Some(path.to_owned())
}

/// 存在する部分はリンクをたどって実際の場所にし、まだない部分をつなげる。分からなければ None。
fn resolve(path: &Path) -> Option<PathBuf> {
    // Windows では ".." はここで(OS が開くときと同じように)畳まれる。
    let path = std::path::absolute(path).ok()?;
    let mut missing = Vec::new();
    let mut existing = path.as_path();
    loop {
        match existing.symlink_metadata() {
            Ok(_) => break,
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return None,
            Err(_) => {
                missing.push(existing.file_name()?);
                existing = existing.parent()?;
            }
        }
    }
    // 行き先のないリンクは、どこを指すことになるか分からないので失敗にする。
    let mut real = existing.canonicalize().ok()?;
    real.extend(missing.iter().rev());
    Some(real)
}

fn read_store(store: &Path) -> std::io::Result<Vec<String>> {
    match std::fs::read(store) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

fn save_error(e: std::io::Error) -> String {
    crate::i18n::tf("Cannot save trust settings: {error}", &[("error", &e)])
}

/// 確認の画面の答え。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Answer {
    Trust,
    NotNow,
}

/// Layer occupied by the LSP trust modal.
pub(crate) fn prompt_layer() -> egui::LayerId {
    egui::LayerId::new(egui::Order::Foreground, Id::unique("lsp-trust"))
}

/// 画面が出た直後のクリックで信頼したり閉じたりしないように、待つ時間(秒)。権限の確認画面と同じ。
const ARM_DELAY: f64 = 0.6;

/// 確認の画面が、同じフォルダーについて出続けている間の記録。
#[derive(Clone)]
struct Shown {
    root: PathBuf,
    since: f64,
    frame: u64,
    /// 最後にマウスのボタンを押し始めた時刻。
    pressed: Option<f64>,
}

/// (クリックを受け付けるまでの残り時間(秒), 直近の押し始めが待ち時間の後か)。
/// ほかの画面の下に隠れていたあとや、対象が変わったときは数え直す。
fn arm_state(ctx: &egui::Context, root: &Path) -> (f64, bool) {
    let id = prompt_layer().id.with("shown");
    let (now, pressing) = ctx.input(|i| (i.time, i.pointer.any_pressed()));
    let frame = ctx.cumulative_frame_nr();
    let shown = ctx.data_mut(|data| {
        let mut shown = data
            .get_temp::<Shown>(id)
            .filter(|shown| shown.root == root && frame <= shown.frame + 1)
            .unwrap_or_else(|| Shown { root: root.to_path_buf(), since: now, frame, pressed: None });
        shown.frame = frame;
        if pressing {
            shown.pressed = Some(now);
        }
        data.insert_temp(id, shown.clone());
        shown
    });
    let wait = (ARM_DELAY - (now - shown.since)).max(0.0);
    (wait, shown.pressed.is_some_and(|at| at - shown.since >= ARM_DELAY))
}

pub fn prompt(ctx: &egui::Context, server: &str, root: &Path, theme: &crate::theme::Theme) -> Option<Answer> {
    use crate::theme;
    use crate::ui::widgets::{self, Variant};

    let (wait, late_press) = arm_state(ctx, root);
    let armed = wait <= 0.0;
    if !armed {
        ctx.request_repaint_after(Duration::from_secs_f64(wait));
    }
    let mut answer = None;
    let modal = egui::Modal::new(prompt_layer().id)
        .frame(theme.popup_frame().inner_margin(14.0))
        .backdrop_color(theme.modal_backdrop())
        .show(ctx, |ui| {
            ui.set_width(330.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (rect, _) = ui.allocate_exact_size(vec2(22.0, 22.0), egui::Sense::hover());
                let c = rect.center();
                let triangle = theme::ensure_contrast(theme.warning, theme.popup_bg, 3.0);
                ui.painter().add(egui::Shape::convex_polygon(vec![
                    c + vec2(0.0, -8.0), c + vec2(-9.0, 7.0), c + vec2(9.0, 7.0),
                ], triangle, egui::Stroke::NONE));
                let ink = theme::ensure_contrast(egui::Color32::BLACK, triangle, 4.5);
                ui.painter().line_segment([c + vec2(0.0, -2.5), c + vec2(0.0, 1.5)], egui::Stroke::new(1.8, ink));
                ui.painter().circle_filled(c + vec2(0.0, 4.5), 1.0, ink);
                ui.add(egui::Label::new(RichText::new(crate::i18n::t("Do you trust this folder?"))
                    .size(theme::tokens::text_size::TITLE).strong().color(theme.text)).wrap());
            });
            ui.add_space(5.0);
            egui::Frame::new().inner_margin(egui::Margin {left: 28, right: 0, top: 0, bottom: 0}).show(ui, |ui| {
                let path = root.display().to_string();
                egui::Frame::new().fill(theme.widget_bg)
                    .stroke(egui::Stroke::new(1.0, theme.border_soft()))
                    .corner_radius(theme::tokens::radius::SM)
                    .inner_margin(7.0).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(egui::Label::new(RichText::new(&path).color(theme.text_dim).monospace().small()).truncate())
                            .on_hover_text(&path);
                    });
                ui.add_space(6.0);
                ui.add(egui::Label::new(RichText::new(if server == "rx-lsp" { crate::i18n::tf(
                    "The built-in language server ({server}) reads source files for code intelligence. Trusting this folder also lets Git run its hooks and filters without asking. Continue only if you trust its authors.",
                    &[("server", &server)],
                ) } else { crate::i18n::tf(
                    "The selected external language server ({server}) may execute project code and access the network with your OS permissions. Trusting this folder also lets Git run its hooks and filters. Continue only if you trust the server and folder authors.",
                    &[("server", &server)],
                ) }).color(theme.text)).wrap());
            });
            ui.add_space(10.0);
            ui.allocate_ui_with_layout(vec2(ui.available_width(), 24.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if widgets::compact_button_variant(ui, theme, &crate::i18n::t("Not Now"), Variant::Secondary).clicked() {
                    answer = Some(Answer::NotNow);
                }
                ui.add_enabled_ui(armed, |ui| {
                    if widgets::compact_button_variant(ui, theme, &crate::i18n::t("Trust and Enable"), Variant::Primary).clicked() {
                        answer = Some(Answer::Trust);
                    }
                });
            });
        });
    // 出た直後の背景クリックは、ファイルを開いたダブルクリックの2回目などなので無視する。
    // 待ち時間中に押し始めて、後で離したものも同じ。
    if modal.should_close() && (late_press || !modal.backdrop_response.clicked()) {
        return Some(Answer::NotNow);
    }
    answer
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Temp(PathBuf);

    impl Temp {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("rustcode-trust-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("trusted")).unwrap();
            std::fs::create_dir_all(dir.join("outside")).unwrap();
            Self(dir)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            // ジャンクションは先に外す(行き先まで消さないように)。
            let _ = std::fs::remove_dir(self.0.join("trusted").join("link"));
            let _ = std::fs::remove_dir(self.0.join("alias"));
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_trust_keys_preserve_exact_names_and_legacy_prefixes() {
        let key = |s: &str| trust_key(Path::new(s));
        assert_eq!(key(r"\\?\C:\Projects\Demo"), key(r"C:\Projects\Demo"));
        assert_eq!(key(r"\\?\UNC\server\share\Demo"), key(r"\\server\share\Demo"));
        assert_ne!(key(r"C:\Projects\Demo"), key(r"C:\Projects\demo"));
        use std::os::windows::ffi::OsStringExt;
        assert!(trust_key(Path::new(&std::ffi::OsString::from_wide(&[0xD800]))).is_none());
    }

    #[test]
    fn workspace_switch_cancels_prior_folder_confirmation() {
        let temp = Temp::new("review-target");
        let (first, next) = (temp.0.join("trusted"), temp.0.join("outside"));
        let review = FolderReview::capture(&first).unwrap();
        let trust = Trust::load(None);
        assert!(trust.grant_reviewed(&review, Some(&next)).is_err());
        assert!(trust.folders().is_empty());
        trust.grant_reviewed(&review, Some(&first)).unwrap();
        assert!(trust.trusted_now(&first));
        assert!(!trust.trusted_now(&next));
    }

    #[test]
    fn display_trust_hint_never_waits_and_reflects_local_revocation() {
        let temp = Temp::new("display-trust-hint");
        let root = temp.0.join("trusted");
        let trust = Trust::load(None);
        let canonical = root.canonicalize().unwrap();
        assert_eq!(trust.cached_canonical_trusted(&canonical), Some(false));
        trust.grant(&root).unwrap();
        assert_eq!(trust.cached_canonical_trusted(&canonical), Some(true));
        {
            let _locked = trust.state();
            assert_eq!(trust.cached_canonical_trusted(&canonical), None);
        }
        trust.revoke(&root).unwrap();
        assert_eq!(trust.cached_canonical_trusted(&canonical), Some(false));
    }

    #[cfg(unix)]
    #[test]
    fn non_unicode_root_is_permanently_untrusted_not_a_busy_hint() {
        use std::os::unix::ffi::OsStringExt;
        let path = PathBuf::from(std::ffi::OsString::from_vec(b"/tmp/not-unicode-\xff".to_vec()));
        let trust = Trust::load(None);
        assert_eq!(trust.cached_canonical_trusted(&path), Some(false));
    }

    #[test]
    fn separate_instances_do_not_restore_revoked_grants() {
        let temp = Temp::new("instances");
        let store = temp.0.join("trust.json");
        let (one, two) = (Trust::load(Some(store.clone())), Trust::load(Some(store.clone())));
        let (a, b) = (temp.0.join("trusted"), temp.0.join("outside"));
        one.grant(&a).unwrap();
        assert!(two.trusted_now(&a));
        one.revoke(&a).unwrap();
        assert!(!two.trusted_now(&a));
        two.grant(&b).unwrap();
        assert!(!one.trusted_now(&a));
        assert!(one.trusted_now(&b));
        std::fs::write(store, b"not json").unwrap();
        assert!(!two.trusted_now(&b));
        assert!(two.grant(&a).is_err());
        assert!(!two.trusted_now(&a));
    }

    #[cfg(windows)]
    fn junction(link: &Path, target: &Path) {
        let status = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .args([link, target])
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    fn dot_dot_does_not_inherit_the_trust_of_a_folder() {
        let temp = Temp::new("dots");
        let trust = Trust::load(None);
        trust.grant(&temp.0.join("trusted")).unwrap();
        assert!(trust.trusted(&temp.0.join("trusted")));
        assert!(trust.trusted(&temp.0.join("trusted").join("not-yet-there")));
        assert!(!trust.trusted(&temp.0.join("trusted").join("..").join("outside")));
    }

    #[cfg(unix)]
    #[test]
    fn trust_persists_the_real_folder_for_an_alias_and_preserves_case() {
        use std::os::unix::fs::symlink;

        let temp = crate::paths::TempDir::new("trust-unix");
        let project = temp.0.join("Project");
        let distinct = temp.0.join("project");
        let alias = temp.0.join("alias");
        let store = temp.0.join("config/trusted-folders.json");
        std::fs::create_dir(&project).unwrap();
        let case_sensitive = match std::fs::create_dir(&distinct) {
            Ok(()) => true,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => false,
            Err(e) => panic!("cannot probe volume case sensitivity: {e}"),
        };
        symlink("Project", &alias).unwrap();
        let trust = Trust::load(Some(store.clone()));
        trust.grant(&alias).unwrap();
        let trust = Trust::load(Some(store));
        assert!(trust.trusted(&project));
        assert!(trust.trusted(&alias));
        assert_eq!(trust.trusted(&distinct), !case_sensitive);
        trust.revoke(&alias).unwrap();
        assert!(!trust.trusted(&project));
    }

    #[cfg(windows)]
    #[test]
    fn trust_does_not_move_when_a_trusted_folder_is_replaced_by_a_link() {
        let temp = Temp::new("replaced");
        let (inside, outside) = (temp.0.join("trusted"), temp.0.join("outside"));
        let trust = Trust::load(None);
        trust.grant(&inside).unwrap();
        std::fs::remove_dir(&inside).unwrap();
        junction(&inside, &outside);
        assert!(!trust.trusted(&outside) && !trust.trusted(&inside));
        std::fs::remove_dir(&inside).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_is_judged_by_where_it_leads() {
        let temp = Temp::new("junction");
        let (inside, outside) = (temp.0.join("trusted"), temp.0.join("outside"));
        let link = inside.join("link");
        junction(&link, &outside);
        let trust = Trust::load(None);
        trust.grant(&inside).unwrap();
        assert!(!trust.trusted(&link), "a link out of a trusted folder is not trusted");
        assert!(!trust.trusted(&link.join("sub")));

        // リンクから開いて信頼すると、行き先を信頼する。取り消しは、リンクの名前でもできる。
        let alias = temp.0.join("alias");
        junction(&alias, &outside);
        trust.grant(&alias).unwrap();
        assert!(trust.trusted(&alias) && trust.trusted(&outside) && trust.trusted(&link));
        trust.revoke(&alias).unwrap();
        assert!(!trust.trusted(&outside) && !trust.trusted(&alias));
        assert!(trust.trusted(&inside));
    }

    #[test]
    fn centered_prompt_keeps_choices_visible_and_returns_only_clicked_choice() {
        for (theme, expected, label) in [
            (crate::theme::Theme::dark(), Answer::NotNow, "Not Now"),
            (crate::theme::Theme::light(), Answer::Trust, "Trust and Enable"),
        ] {
            let ctx = egui::Context::default();
            theme.apply(&ctx);
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(640.0, 400.0));
            let path = PathBuf::from("very-long-folder-name".repeat(12));
            let mut time = 0.0;
            let mut draw = |events| {
                time += 0.05;
                let mut answer = None;
                let input = egui::RawInput { screen_rect: Some(screen), time: Some(time), focused: true, events, ..Default::default() };
                let mut output = ctx.run_ui(input, |ui| {
                    answer = prompt(ui.ctx(), "rust-analyzer", &path, &theme);
                });
                output.textures_delta.clear();
                (answer, output.shapes)
            };
            let mut shapes = Vec::new();
            // 待ち時間(0.6 秒)を過ぎるまで描いてから押す。
            for _ in 0..16 {
                let (answer, current) = draw(Vec::new());
                assert_eq!(answer, None);
                shapes = current;
            }
            let bounds = |text: &str| {
                shapes.iter().find_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(shape) if shape.galley.text() == text => Some(shape.visual_bounding_rect()),
                    _ => None,
                }).expect("button or heading must be drawn")
            };
            let trust = bounds("Trust and Enable");
            let decline = bounds("Not Now");
            assert!(screen.contains_rect(trust) && screen.contains_rect(decline));
            assert!(trust.right() < decline.left());
            assert_eq!(ctx.memory(|m| m.top_modal_layer()), Some(prompt_layer()));
            fn frame_rect(shape: &egui::Shape, fill: egui::Color32) -> Option<egui::Rect> {
                match shape {
                    egui::Shape::Rect(shape) if shape.fill == fill && shape.rect.width() > 300.0 => Some(shape.rect),
                    egui::Shape::Vec(shapes) => shapes.iter().find_map(|s| frame_rect(s, fill)),
                    _ => None,
                }
            }
            let frame = shapes.iter().find_map(|s| frame_rect(&s.shape, theme.popup_bg)).expect("dialog frame");
            assert!((frame.center().x - screen.center().x).abs() < 3.0);
            assert!((frame.center().y - screen.center().y).abs() < 3.0);
            let position = bounds(label).center();
            let press = |pressed| egui::Event::PointerButton {
                pos: position, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
            };
            assert_eq!(draw(vec![egui::Event::PointerMoved(position)]).0, None);
            assert_eq!(draw(vec![press(true)]).0, None);
            assert_eq!(draw(vec![press(false)]).0, Some(expected));
        }
    }

    #[test]
    fn a_click_just_after_the_prompt_appears_neither_trusts_nor_dismisses() {
        let ctx = egui::Context::default();
        let theme = crate::theme::Theme::dark();
        theme.apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(640.0, 400.0));
        // `root` が None のフレームは、確認の画面を出さない。
        let draw = |time: f64, root: Option<&str>, events: Vec<egui::Event>| {
            let mut answer = None;
            let input = egui::RawInput { screen_rect: Some(screen), focused: true, time: Some(time), events, ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| {
                if let Some(root) = root {
                    answer = prompt(ui.ctx(), "rust-analyzer", Path::new(root), &theme);
                }
            });
            output.textures_delta.clear();
            (answer, output.shapes)
        };
        let mut shapes = Vec::new();
        for step in 1..=4 {
            shapes = draw(f64::from(step) * 0.02, Some("project"), Vec::new()).1;
        }
        let trust_button = shapes.iter().find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(shape) if shape.galley.text() == "Trust and Enable" => Some(shape.visual_bounding_rect().center()),
            _ => None,
        }).expect("button must be drawn");
        let not_now = shapes.iter().find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(shape) if shape.galley.text() == "Not Now" => Some(shape.visual_bounding_rect().center()),
            _ => None,
        }).expect("button must be drawn");
        let outside = egui::pos2(10.0, 10.0);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
        };
        let move_to = |pos| egui::Event::PointerMoved(pos);

        // 出た直後: ボタンも背景も、押しても何も起きない。
        let mut time = 0.1;
        for pos in [trust_button, outside] {
            for events in [vec![move_to(pos)], vec![button(pos, true)], vec![button(pos, false)]] {
                assert_eq!(draw(time, Some("project"), events).0, None);
                time += 0.02;
            }
        }
        // 待ち時間の前に押し始めて、後で離しても信頼しない。
        for step in 0..15 {
            assert_eq!(draw(0.24 + f64::from(step) * 0.02, Some("project"), Vec::new()).0, None);
        }
        assert_eq!(draw(0.55, Some("project"), vec![move_to(trust_button)]).0, None);
        assert_eq!(draw(0.57, Some("project"), vec![button(trust_button, true)]).0, None);
        assert_eq!(draw(0.65, Some("project"), vec![button(trust_button, false)]).0, None);
        // 待った後のクリックは通る。
        assert_eq!(draw(0.70, Some("project"), vec![button(trust_button, true)]).0, None);
        assert_eq!(draw(0.72, Some("project"), vec![button(trust_button, false)]).0, Some(Answer::Trust));
        // 対象のフォルダーが変われば数え直す。
        assert_eq!(draw(0.74, Some("other"), vec![button(trust_button, true)]).0, None);
        assert_eq!(draw(0.76, Some("other"), vec![button(trust_button, false)]).0, None);
        // いったん隠れて出直したときも数え直す。
        assert_eq!(draw(2.00, Some("other"), Vec::new()).0, None);
        for step in 0..3 {
            assert_eq!(draw(2.02 + f64::from(step) * 0.02, None, Vec::new()).0, None);
        }
        // 出直した1フレーム目はまだ押す相手がないので、描いてから押す。
        assert_eq!(draw(2.10, Some("other"), Vec::new()).0, None);
        assert_eq!(draw(2.12, Some("other"), vec![button(trust_button, true)]).0, None);
        assert_eq!(draw(2.14, Some("other"), vec![button(trust_button, false)]).0, None);

        // 「いまはしない」は、出た直後でも効く。
        assert_eq!(draw(2.16, Some("third"), vec![move_to(not_now)]).0, None);
        assert_eq!(draw(2.18, Some("third"), vec![button(not_now, true)]).0, None);
        assert_eq!(draw(2.20, Some("third"), vec![button(not_now, false)]).0, Some(Answer::NotNow));
        // 背景を待ち時間中に押し始めて、後で離しても閉じない。
        assert_eq!(draw(2.22, Some("fourth"), vec![move_to(outside)]).0, None);
        for step in 0..28 {
            assert_eq!(draw(2.24 + f64::from(step) * 0.02, Some("fourth"), Vec::new()).0, None);
        }
        assert_eq!(draw(2.80, Some("fourth"), vec![button(outside, true)]).0, None);
        assert_eq!(draw(2.90, Some("fourth"), vec![button(outside, false)]).0, None);
        // 待った後に押し始めた背景クリックは閉じる。
        assert_eq!(draw(2.92, Some("fourth"), vec![button(outside, true)]).0, None);
        assert_eq!(draw(2.94, Some("fourth"), vec![button(outside, false)]).0, Some(Answer::NotNow));
    }

    #[test]
    fn modal_backdrop_and_escape_never_accept_trust() {
        for escape in [false, true] {
            let ctx = egui::Context::default();
            let theme = crate::theme::Theme::dark();
            theme.apply(&ctx);
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(640.0, 400.0));
            let mut time = 0.0;
            let mut draw = |events| {
                time += 0.05;
                let mut answer = None;
                let mut output = ctx.run_ui(egui::RawInput {
                    screen_rect: Some(screen), focused: true, time: Some(time), events, ..Default::default()
                }, |ui| {
                    answer = prompt(ui.ctx(), "rust-analyzer", Path::new("project"), &theme);
                });
                output.textures_delta.clear();
                (answer, output.shapes)
            };
            // Esc は出た直後でも「いまはしない」。背景クリックは待ち時間の後だけ。
            for _ in 0..if escape { 4 } else { 16 } { assert_eq!(draw(Vec::new()).0, None); }
            let (answer, shapes) = draw(Vec::new());
            assert!(answer.is_none());
            assert!(shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Rect(r)
                if r.rect == screen && r.fill == egui::Color32::from_black_alpha(130))));
            if escape {
                let event = egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
                assert_eq!(draw(vec![event]).0, Some(Answer::NotNow));
            } else {
                let pos = egui::pos2(10.0, 10.0);
                let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
                assert_eq!(draw(vec![egui::Event::PointerMoved(pos)]).0, None);
                assert_eq!(draw(vec![button(true)]).0, None);
                assert_eq!(draw(vec![button(false)]).0, Some(Answer::NotNow));
            }
        }
    }
}
