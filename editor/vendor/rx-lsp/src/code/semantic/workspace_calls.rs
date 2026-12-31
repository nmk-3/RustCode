//! Conservative Rust and Go workspace diagnostics. Exact
//! crate/module identity is proven separately from resolver navigation;
//! no guessed external dependency or uncertain identity is allowed.
//! Closed Rust module graph sources may be read only through the sealed
//! project proof and bounded indexed-source snapshot path. Virtual roots
//! without a verified Cargo manifest retain their live ancestor requirement.
use crate::{
    code::{
        index::{same_go_package, text_stamp, Index, SemanticReadBudget, Source},
        keywords,
        model::{Kind, Role, ScopeKind, Span, Symbol, Tk, NONE},
        resolve::{Found, Resolver},
    },
    scan::Lang,
};
use std::collections::{HashMap, HashSet};

const MAX_BYTES: usize = 256 * 1024;
const MAX_TOKENS: usize = 32 * 1024;
const MAX_CANDIDATES: usize = 24;
const MAX_IMPORTS: usize = 24;
const MAX_GROUP_LEAVES: usize = 8;
const MAX_DEPENDENCY_CANDIDATES: usize = 8;
const MAX_MODULE_COMPONENTS: usize = 8;
const MAX_SCOPE_DEPTH: usize = 64;
// Bound repeated verification of live target buffers, even when many calls
// name the same function. The existing semantic diagnostic cap is smaller.
const MAX_PROOF_BYTES: usize = 2 * 1024 * 1024;

fn text(source: &Source, i: usize) -> &str {
    source.file.text(&source.text, i)
}

fn identifier(source: &Source, i: usize) -> bool {
    let name = text(source, i);
    if name.len() > 128 {
        return false;
    }
    let mut bytes = name.bytes();
    source
        .file
        .tokens
        .get(i)
        .is_some_and(|t| t.kind == Tk::Ident)
        && bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && name != "_"
        && !keywords(Lang::Rust).contains(&name)
}

fn eligible(source: &Source) -> bool {
    let file = &source.file;
    file.lang == Lang::Rust
        && source.text.len() <= MAX_BYTES
        && file.tokens.len() <= MAX_TOKENS
        && file.errors.is_empty()
        && !file.rename_incomplete
        && !file.rename_member_incomplete
        && file.globs.is_empty()
        && !file.tokens.iter().enumerate().any(|(i, t)| {
            let word = text(source, i);
            if t.kind == Tk::Ident && (!word.is_ascii() || word.starts_with("r#")) {
                return true;
            }
            if matches!(t.kind, Tk::Str | Tk::Comment) {
                return false;
            }
            // Unexpanded syntax/attributes can alter module identity.
            // Imports are checked separately against a small exact grammar.
            matches!(word, "#" | "macro" | "macro_rules" | "extern")
                || word == "!" && matches!(text(source, i + 1), "(" | "[" | "{")
        })
}

fn current(index: &Index, open: &HashMap<String, Source>, source: &Source) -> bool {
    open.get(&source.key)
        .is_some_and(|live| std::ptr::eq(live, source))
        && index.entries.get(&source.key).is_some_and(|entry| {
            entry.uri == source.uri
                && entry.lang == source.file.lang
                && entry.stamp == text_stamp(&source.text)
                && !entry.rename_incomplete
                && !entry.rename_member_incomplete
        })
}

fn in_function(source: &Source, token: usize) -> bool {
    let file = &source.file;
    let mut scope = file.scope_of.get(token).copied().unwrap_or(NONE);
    let mut function = false;
    for _ in 0..MAX_SCOPE_DEPTH {
        if scope == 0 {
            return function;
        }
        let Some(s) = file.scopes.get(scope as usize) else {
            return false;
        };
        match s.kind {
            ScopeKind::Function => function = true,
            ScopeKind::Block => {}
            _ => return false,
        }
        scope = s.parent;
    }
    false
}

struct Candidate<'a> {
    callee: usize,
    prefix: &'a str,
    components: Vec<&'a str>,
    export_name: &'a str,
}

fn call_site(caller: &Source, start: usize, callee: usize, open: usize, plain: bool) -> bool {
    let Some(before) = start.checked_sub(1) else {
        return false;
    };
    let file = &caller.file;
    if !matches!(text(caller, before), "{" | "}" | ";" | "=" | "return")
        || !in_function(caller, start)
        || text(caller, open) != "("
        || file.declaration(callee).is_some()
        || file.aliased.contains_key(&(callee as u32))
        || file.roles.get(&(callee as u32)).is_some_and(|role| {
            if plain {
                *role != Role::Call
            } else {
                matches!(
                    role,
                    Role::Type | Role::Ignore | Role::Uncertain | Role::Shorthand
                )
            }
        })
    {
        return false;
    }
    let Some(&close) = file.mate.get(open) else {
        return false;
    };
    close != NONE
        && close as usize > open
        && file.mate.get(close as usize) == Some(&(open as u32))
        && text(caller, close as usize) == ")"
        && matches!(text(caller, close as usize + 1), ";" | "}")
}

/// Parse an explicitly anchored path. Only initial `super` components can
/// repeat; identifiers after them must be ordinary ASCII module names.
fn path_components(source: &Source, start: usize) -> Option<(&str, Vec<&str>, usize)> {
    let prefix = text(source, start);
    if !matches!(prefix, "crate" | "self" | "super") {
        return None;
    }
    let mut i = start + 1;
    let mut components = Vec::new();
    let mut only_super = prefix == "super";
    while text(source, i) == "::" {
        i += 1;
        if only_super && text(source, i) == "super" {
            components.push("super");
        } else if identifier(source, i) {
            only_super = false;
            components.push(text(source, i));
        } else {
            return None;
        }
        if components.len() > MAX_MODULE_COMPONENTS + 1 {
            return None;
        }
        i += 1;
    }
    if components.is_empty() || only_super {
        return None;
    }
    Some((prefix, components, i))
}

fn candidate(caller: &Source, start: usize) -> Option<Candidate<'_>> {
    let (prefix, mut components, i) = path_components(caller, start)?;
    let export_name = components.pop()?;
    let callee = i - 1;
    if !call_site(caller, start, callee, i, false) {
        return None;
    }
    Some(Candidate {
        callee,
        prefix,
        components,
        export_name,
    })
}

struct ImportEvidence<'a> {
    prefix: &'a str,
    prefix_token: usize,
    binding: &'a str,
    binding_token: usize,
    original_token: usize,
    components: Vec<&'a str>,
    export_name: &'a str,
}

fn file_import_start(caller: &Source, start: usize) -> bool {
    caller.file.scope_of.get(start).copied() == Some(0)
        && (start == 0 || matches!(text(caller, start - 1), ";" | "}"))
}

