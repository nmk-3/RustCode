//! A small, rejecting parser for conventional Cargo package evidence.
//! This is not a general TOML parser (and never invokes Cargo).
use std::collections::{HashMap, HashSet};

const MAX_BYTES: usize = 64 * 1024;
const MAX_LINES: usize = 512;
const MAX_KEYS: usize = 256;

fn simple_key(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

// Only one unescaped quoted string; comments allowed outside strings.
// Unsupported escape/multiline/dotted/quoted-key syntax declines rather than
// trying to interpret a partially parsed manifest.
fn line_without_comment(line: &str) -> Option<&str> {
    let mut quote = None;
    for (i, b) in line.bytes().enumerate() {
        match (quote, b) {
            (None, b'#') => return Some(&line[..i]),
            (None, b'\'' | b'"') => quote = Some(b),
            (Some(q), b) if q == b => quote = None,
            (Some(b'"'), b'\\') => return None,
            (_, 0..=8 | 10..=31 | 127) => return None,
            _ => {}
        }
    }
    quote.is_none().then_some(line)
}

fn simple_string(value: &str) -> Option<&str> {
    let quote = *value.as_bytes().first()?;
    if !matches!(quote, b'"' | b'\'') || value.len() < 2 || value.as_bytes().last() != Some(&quote)
    {
        return None;
    }
    let inner = &value[1..value.len() - 1];
    (!inner
        .bytes()
        .any(|b| b == quote || b == b'\\' || b.is_ascii_control()))
    .then_some(inner)
}

fn version(s: &str) -> bool {
    let mut pieces = s.split('.');
    for _ in 0..3 {
        let Some(p) = pieces.next() else {
            return false;
        };
        if p.is_empty()
            || !p.bytes().all(|b| b.is_ascii_digit())
            || (p.len() > 1 && p.starts_with('0'))
            || p.parse::<u64>().is_err()
        {
            return false;
        }
    }
    pieces.next().is_none()
}

// Reject complex dependency declarations (path, package, git, features,
// optional, workspace inheritance etc.). Registry version strings do not
// change the file-module graph; explicit crate:: paths cannot name them.
fn simple_dependency(s: &str) -> bool {
    if s == "*" {
        return true;
    }
    let s = s.strip_prefix(['^', '~', '=']).unwrap_or(s);
    let mut count = 0;
    for p in s.split('.') {
        count += 1;
        if count > 3
            || p.is_empty()
            || !p.bytes().all(|b| b.is_ascii_digit())
            || (p.len() > 1 && p.starts_with('0'))
            || p.parse::<u64>().is_err()
        {
            return false;
        }
    }
    count > 0
}

fn bounded_text(text: &str) -> bool {
    text.len() <= MAX_BYTES
        && text.is_ascii()
        && !text.bytes().enumerate().any(|(i, b)| {
            matches!(b, 0..=8 | 11..=12 | 14..=31 | 127)
                || b == b'\r' && text.as_bytes().get(i + 1) != Some(&b'\n')
        })
}

fn clean_line(raw: &str) -> Option<&str> {
    Some(line_without_comment(raw)?.trim_matches([' ', '\t']))
}

pub(super) fn conventional_manifest(text: &str) -> bool {
    package_manifest(text, false).is_some()
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct PathDependency<'a> {
    pub key: &'a str,
    pub path: &'a str,
    pub package_name: &'a str,
}

#[derive(Debug)]
pub(super) struct Package<'a> {
    pub name: &'a str,
    pub path_deps: Vec<PathDependency<'a>>,
    dependency_names: Vec<&'a str>,
}

pub(super) fn crate_name(package: &str) -> String {
    package.replace('-', "_")
}

