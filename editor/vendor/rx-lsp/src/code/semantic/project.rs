//! Lexical proof of a deliberately small subset of Rust file modules.
//!
//! The graph uses synchronized open sources, the existing index, and
//! narrowly proven request-local Cargo source snapshots. It never guesses
//! dependencies by filename suffix. Lexical identity is not filesystem identity: the final result
//! also requires the separate current-path metadata guard to prove every
//! relevant present path and the absence of competing module paths.
use crate::{
    code::{
        index::{key, text_stamp, Index, SemanticReadBudget, Source},
        keywords,
        model::{Kind, Tk},
    },
    scan::Lang,
};
use std::collections::HashMap;

#[path = "manifest.rs"]
mod manifest;

#[path = "go_project.rs"]
mod go_project;
pub(super) use go_project::prove_go_package;

const MAX_MODULE_DEPTH: usize = 8;
const MAX_COMPONENT_BYTES: usize = 128;
const MAX_KEY_BYTES: usize = 1024;
const MAX_TEXT_BYTES: usize = 256 * 1024;
const MAX_TOKENS: usize = 32 * 1024;
const MAX_PROOF_BYTES: usize = 2 * 1024 * 1024;
const MAX_PRESENT: usize = 12;
const MAX_ABSENT: usize = 24;
const MAX_INDEX_KEYS: usize = 4096;
const MAX_INDEX_KEY_BYTES: usize = 1024 * 1024;

/// Exact final target leaf, issued only after the entire module graph and
/// current path metadata have been proven. No arbitrary path constructor
/// is exposed to the diagnostic caller.
pub(crate) struct ProvenSourcePath {
    root: String,
    key: String,
}

impl ProvenSourcePath {
    pub(crate) fn root(&self) -> &str {
        &self.root
    }
    pub(crate) fn key(&self) -> &str {
        &self.key
    }
}

pub(super) struct TargetLeafProof {
    path: ProvenSourcePath,
    uri: String,
    stamp: u64,
    closed: bool,
    snapshot: Option<Source>,
}

impl TargetLeafProof {
    pub(super) fn key(&self) -> &str {
        self.path.key()
    }
    pub(super) fn is_closed(&self) -> bool {
        self.closed
    }
    pub(super) fn path_proof(&self) -> &ProvenSourcePath {
        &self.path
    }
    pub(super) fn snapshot(&self) -> Option<&Source> {
        self.snapshot.as_ref()
    }
}

pub(super) fn validate_target_source(
    index: &Index,
    plan: &TargetLeafProof,
    source: &Source,
) -> bool {
    source.key == plan.key()
        && source.uri == plan.uri
        && text_stamp(&source.text) == plan.stamp
        && current(index, source)
        && eligible(source, false)
        && (!plan.closed || index.semantic_closed_candidate(plan.path.root(), plan.key()))
}

struct LexicalLeaf {
    proof: ModuleProof,
    key: String,
    closed: bool,
    snapshot: Option<Source>,
}

/// Immutable caller-only facts, scoped to one pull. This contains no
/// metadata, manifest, index or closed-file evidence.
pub(super) struct CallerEvidence<'a> {
    source: &'a Source,
    prefixes: Option<Vec<&'a str>>,
    without_imports: bool,
    with_imports: bool,
}

impl<'a> CallerEvidence<'a> {
    pub(super) fn new(source: &'a Source) -> Self {
        let prefixes = super::workspace_calls::external_import_prefixes(source);
        Self::from_validated_prefixes(source, prefixes)
    }

    // The protocol caller obtains these from its already-successful exact
    // parse_imports pass (including external binding certainty).
    pub(super) fn from_validated_prefixes(
        source: &'a Source,
        prefixes: Option<Vec<&'a str>>,
    ) -> Self {
        let without_imports = eligible_tokens(source, false);
        let with_imports = prefixes.is_some() && eligible_tokens(source, true);
        Self {
            source,
            prefixes,
            without_imports,
            with_imports,
        }
    }

    fn eligible(&self, source: &Source, allow_imports: bool) -> bool {
        if !std::ptr::eq(source, self.source) {
            return eligible(source, allow_imports);
        }
        if allow_imports {
            self.with_imports
        } else {
            self.without_imports
        }
    }

    fn external_eligible(&self, prefix: &str) -> bool {
        self.without_imports || self.with_imports && self.supports(prefix)
    }

    fn supports(&self, prefix: &str) -> bool {
        self.prefixes
            .as_ref()
            .is_some_and(|prefixes| prefixes.contains(&prefix))
    }
}

pub(super) fn plan_target_leaf(
    index: &Index,
    open: &HashMap<String, Source>,
    evidence: &CallerEvidence<'_>,
    prefix: &str,
    module_segments: &[&str],
    budget: &mut SemanticReadBudget,
) -> Option<TargetLeafProof> {
    let caller = evidence.source;
    if !index.complete_for_semantic() {
        return None;
    }
    let root = index.semantic_root_of(&caller.key)?;
    if !ordinary_key(root) || open.contains_key(&format!("{root}/Cargo.toml")) {
        return None;
    }
    let leaf = if matches!(prefix, "crate" | "self" | "super") {
        let mut hybrid_member = None;
        let actual_manifest = match index.semantic_manifest(root) {
            Some(Some(text)) if manifest::conventional_manifest(&text) => {
                let package = manifest::package_manifest(&text, false)?;
                if !root_package_import_prefixes_verified_with_evidence(
                    index, root, evidence, &package, None,
                ) {
                    return None;
                }
                true
            }
            Some(Some(text)) => {
                // A supported path-only dependency must not make ordinary
                // local crate paths disappear. Validate the entire exact
                // declared manifest batch before enabling the existing
                // local graph, with no new source/path read authority.
                if !open
                    .get(&caller.key)
                    .is_some_and(|live| std::ptr::eq(live, caller))
                    || !current(index, caller)
                    || !evidence.with_imports
                    || module_segments.len() > MAX_MODULE_DEPTH * 2
                {
                    return None;
                }
                if let Some(package) = manifest::package_manifest(&text, true) {
                    let verified = verified_root_dependencies(index, open, root, &package)?;
                    if !root_package_import_prefixes_verified_with_evidence(
                        index,
                        root,
                        evidence,
                        &package,
                        Some(&verified),
                    ) {
                        return None;
                    }
                } else {
                    let (package, members) = manifest::hybrid_manifest(&text)?;
                    let verified =
                        verified_hybrid_dependencies(index, open, root, &package, &members)?;
                    if exact_root_caller(root, caller) {
                        if !root_package_import_prefixes_verified_with_evidence(
                            index,
                            root,
                            evidence,
                            &package,
                            Some(&verified.root),
                        ) {
                            return None;
                        }
                    } else {
                        let member = *members.iter().find(|member| {
                            caller.key.starts_with(&format!("{root}/{member}/src/"))
                        })?;
                        let member_root = format!("{root}/{member}");
                        if !hybrid_root_layout(index, root)
                            || !verified.member_prefixes_verified(
                                index,
                                &member_root,
                                member,
                                evidence,
                            )
                        {
                            return None;
                        }
                        hybrid_member = Some(member.to_owned());
                    }
                }
                true
            }
            Some(None) => {
                // A virtual fixture cannot establish any external prefix.
                if !evidence.prefixes.as_ref()?.is_empty() {
                    return None;
                }
                false
            } // virtual fixture: no closed root/parent
            _ => return None,
        };
        let mut graph =
            ProofGraph::new(index, open, root, actual_manifest, budget).with_evidence(evidence);
        if let Some(member) = hybrid_member {
            add_hybrid_member_context(&mut graph, &member)?;
            let package_root = format!("{root}/{member}");
            let leaf =
                written_package_leaf(graph, &package_root, caller, prefix, module_segments, true)?;
            if !hybrid_root_layout(index, root) {
                return None;
            }
            leaf
        } else {
            written_leaf(graph, caller, prefix, module_segments)?
        }
    } else {
        workspace_dependency_leaf(index, open, root, evidence, prefix, module_segments, budget)?
    };
    if index.semantic_root_of(&leaf.key) != Some(root)
        || !leaf.proof.aliases_clear(index)
        || !leaf.proof.metadata_valid(index)
    {
        return None;
    }
    let entry = index.entries.get(&leaf.key)?;
    Some(TargetLeafProof {
        path: ProvenSourcePath {
            root: root.to_owned(),
            key: leaf.key,
        },
        uri: entry.uri.clone(),
        stamp: entry.stamp,
        closed: leaf.closed,
        snapshot: leaf.snapshot,
    })
}

#[cfg(test)]
fn proves_local_module_call(
    index: &Index,
    open: &HashMap<String, Source>,
    caller: &Source,
    target: &Source,
    module_segments: &[&str],
) -> bool {
    plan_target_leaf(
        index,
        open,
        &CallerEvidence::new(caller),
        "crate",
        module_segments,
        &mut SemanticReadBudget::default(),
    )
    .is_some_and(|plan| {
        !plan.closed
            && open
                .get(plan.key())
                .is_some_and(|live| std::ptr::eq(live, target))
    })
}

#[derive(Default, Clone)]
struct ModuleProof {
    present: Vec<String>,
    // The other conventional crate root is metadata-only. It is never
    // eligible as a source, ancestor or target of this selected crate.
    alternate_root: Option<String>,
    absent: Vec<String>,
    bytes: usize,
}

impl ModuleProof {
    fn add_checked_source(&mut self, index: &Index, source: &Source) -> Option<()> {
        if self.absent.contains(&source.key) || self.alternate_root.as_ref() == Some(&source.key) {
            return None;
        }
        if self.present.contains(&source.key) {
            return Some(());
        }
        if self.present_count() >= MAX_PRESENT || !current(index, source) {
            return None;
        }
        self.bytes = self.bytes.checked_add(source.text.len())?;
        if self.bytes > MAX_PROOF_BYTES {
            return None;
        }
        self.present.push(source.key.clone());
        Some(())
    }

    fn add_absent(&mut self, index: &Index, candidate: String) -> Option<()> {
        if self.present.contains(&candidate)
            || self.alternate_root.as_ref() == Some(&candidate)
            || index.entries.contains_key(&candidate)
        {
            return None;
        }
        if !self.absent.contains(&candidate) {
            if self.absent.len() >= MAX_ABSENT || !ordinary_key(&candidate) {
                return None;
            }
            self.absent.push(candidate);
        }
        Some(())
    }

    fn present_count(&self) -> usize {
        self.present.len() + usize::from(self.alternate_root.is_some())
    }

    fn add_alternate_root(&mut self, index: &Index, candidate: String) -> Option<()> {
        if self.alternate_root.is_some()
            || self.present_count() >= MAX_PRESENT
            || !ordinary_key(&candidate)
            || self.present.contains(&candidate)
            || self.absent.contains(&candidate)
            || !index.entries.get(&candidate).is_some_and(|entry| {
                entry.lang == Lang::Rust && ordinary_key(&entry.uri) && key(&entry.uri) == candidate
            })
        {
            return None;
        }
        self.alternate_root = Some(candidate);
        Some(())
    }

    fn metadata_valid(&self, index: &Index) -> bool {
        if let Some(alternate) = &self.alternate_root {
            let mut present = self.present.clone();
            present.push(alternate.clone());
            index.semantic_module_paths(&present, &self.absent)
        } else {
            index.semantic_module_paths(&self.present, &self.absent)
        }
    }

    /// Reject possible lexical case aliases even on systems other than
    /// Windows: the filesystem might be case-insensitive. Bound the entire
    /// pass separately from the proof's per-buffer/token limits.
    fn aliases_clear(&self, index: &Index) -> bool {
        if index.entries.len() > MAX_INDEX_KEYS {
            return false;
        }
        let mut expected = HashMap::new();
        for (path, present) in self
            .present
            .iter()
            .chain(self.alternate_root.iter())
            .map(|p| (p, true))
            .chain(self.absent.iter().map(|p| (p, false)))
        {
            if expected
                .insert(path.to_ascii_lowercase(), (path.as_str(), present))
                .is_some()
            {
                return false;
            }
        }
        let mut bytes = 0usize;
        for path in index.entries.keys() {
            bytes = bytes.saturating_add(path.len());
            if bytes > MAX_INDEX_KEY_BYTES {
                return false;
            }
            let folded = if path.is_ascii() {
                path.to_ascii_lowercase()
            } else {
                path.to_lowercase()
            };
            if expected
                .get(&folded)
                .is_some_and(|(exact, present)| !*present || path.as_str() != *exact)
            {
                return false;
            }
        }
        true
    }
}

/// Only simple absolute file URI keys. Percent-encoding, unusual components,
/// authorities, traversal, network paths and alternative path spellings are
/// deliberately unsupported by this positive-evidence pass.
fn ordinary_key(uri: &str) -> bool {
    if uri.len() > MAX_KEY_BYTES || !uri.is_ascii() {
        return false;
    }
    let Some(path) = uri.strip_prefix("file:///") else {
        return false;
    };
    let mut parts = path.split('/');
    if cfg!(windows) {
        let Some(drive) = parts.next() else {
            return false;
        };
        let bytes = drive.as_bytes();
        if bytes.len() != 2 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' {
            return false;
        }
        if parts.clone().next().is_none() {
            return false;
        }
    }
    parts.all(|part| {
        !part.is_empty()
            && !matches!(part, "." | "..")
            && !part.ends_with('.')
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'~'))
    })
}