/// Certify a leaf against the parser's actual import binding, independent
/// of the written use-tree shape. No import identity follows from spelling
/// alone: the exact module, exported name, alias mapping and unique binding
/// must agree before the module/manifest proof may run.
fn certify_import_leaf<'a>(
    caller: &'a Source,
    prefix: &'a str,
    prefix_token: usize,
    components: Vec<&'a str>,
    original_token: usize,
    binding_token: usize,
) -> Option<ImportEvidence<'a>> {
    let file = &caller.file;
    let export_name = text(caller, original_token);
    let id = file.declaration(binding_token)?;
    let symbol = file.symbols.get(id)?;
    let import = symbol.import.as_ref()?;
    let binding = text(caller, binding_token);
    let mut named = file.named(binding);
    if symbol.kind != Kind::Import
        || symbol.scope != 0
        || !symbol.container.is_empty()
        || symbol.name.as_ref() != binding
        || named.next() != Some(id)
        || named.next().is_some()
        || import.name.as_ref() != export_name
        || !import
            .module
            .split("::")
            .eq(std::iter::once(prefix).chain(components.iter().copied()))
        || (binding_token != original_token
            && file.aliased.get(&(original_token as u32)) != Some(&(id as u32)))
    {
        return None;
    }
    Some(ImportEvidence {
        prefix,
        prefix_token,
        binding,
        binding_token,
        original_token,
        components,
        export_name,
    })
}

fn parse_import(caller: &Source, start: usize) -> Option<ImportEvidence<'_>> {
    // Only an unmodified file-scope single import. An anchored crate path
    // or one ordinary external-prelude spelling is independently proven
    // against the actual module/manifest graph, never a path guess.
    // No glob, re-export or local import.
    if !file_import_start(caller, start) {
        return None;
    }
    let prefix_token = start + 1;
    let (prefix, mut components, mut i) = path_components(caller, prefix_token)
        .or_else(|| external_import_components(caller, prefix_token))?;
    components.pop()?;
    let original_token = i - 1;
    let binding_token = if text(caller, i) == "as" {
        if !identifier(caller, i + 1) {
            return None;
        }
        i += 2;
        i - 1
    } else {
        original_token
    };
    if text(caller, i) != ";" {
        return None;
    }
    certify_import_leaf(
        caller,
        prefix,
        prefix_token,
        components,
        original_token,
        binding_token,
    )
}

/// Two or more simple sibling leaves of an explicitly anchored module.
/// A group does not prove a new module/dependency kind: every leaf feeds
/// the same existing independent module/manifest and current-source proof
/// as a single import. No nested groups, globs, self leaf, external group,
/// re-export, or duplicate/uncertain import binding.
fn parse_group_import(caller: &Source, start: usize) -> Option<Vec<ImportEvidence<'_>>> {
    if !file_import_start(caller, start) {
        return None;
    }
    let prefix_token = start + 1;
    let prefix = text(caller, prefix_token);
    if !matches!(prefix, "crate" | "self" | "super") {
        return None;
    }
    let mut i = prefix_token + 1;
    let mut components = Vec::new();
    let mut only_super = prefix == "super";
    loop {
        if text(caller, i) != "::" {
            return None;
        }
        i += 1;
        if text(caller, i) == "{" {
            break;
        }
        if only_super && text(caller, i) == "super" {
            components.push("super");
        } else if identifier(caller, i) {
            only_super = false;
            components.push(text(caller, i));
        } else {
            return None;
        }
        if components.len() > MAX_MODULE_COMPONENTS {
            return None;
        }
        i += 1;
    }
    let open = i;
    let close = *caller.file.mate.get(open)? as usize;
    if close <= open
        || caller.file.mate.get(close) != Some(&(open as u32))
        || text(caller, close) != "}"
        || text(caller, close + 1) != ";"
    {
        return None;
    }
    i += 1;
    let mut leaves = Vec::new();
    let mut names = HashSet::new();
    let mut bindings = HashSet::new();
    while i < close {
        if !identifier(caller, i) || leaves.len() >= MAX_GROUP_LEAVES {
            return None;
        }
        let original = i;
        i += 1;
        let binding = if text(caller, i) == "as" {
            if i + 1 >= close || !identifier(caller, i + 1) {
                return None;
            }
            i += 2;
            i - 1
        } else {
            original
        };
        let leaf = certify_import_leaf(
            caller,
            prefix,
            prefix_token,
            components.clone(),
            original,
            binding,
        )?;
        if !names.insert(leaf.export_name) || !bindings.insert(leaf.binding) {
            return None;
        }
        leaves.push(leaf);
        if i == close {
            break;
        }
        if text(caller, i) != "," {
            return None;
        }
        i += 1; // optional final comma immediately before reciprocal close
    }
    (i == close && leaves.len() >= 2).then_some(leaves)
}

fn external_import_components(source: &Source, start: usize) -> Option<(&str, Vec<&str>, usize)> {
    if !dependency_name(source, start) {
        return None;
    }
    let mut i = start + 1;
    let mut components = Vec::new();
    while text(source, i) == "::" {
        i += 1;
        if !identifier(source, i) {
            return None;
        }
        components.push(text(source, i));
        if components.len() > MAX_MODULE_COMPONENTS + 1 {
            return None;
        }
        i += 1;
    }
    if components.is_empty() {
        return None;
    }
    Some((text(source, start), components, i))
}

fn external_import(import: &ImportEvidence<'_>) -> bool {
    !matches!(import.prefix, "crate" | "self" | "super")
}

fn primitive_import_name(name: &str) -> bool {
    matches!(
        name,
        "bool"
            | "char"
            | "str"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "isize"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "u128"
            | "usize"
            | "f32"
            | "f64"
    )
}

fn parse_imports(caller: &Source) -> Option<Vec<ImportEvidence<'_>>> {
    let mut imports = Vec::new();
    for (i, token) in caller.file.tokens.iter().enumerate() {
        if token.kind == Tk::Ident && text(caller, i) == "use" {
            if imports.len() >= MAX_IMPORTS {
                return None;
            }
            if let Some(single) = parse_import(caller, i) {
                imports.push(single);
            } else {
                let group = parse_group_import(caller, i)?;
                if imports.len() + group.len() > MAX_IMPORTS {
                    return None;
                }
                imports.extend(group);
            }
        }
    }
    // The mixed/external extension is more tightly bounded than existing
    // local-only imports. Every external root occurrence must be exactly
    // one of its parsed import root tokens (repeated imports from the same
    // root are fine). No other binding, call or module component may use
    // that spelling. All import bindings must be certain, independently.
    if imports.iter().any(external_import) {
        if imports.len() > MAX_DEPENDENCY_CANDIDATES {
            return None;
        }
        let mut bindings = HashSet::new();
        let mut roots: HashMap<&str, HashSet<usize>> = HashMap::new();
        for import in &imports {
            if !bindings.insert(import.binding)
                || primitive_import_name(import.binding)
                || primitive_import_name(import.export_name)
                || primitive_import_name(import.prefix)
            {
                return None;
            }
            if external_import(import) {
                if caller.file.named(import.prefix).next().is_some() {
                    return None;
                }
                roots
                    .entry(import.prefix)
                    .or_default()
                    .insert(import.prefix_token);
            }
        }
        for (i, token) in caller.file.tokens.iter().enumerate() {
            if token.kind == Tk::Ident
                && roots
                    .get(text(caller, i))
                    .is_some_and(|positions| !positions.contains(&i))
            {
                return None;
            }
        }
        if !import_certainty(caller, &imports)
            .iter()
            .all(|certain| *certain)
        {
            return None;
        }
    }
    Some(imports)
}