/// Accept just the ordinary path field and optional exact Cargo package
/// rename, in either order. No other inline-table syntax or field can
/// authorize a manifest read or alter the dependency graph.
fn path_dependency<'a>(key: &'a str, value: &'a str) -> Option<PathDependency<'a>> {
    let table = value.strip_prefix('{')?.strip_suffix('}')?;
    let mut path = None;
    let mut package = None;
    for pair in table.split(',') {
        let (field, value) = pair.split_once('=')?;
        let value = simple_string(value.trim_matches([' ', '\t']))?;
        match field.trim_matches([' ', '\t']) {
            "path" if path.is_none() && !value.is_empty() && value.len() <= 512 => {
                path = Some(value)
            }
            "package"
                if package.is_none()
                    && simple_key(value)
                    && value.as_bytes()[0].is_ascii_alphabetic() =>
            {
                package = Some(value)
            }
            _ => return None,
        }
    }
    Some(PathDependency {
        key,
        path: path?,
        package_name: package.unwrap_or(key),
    })
}

pub(super) fn package_manifest(text: &str, allow_paths: bool) -> Option<Package<'_>> {
    package_manifest_parts(text, allow_paths, false).map(|(package, _)| package)
}

/// Actual root package plus an explicit virtual-style member list.
/// The root package is implicitly a Cargo member but never inferred as
/// another listed dependency target.
pub(super) fn hybrid_manifest(text: &str) -> Option<(Package<'_>, Vec<&str>)> {
    let (package, members) = package_manifest_parts(text, true, true)?;
    let members = members?;
    let dirs = if package.dependency_free() {
        Vec::new()
    } else {
        package.direct_path_dirs()?
    };
    if !members
        .iter()
        .all(|member| ordinary_dependency_member(member))
        || !dirs.iter().all(|dir| members.contains(dir))
    {
        return None;
    }
    Some((package, members))
}

fn package_manifest_parts(
    text: &str,
    allow_paths: bool,
    hybrid: bool,
) -> Option<(Package<'_>, Option<Vec<&str>>)> {
    if !bounded_text(text) {
        return None;
    }
    let mut section = "";
    let mut sections = HashSet::new();
    let mut keys = HashSet::new();
    let mut dep_names = HashSet::new();
    let mut name = None;
    let mut edition = false;
    let mut package_version = false;
    let mut path_deps = Vec::new();
    let mut dependency_names = Vec::new();
    let mut members = None;
    let mut resolver = false;
    for (i, raw) in text.lines().enumerate() {
        if i >= MAX_LINES {
            return None;
        }
        let line = clean_line(raw)?;
        if line.is_empty() {
            continue;
        }
        if let Some(table) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            let allowed = matches!(table, "package" | "dependencies")
                || !hybrid && table == "dev-dependencies"
                || hybrid && table == "workspace";
            if !allowed || !sections.insert(table) {
                return None;
            }
            section = table;
            continue;
        }
        let (k, v) = line.split_once('=')?;
        let k = k.trim_matches([' ', '\t']);
        let v = v.trim_matches([' ', '\t']);
        if !simple_key(k) || keys.len() >= MAX_KEYS || !keys.insert((section, k)) {
            return None;
        }
        match section {
            "package" => {
                let value = simple_string(v)?;
                match k {
                    "name" if simple_key(value) && value.as_bytes()[0].is_ascii_alphabetic() => {
                        name = Some(value)
                    }
                    "version" if version(value) => package_version = true,
                    "edition" if matches!(value, "2018" | "2021" | "2024") => edition = true,
                    "description" | "license" | "repository" | "homepage" | "documentation" => {}
                    _ => return None,
                }
            }
            "dependencies" | "dev-dependencies" => {
                dependency_names.push(k);
                // Each external crate identifier must name at most one
                // declaration. No dev/local alias ambiguity in this subset.
                if allow_paths && !dep_names.insert(crate_name(k).to_ascii_lowercase()) {
                    return None;
                }
                if simple_string(v).is_some_and(simple_dependency) {
                    continue;
                }
                if allow_paths && section == "dependencies" {
                    path_deps.push(path_dependency(k, v)?);
                } else {
                    return None;
                }
            }
            "workspace" if hybrid => match k {
                "resolver" if !resolver && matches!(simple_string(v)?, "2" | "3") => {
                    resolver = true
                }
                "members" if members.is_none() => members = Some(members_array(v)?),
                _ => return None,
            },
            _ => return None,
        }
    }
    if !edition || !package_version || hybrid && members.is_none() {
        return None;
    }
    Some((
        Package {
            name: name?,
            path_deps,
            dependency_names,
        },
        members,
    ))
}