fn module_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    name.len() <= MAX_COMPONENT_BYTES
        && bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && name != "_"
        && !keywords(Lang::Rust).contains(&name)
        && !matches!(name, "try" | "union" | "gen" | "macro_rules")
}

fn current(index: &Index, source: &Source) -> bool {
    ordinary_key(&source.key)
        && ordinary_key(&source.uri)
        && source.key == key(&source.uri)
        && index.entries.get(&source.key).is_some_and(|entry| {
            entry.uri == source.uri
                && entry.lang == Lang::Rust
                && entry.stamp == text_stamp(&source.text)
                && !entry.rename_incomplete
                && !entry.rename_member_incomplete
        })
}

fn eligible(source: &Source, allow_imports: bool) -> bool {
    eligible_tokens(source, allow_imports)
        && (!allow_imports || super::workspace_calls::imports_supported(source))
}

fn eligible_tokens(source: &Source, allow_imports: bool) -> bool {
    let file = &source.file;
    file.lang == Lang::Rust
        && source.text.len() <= MAX_TEXT_BYTES
        && file.tokens.len() <= MAX_TOKENS
        && file.errors.is_empty()
        && !file.rename_incomplete
        && !file.rename_member_incomplete
        && file.globs.is_empty()
        && !file.tokens.iter().enumerate().any(|(i, token)| {
            if matches!(token.kind, Tk::Str | Tk::Comment) {
                return false;
            }
            let word = file.text(&source.text, i);
            token.kind == Tk::Ident && (!word.is_ascii() || word.starts_with("r#"))
                // No unexpanded attributes, import aliases or macros,
                // especially cfg/path/include and generated module names.
                || matches!(word, "#" | "!" | "extern" | "macro" | "macro_rules")
                || word == "use" && !allow_imports
        })
}

/// External dependencies normally require no imports. The sole exception
/// is the caller's one exact, unshadowed import of this manifest dependency.
/// Target modules and declaring parents still use the original no-import
/// eligibility unless they are the actual synchronized caller.
fn external_caller_eligible(source: &Source, dependency_ident: &str) -> bool {
    eligible(source, false)
        || (eligible(source, true)
            && super::workspace_calls::external_import_supported(source, dependency_ident))
}

/// One actual, unambiguous outer `mod name;` item in this open file. For
/// nested modules outside the caller's ancestor chain, only public or
/// crate-public visibility is accepted. Inline modules are not inferred.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Visibility {
    PrivateOk,
    CrateOk,
    PublicOnly,
}

fn direct_module(source: &Source, name: &str, visibility: Visibility) -> bool {
    let file = &source.file;
    let mut named = file.named(name);
    let Some(symbol_id) = named.next() else {
        return false;
    };
    if named.next().is_some() {
        return false;
    }
    let Some(symbol) = file.symbols.get(symbol_id) else {
        return false;
    };
    if symbol.kind != Kind::Module
        || symbol.scope != 0
        || !symbol.container.is_empty()
        || symbol.import.is_some()
    {
        return false;
    }
    let name_at = file.tokens.partition_point(|t| t.start < symbol.at.0);
    let first = file.tokens.partition_point(|t| t.start < symbol.full.0);
    let text = |i| file.text(&source.text, i);
    let (Some(name_token), Some(first_token), Some(semi)) = (
        file.tokens.get(name_at),
        file.tokens.get(first),
        file.tokens.get(name_at + 1),
    ) else {
        return false;
    };
    if name_token.kind != Tk::Ident
        || (name_token.start, name_token.end) != symbol.at
        || file.declaration(name_at) != Some(symbol_id)
        || text(name_at) != name
        || first_token.start != symbol.full.0
        || semi.end != symbol.full.1
        || text(name_at + 1) != ";"
        || name_at == 0
        || text(name_at - 1) != "mod"
    {
        return false;
    }
    let Some(prefix) = (name_at - 1).checked_sub(first) else {
        return false;
    };
    match prefix {
        0 => visibility == Visibility::PrivateOk,
        1 => text(first) == "pub",
        4 => {
            visibility != Visibility::PublicOnly
                && text(first) == "pub"
                && text(first + 1) == "("
                && text(first + 2) == "crate"
                && text(first + 3) == ")"
        }
        _ => false,
    }
}

/// The caller's path is only a candidate spelling of its module chain.
/// Every component is checked against an explicit declaration below.
fn caller_modules<'a>(src_dir: &str, root_key: &str, caller: &'a Source) -> Option<Vec<&'a str>> {
    if caller.key == root_key {
        return Some(Vec::new());
    }
    let relative = caller.key.strip_prefix(src_dir)?.strip_prefix('/')?;
    let mut parts: Vec<_> = relative.split('/').collect();
    let last = parts.pop()?;
    if last != "mod.rs" {
        parts.push(last.strip_suffix(".rs")?);
    }
    if parts.is_empty()
        || parts.len() > MAX_MODULE_DEPTH
        || parts.first() == Some(&"bin")
        || !parts.iter().all(|name| module_name(name))
    {
        return None;
    }
    Some(parts)
}

/// Request-local graph. Open sources are borrowed, never cloned; only
/// independently proven closed candidates may obtain ephemeral snapshots.
struct ProofGraph<'a, 'b> {
    index: &'a Index,
    open: &'a HashMap<String, Source>,
    root: &'a str,
    allow_ancestors: bool,
    budget: &'b mut SemanticReadBudget,
    evidence: Option<&'a CallerEvidence<'a>>,
    snapshots: HashMap<String, Source>,
    proof: ModuleProof,
}

impl<'a, 'b> ProofGraph<'a, 'b> {
    fn new(
        index: &'a Index,
        open: &'a HashMap<String, Source>,
        root: &'a str,
        allow_ancestors: bool,
        budget: &'b mut SemanticReadBudget,
    ) -> Self {
        Self {
            index,
            open,
            root,
            allow_ancestors,
            budget,
            evidence: None,
            snapshots: HashMap::new(),
            proof: ModuleProof::default(),
        }
    }

    fn with_evidence(mut self, evidence: &'a CallerEvidence<'a>) -> Self {
        self.evidence = Some(evidence);
        self
    }

    fn eligible(&self, source: &Source, allow_imports: bool) -> bool {
        self.evidence.map_or_else(
            || eligible(source, allow_imports),
            |e| e.eligible(source, allow_imports),
        )
    }

    fn external_eligible(&self, source: &Source, prefix: &str) -> bool {
        match self.evidence.filter(|e| std::ptr::eq(source, e.source)) {
            Some(e) => e.external_eligible(prefix),
            None => external_caller_eligible(source, prefix),
        }
    }

    fn external_supports(&self, source: &Source, prefix: &str) -> bool {
        match self.evidence.filter(|e| std::ptr::eq(source, e.source)) {
            Some(e) => e.supports(prefix),
            None => super::workspace_calls::external_import_supported(source, prefix),
        }
    }

    fn source(&self, key: &str) -> Option<&Source> {
        self.open.get(key).or_else(|| self.snapshots.get(key))
    }

    /// Construct a proof for only the exact path derived from a recognized
    /// Cargo root or direct declaration. This is called after adding its
    /// alternate-path absence fact, before any content read.
    fn seal_next(&self, key: &str) -> Option<ProvenSourcePath> {
        if !ordinary_key(key)
            || !self.index.semantic_closed_candidate(self.root, key)
            || self.proof.absent.iter().any(|path| path == key)
            || self.proof.alternate_root.as_deref() == Some(key)
        {
            return None;
        }
        let mut pending = self.proof.clone();
        if !pending.present.iter().any(|path| path == key) {
            if pending.present_count() >= MAX_PRESENT {
                return None;
            }
            pending.present.push(key.to_owned());
        }
        if !pending.aliases_clear(self.index) || !pending.metadata_valid(self.index) {
            return None;
        }
        Some(ProvenSourcePath {
            root: self.root.to_owned(),
            key: key.to_owned(),
        })
    }

    fn ensure_source(&mut self, key: &str, allow_imports: bool) -> Option<()> {
        if let Some(source) = self.open.get(key).or_else(|| self.snapshots.get(key)) {
            if source.key != key
                || !current(self.index, source)
                || !self.eligible(source, allow_imports)
            {
                return None;
            }
            return self.proof.add_checked_source(self.index, source);
        }
        if !self.allow_ancestors || self.snapshots.len() >= 8 {
            return None;
        }
        let sealed = self.seal_next(key)?;
        let source = self
            .index
            .semantic_proven_rust_source(&sealed, self.budget)?;
        if source.key != key || !current(self.index, &source) || !eligible(&source, false) {
            return None;
        }
        self.proof.add_checked_source(self.index, &source)?;
        self.snapshots.insert(key.to_owned(), source);
        Some(())
    }

    fn edge(
        &mut self,
        parent: &str,
        src_dir: &str,
        modules: &[&str],
        caller: Option<(&[&str], &Source)>,
    ) -> Option<String> {
        let (name, parents) = modules.split_last()?;
        let visibility = match caller {
            None => Visibility::PublicOnly,
            Some((path, _)) if path.starts_with(parents) => Visibility::PrivateOk,
            Some(_) => Visibility::CrateOk,
        };
        if !direct_module(self.source(parent)?, name, visibility) {
            return None;
        }
        let dir = format!("{src_dir}/{}", modules.join("/"));
        let flat = format!("{dir}.rs");
        let nested = format!("{dir}/mod.rs");
        let (present, absent) = match (
            self.index.entries.contains_key(&flat),
            self.index.entries.contains_key(&nested),
        ) {
            (true, false) => (flat, nested),
            (false, true) => (nested, flat),
            _ => return None,
        };
        if self.proof.alternate_root.as_ref() == Some(&present) {
            return None;
        }
        self.proof.add_absent(self.index, absent)?;
        Some(present)
    }

    fn walk(
        &mut self,
        root_key: &str,
        src_dir: &str,
        modules: &[&str],
        caller: Option<(&[&str], &Source)>,
    ) -> Option<String> {
        let mut parent = root_key.to_owned();
        for i in 0..modules.len() {
            let child = self.edge(&parent, src_dir, &modules[..=i], caller)?;
            self.ensure_source(
                &child,
                caller.is_some_and(|(_, source)| source.key == child),
            )?;
            parent = child;
        }
        Some(parent)
    }

    /// Final leaf alone can remain unread until the exact indexed function
    /// and resolver consistency are established by workspace_calls.
    fn finish(
        mut self,
        root_key: &str,
        src_dir: &str,
        modules: &[&str],
        caller: Option<(&[&str], &Source)>,
    ) -> Option<LexicalLeaf> {
        let target = if let Some((_, parents)) = modules.split_last() {
            let parent = self.walk(root_key, src_dir, parents, caller)?;
            self.edge(&parent, src_dir, modules, caller)?
        } else {
            root_key.to_owned()
        };
        if caller.is_some_and(|(_, source)| source.key == target) {
            return None;
        }
        let closed = !self.open.contains_key(&target);
        if let Some(source) = self
            .open
            .get(&target)
            .or_else(|| self.snapshots.get(&target))
        {
            if source.key != target || !current(self.index, source) || !eligible(source, false) {
                return None;
            }
            self.proof.add_checked_source(self.index, source)?;
        } else {
            // Root/parents were already ensured by their manifest/edge
            // proof. Only an actual non-root final module can be deferred.
            if modules.is_empty() {
                return None;
            }
            self.seal_next(&target)?;
            if !self.proof.present.contains(&target) {
                self.proof.present.push(target.clone());
            }
        }
        if !self.proof.aliases_clear(self.index) {
            return None;
        }
        Some(LexicalLeaf {
            snapshot: self.snapshots.remove(&target),
            key: target,
            closed,
            proof: self.proof,
        })
    }

    fn crate_root(
        &mut self,
        package_root: &str,
        library_only: bool,
        caller: Option<&Source>,
    ) -> Option<String> {
        self.crate_root_with_dual(
            package_root,
            library_only,
            caller,
            package_root == self.root,
        )
    }

