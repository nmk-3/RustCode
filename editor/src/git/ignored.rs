//! Explorer-only Git ignore decoration. No ignored entry enters SCM, tabs,
//! diff, staging, or destructive file-status logic.
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use super::{exec, status};
use crate::trust::Trust;

const MAX_BATCH: usize = 256;
const MAX_PATH: usize = 4096;
const MAX_INPUT: usize = 128 * 1024;
const MAX_CACHE: usize = 1024;
const TTL: Duration = Duration::from_secs(10);
const RETRY: Duration = Duration::from_secs(2);
const DEADLINE: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Ticket {
    revision: u64,
    sequence: u64,
}

pub(super) struct Answer {
    values: Vec<(PathBuf, bool)>,
    complete: bool,
}

struct Cached {
    ignored: bool,
    revision: u64,
}

struct Flight {
    ticket: Ticket,
    paths: Vec<PathBuf>,
}

#[derive(Default)]
pub(super) struct Cache {
    values: HashMap<PathBuf, Cached>,
    revision: u64,
    sequence: u64,
    // Keep this token across a root change: never start another worker while
    // the previous one is still reading a slow/malformed repository.
    in_flight: Option<Flight>,
    expires: Option<Instant>,
    retry: Option<Instant>,
    failures: u8,
}

impl Cache {
    /// Hard boundary: no stale result survives a different or untrusted repo.
    pub(super) fn invalidate(&mut self) {
        self.values.clear();
        self.revalidate();
        self.retry = None;
        self.failures = 0;
    }

    /// A normal refresh keeps the last successful decoration visible, but
    /// makes it stale for the next visible query. Never accept an old answer.
    /// This does not arm a timer or interrupt a running child.
    pub(super) fn revalidate(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.expires = None;
    }

    pub(super) fn suppress(&mut self) {
        if self.expires.is_some() || !self.values.is_empty()
            || self.in_flight.as_ref().is_some_and(|job| job.ticket.revision == self.revision)
        {
            self.invalidate();
        }
    }

    pub(super) fn contains(&self, path: &Path) -> bool {
        self.values.get(path).is_some_and(|entry| entry.ignored)
    }

    pub(super) fn request<'a, I>(
        &mut self, paths: I, now: Instant,
    ) -> Option<(Ticket, Vec<PathBuf>)>
    where I: IntoIterator<Item = &'a Path>, I::IntoIter: Clone {
        // Global exclude files can live outside the watcher. Revalidate on a
        // naturally drawn frame or explicit Git refresh, not on an idle timer.
        if self.expires.is_some_and(|at| now >= at) { self.revalidate(); }
        if self.retry.is_some_and(|at| now < at) || self.in_flight.is_some() { return None; }

        let paths = paths.into_iter();
        let mut size = 0usize;
        let mut asked = HashSet::new();
        let mut missing = Vec::new();
        for path in paths.clone() {
            if self.values.get(path).is_some_and(|entry| entry.revision == self.revision) { continue; }
            let len = path.as_os_str().as_encoded_bytes().len();
            if len > MAX_PATH || !asked.insert(path) { continue; }
            let cost = len + 3;
            if missing.len() == MAX_BATCH || size + cost > MAX_INPUT { break; }
            size += cost;
            missing.push(path.to_path_buf());
        }
        if missing.is_empty() { return None; }
        // Some queried paths already have stale values; overestimating by
        // missing.len() is safe and keeps the cache strictly bounded.
        if self.values.len() + missing.len() > MAX_CACHE {
            let visible: HashSet<_> = paths.take(MAX_CACHE).collect();
            self.values.retain(|path, _| visible.contains(path.as_path()));
            if self.values.len() + missing.len() > MAX_CACHE { self.values.clear(); }
        }
        self.expires.get_or_insert(now + TTL);
        self.sequence = self.sequence.wrapping_add(1);
        let ticket = Ticket { revision: self.revision, sequence: self.sequence };
        self.in_flight = Some(Flight { ticket, paths: missing.clone() });
        Some((ticket, missing))
    }

    pub(super) fn receive(&mut self, ticket: Ticket, answer: Option<Answer>, now: Instant) {
        if self.in_flight.as_ref().is_none_or(|job| job.ticket != ticket) { return; }
        let Some(job) = self.in_flight.take() else { return };
        if ticket.revision != self.revision { return; }
        let complete = answer.as_ref().is_some_and(|a| a.complete);
        // Identity/trust failure invalidates the whole display. In a partial
        // query failure, hide the unresolved requested paths, not a different
        // row's successful result. Cache unknown as non-decorated for this
        // revision to avoid repeated attempts on every painted frame.
        if answer.is_none() { self.values.clear(); }
        for path in job.paths {
            self.values.insert(path, Cached { ignored: false, revision: self.revision });
        }
        if let Some(answer) = answer {
            self.values.extend(answer.values.into_iter().map(|(path, ignored)| (path, Cached { ignored, revision: self.revision })));
        }
        if complete {
            self.failures = 0;
            self.retry = None;
        } else {
            self.failures = self.failures.saturating_add(1).min(6);
            let delay = RETRY.saturating_mul(1 << (self.failures - 1)).min(Duration::from_secs(60));
            self.retry = Some(now + delay);
        }
    }
}