impl Package<'_> {
    /// Cargo exposes the package's default library name to its binary.
    /// A dependency with that normalized spelling may compete with it;
    /// this deliberately limited proof never guesses which one wins.
    pub(super) fn default_library_name(&self) -> Option<String> {
        let name = crate_name(self.name);
        (!self
            .dependency_names
            .iter()
            .any(|dependency| crate_name(dependency).eq_ignore_ascii_case(&name)))
        .then_some(name)
    }
}

impl<'a> Package<'a> {
    /// The root-package dependency subset has no registry, development
    /// or transitive local dependencies. Only exact explicitly
    /// declared descendant path directories can authorize manifest reads.
    pub(super) fn direct_path_dirs(&self) -> Option<Vec<&'a str>> {
        if self.path_deps.is_empty()
            || self.path_deps.len() != self.dependency_names.len()
            || self.default_library_name().is_none()
        {
            return None;
        }
        let mut names = HashSet::new();
        let dirs: Vec<_> = self
            .path_deps
            .iter()
            .map(|dependency| {
                if !names.insert(crate_name(dependency.key).to_ascii_lowercase()) {
                    return None;
                }
                if !ordinary_dependency_member(dependency.path) {
                    return None;
                }
                Some(dependency.path)
            })
            .collect::<Option<_>>()?;
        valid_member_paths(&dirs).then_some(dirs)
    }

    /// A listed hybrid workspace member may have no dependencies or exact
    /// normal path edges. Relative paths are checked against the complete
    /// member list by the project graph, not by this syntax-only predicate.
    pub(super) fn member_paths_only(&self) -> bool {
        if self.dependency_free() {
            return true;
        }
        if self.path_deps.len() != self.dependency_names.len()
            || self.path_deps.len() > MAX_MEMBERS
            || self.default_library_name().is_none()
        {
            return false;
        }
        let mut aliases = HashSet::new();
        self.path_deps
            .iter()
            .all(|edge| aliases.insert(crate_name(edge.key).to_ascii_lowercase()))
    }

    pub(super) fn dependency_free(&self) -> bool {
        self.dependency_names.is_empty()
    }
}

const MAX_MEMBERS: usize = 8;
const MAX_MEMBER_DEPTH: usize = 4;

fn member_component(part: &str) -> bool {
    simple_key(part)
}

fn exact_member(path: &str) -> bool {
    path.len() <= 128
        && path.split('/').count() <= MAX_MEMBER_DEPTH
        && path.split('/').all(member_component)
}

fn ordinary_dependency_member(path: &str) -> bool {
    exact_member(path)
        && path.split('/').next().is_some_and(|first| {
            !matches!(
                first.to_ascii_lowercase().as_str(),
                "src" | "tests" | "examples" | "benches" | "target" | "bin" | "build"
            )
        })
}

/// All strict ancestor prefixes between the registered root and a listed
/// member. The caller uses only these exact known paths for metadata.
pub(super) fn intermediate_prefixes(member: &str) -> impl Iterator<Item = &str> {
    member.match_indices('/').map(|(at, _)| &member[..at])
}