/// Shared with the independent lexical module proof. The proof graph may
/// permit exactly these unambiguous imports in the caller (not targets or
/// other ancestors). No arbitrary compiler imports are inferred.
pub(super) fn imports_supported(source: &Source) -> bool {
    parse_imports(source).is_some()
}

/// Every external prefix in a mixed list has exact parsed binding and
/// lexical certainty. The project planner must prove all of these against
/// the same already-read manifest graph before selecting any candidate.
pub(super) fn external_import_prefixes(source: &Source) -> Option<Vec<&str>> {
    let imports = parse_imports(source)?;
    Some(prefixes_from_imports(&imports))
}

fn prefixes_from_imports<'a>(imports: &[ImportEvidence<'a>]) -> Vec<&'a str> {
    let mut prefixes = Vec::new();
    for import in imports {
        if external_import(import) && !prefixes.contains(&import.prefix) {
            prefixes.push(import.prefix);
        }
    }
    prefixes
}

/// Only exact, unshadowed external imports for the candidate's manifest
/// dependency may relax the caller's usual no-import rule.
pub(super) fn external_import_supported(source: &Source, prefix: &str) -> bool {
    external_import_prefixes(source).is_some_and(|prefixes| prefixes.contains(&prefix))
}

/// Same-spelled tokens which the parser did not recognize as declarations
/// can hide bindings (patterns, aliases, closures). Require each occurrence
/// of an imported binding to be either its exact import declaration or a
/// provable simple bare call. Any other occurrence disables that import.
fn import_certainty(caller: &Source, imports: &[ImportEvidence<'_>]) -> Vec<bool> {
    let by_name: HashMap<_, _> = imports
        .iter()
        .enumerate()
        .map(|(i, m)| (m.binding, i))
        .collect();
    let mut certain = vec![true; imports.len()];
    for (i, token) in caller.file.tokens.iter().enumerate() {
        if token.kind != Tk::Ident {
            continue;
        }
        let Some(&n) = by_name.get(text(caller, i)) else {
            continue;
        };
        let m = &imports[n];
        if i != m.binding_token && i != m.original_token && !call_site(caller, i, i, i + 1, true) {
            certain[n] = false;
        }
    }
    certain
}

fn imported_candidate<'a>(
    caller: &'a Source,
    token: usize,
    import: &ImportEvidence<'a>,
) -> Option<Candidate<'a>> {
    if token == import.binding_token
        || token == import.original_token
        || !call_site(caller, token, token, token + 1, true)
    {
        return None;
    }
    Some(Candidate {
        callee: token,
        prefix: import.prefix,
        components: import.components.clone(),
        export_name: import.export_name,
    })
}

/// Rust navigation returns its own Import declaration when it cannot
/// follow the external path. This exact certain local placeholder is not
/// a competing target; permit manifest proof to finish resolving it.
/// Any other local, uncertain or conflicting actual definition is a veto.
fn unresolved_external_import(found: &Found, caller: &Source, import: &ImportEvidence<'_>) -> bool {
    let [def] = found.defs.as_slice() else {
        return false;
    };
    if !found.certain
        || !def.local
        || def.key != caller.key
        || def.uri != caller.uri
        || !external_import(import)
    {
        return false;
    }
    let Some(id) = caller.file.declaration(import.binding_token) else {
        return false;
    };
    let Some(expected) = caller.file.symbols.get(id) else {
        return false;
    };
    let Some(actual) = def.symbol.as_ref() else {
        return false;
    };
    let a = caller.lines.position(&caller.text, expected.at.0);
    let b = caller.lines.position(&caller.text, expected.at.1);
    expected.kind == Kind::Import
        && actual.kind == Kind::Import
        && expected.name.as_ref() == import.binding
        && actual.name == expected.name
        && actual.at == expected.at
        && actual.scope == expected.scope
        && actual.container == expected.container
        && actual.import == expected.import
        && def.range == [a.0, a.1, b.0, b.1]
}

fn dependency_name(source: &Source, i: usize) -> bool {
    identifier(source, i)
        && !matches!(
            text(source, i),
            "std" | "core" | "alloc" | "proc_macro" | "test" | "Self"
        )
}

/// A bare external-prelude candidate, not a proof of a dependency. Its
/// exact package and module graph must be established independently by
/// the manifest/project helper after resolver uniqueness. For this first
/// dependency pass no imported name or other caller binding may compete.
fn dependency_candidate(caller: &Source, start: usize) -> Option<Candidate<'_>> {
    let before = start.checked_sub(1)?;
    let prefix = text(caller, start);
    let file = &caller.file;
    if text(caller, start + 1) != "::"
        || !dependency_name(caller, start)
        || !matches!(text(caller, before), "{" | "}" | ";" | "=" | "return")
        || file.named(prefix).next().is_some()
        || file.declaration(start).is_some()
        || file.aliased.contains_key(&(start as u32))
        || file.roles.contains_key(&(start as u32))
    {
        return None;
    }
    let mut i = start + 1;
    let mut components = Vec::new();
    while text(caller, i) == "::" {
        i += 1;
        if !identifier(caller, i) {
            return None;
        }
        components.push(text(caller, i));
        if components.len() > MAX_MODULE_COMPONENTS + 1 {
            return None;
        }
        i += 1;
    }
    let export_name = components.pop()?;
    let callee = i - 1;
    call_site(caller, start, callee, i, false).then_some(Candidate {
        callee,
        prefix,
        components,
        export_name,
    })
}

/// Every same-spelled occurrence of a prospective external crate name
/// must be the start of a proven direct qualified call. A competing name
/// in a pattern, a local declaration missed by the parser, a path alias,
/// a type annotation, or a function value disables that candidate.
fn dependency_certainty(caller: &Source) -> HashSet<&str> {
    let mut possible = HashSet::new();
    for (i, token) in caller.file.tokens.iter().enumerate() {
        if token.kind == Tk::Ident && dependency_candidate(caller, i).is_some() {
            possible.insert(text(caller, i));
            if possible.len() > MAX_DEPENDENCY_CANDIDATES {
                // Bound the evidence set rather than selecting arbitrary
                // names from a large/ambiguous file.
                return HashSet::new();
            }
        }
    }
    for (i, token) in caller.file.tokens.iter().enumerate() {
        if token.kind != Tk::Ident {
            continue;
        }
        let spelling = text(caller, i);
        if possible.contains(spelling) && dependency_candidate(caller, i).is_none() {
            possible.remove(spelling);
        }
    }
    possible
}