    fn crate_root_with_dual(
        &mut self,
        package_root: &str,
        library_only: bool,
        caller: Option<&Source>,
        allow_dual: bool,
    ) -> Option<String> {
        let src_dir = format!("{package_root}/src");
        let lib = format!("{src_dir}/lib.rs");
        let main = format!("{src_dir}/main.rs");
        let present = match (
            self.index.entries.contains_key(&lib),
            self.index.entries.contains_key(&main),
        ) {
            (true, false) => {
                self.proof.add_absent(self.index, main)?;
                lib
            }
            (false, true) if !library_only => {
                self.proof.add_absent(self.index, lib)?;
                main
            }
            // Actual conventional package, exact open root caller only.
            // Never infer which crate owns a non-root file shared by
            // main.rs and lib.rs. The alternate path is metadata-only.
            (true, true) if self.allow_ancestors && !library_only && allow_dual => {
                let caller = caller?;
                if !self
                    .open
                    .get(&caller.key)
                    .is_some_and(|live| std::ptr::eq(live, caller))
                {
                    return None;
                }
                let (chosen, alternate) = if caller.key == main {
                    (main, lib)
                } else if caller.key == lib {
                    (lib, main)
                } else {
                    return None;
                };
                self.proof.add_alternate_root(self.index, alternate)?;
                chosen
            }
            _ => return None,
        };
        self.proof
            .add_absent(self.index, format!("{src_dir}/bin"))?;
        self.proof
            .add_absent(self.index, format!("{package_root}/build.rs"))?;
        self.proof
            .add_absent(self.index, format!("{package_root}/.cargo"))?;
        self.ensure_source(&present, caller.is_some_and(|source| source.key == present))?;
        Some(present)
    }
}

#[cfg(test)]
fn lexical_proof(
    index: &Index,
    open: &HashMap<String, Source>,
    root: &str,
    caller: &Source,
    target: &Source,
    module_segments: &[&str],
) -> Option<ModuleProof> {
    lexical_written_proof(index, open, root, caller, target, "crate", module_segments)
}

#[cfg(test)]
fn lexical_written_proof(
    index: &Index,
    open: &HashMap<String, Source>,
    root: &str,
    caller: &Source,
    target: &Source,
    prefix: &str,
    module_segments: &[&str],
) -> Option<ModuleProof> {
    let leaf = lexical_written_leaf(index, open, root, caller, prefix, module_segments)?;
    (!leaf.closed
        && open
            .get(&leaf.key)
            .is_some_and(|live| std::ptr::eq(live, target)))
    .then_some(leaf.proof)
}

#[cfg(test)]
fn lexical_written_leaf(
    index: &Index,
    open: &HashMap<String, Source>,
    root: &str,
    caller: &Source,
    prefix: &str,
    module_segments: &[&str],
) -> Option<LexicalLeaf> {
    written_leaf(
        ProofGraph::new(index, open, root, false, &mut SemanticReadBudget::default()),
        caller,
        prefix,
        module_segments,
    )
}

fn written_leaf(
    graph: ProofGraph<'_, '_>,
    caller: &Source,
    prefix: &str,
    module_segments: &[&str],
) -> Option<LexicalLeaf> {
    let root = graph.root;
    written_package_leaf(graph, root, caller, prefix, module_segments, true)
}

fn written_package_leaf(
    mut graph: ProofGraph<'_, '_>,
    package_root: &str,
    caller: &Source,
    prefix: &str,
    module_segments: &[&str],
    allow_dual: bool,
) -> Option<LexicalLeaf> {
    if !ordinary_key(graph.root)
        || graph.index.entries.len() > MAX_INDEX_KEYS
        || module_segments.len() > MAX_MODULE_DEPTH * 2
        || !graph
            .open
            .get(&caller.key)
            .is_some_and(|live| std::ptr::eq(live, caller))
    {
        return None;
    }
    let crate_root = graph.crate_root_with_dual(package_root, false, Some(caller), allow_dual)?;
    let src_dir = format!("{package_root}/src");
    let caller_path = caller_modules(&src_dir, &crate_root, caller)?;
    let mut absolute = match prefix {
        "crate" => Vec::new(),
        "self" => caller_path.clone(),
        "super" => {
            let mut path = caller_path.clone();
            path.pop()?;
            path
        }
        _ => return None,
    };
    let mut rest = module_segments;
    if prefix == "super" {
        while rest.first() == Some(&"super") {
            absolute.pop()?;
            rest = &rest[1..];
        }
    }
    if !rest.iter().all(|name| module_name(name)) {
        return None;
    }
    absolute.extend_from_slice(rest);
    if absolute.len() > MAX_MODULE_DEPTH || absolute.first() == Some(&"bin") {
        return None;
    }
    let verified_caller = graph.walk(
        &crate_root,
        &src_dir,
        &caller_path,
        Some((&caller_path, caller)),
    )?;
    if verified_caller != caller.key {
        return None;
    }
    graph.finish(
        &crate_root,
        &src_dir,
        &absolute,
        Some((&caller_path, caller)),
    )
}

fn workspace_dependency_leaf(
    index: &Index,
    open: &HashMap<String, Source>,
    root: &str,
    evidence: &CallerEvidence<'_>,
    dependency_ident: &str,
    module_segments: &[&str],
    budget: &mut SemanticReadBudget,
) -> Option<LexicalLeaf> {
    let caller = evidence.source;
    let root_text = index.semantic_manifest(root)??;
    if let Some(package) = manifest::package_manifest(&root_text, false) {
        if !root_package_import_prefixes_verified_with_evidence(
            index, root, evidence, &package, None,
        ) {
            return None;
        }
        return implicit_library_leaf(
            ProofGraph::new(index, open, root, true, budget).with_evidence(evidence),
            caller,
            &package,
            dependency_ident,
            module_segments,
        );
    }
    if let Some(package) = manifest::package_manifest(&root_text, true) {
        return root_package_dependency_leaf(
            ProofGraph::new(index, open, root, true, budget).with_evidence(evidence),
            caller,
            &package,
            dependency_ident,
            module_segments,
        );
    }
    if let Some((package, members)) = manifest::hybrid_manifest(&root_text) {
        let mut graph = ProofGraph::new(index, open, root, true, budget).with_evidence(evidence);
        if exact_root_caller(root, caller) {
            if !root_dependency_caller(&graph, caller, dependency_ident, module_segments) {
                return None;
            }
            let verified = verified_hybrid_dependencies(index, open, root, &package, &members)?;
            return verified_root_route(
                graph,
                caller,
                &package,
                &verified.root,
                dependency_ident,
                module_segments,
            );
        }
        // No member shared-module ownership inference. The hybrid member
        // caller must be its own exact live conventional root.
        let caller_member = *members
            .iter()
            .find(|member| exact_root_caller(&format!("{root}/{member}"), caller))?;
        if !evidence.external_eligible(dependency_ident)
            || !open
                .get(&caller.key)
                .is_some_and(|live| std::ptr::eq(live, caller))
            || !hybrid_root_layout(index, root)
        {
            return None;
        }
        let verified = verified_hybrid_dependencies(index, open, root, &package, &members)?;
        let member_root = format!("{root}/{caller_member}");
        let (_, default, _) = verified
            .members
            .iter()
            .find(|(name, _, _)| *name == caller_member)?;
        if default == dependency_ident {
            if !verified.member_prefixes_verified(index, &member_root, caller_member, evidence) {
                return None;
            }
            add_hybrid_member_context(&mut graph, caller_member)?;
            let leaf = implicit_package_library_leaf(
                graph,
                &member_root,
                caller,
                default,
                dependency_ident,
                module_segments,
            )?;
            return hybrid_root_layout(index, root).then_some(leaf);
        }
        let target =
            verified.member_target_with_evidence(caller_member, evidence, dependency_ident)?;
        let leaf = workspace_leaf(
            graph,
            (caller_member, target),
            caller,
            dependency_ident,
            module_segments,
            false,
        )?;
        return hybrid_root_layout(index, root).then_some(leaf);
    }
    let members = manifest::workspace_members(&root_text)?;
    let member_dirs: Vec<_> = members
        .iter()
        .map(|member| format!("{root}/{member}"))
        .collect();
    if member_dirs
        .iter()
        .any(|dir| !ordinary_key(dir) || open.contains_key(&format!("{dir}/Cargo.toml")))
    {
        return None;
    }
    let texts = index.semantic_member_manifests(root, &member_dirs)?;
    if texts.len() != member_dirs.len()
        || texts
            .iter()
            .zip(&member_dirs)
            .any(|((dir, _), expected)| dir != expected)
    {
        return None;
    }
    let packages = texts
        .iter()
        .map(|(_, text)| manifest::package_manifest(text, true))
        .collect::<Option<Vec<_>>>()?;
    let (caller_member, target_member) =
        workspace_edge_plan_with_evidence(root, &members, &packages, evidence, dependency_ident)?;
    workspace_leaf(
        ProofGraph::new(index, open, root, true, budget).with_evidence(evidence),
        (caller_member, target_member),
        caller,
        dependency_ident,
        module_segments,
        true,
    )
}

/// The exact direct-dependency manifest batch has been validated as a
/// whole, even when this particular call targets the local or implicit
/// library crate. No source snapshots or persistent cache are held.
struct VerifiedRootDeps<'a> {
    names: Vec<(String, &'a str)>,
}

impl<'a> VerifiedRootDeps<'a> {
    fn target(&self, dependency_ident: &str) -> Option<&'a str> {
        self.names
            .iter()
            .find(|(name, _)| name == dependency_ident)
            .map(|(_, path)| *path)
    }
}

fn verified_root_dependencies<'a>(
    index: &Index,
    open: &HashMap<String, Source>,
    root: &str,
    package: &manifest::Package<'a>,
) -> Option<VerifiedRootDeps<'a>> {
    let paths = package.direct_path_dirs()?;
    let dirs: Vec<_> = paths.iter().map(|path| format!("{root}/{path}")).collect();
    if dirs
        .iter()
        .any(|dir| !ordinary_key(dir) || open.contains_key(&format!("{dir}/Cargo.toml")))
    {
        return None;
    }
    let texts = index.semantic_member_manifests(root, &dirs)?;
    if texts.len() != dirs.len()
        || texts
            .iter()
            .zip(&dirs)
            .any(|((dir, _), expected)| dir != expected)
    {
        return None;
    }
    let packages = texts
        .iter()
        .map(|(_, text)| manifest::package_manifest(text, false))
        .collect::<Option<Vec<_>>>()?;
    validate_root_dependency_packages(package, &packages)
}

/// Hybrid Cargo root: verify the entire explicit listed member batch,
/// including the root's direct edges and each listed member's direct
/// edges. Every target is dependency-free, so transitive edges and cycles
/// cannot enter this deliberately small graph.
struct VerifiedHybridDeps<'a> {
    root: VerifiedRootDeps<'a>,
    members: Vec<(&'a str, String, VerifiedRootDeps<'a>)>,
}

impl<'a> VerifiedHybridDeps<'a> {
    #[cfg(test)]
    fn member_target(
        &self,
        member: &str,
        caller: &Source,
        dependency_ident: &str,
    ) -> Option<&'a str> {
        self.member_target_with_evidence(member, &CallerEvidence::new(caller), dependency_ident)
    }

    fn member_target_with_evidence(
        &self,
        member: &str,
        evidence: &CallerEvidence<'_>,
        dependency_ident: &str,
    ) -> Option<&'a str> {
        let (_, _, edges) = self.members.iter().find(|(name, _, _)| *name == member)?;
        let prefixes = evidence.prefixes.as_ref()?;
        if prefixes.iter().any(|prefix| edges.target(prefix).is_none()) {
            return None;
        }
        edges.target(dependency_ident)
    }

    fn member_prefixes_verified(
        &self,
        index: &Index,
        member_root: &str,
        member: &str,
        evidence: &CallerEvidence<'_>,
    ) -> bool {
        let caller = evidence.source;
        let Some((_, default, edges)) = self.members.iter().find(|(name, _, _)| *name == member)
        else {
            return false;
        };
        let Some(prefixes) = evidence.prefixes.as_ref() else {
            return false;
        };
        let main = format!("{member_root}/src/main.rs");
        let lib = format!("{member_root}/src/lib.rs");
        let implicit = caller.key == main
            && index.entries.contains_key(&main)
            && index.entries.contains_key(&lib);
        prefixes
            .iter()
            .all(|&prefix| edges.target(prefix).is_some() || implicit && default == prefix)
    }

    #[cfg(test)]
    fn target(&self, dependency_ident: &str) -> Option<&'a str> {
        self.root.target(dependency_ident)
    }
}

fn verified_hybrid_dependencies<'a>(
    index: &Index,
    open: &HashMap<String, Source>,
    root: &str,
    package: &manifest::Package<'a>,
    members: &[&'a str],
) -> Option<VerifiedHybridDeps<'a>> {
    let dirs: Vec<_> = members
        .iter()
        .map(|member| format!("{root}/{member}"))
        .collect();
    if dirs
        .iter()
        .any(|dir| !ordinary_key(dir) || open.contains_key(&format!("{dir}/Cargo.toml")))
    {
        return None;
    }
    let texts = index.semantic_member_manifests(root, &dirs)?;
    if texts.len() != dirs.len()
        || texts
            .iter()
            .zip(&dirs)
            .any(|((dir, _), expected)| dir != expected)
    {
        return None;
    }
    let packages = texts
        .iter()
        .map(|(_, text)| manifest::package_manifest(text, true))
        .collect::<Option<Vec<_>>>()?;
    validate_hybrid_dependency_packages(package, members, &packages)
}