fn identity(snapshot: &status::Snapshot, trust: &Trust, deadline: Instant) -> bool {
    Instant::now() < deadline
        && trust.trusted_now(&snapshot.top)
        && status::real_root(&snapshot.opened).is_ok_and(|actual| actual == snapshot.canonical_opened)
        && status::verify_top_for_ignore(&snapshot.top, &snapshot.git_dir, deadline).is_ok()
}

fn link_or_reparse(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 { return true; }
    }
    meta.file_type().is_symlink()
}

// The opened-root alias is mapped without canonicalizing the leaf. Never send
// a link/reparse-point traversal or enter another repo (including worktrees/
// submodules with a .git pointer). Git receives slash-separated native Unix
// bytes, or exact UTF-8 on Windows (invalid UTF-16 is deliberately unknown).
fn operand(snapshot: &status::Snapshot, path: &Path) -> Option<Vec<u8>> {
    let mapped = snapshot.mapped(path);
    let rel = mapped.strip_prefix(&snapshot.top).ok()?;
    let mut parts = rel.components().peekable();
    let mut full = snapshot.top.clone();
    let mut input = b"./".to_vec();
    let mut depth = 0usize;
    while let Some(part) = parts.next() {
        let Component::Normal(name) = part else { return None };
        if if cfg!(any(windows, target_os = "macos")) { name.eq_ignore_ascii_case(".git") } else { name == ".git" } { return None; }
        depth += 1;
        if depth > 128 { return None; }
        full.push(name);
        let meta = full.symlink_metadata().ok()?;
        let leaf = parts.peek().is_none();
        // Git can match the name of a POSIX symlink itself without following
        // it. A link/reparse point in an ancestor is never a queryable path.
        if link_or_reparse(&meta) {
            if !leaf || !cfg!(unix) || !meta.file_type().is_symlink() { return None; }
        } else if meta.is_dir() {
            match full.join(".git").symlink_metadata() {
                Ok(_) if !leaf => return None,
                Ok(_) => {},
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return None,
            }
        } else if !meta.is_file() || parts.peek().is_some() {
            return None;
        }
        #[cfg(unix)]
        let bytes = {
            use std::os::unix::ffi::OsStrExt;
            name.as_bytes()
        };
        #[cfg(not(unix))]
        let bytes = name.to_str()?.as_bytes();
        if bytes.contains(&0) { return None; }
        if depth > 1 { input.push(b'/'); }
        input.extend_from_slice(bytes);
        if input.len() > MAX_PATH + 2 { return None; }
    }
    (depth > 0).then_some(input)
}

/// In non-verbose mode, Git emits only positive matches. Exit 1 means no
/// ignored paths; negations and force-tracked files are deliberately absent.
/// Never interpret a diagnostic or unknown/duplicate/NUL-truncated name as
/// an ignored match.
fn parse_matches(code: Option<i32>, stdout: &[u8], stderr: &str, keys: &HashSet<&[u8]>) -> Option<HashSet<Vec<u8>>> {
    if !stderr.is_empty() { return None; }
    if code == Some(1) { return stdout.is_empty().then(HashSet::new); }
    if code != Some(0) || stdout.is_empty() { return None; }
    let mut matched = HashSet::new();
    for field in stdout.strip_suffix(&[0])?.split(|&b| b == 0) {
        if field.is_empty() || !keys.contains(field) || !matched.insert(field.to_vec()) { return None; }
    }
    Some(matched)
}