fn exact_function(symbol: &Symbol, name: &str) -> bool {
    symbol.kind == Kind::Function
        && symbol.name.as_ref() == name
        && symbol.scope == 0
        && symbol.container.is_empty()
        && symbol.import.is_none()
        && !symbol.rename_unsafe
}

fn indexed_function<'a>(index: &'a Index, key: &str, name: &str) -> Option<&'a Symbol> {
    indexed_function_with_lang(index, key, name, Lang::Rust)
}

fn indexed_function_with_lang<'a>(
    index: &'a Index,
    key: &str,
    name: &str,
    lang: Lang,
) -> Option<&'a Symbol> {
    let entry = index.entries.get(key)?;
    if entry.lang != lang
        || entry.rename_incomplete
        || entry.rename_member_incomplete
        || entry.symbols.len() > MAX_TOKENS
    {
        return None;
    }
    let mut named = entry
        .symbols
        .iter()
        .filter(|symbol| symbol.name.as_ref() == name);
    let symbol = named.next()?;
    if named.next().is_some() || !exact_function(symbol, name) {
        return None;
    }
    Some(symbol)
}

fn consistent_resolution(
    found: &Found,
    key: &str,
    uri: &str,
    indexed: &Symbol,
    dependency: bool,
) -> bool {
    // The independent explicit Cargo manifest/module graph can establish
    // a dependency path even when filename-based navigation found nothing
    // (e.g. package name != directory). But any conflicting/uncertain
    // positive navigation result or competing definition is a veto.
    if found.defs.is_empty() {
        return dependency;
    }
    let [def] = found.defs.as_slice() else {
        return false;
    };
    found.certain
        && !def.local
        && def.key == key
        && def.uri == uri
        && def
            .symbol
            .as_ref()
            .is_some_and(|symbol| exact_function(symbol, &indexed.name) && symbol.at == indexed.at)
}

fn source_function_matches(source: &Source, indexed: &Symbol) -> bool {
    let file = &source.file;
    let mut named = file.named(&indexed.name);
    let Some(id) = named.next() else {
        return false;
    };
    if named.next().is_some() {
        return false;
    }
    let symbol = &file.symbols[id];
    exact_function(symbol, &indexed.name) && symbol.at == indexed.at
}

/// Ordinary Go same-package calls. The project proof inventories one exact
/// immediate directory and verifies every eligible package source, including
/// at most one sealed, fresh closed snapshot. No general import graph.
fn check_go(
    index: &Index,
    caller: &Source,
    open: &HashMap<String, Source>,
    errors: &mut Vec<(Span, String)>,
) {
    if !current(index, open, caller) {
        return;
    }
    let sites = super::calls::go_workspace_sites(caller, MAX_CANDIDATES);
    let local =
        super::calls::go_local_package_sites(caller, MAX_CANDIDATES.saturating_sub(sites.len()));
    let returns = super::go_return_arity::literal_sites(
        &caller.file,
        &caller.text,
        MAX_CANDIDATES.saturating_sub(sites.len() + local.len()),
    );
    if sites.is_empty() && local.is_empty() && returns.is_empty() {
        return;
    }
    // One bounded current directory membership proof per pull, reused
    // only for this caller's sites. No persistent package cache.
    let Some(package) = super::project::prove_go_package(index, open, caller) else {
        return;
    };
    let literal_proof = super::calls::go_workspace_literal_proof(package.sources());
    for site in &local {
        if errors.len() >= super::MAX_DIAGNOSTICS {
            break;
        }
        let name = text(caller, site.token());
        // Reject any occurrence of this candidate spelling in another
        // package member. A conservative peer veto covers hidden local
        // declaration/rebinding ambiguity without guessing symbol identity.
        if package.sources().any(|member| {
            !std::ptr::eq(member, caller)
                && member
                    .file
                    .tokens
                    .iter()
                    .enumerate()
                    .any(|(i, t)| t.kind == Tk::Ident && text(member, i) == name)
        }) {
            continue;
        }
        super::calls::go_local_package_check(caller, site, &literal_proof, errors);
    }
    let resolver = Resolver::new(index, caller);
    for site in &sites {
        if errors.len() >= super::MAX_DIAGNOSTICS {
            break;
        }
        let name = text(caller, site.token());
        let found = resolver.resolve(site.token());
        let [def] = found.defs.as_slice() else {
            continue;
        };
        if !found.certain || def.local || def.key == caller.key {
            continue;
        }
        let Some(entry) = index.entries.get(&def.key) else {
            continue;
        };
        let Some(target) = package.source(&def.key) else {
            continue;
        };
        if !same_go_package(caller, &def.key, entry)
            || (!package.is_closed(&def.key) && !current(index, open, target))
            || target.uri != entry.uri
            || target.file.lang != entry.lang
            || text_stamp(&target.text) != entry.stamp
        {
            continue;
        }
        let Some(symbol) = indexed_function_with_lang(index, &def.key, name, Lang::Go) else {
            continue;
        };
        if !consistent_resolution(&found, &def.key, &entry.uri, symbol, false)
            || !source_function_matches(target, symbol)
        {
            continue;
        }
        // Resolver navigation may ignore a competing non-callable
        // declaration. Require no same-named package-scope binding in
        // any other proven package member, independently of navigation.
        if package.sources().any(|member| {
            !std::ptr::eq(member, target)
                && member
                    .file
                    .named(name)
                    .any(|id| member.file.symbols[id].scope == 0)
        }) {
            continue;
        }
        super::calls::go_workspace_check(
            target,
            symbol.at,
            caller,
            site,
            Some(&literal_proof),
            errors,
        );
    }
    for site in &returns {
        if errors.len() >= super::MAX_DIAGNOSTICS {
            break;
        }
        super::calls::go_return_literal_check(caller, site, &literal_proof, errors);
    }
}