fn validate_hybrid_dependency_packages<'a>(
    package: &manifest::Package<'a>,
    members: &[&'a str],
    dependencies: &[manifest::Package<'_>],
) -> Option<VerifiedHybridDeps<'a>> {
    if !package.dependency_free() {
        package.direct_path_dirs()?;
    }
    if members.is_empty() || members.len() > 8 || members.len() != dependencies.len() {
        return None;
    }
    let mut names = std::collections::HashSet::new();
    let root_name = manifest::crate_name(package.name);
    if !external_crate_name(&root_name) {
        return None;
    }
    names.insert(root_name.to_ascii_lowercase());
    for actual in dependencies {
        let name = manifest::crate_name(actual.name);
        if !actual.member_paths_only()
            || !external_crate_name(&name)
            || !names.insert(name.to_ascii_lowercase())
        {
            return None;
        }
    }
    // All edges are resolved only against exact explicitly listed members.
    // No member can target the root, itself or a dependency-bearing
    // member. This excludes every transitive dependency and cycle.
    let verify_edges =
        |source: Option<&str>, pkg: &manifest::Package<'_>| -> Option<VerifiedRootDeps<'a>> {
            let mut aliases = std::collections::HashSet::new();
            let mut targets = std::collections::HashSet::new();
            let mut edges = Vec::new();
            for edge in &pkg.path_deps {
                let resolved = match source {
                    Some(member) => manifest::member_dependency(member, edge.path)?,
                    None => edge.path.to_owned(),
                };
                let j = members.iter().position(|member| *member == resolved)?;
                let actual = &dependencies[j];
                let actual_name = manifest::crate_name(actual.name);
                let alias = manifest::crate_name(edge.key);
                let folded = alias.to_ascii_lowercase();
                if source == Some(members[j])
                    || !actual.dependency_free()
                    || edge.package_name != actual.name
                    || !targets.insert(j)
                    || !external_crate_name(&alias)
                    || !aliases.insert(folded.clone())
                    || names.contains(&folded) && alias != actual_name
                {
                    return None;
                }
                edges.push((alias, members[j]));
            }
            Some(VerifiedRootDeps { names: edges })
        };
    let root = verify_edges(None, package)?;
    let mut member_edges = Vec::with_capacity(members.len());
    for (&member, actual) in members.iter().zip(dependencies) {
        member_edges.push((
            member,
            actual.default_library_name()?,
            verify_edges(Some(member), actual)?,
        ));
    }
    Some(VerifiedHybridDeps {
        root,
        members: member_edges,
    })
}

/// The registered hybrid package itself must have at least one exact
/// standard root. Metadata only; its contents do not participate in a
/// member-to-member proof. No extra path or broad directory search.
fn hybrid_root_layout(index: &Index, root: &str) -> bool {
    let mut present = Vec::new();
    let mut absent = vec![
        format!("{root}/src/bin"),
        format!("{root}/build.rs"),
        format!("{root}/.cargo"),
    ];
    for name in ["main.rs", "lib.rs"] {
        let key_name = format!("{root}/src/{name}");
        if let Some(entry) = index.entries.get(&key_name) {
            if entry.lang != Lang::Rust || !ordinary_key(&entry.uri) || key(&entry.uri) != key_name
            {
                return false;
            }
            present.push(key_name);
        } else {
            absent.push(key_name);
        }
    }
    let evidence = ModuleProof {
        present,
        absent,
        ..ModuleProof::default()
    };
    !evidence.present.is_empty() && evidence.aliases_clear(index) && evidence.metadata_valid(index)
}

fn add_hybrid_member_context(graph: &mut ProofGraph<'_, '_>, member: &str) -> Option<()> {
    let root = graph.root;
    for path in [
        format!("{root}/.cargo"),
        format!("{root}/build.rs"),
        format!("{root}/src/bin"),
    ] {
        graph.proof.add_absent(graph.index, path)?;
    }
    for prefix in manifest::intermediate_prefixes(member) {
        graph
            .proof
            .add_absent(graph.index, format!("{root}/{prefix}/Cargo.toml"))?;
        graph
            .proof
            .add_absent(graph.index, format!("{root}/{prefix}/.cargo"))?;
    }
    Some(())
}

fn exact_root_caller(root: &str, caller: &Source) -> bool {
    caller.key == format!("{root}/src/main.rs") || caller.key == format!("{root}/src/lib.rs")
}

/// A conventional package may use the existing implicit same-package
/// library graph or one exact declared path dependency, but neither path
/// proceeds before the shared manifest batch is fully verified.
fn root_package_dependency_leaf(
    graph: ProofGraph<'_, '_>,
    caller: &Source,
    package: &manifest::Package<'_>,
    dependency_ident: &str,
    modules: &[&str],
) -> Option<LexicalLeaf> {
    if !root_dependency_caller(&graph, caller, dependency_ident, modules) {
        return None;
    }
    let verified = verified_root_dependencies(graph.index, graph.open, graph.root, package)?;
    verified_root_route(graph, caller, package, &verified, dependency_ident, modules)
}

fn verified_root_route(
    graph: ProofGraph<'_, '_>,
    caller: &Source,
    package: &manifest::Package<'_>,
    verified: &VerifiedRootDeps<'_>,
    dependency_ident: &str,
    modules: &[&str],
) -> Option<LexicalLeaf> {
    let fallback;
    let evidence = if let Some(evidence) = graph.evidence.filter(|e| std::ptr::eq(e.source, caller))
    {
        evidence
    } else {
        fallback = CallerEvidence::new(caller);
        &fallback
    };
    if !root_package_import_prefixes_verified_with_evidence(
        graph.index,
        graph.root,
        evidence,
        package,
        Some(verified),
    ) {
        return None;
    }
    if package.default_library_name().as_deref() == Some(dependency_ident) {
        implicit_library_leaf(graph, caller, package, dependency_ident, modules)
    } else {
        root_dependency_graph(
            graph,
            caller,
            verified.target(dependency_ident)?,
            dependency_ident,
            modules,
        )
    }
}

/// Multiple imported external prefixes must all be declared in the exact
/// already-read graph, not merely the candidate's prefix. The package's
/// implicit default library is available only to its exact main root with
/// both conventional indexed roots. Registry names do not establish edges.
#[cfg(test)]
fn root_package_import_prefixes_verified(
    index: &Index,
    root: &str,
    caller: &Source,
    package: &manifest::Package<'_>,
    verified: Option<&VerifiedRootDeps<'_>>,
) -> bool {
    root_package_import_prefixes_verified_with_evidence(
        index,
        root,
        &CallerEvidence::new(caller),
        package,
        verified,
    )
}

fn root_package_import_prefixes_verified_with_evidence(
    index: &Index,
    root: &str,
    evidence: &CallerEvidence<'_>,
    package: &manifest::Package<'_>,
    verified: Option<&VerifiedRootDeps<'_>>,
) -> bool {
    let caller = evidence.source;
    let Some(prefixes) = evidence.prefixes.as_ref() else {
        return false;
    };
    if prefixes.is_empty() {
        return true;
    }
    let default = package.default_library_name();
    let main = format!("{root}/src/main.rs");
    let lib = format!("{root}/src/lib.rs");
    let implicit = caller.key == main
        && index.entries.contains_key(&main)
        && index.entries.contains_key(&lib)
        && default.as_deref().is_some_and(external_crate_name);
    prefixes.iter().all(|&prefix| {
        verified.is_some_and(|deps| deps.target(prefix).is_some())
            || implicit && default.as_deref() == Some(prefix)
    })
}

fn validate_root_dependency_packages<'a>(
    package: &manifest::Package<'a>,
    dependencies: &[manifest::Package<'_>],
) -> Option<VerifiedRootDeps<'a>> {
    let dirs = package.direct_path_dirs()?;
    if dirs.len() != dependencies.len() {
        return None;
    }
    let mut names = std::collections::HashSet::new();
    let root_name = manifest::crate_name(package.name);
    if !external_crate_name(&root_name) {
        return None;
    }
    names.insert(root_name.to_ascii_lowercase());
    // Actual package names and caller-visible aliases are separate
    // identities. Prove every target name first, then reject any alias
    // collision with the root or another actual package/extern spelling.
    for (edge, actual) in package.path_deps.iter().zip(dependencies) {
        let actual_name = manifest::crate_name(actual.name);
        if edge.package_name != actual.name
            || !actual.dependency_free()
            || !external_crate_name(&actual_name)
            || !names.insert(actual_name.to_ascii_lowercase())
        {
            return None;
        }
    }
    let mut aliases = std::collections::HashSet::new();
    let mut targets = Vec::with_capacity(dirs.len());
    for (edge, actual) in package.path_deps.iter().zip(dependencies) {
        let alias = manifest::crate_name(edge.key);
        let actual_name = manifest::crate_name(actual.name);
        let folded = alias.to_ascii_lowercase();
        if !external_crate_name(&alias)
            || !aliases.insert(folded.clone())
            || names.contains(&folded) && alias != actual_name
        {
            return None;
        }
        targets.push((alias, edge.path));
    }
    Some(VerifiedRootDeps { names: targets })
}

#[cfg(test)]
fn root_dependency_target<'a>(
    package: &manifest::Package<'a>,
    dependencies: &[manifest::Package<'_>],
    dependency_ident: &str,
) -> Option<&'a str> {
    validate_root_dependency_packages(package, dependencies)?.target(dependency_ident)
}

fn root_dependency_caller(
    graph: &ProofGraph<'_, '_>,
    caller: &Source,
    dependency_ident: &str,
    modules: &[&str],
) -> bool {
    let root = graph.root;
    graph.allow_ancestors
        && exact_root_caller(root, caller)
        && graph
            .open
            .get(&caller.key)
            .is_some_and(|live| std::ptr::eq(live, caller))
        && graph.external_eligible(caller, dependency_ident)
        && external_crate_name(dependency_ident)
        && caller.file.named(dependency_ident).next().is_none()
        && modules.len() <= MAX_MODULE_DEPTH
        && modules.first() != Some(&"bin")
        && modules.iter().all(|name| module_name(name))
}

fn root_dependency_graph(
    mut graph: ProofGraph<'_, '_>,
    caller: &Source,
    target_member: &str,
    dependency_ident: &str,
    modules: &[&str],
) -> Option<LexicalLeaf> {
    if !root_dependency_caller(&graph, caller, dependency_ident, modules) {
        return None;
    }
    let root = graph.root;
    let target_root = format!("{root}/{target_member}");
    // Repeat only the selected dependency's already checked ancestor
    // absence facts in the existing graph metadata proof.
    for prefix in manifest::intermediate_prefixes(target_member) {
        graph
            .proof
            .add_absent(graph.index, format!("{root}/{prefix}/Cargo.toml"))?;
        graph
            .proof
            .add_absent(graph.index, format!("{root}/{prefix}/.cargo"))?;
    }
    let caller_root = graph.crate_root(root, false, Some(caller))?;
    if caller_root != caller.key {
        return None;
    }
    let target_crate = graph.crate_root(&target_root, true, None)?;
    let target_dir = format!("{target_root}/src");
    graph.finish(&target_crate, &target_dir, modules, None)
}

/// The default library of the same actual conventional Cargo package is
/// implicitly available to its binary through the external prelude. Only
/// the exact live main.rs caller and the exact default library name are
/// supported; no inferred membership of non-root/shared modules.
fn implicit_library_leaf(
    graph: ProofGraph<'_, '_>,
    caller: &Source,
    package: &manifest::Package<'_>,
    dependency_ident: &str,
    modules: &[&str],
) -> Option<LexicalLeaf> {
    let root = graph.root;
    implicit_package_library_leaf(
        graph,
        root,
        caller,
        &package.default_library_name()?,
        dependency_ident,
        modules,
    )
}

fn implicit_package_library_leaf(
    mut graph: ProofGraph<'_, '_>,
    root: &str,
    caller: &Source,
    default_library_name: &str,
    dependency_ident: &str,
    modules: &[&str],
) -> Option<LexicalLeaf> {
    let src_dir = format!("{root}/src");
    let main = format!("{src_dir}/main.rs");
    let lib = format!("{src_dir}/lib.rs");
    if !graph.allow_ancestors
        || caller.key != main
        || !graph
            .open
            .get(&main)
            .is_some_and(|live| std::ptr::eq(live, caller))
        || !graph.index.entries.contains_key(&main)
        || !graph.index.entries.contains_key(&lib)
        || !graph.external_eligible(caller, dependency_ident)
        || !external_crate_name(dependency_ident)
        || default_library_name != dependency_ident
        || caller.file.named(dependency_ident).next().is_some()
        || modules.len() > MAX_MODULE_DEPTH
        || modules
            .first()
            .is_some_and(|name| matches!(*name, "bin" | "main" | "lib"))
        || !modules.iter().all(|name| module_name(name))
    {
        return None;
    }
    graph
        .proof
        .add_absent(graph.index, format!("{root}/.cargo"))?;
    graph
        .proof
        .add_absent(graph.index, format!("{root}/build.rs"))?;
    graph
        .proof
        .add_absent(graph.index, format!("{src_dir}/bin"))?;
    // Both exact roots are actual sources in this proof: the binary
    // caller must be live, and the library is the explicit target crate.
    // A closed lib.rs may only use the existing sealed-root snapshot path.
    graph.ensure_source(&main, graph.external_supports(caller, dependency_ident))?;
    graph.ensure_source(&lib, false)?;
    graph.finish(&lib, &src_dir, modules, None)
}