fn valid_member_paths(paths: &[&str]) -> bool {
    if paths.is_empty() || paths.len() > MAX_MEMBERS {
        return false;
    }
    let mut previous: Vec<String> = Vec::new();
    let mut prefix_spellings = HashMap::new();
    for &path in paths {
        if !exact_member(path) {
            return false;
        }
        let folded = path.to_ascii_lowercase();
        if previous.iter().any(|other| {
            other == &folded
                || other.starts_with(&format!("{folded}/"))
                || folded.starts_with(&format!("{other}/"))
        }) {
            return false;
        }
        for prefix in intermediate_prefixes(path) {
            if prefix_spellings
                .insert(prefix.to_ascii_lowercase(), prefix)
                .is_some_and(|old| old != prefix)
            {
                return false;
            }
        }
        previous.push(folded);
    }
    true
}

fn members_array(value: &str) -> Option<Vec<&str>> {
    let array = value
        .strip_prefix('[')?
        .strip_suffix(']')?
        .trim_matches([' ', '\t']);
    let array = array.strip_suffix(',').unwrap_or(array);
    let mut members = Vec::new();
    for member in array.split(',') {
        if members.len() >= MAX_MEMBERS {
            return None;
        }
        members.push(simple_string(member.trim_matches([' ', '\t']))?);
    }
    valid_member_paths(&members).then_some(members)
}

/// A virtual workspace root, not a root package. No TOML arrays of tables,
/// custom layouts, glob membership, exclusions or inherited dependencies.
pub(super) fn workspace_members(text: &str) -> Option<Vec<&str>> {
    if !bounded_text(text) {
        return None;
    }
    let mut section = false;
    let mut members = None;
    let mut resolver = false;
    for (i, raw) in text.lines().enumerate() {
        if i >= MAX_LINES {
            return None;
        }
        let line = clean_line(raw)?;
        if line.is_empty() {
            continue;
        }
        if line == "[workspace]" && !section {
            section = true;
            continue;
        }
        if !section {
            return None;
        }
        let (k, v) = line.split_once('=')?;
        let k = k.trim_matches([' ', '\t']);
        let v = v.trim_matches([' ', '\t']);
        match k {
            "resolver" if !resolver && matches!(simple_string(v)?, "2" | "3") => resolver = true,
            "members" if members.is_none() => members = Some(members_array(v)?),
            _ => return None,
        }
    }
    members
}