fn query_matches(snapshot: &status::Snapshot, keys: &HashSet<&[u8]>, no_index: bool, deadline: Instant) -> Option<HashSet<Vec<u8>>> {
    if keys.is_empty() { return Some(HashSet::new()); }
    let input: Vec<u8> = keys.iter().flat_map(|operand| operand.iter().copied().chain([0])).collect();
    if input.len() > MAX_INPUT { return None; }
    let args: &[&str] = if no_index { &["check-ignore", "--no-index", "-z", "--stdin"] } else { &["check-ignore", "-z", "--stdin"] };
    let out = exec::bounded_read(&snapshot.top, args, Some(&input), deadline).ok()?;
    if out.stdout.len() > input.len() { return None; }
    parse_matches(out.exit_code, &out.stdout, &out.stderr, keys)
}

fn metacharacter(key: &[u8]) -> bool {
    key.iter().any(|b| b"*[?\\]".contains(b))
}

fn exclude_exact_tracked(snapshot: &status::Snapshot, mut matched: HashSet<Vec<u8>>, deadline: Instant) -> Option<HashSet<Vec<u8>>> {
    if matched.is_empty() { return Some(matched); }
    // check-ignore uses a glob pathspec against the index even when its
    // actual ignore-rule lookup is literal. --no-index avoids that false
    // negative, but we must then independently exclude exact tracked
    // names (or tracked descendants of a requested directory).
    let args: Vec<std::ffi::OsString> = matched.iter().map(|key| {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            Some(std::ffi::OsString::from_vec(key.clone()))
        }
        #[cfg(not(unix))]
        { Some(std::ffi::OsString::from(std::str::from_utf8(key).ok()?)) }
    }).collect::<Option<_>>()?;
    // Native Windows command lines cap UTF-16 units including quoting.
    // 12 KiB encoded path bytes + overhead is comfortably below that cap.
    if args.iter().map(|a| a.as_encoded_bytes().len() + 3).sum::<usize>() > 12 * 1024 { return None; }
    let out = exec::bounded_tracked_paths(&snapshot.top, &args, deadline).ok()?;
    if !out.ok || !out.stderr.is_empty() { return None; }
    if out.stdout.is_empty() { return Some(matched); }
    let keys = &matched;
    let mut tracked = HashSet::new();
    for path in out.stdout.strip_suffix(&[0])?.split(|&b| b == 0) {
        if path.is_empty() || Instant::now() >= deadline { return None; }
        let mut relevant = false;
        for key in keys {
            let rel = key.strip_prefix(b"./")?;
            if path == rel || path.strip_prefix(rel).is_some_and(|tail| tail.starts_with(b"/")) {
                relevant = true;
                tracked.insert(key.clone());
            }
        }
        if !relevant { return None; }
    }
    matched.retain(|key| !tracked.contains(key));
    Some(matched)
}

fn query(snapshot: &status::Snapshot, paths: &[(PathBuf, Vec<u8>)], deadline: Instant) -> Option<HashSet<Vec<u8>>> {
    let (literal, ordinary): (HashSet<&[u8]>, HashSet<&[u8]>) =
        paths.iter().map(|(_, operand)| operand.as_slice()).partition(|key| metacharacter(key));
    let mut result = query_matches(snapshot, &ordinary, false, deadline)?;
    let ignored = query_matches(snapshot, &literal, true, deadline)?;
    result.extend(exclude_exact_tracked(snapshot, ignored, deadline)?);
    Some(result)
}