pub(super) fn check(
    index: &Index,
    caller: &Source,
    open: &HashMap<String, Source>,
    errors: &mut Vec<(Span, String)>,
) {
    if errors.len() >= super::MAX_DIAGNOSTICS || !index.complete_for_semantic() {
        return;
    }
    if caller.file.lang == Lang::Go {
        check_go(index, caller, open, errors);
        return;
    }
    if !eligible(caller) || !current(index, open, caller) {
        return;
    }
    let Some(imports) = parse_imports(caller) else {
        return;
    };
    let certain_imports = import_certainty(caller, &imports);
    let import_names: HashMap<_, _> = imports
        .iter()
        .enumerate()
        .map(|(i, m)| (m.binding, i))
        .collect();
    // Imports (even otherwise supported local imports) can obscure which
    // crate a bare path denotes. Keep the dependency path pass separate.
    let certain_dependencies = if imports.is_empty() {
        dependency_certainty(caller)
    } else {
        HashSet::new()
    };
    // Resolver navigation is index-only. Every selected target is proven
    // independently before reading a closed leaf; the signature is always
    // checked against a current analyzed Source, never an Entry alone.
    let resolver = Resolver::new(index, caller);
    let mut candidates = 0;
    let mut dependency_candidates = 0;
    let mut proof_bytes = 0usize;
    // One request-local budget for every closed graph source, including
    // any root/declaring parent snapshot needed to prove a target. The
    // sealed reader debits failed attempts and content bytes centrally.
    let mut snapshot_budget = SemanticReadBudget::default();
    let mut caller_evidence = None;
    for (i, token) in caller.file.tokens.iter().enumerate() {
        if errors.len() >= super::MAX_DIAGNOSTICS || candidates >= MAX_CANDIDATES {
            break;
        }
        if token.kind != Tk::Ident {
            continue;
        }
        let spelling = text(caller, i);
        let c = if matches!(spelling, "crate" | "self" | "super") {
            candidate(caller, i)
        } else if let Some(&n) = import_names.get(spelling) {
            if certain_imports[n] {
                imported_candidate(caller, i, &imports[n])
            } else {
                None
            }
        } else if dependency_candidates < MAX_DEPENDENCY_CANDIDATES
            && certain_dependencies.contains(spelling)
        {
            dependency_candidate(caller, i)
        } else {
            None
        };
        let Some(c) = c else {
            continue;
        };
        let dependency = !matches!(c.prefix, "crate" | "self" | "super");
        if dependency && dependency_candidates >= MAX_DEPENDENCY_CANDIDATES {
            continue;
        }
        candidates += 1;
        if dependency {
            dependency_candidates += 1;
        }
        let found = resolver.resolve(c.callee);
        let exact_import_placeholder = dependency
            && import_names.get(spelling).is_some_and(|&n| {
                certain_imports[n] && unresolved_external_import(&found, caller, &imports[n])
            });
        // The ordinary local paths must retain their existing unique
        // navigation proof. Only explicit dependencies with a sealed
        // Cargo edge can overcome an empty filename heuristic result.
        if !dependency && (!found.certain || found.defs.len() != 1) {
            continue;
        }
        if !found.defs.is_empty() && (!found.certain || found.defs.len() != 1) {
            continue;
        }
        let evidence = caller_evidence.get_or_insert_with(|| {
            super::project::CallerEvidence::from_validated_prefixes(
                caller,
                Some(prefixes_from_imports(&imports)),
            )
        });
        let Some(plan) = super::project::plan_target_leaf(
            index,
            open,
            evidence,
            c.prefix,
            &c.components,
            &mut snapshot_budget,
        ) else {
            continue;
        };
        if plan.key() == caller.key {
            continue;
        }
        let Some(entry) = index.entries.get(plan.key()) else {
            continue;
        };
        let Some(symbol) = indexed_function(index, plan.key(), c.export_name) else {
            continue;
        };
        if !exact_import_placeholder
            && !consistent_resolution(&found, plan.key(), &entry.uri, symbol, dependency)
        {
            continue;
        }
        let snapshot;
        let target = if plan.is_closed() {
            // No raw URI/path read is available here. The project
            // planner sealed this exact graph source and the index
            // independently verifies ordinary path/fd and current stamp.
            // The same budget was already used by graph ancestors.
            if let Some(source) = plan.snapshot() {
                // The target itself may already have been verified as
                // an ancestor of the caller. Reuse only this ephemeral
                // graph snapshot, not a persistent or cross-call cache.
                source
            } else {
                snapshot =
                    index.semantic_proven_rust_source(plan.path_proof(), &mut snapshot_budget);
                let Some(source) = snapshot.as_ref() else {
                    continue;
                };
                source
            }
        } else {
            let Some(source) = open.get(plan.key()) else {
                continue;
            };
            if !current(index, open, source) {
                continue;
            }
            source
        };
        proof_bytes = proof_bytes.saturating_add(target.text.len());
        if proof_bytes > MAX_PROOF_BYTES {
            break;
        }
        if target.uri != entry.uri
            || !eligible(target)
            || !super::project::validate_target_source(index, &plan, target)
            || !source_function_matches(target, symbol)
        {
            continue;
        }
        super::calls::workspace_literal_check(
            target,
            symbol.at,
            caller,
            c.callee,
            c.export_name,
            errors,
        );
        super::rust_results::check(target, symbol.at, caller, c.callee, errors);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(name: &str, text: &str) -> Source {
        Source::new(
            format!("file:///workspace/project/src/{name}"),
            Lang::Rust,
            text.into(),
        )
        .unwrap()
    }

    fn candidates(source: &Source) -> Vec<Candidate<'_>> {
        (0..source.file.tokens.len())
            .filter_map(|i| candidate(source, i))
            .collect()
    }

    #[test]
    fn exact_crate_qualified_call_syntax() {
        let caller = src(
            "main.rs",
            "mod math; fn main(){ crate::math::take(1); let n = crate::math::sub::take(2); }",
        );
        let found = candidates(&caller);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].components, ["math"]);
        assert_eq!(found[1].components, ["math", "sub"]);
        assert_eq!(text(&caller, found[0].callee), "take");
    }

    #[test]
    fn anchored_relative_calls_preserve_written_module_components() {
        let caller = src(
            "math.rs",
            "mod child; fn f(){ self::child::take(1); super::take(2); super::super::math::take(3); }",
        );
        let found = candidates(&caller);
        assert_eq!(found.len(), 3);
        assert_eq!(found[0].prefix, "self");
        assert_eq!(found[0].components, ["child"]);
        assert_eq!(found[1].prefix, "super");
        assert!(found[1].components.is_empty());
        assert_eq!(found[2].prefix, "super");
        assert_eq!(found[2].components, ["super", "math"]);
    }

    #[test]
    fn exact_imported_calls_and_aliases_have_independent_binding_proof() {
        for (code, binding) in [
            ("mod math; use crate::math::take; fn f(){take(1);}", "take"),
            (
                "mod math; use crate::math::take as renamed; fn f(){renamed(1); renamed(2);}",
                "renamed",
            ),
        ] {
            let caller = src("main.rs", code);
            let imports = parse_imports(&caller).expect(code);
            assert_eq!(imports.len(), 1);
            assert_eq!(imports[0].binding, binding);
            assert_eq!(imports[0].export_name, "take");
            assert_eq!(imports[0].components, ["math"]);
            assert_eq!(import_certainty(&caller, &imports), [true], "{code}");
            let candidate = (0..caller.file.tokens.len())
                .find_map(|i| {
                    (text(&caller, i) == binding)
                        .then(|| imported_candidate(&caller, i, &imports[0]))
                        .flatten()
                })
                .unwrap();
            let target = src("math.rs", "pub fn take(n: bool){}");
            let symbol = &target.file.symbols[target.file.named("take").next().unwrap()];
            let mut errors = Vec::new();
            super::super::calls::workspace_literal_check(
                &target,
                symbol.at,
                &caller,
                candidate.callee,
                candidate.export_name,
                &mut errors,
            );
            assert_eq!(errors.len(), 1, "{code}: {errors:?}");
            assert!(errors[0].1.contains(&format!("Function '{binding}'")));
            assert!(errors[0].1.contains("incompatible integer literal"));
        }
    }

    #[test]
    fn ordinary_flat_grouped_import_leaves_reuse_single_binding_proof() {
        for (code, prefix, components, bindings) in [
            (
                "mod math; use crate::math::{take, count}; fn f(){take(1);count(2);}",
                "crate",
                vec!["math"],
                vec!["take", "count"],
            ),
            (
                "mod math; use self::math::{take as call, count,}; fn f(){call(1);count(2);}",
                "self",
                vec!["math"],
                vec!["call", "count"],
            ),
            (
                "use super::super::{take, count as n}; fn f(){take(1);n(2);}",
                "super",
                vec!["super"],
                vec!["take", "n"],
            ),
            (
                "use crate::{take, count}; fn f(){take(1);count(2);}",
                "crate",
                vec![],
                vec!["take", "count"],
            ),
        ] {
            let caller = src("main.rs", code);
            let imports = parse_imports(&caller).expect(code);
            assert_eq!(imports.len(), 2, "{code}");
            assert_eq!(import_certainty(&caller, &imports), [true, true], "{code}");
            for (n, leaf) in imports.iter().enumerate() {
                assert_eq!(leaf.prefix, prefix);
                assert_eq!(leaf.components, components);
                assert_eq!(leaf.binding, bindings[n]);
                assert_eq!(leaf.export_name, ["take", "count"][n]);
                let actual = (0..caller.file.tokens.len())
                    .find_map(|i| {
                        (text(&caller, i) == leaf.binding)
                            .then(|| imported_candidate(&caller, i, leaf))
                            .flatten()
                    })
                    .expect(code);
                assert_eq!(actual.components, components);
                assert_eq!(actual.export_name, leaf.export_name);
            }
        }
    }

    #[test]
    fn grouped_import_proof_refuses_unknown_or_duplicate_leaves() {
        for code in [
            "use crate::math::{take}; fn f(){take(1);}",
            "use crate::math::{take, *}; fn f(){take(1);}",
            "use crate::math::{self, take}; fn f(){take(1);}",
            "use crate::math::{take, nested::{other}}; fn f(){take(1);}",
            "use crate::math::{take, count as _}; fn f(){take(1);}",
            "use crate::math::{take, take as again}; fn f(){take(1);}",
            "use crate::math::{take, count as take}; fn f(){take(1);}",
            "use dep_math::ops::{take, count}; fn f(){take(1);}",
            "pub use crate::math::{take, count}; fn f(){take(1);}",
            "fn f(){use crate::math::{take, count};take(1);}",
            "use crate::math::{take count}; fn f(){take(1);}",
            "use crate::math::{take, count; fn f(){take(1);}",
            "use crate::math::{a,b,c,d,e,f,g,h,i}; fn f(){a(1);}",
        ] {
            let caller = src("main.rs", code);
            assert!(parse_imports(&caller).is_none(), "{code}");
        }
        let caller = src(
            "main.rs",
            "use crate::math::{take, count}; fn f(){let take=|n:i32|n;take(1);count(2);}",
        );
        assert!(parse_imports(&caller).is_none());
        let caller = src(
            "main.rs",
            "use crate::math::{take, count}; fn f(){let g=take;g(1);count(2);}",
        );
        let imports = parse_imports(&caller).unwrap();
        assert_eq!(import_certainty(&caller, &imports), [false, true]);
    }

    #[test]
    fn relative_import_preserves_exact_anchor_and_parent_chain() {
        for (code, prefix, parts, binding) in [
            (
                "mod child; use self::child::take; fn f(){take(1);}",
                "self",
                vec!["child"],
                "take",
            ),
            (
                "use super::sibling::take as call; fn f(){call(1);}",
                "super",
                vec!["sibling"],
                "call",
            ),
            (
                "use super::super::take as call; fn f(){call(1);}",
                "super",
                vec!["super"],
                "call",
            ),
            ("use super::take; fn f(){take(1);}", "super", vec![], "take"),
            ("use crate::take; fn f(){take(1);}", "crate", vec![], "take"),
        ] {
            let caller = src("nested.rs", code);
            let imports = parse_imports(&caller).unwrap();
            assert_eq!(imports.len(), 1, "{code}");
            assert_eq!(imports[0].prefix, prefix);
            assert_eq!(imports[0].components, parts);
            assert_eq!(imports[0].binding, binding);
            assert_eq!(import_certainty(&caller, &imports), [true]);
            let candidate = (0..caller.file.tokens.len())
                .find_map(|i| {
                    (text(&caller, i) == binding)
                        .then(|| imported_candidate(&caller, i, &imports[0]))
                        .flatten()
                })
                .unwrap();
            assert_eq!(candidate.prefix, prefix);
            assert_eq!(candidate.components, parts);
            assert_eq!(candidate.export_name, "take");
        }
    }

    #[test]
    fn competing_or_uncertain_import_bindings_are_declined() {
        for code in [
            "use super::child::*; fn f(){take(1);}",
            "use self::child::{take}; fn f(){take(1);}",
            "use super::super::take as _; fn f(){}",
            "pub use super::take; fn f(){take(1);}",
            "fn f(){use super::take; take(1);}",
            "use super::take as call; fn f(){let call=|n:i32|{}; call(1);}",
            "mod math; use crate::math::*; fn f(){take(1);}",
            "mod math; use crate::math::{take}; fn f(){take(1);}",
            "mod math; use crate::math::take as _; fn f(){}",
            "mod external; use external::math::take; fn f(){take(1);}",
            "mod math; pub use crate::math::take; fn f(){take(1);}",
            "mod math; fn f(){use crate::math::take; take(1);}",
            "mod math; use crate::math::take; fn take(n:i32){} fn f(){take(1);}",
            "mod math; use crate::math::take as f; fn f(){}",
            "mod math; use crate::math::take as renamed; fn f(){let renamed=|n:i32|{}; renamed(1);}",
            "mod math; use crate::math::take as renamed; fn f(){let g=renamed; g(1); renamed(1);}",
            "mod math; use crate::math::take as renamed; fn f(){renamed::<i32>(1); renamed(1);}",
            "mod math; use crate::math::take as renamed; fn f(){match 1 {renamed=>{renamed(1);}}}",
        ] {
            let caller = src("main.rs", code);
            if let Some(imports) = parse_imports(&caller) {
                assert!(
                    import_certainty(&caller, &imports).iter().all(|c| !c),
                    "{code}"
                );
            }
        }
    }

    #[test]
    fn exact_single_external_import_and_alias() {
        for (code, prefix, components, binding) in [
            (
                "use dep_math::ops::take as call; fn main(){call(1);}",
                "dep_math",
                vec!["ops"],
                "call",
            ),
            (
                "use dep_math::take; fn main(){take(1);}",
                "dep_math",
                vec![],
                "take",
            ),
        ] {
            let caller = src("main.rs", code);
            let imports = parse_imports(&caller).unwrap();
            assert_eq!(imports.len(), 1);
            assert!(external_import_supported(&caller, prefix), "{code}");
            assert_eq!(imports[0].components, components);
            assert_eq!(imports[0].binding, binding);
            let c = (0..caller.file.tokens.len())
                .find_map(|i| {
                    (text(&caller, i) == binding)
                        .then(|| imported_candidate(&caller, i, &imports[0]))
                        .flatten()
                })
                .unwrap();
            assert_eq!(c.prefix, prefix);
            assert_eq!(c.export_name, "take");
        }
        for code in [
            "use dep::take as call; mod dep; fn f(){call(1);}",
            "use dep::take as call; fn f(){let dep=1;call(1);}",
            "use dep::take as call; fn f(){let call=|n:i32|{};call(1);}",
            "use dep::take as call; use crate::m::f as call; fn g(){call(1);}",
            "use dep::{take}; fn f(){take(1);}",
            "use dep::*; fn f(){take(1);}",
            "pub use dep::take; fn f(){take(1);}",
            "fn f(){use dep::take;take(1);}",
            "use dep::take; fn f(){dep::other();take(1);}",
            "use dep::take as dep; fn f(){dep(1);}",
        ] {
            assert!(
                !external_import_supported(&src("main.rs", code), "dep"),
                "{code}"
            );
        }
    }

    #[test]
    fn exact_mixed_external_imports_require_all_prefixes_and_bindings_certain() {
        let caller=src("main.rs","mod local; use dep_math::ops::take as first; use dep_math::value as second; use dep_util::add as third; use crate::local::f as fourth; fn main(){first(1);second(1);third(1);fourth(1);}");
        assert_eq!(
            external_import_prefixes(&caller),
            Some(vec!["dep_math", "dep_util"])
        );
        assert!(external_import_supported(&caller, "dep_math"));
        assert!(external_import_supported(&caller, "dep_util"));
        assert!(!external_import_supported(&caller, "unknown"));
        assert_eq!(parse_imports(&caller).unwrap().len(), 4);
        for code in [
            "use dep::take as first; use dep::other as first; fn f(){first(1);}",
            "use dep::take as first; use other::take as bool; fn f(){first(1);}",
            "use dep::take as first; use other::dep::take as second; fn f(){first(1);second(1);}",
            "use dep::take as first; use other::take as dep; fn f(){first(1);dep(1);}",
            "use dep::take as first; use other::take as second; fn f(){let second=1;first(1);}",
            "use dep::take as first; use other::take as second; fn f(){let f=second;first(1);}",
            "use dep::take as first; use crate::local::*; fn f(){first(1);}",
        ] {
            assert!(
                external_import_prefixes(&src("main.rs", code)).is_none(),
                "{code}"
            );
        }
        let many = (0..=MAX_DEPENDENCY_CANDIDATES)
            .map(|i| format!("use dep::f{i};"))
            .collect::<Vec<_>>()
            .join(" ");
        assert!(parse_imports(&src("main.rs", &many)).is_none());
    }

    #[test]
    fn only_exact_unresolved_external_import_placeholder_allows_manifest_fallback() {
        let caller = src(
            "main.rs",
            "use dep_math::ops::take as call; fn main(){call(1);}",
        );
        let imports = parse_imports(&caller).unwrap();
        let import = &imports[0];
        let mut index = Index::default();
        index.put(&caller);
        let id = caller.file.declaration(import.binding_token).unwrap();
        let resolver = Resolver::new(&index, &caller);
        let exact = resolver.own(id);
        let found = Found {
            certain: true,
            call_derived: false,
            defs: vec![exact.clone()],
        };
        assert!(unresolved_external_import(&found, &caller, import));
        let mut wrong = exact.clone();
        wrong.key = "file:///other/src/main.rs".into();
        assert!(!unresolved_external_import(
            &Found {
                certain: true,
                call_derived: false,
                defs: vec![wrong]
            },
            &caller,
            import
        ));
        assert!(!unresolved_external_import(
            &Found {
                certain: false,
                call_derived: false,
                defs: vec![exact.clone()]
            },
            &caller,
            import
        ));
        assert!(!unresolved_external_import(
            &Found {
                certain: true,
                call_derived: false,
                defs: vec![exact.clone(), exact]
            },
            &caller,
            import
        ));
    }

    #[test]
    fn dependency_paths_require_certain_bare_crate_spelling() {
        let caller = src(
            "main.rs",
            "fn main(){dep::take(1); let n = dep::math::take(2); other_dep::f(true);}",
        );
        let certain = dependency_certainty(&caller);
        assert_eq!(certain, HashSet::from(["dep", "other_dep"]));
        let found: Vec<_> = (0..caller.file.tokens.len())
            .filter_map(|i| dependency_candidate(&caller, i))
            .collect();
        assert_eq!(found.len(), 3);
        assert_eq!(found[0].prefix, "dep");
        assert!(found[0].components.is_empty());
        assert_eq!(found[0].export_name, "take");
        assert_eq!(found[1].components, ["math"]);
        assert_eq!(found[2].export_name, "f");
    }

    #[test]
    fn dependency_spelling_with_any_competing_or_uncertain_use_is_declined() {
        for code in [
            "mod dep; fn main(){dep::take(1);}",
            "struct dep; fn main(){dep::take(1);}",
            "fn dep(){} fn main(){dep::take(1);}",
            "fn main(){let dep=1; dep::take(1);}",
            "fn main(){let c=|dep:i32|{}; dep::take(1);}",
            "fn main(){let f=dep::take; dep::take(1);}",
            "fn main(){let _=dep::T; dep::take(1);}",
            "fn main(){dep::take::<i32>(1); dep::take(1);}",
            "fn main(){::dep::take(1); dep::take(1);}",
            "fn main(){std::take(1); core::take(1); alloc::take(1);}",
            "use crate::math::take as dep; fn main(){dep::take(1);}",
        ] {
            let caller = src("main.rs", code);
            assert!(dependency_certainty(&caller).is_empty(), "{code}");
        }
        // Other same-spelled tokens in an unrecognized pattern must not
        // make the first direct call appear to name an external crate.
        let caller = src("main.rs", "fn main(){match 1 {dep=>{dep::take(1);}}}");
        assert!(dependency_certainty(&caller).is_empty());
        let many = format!(
            "fn main(){{ {} }}",
            (0..=MAX_DEPENDENCY_CANDIDATES)
                .map(|n| format!("dep{n}::take(1);"))
                .collect::<Vec<_>>()
                .join(" ")
        );
        assert!(dependency_certainty(&src("main.rs", &many)).is_empty());
    }

    #[test]
    fn exact_target_function_identity_is_independent_of_filename_guess() {
        let target = src("math.rs", "pub fn take(n:bool){}");
        let mut index = Index::default();
        index.put(&target);
        let symbol = indexed_function(&index, &target.key, "take").unwrap();
        assert!(source_function_matches(&target, symbol));
        assert!(!source_function_matches(
            &src("math.rs", "// shifted\npub fn take(n:bool){}"),
            symbol,
        ));
        assert!(!source_function_matches(
            &src("math.rs", "pub fn take(n:bool){} fn f(){fn take(){} }"),
            symbol,
        ));
        assert!(indexed_function(&index, &target.key, "other").is_none());
        let exact = crate::code::resolve::Def {
            key: target.key.clone(),
            uri: target.uri.clone(),
            range: [0; 4],
            symbol: Some(symbol.clone()),
            local: false,
        };
        let found = Found {
            defs: vec![exact.clone()],
            certain: true,
            call_derived: false,
        };
        assert!(consistent_resolution(
            &found,
            &target.key,
            &target.uri,
            symbol,
            false
        ));
        // Only a sealed dependency graph may overcome an empty heuristic
        // lookup. An ordinary qualified module path still needs navigation.
        assert!(consistent_resolution(
            &Found::default(),
            &target.key,
            &target.uri,
            symbol,
            true
        ));
        assert!(!consistent_resolution(
            &Found::default(),
            &target.key,
            &target.uri,
            symbol,
            false
        ));
        let mut other = exact.clone();
        other.key = "file:///another/src/math.rs".into();
        for found in [
            Found {
                defs: vec![other],
                certain: true,
                call_derived: false,
            },
            Found {
                defs: vec![exact.clone(), exact.clone()],
                certain: true,
                call_derived: false,
            },
            Found {
                defs: vec![exact],
                certain: false,
                call_derived: false,
            },
        ] {
            assert!(!consistent_resolution(
                &found,
                &target.key,
                &target.uri,
                symbol,
                true
            ));
        }
    }

    #[test]
    fn unsupported_contexts_and_imports_remain_uncertain() {
        for code in [
            "mod a; fn main(){ a::take(1); }",
            "mod a; fn main(){ ::crate::a::take(1); }",
            "mod a; fn main(){ crate::a::take::<i32>(1); }",
            "mod a; fn main(){ crate::a::take(1).method(); }",
            "mod a; fn main(){ let f = crate::a::take; }",
            "mod a; fn main(){ let x = (crate::a::take(1)); }",
            "mod a; fn main(){ match 1 { crate::a::take(1) => (), _ => () }; }",
            "mod a; mod inner { fn main(){ crate::a::take(1); } }",
        ] {
            let caller = src("main.rs", code);
            assert!(candidates(&caller).is_empty(), "{code}");
        }
        for code in [
            "mod a; use crate::a::*; fn main(){ take(1); }",
            "#[path=\"other.rs\"] mod a; fn main(){ crate::a::take(1); }",
            "mod a; fn main(){ other!(); crate::a::take(1); }",
        ] {
            let caller = src("main.rs", code);
            assert!(!eligible(&caller) || !imports_supported(&caller), "{code}");
        }
    }

    fn literal_diagnostics(target_code: &str, caller_code: &str) -> Vec<(Span, String)> {
        let target = src("math.rs", target_code);
        let caller = src("main.rs", caller_code);
        let found = candidates(&caller);
        assert_eq!(found.len(), 1);
        let mut errors = Vec::new();
        let definition = target.file.named("take").next().unwrap();
        super::super::calls::workspace_literal_check(
            &target,
            target.file.symbols[definition].at,
            &caller,
            found[0].callee,
            found[0].export_name,
            &mut errors,
        );
        errors
    }

    #[test]
    fn verified_workspace_literal_checks_reuse_local_signature_proof() {
        let target = "pub fn take(a: bool) {}";
        for (body, span, message) in [
            ("crate::math::take();", "take", "expects 1 argument(s)"),
            ("crate::math::take(1);", "1", "expects `bool`"),
            ("crate::math::take(1,2);", "take", "supplies 2"),
        ] {
            let caller = format!("mod math; fn main(){{ {body} }}");
            let found = literal_diagnostics(target, &caller);
            assert_eq!(found.len(), 1, "{caller}: {found:?}");
            let ((a, b), m) = &found[0];
            assert_eq!(&caller[*a as usize..*b as usize], span);
            assert!(m.contains(message), "{m}");
        }
        for code in [
            "mod math; fn main(){ crate::math::take(true); }",
            "mod math; fn main(){ let n = true; crate::math::take(n); }",
            "mod math; fn main(){ crate::math::take(1 + 2); }",
            "mod math; fn main(){ crate::math::take(other()); }",
        ] {
            assert!(literal_diagnostics(target, code).is_empty(), "{code}");
        }
        for target in [
            "fn take(a:bool){}",
            "pub(crate) fn take(a:bool){}",
            "pub fn take<T>(a:T){}",
            "pub fn take(a:bool) { m!(); }",
            "#[cfg(any())] pub fn take(a:bool){}",
            "type bool = i32; pub fn take(a:bool){}",
        ] {
            assert!(
                literal_diagnostics(target, "mod math; fn main(){crate::math::take(1);}")
                    .is_empty(),
                "{target}"
            );
        }
    }

    #[test]
    fn incomplete_or_unregistered_index_cannot_produce_workspace_diagnostics() {
        let caller = src("main.rs", "mod math; fn main(){ crate::math::take(1); }");
        let target = src("math.rs", "pub fn take(a:bool){}");
        let mut open = HashMap::new();
        open.insert(caller.key.clone(), caller);
        open.insert(target.key.clone(), target);
        let mut index = Index::default();
        for s in open.values() {
            index.put(s);
        }
        let caller = open.values().find(|s| s.key.ends_with("/main.rs")).unwrap();
        let mut errors = Vec::new();
        check(&index, caller, &open, &mut errors);
        assert!(errors.is_empty());
    }
}