fn external_crate_name(name: &str) -> bool {
    module_name(name)
        && !matches!(
            name,
            "std" | "core" | "alloc" | "proc_macro" | "test" | "proc_macro2"
        )
}

/// Validate the entire bounded member/edge declaration graph before
/// selecting the exact caller -> target edge. Only explicit package
/// renames; no cyclic/duplicate edges or normalized name collisions.
#[cfg(test)]
fn workspace_edge<'a>(
    root: &str,
    members: &[&'a str],
    packages: &[manifest::Package<'_>],
    caller: &Source,
    target: &Source,
    dependency_ident: &str,
) -> Option<(&'a str, &'a str)> {
    let (from, to) = workspace_edge_plan(root, members, packages, caller, dependency_ident)?;
    target
        .key
        .starts_with(&format!("{root}/{to}/src/"))
        .then_some((from, to))
}

#[cfg(test)]
fn workspace_edge_plan<'a>(
    root: &str,
    members: &[&'a str],
    packages: &[manifest::Package<'_>],
    caller: &Source,
    dependency_ident: &str,
) -> Option<(&'a str, &'a str)> {
    workspace_edge_plan_with_evidence(
        root,
        members,
        packages,
        &CallerEvidence::new(caller),
        dependency_ident,
    )
}

fn workspace_edge_plan_with_evidence<'a>(
    root: &str,
    members: &[&'a str],
    packages: &[manifest::Package<'_>],
    evidence: &CallerEvidence<'_>,
    dependency_ident: &str,
) -> Option<(&'a str, &'a str)> {
    let caller = evidence.source;
    if members.len() > 8
        || members.len() != packages.len()
        || !external_crate_name(dependency_ident)
    {
        return None;
    }
    let mut names = std::collections::HashSet::new();
    for package in packages {
        let name = manifest::crate_name(package.name);
        if !external_crate_name(&name) || !names.insert(name.to_ascii_lowercase()) {
            return None;
        }
    }
    let mut edges = vec![Vec::new(); members.len()];
    for (i, package) in packages.iter().enumerate() {
        let mut targets = std::collections::HashSet::new();
        let mut aliases = std::collections::HashSet::new();
        for edge in &package.path_deps {
            let path = manifest::member_dependency(members[i], edge.path)?;
            let j = members.iter().position(|member| *member == path)?;
            let alias = manifest::crate_name(edge.key);
            let actual = manifest::crate_name(packages[j].name);
            let folded = alias.to_ascii_lowercase();
            if i == j
                || edge.package_name != packages[j].name
                || !targets.insert(j)
                || !external_crate_name(&alias)
                || !aliases.insert(folded.clone())
                || names.contains(&folded) && alias != actual
            {
                return None;
            }
            edges[i].push((j, alias));
        }
    }
    // Tiny graph (at most 8 vertices). A transitive reachability closure
    // detects cycles without recursion or walking arbitrary source trees.
    let mut reach: Vec<u8> = edges
        .iter()
        .map(|list| list.iter().fold(0, |mask, (j, _)| mask | 1 << *j))
        .collect();
    for k in 0..members.len() {
        let via = reach[k];
        for row in &mut reach {
            if *row & (1 << k) != 0 {
                *row |= via;
            }
        }
    }
    if reach.iter().enumerate().any(|(i, row)| row & (1 << i) != 0) {
        return None;
    }
    let member_of = |source: &Source| {
        members
            .iter()
            .position(|member| source.key.starts_with(&format!("{root}/{member}/src/")))
    };
    let i = member_of(caller)?;
    let prefixes = evidence.prefixes.as_ref()?;
    if prefixes
        .iter()
        .any(|prefix| !edges[i].iter().any(|(_, alias)| alias == *prefix))
    {
        return None;
    }
    let (j, _) = edges[i]
        .iter()
        .find(|(_, alias)| alias == dependency_ident)?;
    let j = *j;
    (i != j).then_some((members[i], members[j]))
}

#[cfg(test)]
fn lexical_workspace_proof(
    index: &Index,
    open: &HashMap<String, Source>,
    roots: (&str, &str, &str),
    sources: (&Source, &Source),
    dependency_ident: &str,
    modules: &[&str],
) -> Option<ModuleProof> {
    let (caller, target) = sources;
    let leaf = lexical_workspace_leaf(index, open, roots, caller, dependency_ident, modules)?;
    (!leaf.closed
        && open
            .get(&leaf.key)
            .is_some_and(|live| std::ptr::eq(live, target)))
    .then_some(leaf.proof)
}

#[cfg(test)]
fn lexical_workspace_leaf(
    index: &Index,
    open: &HashMap<String, Source>,
    roots: (&str, &str, &str),
    caller: &Source,
    dependency_ident: &str,
    modules: &[&str],
) -> Option<LexicalLeaf> {
    let (root, from, to) = roots;
    workspace_leaf(
        ProofGraph::new(index, open, root, false, &mut SemanticReadBudget::default()),
        (from, to),
        caller,
        dependency_ident,
        modules,
        true,
    )
}

fn workspace_leaf(
    mut graph: ProofGraph<'_, '_>,
    members: (&str, &str),
    caller: &Source,
    dependency_ident: &str,
    modules: &[&str],
    virtual_root: bool,
) -> Option<LexicalLeaf> {
    let (caller_member, target_member) = members;
    if caller_member == target_member
        || modules.len() > MAX_MODULE_DEPTH
        || modules.first() == Some(&"bin")
        || !modules.iter().all(|name| module_name(name))
        || !external_crate_name(dependency_ident)
        || !graph.external_eligible(caller, dependency_ident)
        || !graph
            .open
            .get(&caller.key)
            .is_some_and(|live| std::ptr::eq(live, caller))
    {
        return None;
    }
    let root = graph.root;
    let caller_root = format!("{root}/{caller_member}");
    let target_root = format!("{root}/{target_member}");
    graph
        .proof
        .add_absent(graph.index, format!("{root}/.cargo"))?;
    if virtual_root {
        graph.proof.add_absent(graph.index, format!("{root}/src"))?;
    } else {
        graph
            .proof
            .add_absent(graph.index, format!("{root}/src/bin"))?;
    }
    graph
        .proof
        .add_absent(graph.index, format!("{root}/build.rs"))?;
    // The manifest batch reader already proves every intermediate member
    // directory. Retain absence facts for both selected member chains in
    // the source graph too, including before a closed-source snapshot.
    // The existing MAX_ABSENT cap remains unchanged.
    for member in [caller_member, target_member] {
        for prefix in manifest::intermediate_prefixes(member) {
            graph
                .proof
                .add_absent(graph.index, format!("{root}/{prefix}/Cargo.toml"))?;
            graph
                .proof
                .add_absent(graph.index, format!("{root}/{prefix}/.cargo"))?;
        }
    }
    let caller_crate = graph.crate_root(&caller_root, false, Some(caller))?;
    let caller_dir = format!("{caller_root}/src");
    let caller_path = caller_modules(&caller_dir, &caller_crate, caller)?;
    let verified_caller = graph.walk(
        &caller_crate,
        &caller_dir,
        &caller_path,
        Some((&caller_path, caller)),
    )?;
    if verified_caller != caller.key {
        return None;
    }
    for path in &graph.proof.present {
        if graph
            .source(path)?
            .file
            .named(dependency_ident)
            .next()
            .is_some()
        {
            return None;
        }
    }
    let target_crate = graph.crate_root(&target_root, true, None)?;
    let target_dir = format!("{target_root}/src");
    graph.finish(&target_crate, &target_dir, modules, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> &'static str {
        if cfg!(windows) {
            "file:///c:/work/project"
        } else {
            "file:///work/project"
        }
    }

    fn uri(path: &str) -> String {
        format!("{}/{path}", root())
    }

    #[derive(Default)]
    struct Fixture {
        index: Index,
        open: HashMap<String, Source>,
    }

    impl Fixture {
        fn add(&mut self, path: &str, text: &str) {
            let source = Source::new(uri(path), Lang::Rust, text.to_owned()).unwrap();
            self.index.put(&source);
            self.open.insert(source.key.clone(), source);
        }

        fn proof(&self, caller: &str, target: &str, modules: &[&str]) -> Option<ModuleProof> {
            lexical_proof(
                &self.index,
                &self.open,
                root(),
                self.open.get(&uri(caller))?,
                self.open.get(&uri(target))?,
                modules,
            )
        }
    }

    #[test]
    fn conventional_root_and_direct_module_exactly_proven() {
        let mut f = Fixture::default();
        f.add(
            "src/main.rs",
            "mod math; fn main() { crate::math::add(1); }",
        );
        f.add("src/math.rs", "pub fn add(a: i32, b: i32) {}");
        let proof = f.proof("src/main.rs", "src/math.rs", &["math"]).unwrap();
        assert_eq!(proof.present, [uri("src/main.rs"), uri("src/math.rs")]);
        assert!(proof.absent.contains(&uri("src/lib.rs")));
        assert!(proof.absent.contains(&uri("src/math/mod.rs")));
        assert!(proof.absent.contains(&uri("src/bin")));
        // A pure lexical proof is not sufficient for actual diagnostics:
        // this fixture has no registered physical workspace at all.
        assert!(!proves_local_module_call(
            &f.index,
            &f.open,
            &f.open[&uri("src/main.rs")],
            &f.open[&uri("src/math.rs")],
            &["math"],
        ));
    }

    #[test]
    fn nested_module_and_sibling_caller_identity() {
        let mut f = Fixture::default();
        f.add("src/lib.rs", "mod outer; mod caller;");
        f.add("src/outer.rs", "pub(crate) mod child;");
        f.add(
            "src/caller/mod.rs",
            "fn call() { crate::outer::child::run(); }",
        );
        f.add("src/outer/child/mod.rs", "pub fn run(value: bool) {}");
        let proof = f
            .proof(
                "src/caller/mod.rs",
                "src/outer/child/mod.rs",
                &["outer", "child"],
            )
            .unwrap();
        assert!(proof.present.contains(&uri("src/lib.rs")));
        assert!(proof.present.contains(&uri("src/outer.rs")));
        assert!(proof.present.contains(&uri("src/caller/mod.rs")));
        assert!(proof.present.contains(&uri("src/outer/child/mod.rs")));
        assert!(proof.absent.contains(&uri("src/caller.rs")));
        assert!(proof.absent.contains(&uri("src/outer/mod.rs")));
        assert!(proof.absent.contains(&uri("src/outer/child.rs")));
    }

    #[test]
    fn nested_private_module_requires_caller_ancestor() {
        let mut f = Fixture::default();
        f.add("src/lib.rs", "mod outer;");
        f.add("src/outer/mod.rs", "mod child; mod caller;");
        f.add("src/outer/child.rs", "pub fn run() {}");
        f.add(
            "src/outer/caller.rs",
            "fn call() { crate::outer::child::run(); }",
        );
        assert!(f
            .proof("src/lib.rs", "src/outer/child.rs", &["outer", "child"])
            .is_none());
        assert!(f
            .proof(
                "src/outer/caller.rs",
                "src/outer/child.rs",
                &["outer", "child"]
            )
            .is_some());
    }

    #[test]
    fn missing_or_competing_root_files_and_modules_refused() {
        let mut f = Fixture::default();
        f.add("src/main.rs", "mod math;");
        f.add("src/math.rs", "pub fn f() {}");
        f.add("src/lib.rs", "mod math;");
        assert!(f.proof("src/main.rs", "src/math.rs", &["math"]).is_none());

        let mut f = Fixture::default();
        f.add("src/main.rs", "mod math;");
        f.add("src/math.rs", "pub fn f() {}");
        f.add("src/math/mod.rs", "pub fn f() {}");
        assert!(f.proof("src/main.rs", "src/math.rs", &["math"]).is_none());

        let mut f = Fixture::default();
        f.add("src/main.rs", "mod math;");
        f.add("src/other/math.rs", "pub fn f() {}");
        assert!(f
            .proof("src/main.rs", "src/other/math.rs", &["math"])
            .is_none());
    }

    #[test]
    fn no_attributes_macros_import_aliases_inline_or_undeclared_modules() {
        for root_text in [
            "#[path = \"math.rs\"] mod math;",
            "#[cfg(unix)] mod math;",
            "macro_rules! m { () => { mod math; } } m!();",
            "use somewhere::math;",
            "mod math { pub fn f() {} }",
            "mod math; mod math;",
            "fn nothing() {}",
        ] {
            let mut f = Fixture::default();
            f.add("src/main.rs", root_text);
            f.add("src/math.rs", "pub fn f() {}");
            assert!(
                f.proof("src/main.rs", "src/math.rs", &["math"]).is_none(),
                "{root_text:?}"
            );
        }
    }

    #[test]
    fn closed_or_stale_sources_case_aliases_and_other_callers_refused() {
        let mut f = Fixture::default();
        f.add("src/main.rs", "mod math;");
        f.add("src/math.rs", "pub fn f() {}");
        f.add("src/undeclared.rs", "fn x() {}");
        assert!(f
            .proof("src/undeclared.rs", "src/math.rs", &["math"])
            .is_none());
        let stale = Source::new(uri("src/math.rs"), Lang::Rust, "pub fn g() {}".into()).unwrap();
        f.index.put(&stale);
        assert!(f.proof("src/main.rs", "src/math.rs", &["math"]).is_none());
        f.open.remove(&uri("src/math.rs"));
        assert!(f.proof("src/main.rs", "src/math.rs", &["math"]).is_none());

        let mut f = Fixture::default();
        f.add("src/main.rs", "mod math;");
        f.add("src/math.rs", "pub fn f() {}");
        f.add("src/MATH.rs", "pub fn f() {}");
        assert!(f.proof("src/main.rs", "src/math.rs", &["math"]).is_none());

        let mut f = Fixture::default();
        f.add("src/lib.rs", "mod bin;");
        f.add("src/bin/mod.rs", "pub fn f() {}");
        assert!(f.proof("src/lib.rs", "src/bin/mod.rs", &["bin"]).is_none());
    }

    #[test]
    fn relative_paths_resolve_only_verified_module_chains() {
        let mut f = Fixture::default();
        f.add("src/lib.rs", "mod outer; mod sibling; pub fn root_fn() {}");
        f.add("src/outer.rs", "mod inner; pub fn parent_fn() {}");
        f.add("src/outer/inner.rs", "fn test() {}");
        f.add("src/sibling.rs", "pub fn f() {}");
        let proof = |caller: &str, target: &str, prefix: &str, modules: &[&str]| {
            lexical_written_proof(
                &f.index,
                &f.open,
                root(),
                &f.open[&uri(caller)],
                &f.open[&uri(target)],
                prefix,
                modules,
            )
        };
        assert!(proof("src/outer.rs", "src/outer/inner.rs", "self", &["inner"]).is_some());
        assert!(proof("src/outer/inner.rs", "src/outer.rs", "super", &[]).is_some());
        assert!(proof("src/outer/inner.rs", "src/lib.rs", "super", &["super"]).is_some());
        assert!(proof(
            "src/outer/inner.rs",
            "src/sibling.rs",
            "super",
            &["super", "sibling"]
        )
        .is_some());
        assert!(proof(
            "src/outer/inner.rs",
            "src/sibling.rs",
            "super",
            &["sibling"]
        )
        .is_none());
        assert!(proof("src/lib.rs", "src/sibling.rs", "super", &["sibling"]).is_none());
        assert!(proof("src/outer.rs", "src/sibling.rs", "self", &["sibling"]).is_none());
        assert!(proof(
            "src/outer.rs",
            "src/sibling.rs",
            "crate",
            &["super", "sibling"]
        )
        .is_none());
    }

    #[test]
    fn explicit_workspace_path_edge_and_public_module_graph() {
        let mut f = Fixture::default();
        f.add("app/src/main.rs", "fn main() { math::ops::add(1); }");
        f.add("math/src/lib.rs", "pub mod ops;");
        f.add("math/src/ops.rs", "pub fn add(x: i32, y: i32) {}");
        let caller = &f.open[&uri("app/src/main.rs")];
        let target = &f.open[&uri("math/src/ops.rs")];
        let app = "[package]\nname='app'\nversion='1.0.0'\nedition='2021'\n[dependencies]\nmath={path='../math'}";
        let math = "[package]\nname='math'\nversion='1.0.0'\nedition='2021'\n";
        let packages = [
            manifest::package_manifest(app, true).unwrap(),
            manifest::package_manifest(math, true).unwrap(),
        ];
        assert_eq!(
            workspace_edge(root(), &["app", "math"], &packages, caller, target, "math"),
            Some(("app", "math"))
        );
        assert!(workspace_edge(
            root(),
            &["app", "math"],
            &packages,
            caller,
            target,
            "unknown"
        )
        .is_none());
        let proof = lexical_workspace_proof(
            &f.index,
            &f.open,
            (root(), "app", "math"),
            (caller, target),
            "math",
            &["ops"],
        )
        .unwrap();
        assert!(proof.present.contains(&uri("app/src/main.rs")));
        assert!(proof.present.contains(&uri("math/src/lib.rs")));
        assert!(proof.present.contains(&uri("math/src/ops.rs")));
        assert!(proof.absent.contains(&uri("math/src/main.rs")));
        for new_manifest in [
            app.replace("math={", "alias={"),
            app.replace("../math", "../other"),
            app.replace("../math", "../../math"),
        ] {
            let invalid = [
                manifest::package_manifest(&new_manifest, true).unwrap(),
                manifest::package_manifest(math, true).unwrap(),
            ];
            assert!(
                workspace_edge(root(), &["app", "math"], &invalid, caller, target, "math")
                    .is_none()
            );
        }
        let cycle = format!("{math}[dependencies]\napp={{path='../app'}}");
        let cyclic = [
            manifest::package_manifest(app, true).unwrap(),
            manifest::package_manifest(&cycle, true).unwrap(),
        ];
        assert!(
            workspace_edge(root(), &["app", "math"], &cyclic, caller, target, "math").is_none()
        );
    }

    #[test]
    fn workspace_module_visibility_and_caller_shadow_fail_closed() {
        for library in ["mod ops;", "pub(crate) mod ops;", "pub(super) mod ops;"] {
            let mut f = Fixture::default();
            f.add("app/src/main.rs", "fn main() { math::ops::add(1); }");
            f.add("math/src/lib.rs", library);
            f.add("math/src/ops.rs", "pub fn add(x: i32, y: i32) {}");
            let caller = &f.open[&uri("app/src/main.rs")];
            let target = &f.open[&uri("math/src/ops.rs")];
            assert!(
                lexical_workspace_proof(
                    &f.index,
                    &f.open,
                    (root(), "app", "math"),
                    (caller, target),
                    "math",
                    &["ops"]
                )
                .is_none(),
                "{library}"
            );
        }
        let mut f = Fixture::default();
        f.add("app/src/main.rs", "mod math; fn main() { math::add(1); }");
        f.add("math/src/lib.rs", "pub fn add(x: i32, y: i32) {}");
        let caller = &f.open[&uri("app/src/main.rs")];
        let target = &f.open[&uri("math/src/lib.rs")];
        assert!(lexical_workspace_proof(
            &f.index,
            &f.open,
            (root(), "app", "math"),
            (caller, target),
            "math",
            &[]
        )
        .is_none());
    }

    #[test]
    fn manifest_edge_plans_package_name_independently_of_directory() {
        let mut f = Fixture::default();
        f.add("app/src/main.rs", "fn main() { my_math::ops::f(); }");
        f.add("math/src/lib.rs", "pub mod ops;");
        f.add("math/src/ops.rs", "pub fn f(x:i32) {}");
        let caller = &f.open[&uri("app/src/main.rs")];
        let app = "[package]\nname='app'\nversion='1.0.0'\nedition='2021'\n[dependencies]\nmy-math={path='../math'}";
        let math = "[package]\nname='my-math'\nversion='1.0.0'\nedition='2021'";
        let packages = [
            manifest::package_manifest(app, true).unwrap(),
            manifest::package_manifest(math, true).unwrap(),
        ];
        let (from, to) =
            workspace_edge_plan(root(), &["app", "math"], &packages, caller, "my_math").unwrap();
        let leaf = lexical_workspace_leaf(
            &f.index,
            &f.open,
            (root(), from, to),
            caller,
            "my_math",
            &["ops"],
        )
        .unwrap();
        assert_eq!(leaf.key, uri("math/src/ops.rs"));
        assert!(!leaf.closed);
        assert!(workspace_edge_plan(root(), &["app", "math"], &packages, caller, "math").is_none());
    }

    #[test]
    fn lexical_plan_declines_missing_or_unverified_live_parents() {
        let mut f = Fixture::default();
        f.add("src/main.rs", "mod a; fn main() { crate::a::b::f(); }");
        f.add("src/a.rs", "pub mod b;");
        f.add("src/a/b.rs", "pub fn f(x:i32) {}");
        assert!(lexical_written_leaf(
            &f.index,
            &f.open,
            root(),
            &f.open[&uri("src/main.rs")],
            "crate",
            &["a", "b"]
        )
        .is_some());
        f.open.remove(&uri("src/a.rs"));
        assert!(lexical_written_leaf(
            &f.index,
            &f.open,
            root(),
            &f.open[&uri("src/main.rs")],
            "crate",
            &["a", "b"]
        )
        .is_none());
        f.open.remove(&uri("src/a/b.rs"));
        // Without registered metadata, even a final leaf may not be read.
        assert!(lexical_written_leaf(
            &f.index,
            &f.open,
            root(),
            &f.open[&uri("src/main.rs")],
            "crate",
            &["a"]
        )
        .is_none());
    }

    #[test]
    fn conventional_dual_roots_require_exact_open_root_caller() {
        let mut f = Fixture::default();
        f.add("src/main.rs", "mod math; fn main(){crate::math::f(1);}");
        f.add("src/lib.rs", "mod util; pub fn run(){crate::util::g(1);}");
        f.add("src/math.rs", "pub fn f(x:bool){}");
        f.add("src/util.rs", "pub fn g(x:bool){}");
        let plan = |caller: &str, path: &[&str], actual: bool| {
            written_leaf(
                ProofGraph::new(
                    &f.index,
                    &f.open,
                    root(),
                    actual,
                    &mut SemanticReadBudget::default(),
                ),
                &f.open[&uri(caller)],
                "crate",
                path,
            )
        };
        let main = plan("src/main.rs", &["math"], true).unwrap();
        assert_eq!(main.key, uri("src/math.rs"));
        assert_eq!(
            main.proof.alternate_root.as_deref(),
            Some(uri("src/lib.rs").as_str())
        );
        assert!(!main.proof.present.contains(&uri("src/lib.rs")));
        assert!(main.snapshot.is_none());
        let lib = plan("src/lib.rs", &["util"], true).unwrap();
        assert_eq!(lib.key, uri("src/util.rs"));
        assert_eq!(
            lib.proof.alternate_root.as_deref(),
            Some(uri("src/main.rs").as_str())
        );
        assert!(!lib.proof.present.contains(&uri("src/main.rs")));
        assert!(plan("src/main.rs", &["math"], false).is_none()); // no recognized manifest
        assert!(plan("src/math.rs", &["util"], true).is_none()); // nonroot ownership ambiguous
        assert!(plan("src/main.rs", &["util"], true).is_none()); // wrong graph
    }

    #[test]
    fn alternate_root_is_never_a_module_target_or_snapshot() {
        let mut f = Fixture::default();
        f.add("src/main.rs", "mod lib; fn main(){crate::lib::f(1);}");
        f.add("src/lib.rs", "pub fn f(x:bool){}");
        let caller = &f.open[&uri("src/main.rs")];
        let leaf = written_leaf(
            ProofGraph::new(
                &f.index,
                &f.open,
                root(),
                true,
                &mut SemanticReadBudget::default(),
            ),
            caller,
            "crate",
            &["lib"],
        );
        assert!(leaf.is_none());
    }

    #[test]
    fn same_package_default_library_exact_main_and_normalized_name() {
        let mut f = Fixture::default();
        f.add("src/main.rs", "fn main(){my_math::ops::take(1);}");
        f.add("src/lib.rs", "pub mod ops; pub fn take(x:bool){}");
        f.add("src/ops.rs", "pub fn take(x:bool){}");
        let manifest = "[package]\nname='my-math'\nversion='1.0.0'\nedition='2021'\n";
        let package = manifest::package_manifest(manifest, false).unwrap();
        let plan = |caller: &str, name: &str, modules: &[&str], package: &manifest::Package<'_>| {
            implicit_library_leaf(
                ProofGraph::new(
                    &f.index,
                    &f.open,
                    root(),
                    true,
                    &mut SemanticReadBudget::default(),
                ),
                &f.open[&uri(caller)],
                package,
                name,
                modules,
            )
        };
        let leaf = plan("src/main.rs", "my_math", &["ops"], &package).unwrap();
        assert_eq!(leaf.key, uri("src/ops.rs"));
        assert_eq!(
            leaf.proof.present,
            [uri("src/main.rs"), uri("src/lib.rs"), uri("src/ops.rs")]
        );
        assert!(leaf.proof.alternate_root.is_none());
        assert_eq!(
            plan("src/main.rs", "my_math", &[], &package).unwrap().key,
            uri("src/lib.rs")
        );
        assert!(plan("src/main.rs", "my-math", &["ops"], &package).is_none());
        assert!(plan("src/ops.rs", "my_math", &[], &package).is_none());
        let conflicting = format!("{manifest}[dependencies]\nmy_math='1'\n");
        let conflicting = manifest::package_manifest(&conflicting, false).unwrap();
        assert!(plan("src/main.rs", "my_math", &["ops"], &conflicting).is_none());
    }

    #[test]
    fn same_package_default_library_declines_private_modules_and_shadows() {
        let package = manifest::package_manifest(
            "[package]\nname='math'\nversion='1.0.0'\nedition='2021'\n",
            false,
        )
        .unwrap();
        for (main, lib) in [
            ("fn main(){math::ops::take(1);}", "mod ops;"),
            ("fn main(){math::ops::take(1);}", "pub(crate) mod ops;"),
            ("mod math; fn main(){math::ops::take(1);}", "pub mod ops;"),
            (
                "use other::math; fn main(){math::ops::take(1);}",
                "pub mod ops;",
            ),
        ] {
            let mut f = Fixture::default();
            f.add("src/main.rs", main);
            f.add("src/lib.rs", lib);
            f.add("src/ops.rs", "pub fn take(x:bool){}");
            assert!(
                implicit_library_leaf(
                    ProofGraph::new(
                        &f.index,
                        &f.open,
                        root(),
                        true,
                        &mut SemanticReadBudget::default()
                    ),
                    &f.open[&uri("src/main.rs")],
                    &package,
                    "math",
                    &["ops"]
                )
                .is_none(),
                "{main} {lib}"
            );
        }
    }

    #[test]
    fn nested_workspace_listed_path_edge_and_intermediate_absence_facts() {
        let mut f = Fixture::default();
        f.add("apps/app/src/main.rs", "fn main(){my_math::ops::take(1);}");
        f.add("libs/math/src/lib.rs", "pub mod ops;");
        f.add("libs/math/src/ops.rs", "pub fn take(n:bool){}");
        let caller = &f.open[&uri("apps/app/src/main.rs")];
        let app="[package]\nname='app'\nversion='1.0.0'\nedition='2021'\n[dependencies]\nmy-math={path='../../libs/math'}";
        let math = "[package]\nname='my-math'\nversion='1.0.0'\nedition='2021'";
        let packages = [
            manifest::package_manifest(app, true).unwrap(),
            manifest::package_manifest(math, true).unwrap(),
        ];
        let members =
            manifest::workspace_members("[workspace]\nmembers=['apps/app','libs/math']").unwrap();
        let (from, to) =
            workspace_edge_plan(root(), &members, &packages, caller, "my_math").unwrap();
        let leaf = lexical_workspace_leaf(
            &f.index,
            &f.open,
            (root(), from, to),
            caller,
            "my_math",
            &["ops"],
        )
        .unwrap();
        assert_eq!(leaf.key, uri("libs/math/src/ops.rs"));
        for absent in [
            "apps/Cargo.toml",
            "apps/.cargo",
            "libs/Cargo.toml",
            "libs/.cargo",
        ] {
            assert!(leaf.proof.absent.contains(&uri(absent)), "{absent}");
        }
        let unknown = app.replace("../../libs/math", "../../libs/other");
        let unknown = [
            manifest::package_manifest(&unknown, true).unwrap(),
            manifest::package_manifest(math, true).unwrap(),
        ];
        assert!(workspace_edge_plan(root(), &members, &unknown, caller, "my_math").is_none());
    }

    #[test]
    fn exact_root_package_in_root_path_dependency_graph() {
        let root_text="[package]\nname='app'\nversion='1.0.0'\nedition='2021'\n[dependencies]\nmy-math={path='deps/math'}";
        let dependency_text = "[package]\nname='my-math'\nversion='1.0.0'\nedition='2021'";
        let package = manifest::package_manifest(root_text, true).unwrap();
        let dependency = manifest::package_manifest(dependency_text, false).unwrap();
        let member = root_dependency_target(&package, &[dependency], "my_math").unwrap();
        assert_eq!(member, "deps/math");
        let mut f = Fixture::default();
        f.add("src/main.rs", "fn main(){my_math::ops::take(1);}");
        f.add("deps/math/src/lib.rs", "pub mod ops;");
        f.add("deps/math/src/ops.rs", "pub fn take(n:bool){}");
        let caller = &f.open[&uri("src/main.rs")];
        let leaf = root_dependency_graph(
            ProofGraph::new(
                &f.index,
                &f.open,
                root(),
                true,
                &mut SemanticReadBudget::default(),
            ),
            caller,
            member,
            "my_math",
            &["ops"],
        )
        .unwrap();
        assert_eq!(leaf.key, uri("deps/math/src/ops.rs"));
        assert!(leaf.proof.absent.contains(&uri("deps/.cargo")));
        assert!(leaf.proof.absent.contains(&uri("deps/Cargo.toml")));
        let renamed = manifest::package_manifest(
            "[package]\nname='other'\nversion='1.0.0'\nedition='2021'",
            false,
        )
        .unwrap();
        assert!(root_dependency_target(&package, &[renamed], "my_math").is_none());
        let registry = format!("{dependency_text}\n[dependencies]\nother='1'");
        let registry = manifest::package_manifest(&registry, false).unwrap();
        assert!(root_dependency_target(&package, &[registry], "my_math").is_none());
        assert!(root_dependency_graph(
            ProofGraph::new(
                &f.index,
                &f.open,
                root(),
                true,
                &mut SemanticReadBudget::default()
            ),
            &f.open[&uri("deps/math/src/ops.rs")],
            member,
            "my_math",
            &[]
        )
        .is_none());
    }

    #[test]
    fn shared_path_package_evidence_preserves_local_implicit_and_explicit_graphs() {
        let root_text="[package]\nname='root-app'\nversion='1.0.0'\nedition='2021'\n[dependencies]\ndep-math={path='deps/math'}";
        let dep_text = "[package]\nname='dep-math'\nversion='1.0.0'\nedition='2021'";
        let package = manifest::package_manifest(root_text, true).unwrap();
        let dep = manifest::package_manifest(dep_text, false).unwrap();
        let verified = validate_root_dependency_packages(&package, &[dep]).unwrap();
        assert_eq!(verified.target("dep_math"), Some("deps/math"));
        assert_eq!(verified.target("root_app"), None);
        assert!(validate_root_dependency_packages(&package, &[]).is_none());
        let bad = manifest::package_manifest(
            "[package]\nname='different'\nversion='1.0.0'\nedition='2021'",
            false,
        )
        .unwrap();
        assert!(validate_root_dependency_packages(&package, &[bad]).is_none());
        let mut f = Fixture::default();
        f.add(
            "src/main.rs",
            "mod local; fn main(){crate::local::take(1);root_app::value(1);dep_math::add(1);}",
        );
        f.add("src/local.rs", "pub fn take(n:bool){}");
        f.add("src/lib.rs", "pub fn value(n:bool){}");
        f.add("deps/math/src/lib.rs", "pub fn add(n:bool){}");
        let caller = &f.open[&uri("src/main.rs")];
        let local = written_leaf(
            ProofGraph::new(
                &f.index,
                &f.open,
                root(),
                true,
                &mut SemanticReadBudget::default(),
            ),
            caller,
            "crate",
            &["local"],
        )
        .unwrap();
        assert_eq!(local.key, uri("src/local.rs"));
        let implicit = implicit_library_leaf(
            ProofGraph::new(
                &f.index,
                &f.open,
                root(),
                true,
                &mut SemanticReadBudget::default(),
            ),
            caller,
            &package,
            "root_app",
            &[],
        )
        .unwrap();
        assert_eq!(implicit.key, uri("src/lib.rs"));
        let direct = root_dependency_graph(
            ProofGraph::new(
                &f.index,
                &f.open,
                root(),
                true,
                &mut SemanticReadBudget::default(),
            ),
            caller,
            verified.target("dep_math").unwrap(),
            "dep_math",
            &[],
        )
        .unwrap();
        assert_eq!(direct.key, uri("deps/math/src/lib.rs"));
    }

    #[test]
    fn exact_external_import_caller_uses_same_proven_graph_without_relaxing_targets() {
        let package = manifest::package_manifest(
            "[package]\nname='root-app'\nversion='1.0.0'\nedition='2021'",
            false,
        )
        .unwrap();
        let mut f = Fixture::default();
        f.add(
            "src/main.rs",
            "use root_app::take as call; fn main(){call(1);}",
        );
        f.add("src/lib.rs", "pub fn take(n:bool){}");
        let caller = &f.open[&uri("src/main.rs")];
        assert!(external_caller_eligible(caller, "root_app"));
        assert!(!external_caller_eligible(caller, "other"));
        let leaf = implicit_library_leaf(
            ProofGraph::new(
                &f.index,
                &f.open,
                root(),
                true,
                &mut SemanticReadBudget::default(),
            ),
            caller,
            &package,
            "root_app",
            &[],
        )
        .unwrap();
        assert_eq!(leaf.key, uri("src/lib.rs"));
        let mut f = Fixture::default();
        f.add(
            "src/main.rs",
            "use dep_math::take as call; fn main(){call(1);}",
        );
        f.add("deps/math/src/lib.rs", "pub fn take(n:bool){}");
        let caller = &f.open[&uri("src/main.rs")];
        assert!(root_dependency_graph(
            ProofGraph::new(
                &f.index,
                &f.open,
                root(),
                true,
                &mut SemanticReadBudget::default()
            ),
            caller,
            "deps/math",
            "dep_math",
            &[]
        )
        .is_some());
        f.add(
            "deps/math/src/lib.rs",
            "use crate::other::f; pub fn take(n:bool){}",
        );
        assert!(root_dependency_graph(
            ProofGraph::new(
                &f.index,
                &f.open,
                root(),
                true,
                &mut SemanticReadBudget::default()
            ),
            &f.open[&uri("src/main.rs")],
            "deps/math",
            "dep_math",
            &[]
        )
        .is_none());
        let mut f = Fixture::default();
        f.add(
            "app/src/main.rs",
            "use dep_math::take as call; fn main(){call(1);}",
        );
        f.add("math/src/lib.rs", "pub fn take(n:bool){}");
        let caller = &f.open[&uri("app/src/main.rs")];
        assert!(lexical_workspace_leaf(
            &f.index,
            &f.open,
            (root(), "app", "math"),
            caller,
            "dep_math",
            &[]
        )
        .is_some());
    }

    #[test]
    fn all_mixed_import_prefixes_require_same_verified_package_edges() {
        let root_text="[package]\nname='root-app'\nversion='1.0.0'\nedition='2021'\n[dependencies]\ndep-math={path='deps/math'}";
        let dep_text = "[package]\nname='dep-math'\nversion='1.0.0'\nedition='2021'";
        let package = manifest::package_manifest(root_text, true).unwrap();
        let dep = manifest::package_manifest(dep_text, false).unwrap();
        let verified = validate_root_dependency_packages(&package, &[dep]).unwrap();
        let mut f = Fixture::default();
        f.add("src/main.rs","use dep_math::take as ext; use root_app::value as own; use crate::local::f as localcall; mod local; fn main(){ext(1);own(1);localcall(1);}");
        f.add("src/lib.rs", "pub fn value(n:bool){}");
        let caller = &f.open[&uri("src/main.rs")];
        assert!(root_package_import_prefixes_verified(
            &f.index,
            root(),
            caller,
            &package,
            Some(&verified)
        ));
        assert!(!root_package_import_prefixes_verified(
            &f.index,
            root(),
            caller,
            &package,
            None
        ));
        let mut f = Fixture::default();
        f.add(
            "src/main.rs",
            "use dep_math::take as ext; use unknown::value as own; fn main(){ext(1);own(1);}",
        );
        assert!(!root_package_import_prefixes_verified(
            &f.index,
            root(),
            &f.open[&uri("src/main.rs")],
            &package,
            Some(&verified)
        ));
        let app="[package]\nname='app'\nversion='1.0.0'\nedition='2021'\n[dependencies]\ndep-math={path='../math'}";
        let packages = [
            manifest::package_manifest(app, true).unwrap(),
            manifest::package_manifest(dep_text, true).unwrap(),
        ];
        let mut f = Fixture::default();
        f.add("app/src/main.rs","use dep_math::take as first; use dep_math::value as second; fn main(){first(1);second(1);}");
        assert!(workspace_edge_plan(
            root(),
            &["app", "math"],
            &packages,
            &f.open[&uri("app/src/main.rs")],
            "dep_math"
        )
        .is_some());
        f.add("app/src/main.rs","use dep_math::take as first; use unknown::value as second; fn main(){first(1);second(1);}");
        assert!(workspace_edge_plan(
            root(),
            &["app", "math"],
            &packages,
            &f.open[&uri("app/src/main.rs")],
            "dep_math"
        )
        .is_none());
    }

    #[test]
    fn renamed_dependency_alias_selects_exact_actual_package() {
        let root_text="[package]\nname='root-app'\nversion='1.0.0'\nedition='2021'\n[dependencies]\nmy-alias={path='deps/math',package='actual-math'}";
        let actual_text = "[package]\nname='actual-math'\nversion='1.0.0'\nedition='2021'";
        let root_package = manifest::package_manifest(root_text, true).unwrap();
        let actual = manifest::package_manifest(actual_text, false).unwrap();
        let verified = validate_root_dependency_packages(&root_package, &[actual]).unwrap();
        assert_eq!(verified.target("my_alias"), Some("deps/math"));
        assert_eq!(verified.target("actual_math"), None);
        let wrong = manifest::package_manifest(
            "[package]\nname='other-math'\nversion='1.0.0'\nedition='2021'",
            false,
        )
        .unwrap();
        assert!(validate_root_dependency_packages(&root_package, &[wrong]).is_none());
        let mut f = Fixture::default();
        f.add(
            "src/main.rs",
            "use my_alias::take as call; fn main(){call(1);}",
        );
        f.add("deps/math/src/lib.rs", "pub fn take(n:bool){}");
        let caller = &f.open[&uri("src/main.rs")];
        assert!(root_package_import_prefixes_verified(
            &f.index,
            root(),
            caller,
            &root_package,
            Some(&verified)
        ));
        let leaf = root_dependency_graph(
            ProofGraph::new(
                &f.index,
                &f.open,
                root(),
                true,
                &mut SemanticReadBudget::default(),
            ),
            caller,
            verified.target("my_alias").unwrap(),
            "my_alias",
            &[],
        )
        .unwrap();
        assert_eq!(leaf.key, uri("deps/math/src/lib.rs"));
    }

    #[test]
    fn renamed_virtual_workspace_edges_keep_alias_and_target_distinct() {
        let app="[package]\nname='app'\nversion='1.0.0'\nedition='2021'\n[dependencies]\nmy-alias={package='actual-math',path='../math'}";
        let math = "[package]\nname='actual-math'\nversion='1.0.0'\nedition='2021'";
        let packages = [
            manifest::package_manifest(app, true).unwrap(),
            manifest::package_manifest(math, true).unwrap(),
        ];
        let mut f = Fixture::default();
        f.add("app/src/main.rs", "use my_alias::take; fn main(){take(1);}");
        let caller = &f.open[&uri("app/src/main.rs")];
        assert_eq!(
            workspace_edge_plan(root(), &["app", "math"], &packages, caller, "my_alias"),
            Some(("app", "math"))
        );
        assert!(
            workspace_edge_plan(root(), &["app", "math"], &packages, caller, "actual_math")
                .is_none()
        );
        for invalid in [
            app.replace("actual-math", "wrong"),
            app.replace("my-alias", "app"),
            format!("{app}\nother-alias={{path='../math',package='actual-math'}}"),
        ] {
            let packages = [
                manifest::package_manifest(&invalid, true).unwrap(),
                manifest::package_manifest(math, true).unwrap(),
            ];
            assert!(
                workspace_edge_plan(root(), &["app", "math"], &packages, caller, "my_alias")
                    .is_none(),
                "{invalid}"
            );
        }
    }

    #[test]
    fn hybrid_root_proves_local_implicit_and_exact_listed_renamed_dependency() {
        let manifest="[package]\nname='root-app'\nversion='1.0.0'\nedition='2021'\n[dependencies]\nmath-alias={path='crates/math',package='actual-math'}\n[workspace]\nmembers=['crates/math','crates/util']\nresolver='2'";
        let (package, members) = manifest::hybrid_manifest(manifest).unwrap();
        let math = "[package]\nname='actual-math'\nversion='1.0.0'\nedition='2021'";
        let util = "[package]\nname='util'\nversion='1.0.0'\nedition='2021'";
        let deps = [
            manifest::package_manifest(math, false).unwrap(),
            manifest::package_manifest(util, false).unwrap(),
        ];
        let verified = validate_hybrid_dependency_packages(&package, &members, &deps).unwrap();
        assert_eq!(verified.target("math_alias"), Some("crates/math"));
        assert_eq!(verified.target("actual_math"), None);
        assert_eq!(verified.target("util"), None);
        assert!(validate_hybrid_dependency_packages(
            &package,
            &["crates/util"],
            &[manifest::package_manifest(util, false).unwrap()]
        )
        .is_none());
        let collision = "[package]\nname='math-alias'\nversion='1.0.0'\nedition='2021'";
        assert!(validate_hybrid_dependency_packages(
            &package,
            &members,
            &[
                manifest::package_manifest(math, false).unwrap(),
                manifest::package_manifest(collision, false).unwrap()
            ]
        )
        .is_none());
        let mut f = Fixture::default();
        f.add(
            "src/main.rs",
            "mod local; fn main(){crate::local::take(1);root_app::value(1);math_alias::add(1);}",
        );
        f.add("src/local.rs", "pub fn take(n:bool){}");
        f.add("src/lib.rs", "pub fn value(n:bool){}");
        f.add("crates/math/src/lib.rs", "pub fn add(n:bool){}");
        let caller = &f.open[&uri("src/main.rs")];
        let local = written_leaf(
            ProofGraph::new(
                &f.index,
                &f.open,
                root(),
                true,
                &mut SemanticReadBudget::default(),
            ),
            caller,
            "crate",
            &["local"],
        )
        .unwrap();
        assert_eq!(local.key, uri("src/local.rs"));
        let implicit = verified_root_route(
            ProofGraph::new(
                &f.index,
                &f.open,
                root(),
                true,
                &mut SemanticReadBudget::default(),
            ),
            caller,
            &package,
            &verified.root,
            "root_app",
            &[],
        )
        .unwrap();
        assert_eq!(implicit.key, uri("src/lib.rs"));
        let explicit = verified_root_route(
            ProofGraph::new(
                &f.index,
                &f.open,
                root(),
                true,
                &mut SemanticReadBudget::default(),
            ),
            caller,
            &package,
            &verified.root,
            "math_alias",
            &[],
        )
        .unwrap();
        assert_eq!(explicit.key, uri("crates/math/src/lib.rs"));
        assert!(!exact_root_caller(root(), &f.open[&uri("src/local.rs")]));
    }

    #[test]
    fn hybrid_member_direct_edge_no_transitive_or_root_ownership() {
        let root_text="[package]\nname='root-app'\nversion='1.0.0'\nedition='2021'\n[workspace]\nmembers=['apps/caller','libs/math']";
        let (package, members) = manifest::hybrid_manifest(root_text).unwrap();
        let app="[package]\nname='caller-app'\nversion='1.0.0'\nedition='2021'\n[dependencies]\nmath-alias={path='../../libs/math',package='actual-math'}";
        let math = "[package]\nname='actual-math'\nversion='1.0.0'\nedition='2021'";
        let packages = [
            manifest::package_manifest(app, true).unwrap(),
            manifest::package_manifest(math, true).unwrap(),
        ];
        let verified = validate_hybrid_dependency_packages(&package, &members, &packages).unwrap();
        let mut f = Fixture::default();
        f.add("src/main.rs", "fn main(){}");
        f.add(
            "apps/caller/src/main.rs",
            "fn main(){math_alias::ops::take(1);}",
        );
        f.add("libs/math/src/lib.rs", "pub mod ops;");
        f.add("libs/math/src/ops.rs", "pub fn take(n:bool){}");
        let caller = &f.open[&uri("apps/caller/src/main.rs")];
        let target = verified
            .member_target("apps/caller", caller, "math_alias")
            .unwrap();
        assert_eq!(target, "libs/math");
        let leaf = workspace_leaf(
            ProofGraph::new(
                &f.index,
                &f.open,
                root(),
                false,
                &mut SemanticReadBudget::default(),
            ),
            ("apps/caller", target),
            caller,
            "math_alias",
            &["ops"],
            false,
        )
        .unwrap();
        assert_eq!(leaf.key, uri("libs/math/src/ops.rs"));
        assert!(!leaf.proof.absent.contains(&uri("src")));
        assert!(leaf.proof.absent.contains(&uri("src/bin")));
        assert!(verified
            .member_target("libs/math", caller, "math_alias")
            .is_none());
        let cycle = format!("{math}\n[dependencies]\ncaller-app={{path='../../apps/caller'}}");
        let packages = [
            manifest::package_manifest(app, true).unwrap(),
            manifest::package_manifest(&cycle, true).unwrap(),
        ];
        assert!(validate_hybrid_dependency_packages(&package, &members, &packages).is_none());
        let transitive_root="[package]\nname='root-app'\nversion='1.0.0'\nedition='2021'\n[dependencies]\ncaller-app={path='apps/caller'}\n[workspace]\nmembers=['apps/caller','libs/math']";
        let (transitive_root, members) = manifest::hybrid_manifest(transitive_root).unwrap();
        let packages = [
            manifest::package_manifest(app, true).unwrap(),
            manifest::package_manifest(math, true).unwrap(),
        ];
        assert!(
            validate_hybrid_dependency_packages(&transitive_root, &members, &packages).is_none()
        );
    }

    #[test]
    fn lexical_path_spelling_is_strict() {
        assert!(ordinary_key(&uri("src/main.rs")));
        for candidate in [
            uri("src//main.rs"),
            uri("src/../main.rs"),
            uri("src/%6dain.rs"),
            uri("src/main.rs?query"),
            uri("src/main.rs#fragment"),
            uri("src/main.rs."),
            uri("src/dot\\main.rs"),
            uri("src/日本語.rs"),
        ] {
            assert!(!ordinary_key(&candidate), "{candidate:?}");
        }
    }
    #[test]
    fn listed_member_local_graph_and_implicit_library_keep_package_identity() {
        let mut f = Fixture::default();
        f.add(
            "apps/client/src/main.rs",
            "mod local; mod math; fn main(){}",
        );
        f.add(
            "apps/client/src/local.rs",
            "fn caller(){super::math::take(1);}",
        );
        f.add("apps/client/src/math.rs", "pub fn take(n:bool){}");
        let caller = &f.open[&uri("apps/client/src/local.rs")];
        let member_root = uri("apps/client");
        let local_leaf = |fixture: &Fixture| {
            let caller = &fixture.open[&uri("apps/client/src/local.rs")];
            let mut budget = SemanticReadBudget::default();
            written_package_leaf(
                ProofGraph::new(&fixture.index, &fixture.open, root(), true, &mut budget),
                &member_root,
                caller,
                "super",
                &["math"],
                true,
            )
        };
        assert_eq!(local_leaf(&f).unwrap().key, uri("apps/client/src/math.rs"));
        assert!(caller.key.starts_with(&member_root));
        f.add("apps/client/src/lib.rs", "pub fn take(n:bool){}");
        assert!(local_leaf(&f).is_none());
        f.add(
            "apps/client/src/main.rs",
            "mod math; fn main(){crate::math::take(1);}",
        );
        let mut budget = SemanticReadBudget::default();
        let leaf = written_package_leaf(
            ProofGraph::new(&f.index, &f.open, root(), true, &mut budget),
            &member_root,
            &f.open[&uri("apps/client/src/main.rs")],
            "crate",
            &["math"],
            true,
        )
        .unwrap();
        assert_eq!(leaf.key, uri("apps/client/src/math.rs"));
        assert_eq!(
            leaf.proof.alternate_root,
            Some(uri("apps/client/src/lib.rs"))
        );
        f.add("apps/client/src/main.rs", "fn main(){my_client::take(1);}");
        let leaf = implicit_package_library_leaf(
            ProofGraph::new(&f.index, &f.open, root(), true, &mut budget),
            &member_root,
            &f.open[&uri("apps/client/src/main.rs")],
            "my_client",
            "my_client",
            &[],
        )
        .unwrap();
        assert_eq!(leaf.key, uri("apps/client/src/lib.rs"));
    }
    #[test]
    fn request_local_caller_evidence_matches_uncached_facts_and_never_other_sources() {
        let mut fixture = Fixture::default();
        for (name, source) in [
            ("plain.rs", "fn f(){crate::m::take(1);crate::m::take(2);}"),
            (
                "imports.rs",
                "use dep::take as first;use dep::other as second;fn f(){first(1);second(2);}",
            ),
            ("unknown.rs", "use unknown::take;fn f(){take(1);}"),
            ("glob.rs", "use dep::*;fn f(){take(1);}"),
            ("shadow.rs", "use dep::take;fn f(){let take=1;take(1);}"),
        ] {
            fixture.add(name, source);
        }
        let plain = &fixture.open[&uri("plain.rs")];
        let evidence = CallerEvidence::new(plain);
        for source in fixture.open.values() {
            let cached = CallerEvidence::new(source);
            assert_eq!(
                cached.prefixes,
                super::super::workspace_calls::external_import_prefixes(source)
            );
            for allow in [false, true] {
                assert_eq!(cached.eligible(source, allow), eligible(source, allow));
                assert_eq!(evidence.eligible(source, allow), eligible(source, allow));
            }
            for prefix in ["dep", "unknown", "other"] {
                assert_eq!(
                    cached.external_eligible(prefix),
                    external_caller_eligible(source, prefix)
                );
            }
        }
    }
}