pub(super) fn load(snapshot: &status::Snapshot, trust: &Trust, paths: Vec<PathBuf>) -> Option<Answer> {
    let deadline = Instant::now() + DEADLINE;
    if !identity(snapshot, trust, deadline) { return None; }

    let mut values = Vec::new();
    let mut operands = Vec::new();
    for path in paths {
        if Instant::now() >= deadline { return None; }
        match operand(snapshot, &path) {
            Some(key) => operands.push((path, key)),
            None => values.push((path, false)),
        }
    }

    let mut complete = true;
    let mut evaluate = |parts: &[(PathBuf, Vec<u8>)], matches: Option<HashSet<Vec<u8>>>| {
        if let Some(matches) = matches {
            for (path, key) in parts {
                // If a path moved into a symlink or nested repository while
                // Git was working, fail closed rather than show a stale mark.
                if Instant::now() < deadline && operand(snapshot, path).as_ref() == Some(key) {
                    values.push((path.clone(), matches.contains(key)));
                } else {
                    complete = false;
                }
            }
        } else {
            complete = false;
        }
    };

    match query(snapshot, &operands, deadline) {
        Some(matched) => evaluate(&operands, Some(matched)),
        None if operands.len() > 1 && Instant::now() < deadline => {
            // A path raced with a directory rename, or Git rejected one
            // unusual operand. At most TWO extra bounded query groups within
            // the SAME deadline; a successful half can still be displayed.
            // No timer retries failed paths while the Explorer is idle.
            let (a, b) = operands.split_at(operands.len() / 2);
            evaluate(a, query(snapshot, a, deadline));
            evaluate(b, query(snapshot, b, deadline));
        }
        None => evaluate(&operands, None),
    }
    if !identity(snapshot, trust, deadline) { return None; }
    Some(Answer { values, complete })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nul_output_is_exact_and_fail_closed() {
        let keys: HashSet<&[u8]> = [b"./one".as_slice(), b"./two\n".as_slice()].into_iter().collect();
        assert_eq!(parse_matches(Some(0), b"./two\n\0", "", &keys), Some([b"./two\n".to_vec()].into_iter().collect()));
        assert_eq!(parse_matches(Some(1), b"", "", &keys), Some(HashSet::new()));
        for (code, bytes, diagnostic) in [
            (Some(0), b"./two\n".as_slice(), ""),
            (Some(0), b"./other\0".as_slice(), ""),
            (Some(0), b"./one\0./one\0".as_slice(), ""),
            (Some(0), b"./one\0".as_slice(), "warning"),
            (Some(1), b"./one\0".as_slice(), ""),
            (Some(128), b"".as_slice(), ""),
        ] {
            assert!(parse_matches(code, bytes, diagnostic, &keys).is_none());
        }
    }

    #[test]
    fn cache_invalidation_rejects_inflight_and_expired_results() {
        let mut cache = Cache::default();
        let now = Instant::now();
        let p = PathBuf::from("visible");
        let (old, _) = cache.request([p.as_path()], now).unwrap();
        cache.invalidate();
        assert!(cache.request([p.as_path()], now).is_none(), "only one worker even across a root switch");
        cache.receive(old, Some(Answer { values: vec![(p.clone(), true)], complete: true }), now);
        assert!(!cache.contains(&p));
        let (fresh, _) = cache.request([p.as_path()], now).unwrap();
        cache.receive(fresh, Some(Answer { values: vec![(p.clone(), true)], complete: true }), now);
        assert!(cache.contains(&p));
        assert!(cache.request([p.as_path()], now).is_none());
        let (next, _) = cache.request([p.as_path()], now + TTL).unwrap();
        assert!(cache.contains(&p), "old result stays visible while revalidating");
        cache.receive(next, None, now + TTL);
        assert!(!cache.contains(&p), "failed refresh clears stale mark");
        assert!(cache.request([p.as_path()], now + TTL).is_none(), "errors back off");
    }

    #[test]
    fn refresh_rejects_old_answers_without_flicker_and_failure_does_not_spin() {
        let now = Instant::now();
        let mut cache = Cache::default();
        let p = PathBuf::from("visible");
        let (first, _) = cache.request([p.as_path()], now).unwrap();
        cache.receive(first, Some(Answer { values: vec![(p.clone(), true)], complete: true }), now);
        cache.revalidate();
        let (stale, _) = cache.request([p.as_path()], now).unwrap();
        assert!(cache.contains(&p));
        cache.revalidate(); // newer watcher event during worker
        cache.receive(stale, Some(Answer { values: vec![(p.clone(), false)], complete: true }), now);
        assert!(cache.contains(&p));
        let (fresh, _) = cache.request([p.as_path()], now).unwrap();
        cache.receive(fresh, Some(Answer { values: Vec::new(), complete: false }), now);
        assert!(!cache.contains(&p));
        assert!(cache.request([p.as_path()], now + RETRY).is_none(), "same failed name not retried on every frame");
        let (again, _) = cache.request([p.as_path()], now + TTL).unwrap();
        cache.receive(again, None, now + TTL);
        assert!(cache.retry.is_some_and(|at| at >= now + TTL + RETRY * 2));
    }

    #[test]
    fn only_bounded_visible_paths_are_cached() {
        let now = Instant::now();
        let mut cache = Cache::default();
        for batch in 0..10 {
            let paths: Vec<PathBuf> = (0..512).map(|n| PathBuf::from(format!("{batch}/{n}"))).collect();
            let (ticket, asked) = cache.request(paths.iter().map(PathBuf::as_path), now).unwrap();
            assert!(asked.len() <= MAX_BATCH);
            cache.receive(ticket, Some(Answer { values: asked.into_iter().map(|p| (p, false)).collect(), complete: true }), now);
            assert!(cache.values.len() <= MAX_CACHE);
        }
    }

    fn git(root: &Path, args: &[&str]) {
        let output = std::process::Command::new("git").current_dir(root).args(args).output().unwrap();
        assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    }

    #[test]
    fn real_git_literal_metacharacters_and_leaf_links_do_not_confuse_index() {
        let temp = tempfile::tempdir().unwrap();
        let top = status::real_root(temp.path()).unwrap();
        git(&top, &["init", "--quiet"]);
        std::fs::write(top.join(".gitignore"), "*.log\nexact\\[2\\].txt\nmeta\\[x\\]/\nignored-repo/\nlink\n*.tmp\n").unwrap();
        for name in ["data[1].log", "data1.log", "exact[2].txt", "exact2.txt", "tracked[3].log"] {
            std::fs::write(top.join(name), "").unwrap();
        }
        std::fs::create_dir(top.join("meta[x]")).unwrap();
        std::fs::write(top.join("meta[x]/tracked.txt"), "").unwrap();
        std::fs::write(top.join("meta[x]/free.txt"), "").unwrap();
        std::fs::create_dir_all(top.join("ignored-repo/dep")).unwrap();
        git(&top.join("ignored-repo/dep"), &["init", "--quiet"]);
        std::fs::write(top.join("ignored-repo/dep/private.tmp"), "").unwrap();
        git(&top, &["--literal-pathspecs", "add", "-f", "--", "data1.log", "exact2.txt", "tracked[3].log", "meta[x]/tracked.txt"]);
        let mut expected: HashMap<PathBuf, bool> = [
            ("data[1].log", true), ("data1.log", false), ("exact[2].txt", true),
            ("exact2.txt", false), ("tracked[3].log", false), ("meta[x]", false),
            ("meta[x]/tracked.txt", false), ("meta[x]/free.txt", true),
            ("ignored-repo/dep", true), ("ignored-repo/dep/private.tmp", false),
        ].into_iter().map(|(name, ignored)| (top.join(name), ignored)).collect();
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            std::os::unix::fs::symlink(top.join("meta[x]"), top.join("link")).unwrap();
            expected.insert(top.join("link"), true);
            expected.insert(top.join("link/free.txt"), false);
            let raw = top.join(std::ffi::OsString::from_vec(b"raw-\xff[1].tmp".to_vec()));
            match std::fs::write(&raw, "") {
                Ok(()) => { expected.insert(raw, true); }
                Err(e) if cfg!(target_os = "macos") && e.raw_os_error() == Some(libc::EILSEQ) => {}
                Err(e) => panic!("non-UTF8 filename fixture: {e}"),
            }
        }
        #[cfg(windows)]
        {
            // A junction is not a safe ordinary symlink leaf in Git for
            // Windows. Keep both it and its descendant unknown/fail closed.
            let link = top.join("link");
            let status = std::process::Command::new("cmd").args(["/c", "mklink", "/J"])
                .arg(&link).arg(top.join("meta[x]")).output().unwrap();
            assert!(status.status.success());
            expected.insert(link.clone(), false);
            expected.insert(link.join("free.txt"), false);
        }
        let trust = Trust::load(None);
        trust.grant(&top).unwrap();
        let snapshot = status::load(&top, &trust).unwrap().unwrap();
        let answer = load(&snapshot, &trust, expected.keys().cloned().collect()).unwrap();
        assert!(answer.complete);
        assert_eq!(answer.values.into_iter().collect::<HashMap<_, _>>(), expected);
        #[cfg(windows)]
        std::fs::remove_dir(top.join("link")).unwrap();
    }

    #[test]
    fn real_git_rules_tracked_negation_global_nested_and_trust() {
        let temp = tempfile::tempdir().unwrap();
        let top = status::real_root(temp.path()).unwrap();
        git(&top, &["init", "--quiet"]);
        std::fs::write(top.join(".gitignore"), "*.tmp\n!important.tmp\nignored/\n").unwrap();
        std::fs::write(top.join(".git/info/exclude"), "local-excluded\n").unwrap();
        let global = temp.path().join("global-excludes-test");
        std::fs::write(&global, "global-excluded\n").unwrap();
        git(&top, &["config", "core.excludesFile", global.to_str().unwrap()]);
        std::fs::create_dir(top.join("ignored")).unwrap();
        std::fs::create_dir(top.join("inner")).unwrap();
        std::fs::write(top.join("inner/.gitignore"), "*.obj\n!keep.obj\n").unwrap();
        let files = vec![
            ("one.tmp", true), ("important.tmp", false), ("force.tmp", false),
            ("ignored", true), ("ignored/sub.txt", true),
            ("inner/nested.obj", true), ("inner/keep.obj", false),
            ("local-excluded", true), ("global-excluded", true),
            ("plain.txt", false),
        ];
        #[cfg(unix)]
        let files: Vec<_> = files.into_iter().chain([(":colon.tmp", true), ("line\nbreak.tmp", true)]).collect();
        for (name, _) in &files {
            if *name != "ignored" { std::fs::write(top.join(name), "").unwrap(); }
        }
        git(&top, &["add", "-f", "--", "force.tmp"]);
        std::fs::create_dir(top.join("inner/repo")).unwrap();
        git(&top.join("inner/repo"), &["init", "--quiet"]);
        std::fs::write(top.join("inner/repo/name.tmp"), "").unwrap();
        #[cfg(unix)]
        let alias = {
            let link = top.join("inner/alias");
            std::os::unix::fs::symlink(top.join("ignored"), &link).unwrap();
            link
        };
        #[cfg(unix)]
        let non_utf8 = {
            use std::os::unix::ffi::OsStringExt;
            let path = top.join(std::ffi::OsString::from_vec(b"raw-\xff.tmp".to_vec()));
            match std::fs::write(&path, "") {
                Ok(()) => Some(path),
                // APFS refuses malformed UTF-8 file names. Keep this case on
                // Unix filesystems that support it, without masking other errors.
                Err(e) if cfg!(target_os = "macos") && e.raw_os_error() == Some(libc::EILSEQ) => None,
                Err(e) => panic!("non-UTF-8 fixture: {e}"),
            }
        };

        let trust = Trust::load(None);
        let snapshot = status::load(&top, &trust).unwrap().unwrap();
        let mut expected: HashMap<PathBuf, bool> = files.into_iter().map(|(name, ignored)| (top.join(name), ignored)).collect();
        expected.insert(top.join("inner/repo"), false);
        expected.insert(top.join("inner/repo/name.tmp"), false);
        #[cfg(unix)]
        {
            expected.insert(alias.clone(), false);
            expected.insert(alias.join("sub.txt"), false);
            if let Some(path) = non_utf8 { expected.insert(path, true); }
        }
        let paths: Vec<PathBuf> = expected.keys().cloned().collect();
        assert!(load(&snapshot, &trust, paths.clone()).is_none());
        trust.grant(&top).unwrap();
        let answer = load(&snapshot, &trust, paths).expect("trusted ignore read");
        assert!(answer.complete);
        assert_eq!(answer.values.into_iter().collect::<HashMap<_, _>>(), expected);
        trust.revoke(&top).unwrap();
        assert!(load(&snapshot, &trust, vec![top.join("one.tmp")]).is_none());
    }
}