/// Resolve only simple relative member paths. All paths must refer to the
/// explicit workspace list; no filesystem normalization/search is needed.
pub(super) fn member_dependency(member: &str, relative: &str) -> Option<String> {
    if !exact_member(member) || relative.len() > 512 {
        return None;
    }
    let mut parts: Vec<_> = member.split('/').collect();
    let mut count = 0;
    let mut descending = false;
    for part in relative.split('/') {
        count += 1;
        if count > MAX_MEMBER_DEPTH * 2 {
            return None;
        }
        if part == ".." && !descending {
            parts.pop()?;
        } else if member_component(part) {
            descending = true;
            parts.push(part);
        } else {
            return None;
        }
        if parts.len() > MAX_MEMBER_DEPTH {
            return None;
        }
    }
    if parts.is_empty() {
        return None;
    }
    let result = parts.join("/");
    exact_member(&result).then_some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PACKAGE: &str =
        "[package]\nname = \"my-package\"\nversion = '1.0.0'\nedition = \"2021\"\n";

    #[test]
    fn accepts_conventional_package_and_simple_registry_dependencies() {
        assert!(conventional_manifest(PACKAGE));
        assert!(conventional_manifest(&format!("# comment\n{PACKAGE}description = \"Example #1\"\n[dependencies]\nserde = \"1\"\nlog = \"0.4.20\"\n[dev-dependencies]\nrand = '~0.8' # comment\n")));
        assert!(conventional_manifest(&PACKAGE.replace('\n', "\r\n")));
    }

    #[test]
    fn accepts_only_bare_wildcard_or_simple_numeric_requirement() {
        for valid in ["*", "^1.2", "~1.2.3", "=1", "1.0.0"] {
            assert!(simple_dependency(valid), "{valid}");
        }
        for invalid in [
            "^*", "~*", "=*", "^^1", "~=1", "1..2", "1.02", "1.2.3.4", "1.2.", "",
        ] {
            assert!(!simple_dependency(invalid), "{invalid}");
            assert!(!conventional_manifest(&format!(
                "{PACKAGE}[dependencies]\nfoo = \"{invalid}\"\n"
            )));
        }
    }

    #[test]
    fn default_library_name_requires_no_competing_dependency_spelling() {
        let package = "[package]\nname='my-math'\nversion='1.0.0'\nedition='2021'\n";
        assert_eq!(
            package_manifest(package, false)
                .unwrap()
                .default_library_name()
                .as_deref(),
            Some("my_math")
        );
        for tail in [
            "[dependencies]\nmy_math='1'\n",
            "[dependencies]\nmy-math='1'\n",
            "[dev-dependencies]\nMY-MATH='1'\n",
        ] {
            let text = format!("{package}{tail}");
            assert!(package_manifest(&text, false)
                .unwrap()
                .default_library_name()
                .is_none());
        }
        assert!(package_manifest(&format!("{package}[lib]\nname='other'\n"), false).is_none());
    }

    #[test]
    fn exact_renamed_path_dependency_fields_and_order() {
        let root = "[package]\nname='root-app'\nversion='1.0.0'\nedition='2021'\n[dependencies]\n";
        for declaration in [
            r#"my-alias={path="deps/math",package="actual-math"}"#,
            r#"my-alias={package='actual-math',path='deps/math'}"#,
        ] {
            let text = format!("{root}{declaration}");
            let package = package_manifest(&text, true).unwrap();
            assert_eq!(
                package.path_deps,
                [PathDependency {
                    key: "my-alias",
                    path: "deps/math",
                    package_name: "actual-math"
                }]
            );
            assert_eq!(package.direct_path_dirs(), Some(vec!["deps/math"]));
            assert!(!conventional_manifest(&text));
        }
        for declaration in [
            r#"alias={path="deps/math",package="actual",package="other"}"#,
            r#"alias={path="deps/math",path="other",package="actual"}"#,
            r#"alias={package="actual"}"#,
            r#"alias={path="deps/math",package="actual",features=[]}"#,
            r#"alias={path="deps/math",package="actual",version="1"}"#,
            r#"alias={path="deps/math",package="bad/name"}"#,
            r#"alias={path="deps/math",package="actual",}"#,
        ] {
            assert!(
                package_manifest(&format!("{root}{declaration}"), true).is_none(),
                "{declaration}"
            );
        }
    }

    #[test]
    fn strict_workspace_and_local_path_manifests() {
        let root =
            "[workspace]\nmembers = [\"apps/editor\", 'libs/math', ] # comment\nresolver = \"2\"\n";
        assert_eq!(
            workspace_members(root),
            Some(vec!["apps/editor", "libs/math"])
        );
        let member = format!("{PACKAGE}[dependencies]\nmath = {{ path = \"../../libs/math\" }}\n");
        assert!(!conventional_manifest(&member));
        let member = package_manifest(&member, true).unwrap();
        assert_eq!(member.name, "my-package");
        assert_eq!(
            member.path_deps,
            [PathDependency {
                key: "math",
                path: "../../libs/math",
                package_name: "math"
            }]
        );
        assert_eq!(
            member_dependency("apps/editor", "../../libs/math").as_deref(),
            Some("libs/math")
        );
        for path in [
            "../../../outside",
            "/other",
            ".././other",
            "../some/../other",
            "..//other",
            "../",
        ] {
            assert_eq!(member_dependency("apps/editor", path), None, "{path}");
        }
        for list in [
            "[]",
            r#"["apps/*"]"#,
            r#"["../a"]"#,
            r#"["a", "A"]"#,
            r#"["a", "a/b"]"#,
            r#"["a", "a"]"#,
            r#"["a/b/c/d/e"]"#,
        ] {
            assert!(
                workspace_members(&format!("[workspace]\nmembers = {list}\n")).is_none(),
                "{list}"
            );
        }
        for tail in [
            "exclude = []",
            r#"default-members = ["apps/editor"]"#,
            "[package]",
            "[workspace.dependencies]",
            r#"resolver = "2""#,
        ] {
            assert!(
                workspace_members(&format!("{root}{tail}\n")).is_none(),
                "{tail}"
            );
        }
        for declaration in [
            r#"math = { path = "../math", package = "other", version = "1" }"#,
            r#"math = { path = "../math", features = [] }"#,
            "math = { workspace = true }",
            r#"math = { git = "https://example.invalid/repo" }"#,
        ] {
            assert!(
                package_manifest(&format!("{PACKAGE}[dependencies]\n{declaration}\n"), true)
                    .is_none(),
                "{declaration}"
            );
        }
    }

    #[test]
    fn hybrid_root_can_have_only_listed_member_edges() {
        let root="[package]\nname='root-app'\nversion='1.0.0'\nedition='2021'\n[workspace]\nmembers=['apps/caller','libs/math']";
        let (package, members) = hybrid_manifest(root).unwrap();
        assert!(package.dependency_free());
        assert_eq!(members, ["apps/caller", "libs/math"]);
        let member="[package]\nname='caller-app'\nversion='1.0.0'\nedition='2021'\n[dependencies]\nmath-alias={path='../../libs/math',package='actual-math'}";
        assert!(package_manifest(member, true).unwrap().member_paths_only());
        let registry = format!("{member}\nother='1'");
        assert!(!package_manifest(&registry, true)
            .unwrap()
            .member_paths_only());
    }

    #[test]
    fn hybrid_package_requires_all_path_dependencies_explicitly_listed() {
        let root="[package]\nname='root-app'\nversion='1.0.0'\nedition='2021'\n[dependencies]\nmath-alias={path='crates/math',package='actual-math'}\n";
        let text =
            format!("{root}[workspace]\nmembers=['crates/math','crates/util']\nresolver='2'");
        let (package, members) = hybrid_manifest(&text).unwrap();
        assert_eq!(package.name, "root-app");
        assert_eq!(members, ["crates/math", "crates/util"]);
        assert_eq!(package.path_deps[0].package_name, "actual-math");
        assert!(package_manifest(&text, true).is_none());
        assert!(workspace_members(&text).is_none());
        for bad in [
            "[workspace]\nmembers=[]",
            "[workspace]\nmembers=['crates/util']",
            "[workspace]\nmembers=['crates/math','src/other']",
            "[workspace]\nmembers=['crates/math','CRATES/util']",
            "[workspace]\nmembers=['crates/math']\nexclude=[]",
            "[workspace]\nmembers=['crates/math']\n[workspace.dependencies]",
            "[workspace]\nmembers=['crates/math']\n[dev-dependencies]",
        ] {
            assert!(hybrid_manifest(&format!("{root}{bad}")).is_none(), "{bad}");
        }
        let mixed = format!("{root}other='1'\n[workspace]\nmembers=['crates/math']");
        assert!(hybrid_manifest(&mixed).is_none());
    }

    #[test]
    fn root_package_exact_descendant_path_dependencies_only() {
        assert!(package_manifest(PACKAGE, false).unwrap().dependency_free());
        assert!(
            !package_manifest(&format!("{PACKAGE}[dependencies]\nother='1'"), false)
                .unwrap()
                .dependency_free()
        );
        let root = "[package]\nname='app'\nversion='1.0.0'\nedition='2021'\n[dependencies]\n";
        let text = format!("{root}math={{path='deps/math'}}\nutil={{path='deps/util'}}");
        assert_eq!(
            package_manifest(&text, true).unwrap().direct_path_dirs(),
            Some(vec!["deps/math", "deps/util"])
        );
        for tail in [
            "math={path='../math'}",
            "math={path='./deps/math'}",
            "math={path='/deps/math'}",
            "math={path='deps/../math'}",
            "math={path='deps/*'}",
            "math={path='src/math'}",
            "math={path='tests/math'}",
            "math={path='a/b/c/d/e'}",
            "math={path='deps/math'}\nutil={path='DEPS/util'}",
            "math={path='deps/math'}\nutil={path='deps/math/sub'}",
            "math={path='deps/math'}\nutil='1'",
            "math={path='deps/math'}\n[dev-dependencies]\nutil='1'",
            "app={path='deps/other'}",
        ] {
            let text = format!("{root}{tail}");
            assert!(
                package_manifest(&text, true)
                    .and_then(|p| p.direct_path_dirs())
                    .is_none(),
                "{tail}"
            );
        }
    }

    #[test]
    fn nested_members_prefix_spelling_and_dependency_normalization() {
        for list in [
            r#"["apps/app","APPS/math"]"#,
            r#"["shared/Apps/app","shared/apps/math"]"#,
            r#"["a/b/c/d/e","m"]"#,
            r#"["apps/../app","math"]"#,
            r#"["apps/*","math"]"#,
        ] {
            assert!(
                workspace_members(&format!("[workspace]\nmembers={list}\n")).is_none(),
                "{list}"
            );
        }
        assert_eq!(
            workspace_members("[workspace]\nmembers=['apps/app','apps/math','libs/tools']"),
            Some(vec!["apps/app", "apps/math", "libs/tools"])
        );
        assert_eq!(
            workspace_members("[workspace]\nmembers=['a/b/c/app','w/x/y/math']"),
            Some(vec!["a/b/c/app", "w/x/y/math"])
        );
        assert_eq!(
            intermediate_prefixes("a/b/c/app").collect::<Vec<_>>(),
            ["a", "a/b", "a/b/c"]
        );
        assert_eq!(
            member_dependency("apps/app", "../math").as_deref(),
            Some("apps/math")
        );
        assert_eq!(
            member_dependency("apps/app", "../../libs/math").as_deref(),
            Some("libs/math")
        );
        assert_eq!(
            member_dependency("a/b/c/app", "../../../../w/x/y/math").as_deref(),
            Some("w/x/y/math")
        );
        for path in [
            "../../../outside",
            "../../libs/../math",
            "../../libs//math",
            "../.././math",
            "/math",
        ] {
            assert!(member_dependency("apps/app", path).is_none(), "{path}");
        }
    }

    #[test]
    fn refuses_nonconventional_or_uncertain_manifests() {
        for tail in [
            "[workspace]\n",
            "[lib]\npath = \"src/alt.rs\"\n",
            "[[bin]]\nname = \"other\"\npath = \"other.rs\"\n",
            "build = \"build.rs\"\n",
            "autobins = false\n",
            "name = \"other\"\n",
            "[dependencies]\nlocal = { path = \"other\" }\n",
            "[features]\ndefault = []\n",
            "[dependencies]\nfoo = \"1\n",
            "[package]\n",
            "[package.metadata]\n",
            "workspace = \"..\"\n",
            "name.foo = \"bar\"\n",
            "[dependencies]\nfoo = \"invalid\"\n",
        ] {
            assert!(
                !conventional_manifest(&format!("{PACKAGE}{tail}")),
                "{tail}"
            );
        }
        assert!(!conventional_manifest(
            "[package]\nname=\"sample\"\nversion=\"1.0.0\"\n"
        ));
        assert!(!conventional_manifest(&PACKAGE.replace("1.0.0", "01.0.0")));
        assert!(!conventional_manifest(&PACKAGE.replace("2021", "2015")));
        assert!(!conventional_manifest(&format!(
            "{PACKAGE}{}",
            "#x\n".repeat(MAX_LINES)
        )));
    }
}
