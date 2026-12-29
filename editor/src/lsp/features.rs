//! Explicit, bounded navigation and refactoring replies. No executeCommand or
//! server-initiated edit is handled by these features.
use super::{
    Pos,
    text::{LineIndex, uri_to_path},
};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    ops::Range,
    path::{Component, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FeatureKind {
    References,
    DocumentSymbols,
    WorkspaceSymbols,
    Rename,
    Actions,
}

impl FeatureKind {
    pub(super) fn method(self) -> &'static str {
        match self {
            Self::References => "textDocument/references",
            Self::DocumentSymbols => "textDocument/documentSymbol",
            Self::WorkspaceSymbols => "workspace/symbol",
            Self::Rename => "textDocument/rename",
            Self::Actions => "textDocument/codeAction",
        }
    }
}

#[derive(Default)]
pub(super) struct FeatureCapabilities([bool; 5]);
impl FeatureCapabilities {
    pub(super) fn read(v: &Value) -> Self {
        Self(
            [
                "referencesProvider",
                "documentSymbolProvider",
                "workspaceSymbolProvider",
                "renameProvider",
                "codeActionProvider",
            ]
            .map(|key| v[key] == true || v[key].is_object()),
        )
    }
    pub(super) fn supports(&self, kind: FeatureKind) -> bool {
        self.0[kind as usize]
    }
}

const MAX_ROWS: usize = 1000;
const MAX_FILES: usize = 64;
const MAX_EDITS: usize = 4096;
const MAX_EDIT_BYTES: usize = 2 * 1024 * 1024;

pub(crate) fn strict_local_uri(uri: &str) -> Option<PathBuf> {
    if uri.len() > 8192 || !uri.starts_with("file:///") || uri.contains(['?', '#', '\\', '\0']) {
        return None;
    }
    let raw = uri.as_bytes();
    for (i, b) in raw.iter().enumerate() {
        if *b == b'%'
            && !raw
                .get(i + 1..i + 3)
                .is_some_and(|s| s.iter().all(u8::is_ascii_hexdigit))
        {
            return None;
        }
    }
    let path = uri_to_path(uri)?;
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return None;
    }
    Some(path)
}

#[derive(Clone, Debug)]
pub(crate) struct FeatureRow {
    pub label: String,
    pub uri: String,
    pub range: Value,
    pub depth: usize,
    pub kind: u8,
}
impl FeatureRow {
    pub(crate) fn line(&self) -> usize {
        self.range["start"]["line"].as_u64().unwrap_or(0) as usize + 1
    }
}
fn raw_pos(value: &Value) -> Option<(u32, u32)> {
    let line = u32::try_from(value["line"].as_u64()?).ok()?;
    let character = u32::try_from(value["character"].as_u64()?).ok()?;
    (line <= i32::MAX as u32 && character <= i32::MAX as u32).then_some((line, character))
}
fn canonical_range(range: &Value) -> Option<Value> {
    let (sl, sc) = raw_pos(&range["start"])?;
    let (el, ec) = raw_pos(&range["end"])?;
    ((sl, sc) <= (el, ec)).then(
        || serde_json::json!({"start":{"line":sl,"character":sc},"end":{"line":el,"character":ec}}),
    )
}
fn display_label(text: &str) -> String {
    crate::i18n::sanitize(text).replace('\n', " ")
}
fn row(label: &str, uri: &str, range: &Value, depth: usize, kind: u8) -> Option<FeatureRow> {
    if label.len() > 1024 || strict_local_uri(uri).is_none() {
        return None;
    }
    Some(FeatureRow {
        label: display_label(label),
        uri: uri.to_owned(),
        range: canonical_range(range)?,
        depth,
        kind,
    })
}

pub(crate) fn parse_rows(
    kind: FeatureKind,
    result: &Value,
    origin: &str,
) -> Option<Vec<FeatureRow>> {
    if result.is_null() {
        return Some(Vec::new());
    }
    let items = result.as_array()?;
    if items.len() > MAX_ROWS {
        return None;
    }
    let mut rows = Vec::new();
    fn symbol(item: &Value, origin: &str, depth: usize, rows: &mut Vec<FeatureRow>) -> Option<()> {
        if depth > 32 || rows.len() >= MAX_ROWS {
            return None;
        }
        let name = item["name"].as_str()?;
        let kind = u8::try_from(item["kind"].as_u64()?).ok()?;
        if let Some(uri) = item["location"]["uri"].as_str() {
            rows.push(row(name, uri, &item["location"]["range"], depth, kind)?);
        } else {
            rows.push(row(name, origin, &item["selectionRange"], depth, kind)?);
        }
        if let Some(children) = item.get("children")
            && !children.is_null()
        {
            for child in children.as_array()? {
                symbol(child, origin, depth + 1, rows)?;
            }
        }
        Some(())
    }
    for item in items {
        match kind {
            FeatureKind::References => {
                let uri = item["uri"].as_str()?;
                // Skip virtual/dependency locations that are not local files.
                if strict_local_uri(uri).is_some() {
                    rows.push(row("", uri, &item["range"], 0, 0)?);
                }
            }
            FeatureKind::DocumentSymbols => symbol(item, origin, 0, &mut rows)?,
            FeatureKind::WorkspaceSymbols => {
                let uri = item["location"]["uri"].as_str()?;
                if strict_local_uri(uri).is_some() {
                    rows.push(row(
                        item["name"].as_str()?,
                        uri,
                        &item["location"]["range"],
                        0,
                        u8::try_from(item["kind"].as_u64()?).ok()?,
                    )?);
                }
            }
            _ => return None,
        }
    }
    Some(rows)
}

#[derive(Clone, Debug)]
pub(crate) struct FeatureEdit {
    pub uri: String,
    pub version: Option<i32>,
    pub edits: Vec<(Value, String)>,
}
pub(crate) fn parse_edit(value: &Value) -> Option<Vec<FeatureEdit>> {
    if value.is_null() {
        return Some(Vec::new());
    }
    let obj = value.as_object()?;
    // Resource operations, annotations that require confirmation, mixed forms,
    // snippets and command payloads are intentionally unsupported.
    if obj
        .keys()
        .any(|k| !matches!(k.as_str(), "changes" | "documentChanges"))
    {
        return None;
    }
    let mut files = Vec::new();
    let mut seen = BTreeSet::new();
    let mut count = 0usize;
    let mut bytes = 0usize;
    let mut add = |uri: &str, version: Option<i32>, list: &Value| -> Option<()> {
        strict_local_uri(uri)?;
        if seen.len() >= MAX_FILES || !seen.insert(uri.to_owned()) {
            return None;
        }
        let list = list.as_array()?;
        count = count.checked_add(list.len())?;
        if count > MAX_EDITS {
            return None;
        }
        let edits = list
            .iter()
            .map(|e| {
                if e.as_object()?
                    .keys()
                    .any(|k| !matches!(k.as_str(), "range" | "newText"))
                {
                    return None;
                }
                let new = e["newText"].as_str()?;
                if new.contains('\0') {
                    return None;
                }
                bytes = bytes.checked_add(new.len())?;
                if bytes > MAX_EDIT_BYTES {
                    return None;
                }
                Some((canonical_range(&e["range"])?, new.replace("\r\n", "\n")))
            })
            .collect::<Option<Vec<_>>>()?;
        if !edits.is_empty() {
            files.push(FeatureEdit {
                uri: uri.to_owned(),
                version,
                edits,
            });
        }
        Some(())
    };
    match (obj.get("changes"), obj.get("documentChanges")) {
        (Some(changes), None) => {
            for (uri, list) in changes.as_object()? {
                add(uri, None, list)?;
            }
        }
        (None, Some(changes)) => {
            for change in changes.as_array()? {
                if change
                    .as_object()?
                    .keys()
                    .any(|k| !matches!(k.as_str(), "textDocument" | "edits"))
                {
                    return None;
                }
                let doc = &change["textDocument"];
                let version = match doc.get("version") {
                    Some(v) if v.is_null() => None,
                    Some(v) => Some(i32::try_from(v.as_i64()?).ok()?),
                    None => return None,
                };
                add(doc["uri"].as_str()?, version, &change["edits"])?;
            }
        }
        (None, None) => {}
        _ => return None,
    }
    Some(files)
}

pub(crate) fn parse_actions(result: &Value) -> Option<Vec<(String, Vec<FeatureEdit>)>> {
    if result.is_null() {
        return Some(Vec::new());
    }
    let items = result.as_array()?;
    if items.len() > 128 {
        return None;
    }
    // Keep total action payload low: no resolve, commands, or disabled actions.
    let mut out = Vec::new();
    let mut bytes = 0usize;
    let mut edits = 0usize;
    for item in items {
        if item.get("command").is_some_and(|v| !v.is_null())
            || item.get("disabled").is_some_and(|v| !v.is_null())
        {
            continue;
        }
        let Some(title) = item["title"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 1024)
        else {
            continue;
        };
        let Some(edit) = item
            .get("edit")
            .and_then(parse_edit)
            .filter(|e| !e.is_empty())
        else {
            continue;
        };
        for f in &edit {
            edits = edits.checked_add(f.edits.len())?;
            for (_, new) in &f.edits {
                bytes = bytes.checked_add(new.len())?;
            }
        }
        if bytes > MAX_EDIT_BYTES || edits > MAX_EDITS {
            return None;
        }
        out.push((display_label(title), edit));
    }
    Some(out)
}

/// Strict UTF-16 positions, not the clamping navigation converter. The
/// cumulative scan budget also covers all ranges on huge single-line files.
pub(crate) fn checked_ranges(text: &str, edits: &[(Value, String)]) -> Option<Vec<Range<usize>>> {
    let lines = LineIndex::new(text);
    let mut starts = vec![0];
    starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
    let mut work = 16 * 1024 * 1024usize;
    let mut position = |v: &Value| -> Option<usize> {
        let (line, mut units) = raw_pos(v)?;
        let line = line as usize;
        let content = lines.line(line);
        if line >= starts.len() || units as usize > content.len() {
            return None;
        }
        work = work.checked_sub(units as usize + 1)?;
        for (offset, c) in content.char_indices() {
            if units == 0 {
                return Some(starts[line] + offset);
            }
            units = units.checked_sub(c.len_utf16() as u32)?;
        }
        (units == 0).then_some(starts[line] + content.len())
    };
    let ranges = edits
        .iter()
        .map(|(range, _)| {
            let start = position(&range["start"])?;
            let end = position(&range["end"])?;
            (start <= end).then_some(start..end)
        })
        .collect::<Option<Vec<_>>>()?;
    let mut sorted = ranges.clone();
    sorted.sort_by_key(|r| (r.start, r.end));
    if sorted
        .windows(2)
        .any(|p| p[0].end > p[1].start || p[0].start == p[1].start)
    {
        return None;
    }
    Some(ranges)
}

pub(crate) fn checked_position(text: &str, range: &Value) -> Option<Pos> {
    let ranges = checked_ranges(text, &[(range.clone(), String::new())])?;
    let before = &text[..ranges[0].start];
    Some(Pos {
        line: before.bytes().filter(|&b| b == b'\n').count() + 1,
        col: before.rsplit('\n').next()?.chars().count() + 1,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn supplementary_characters_and_overlap_are_strict() {
        let range = |s, e| json!({"start":{"line":0,"character":s},"end":{"line":0,"character":e}});
        let t = "a😀b";
        let checked = checked_ranges(t, &[(range(1, 3), "x".into())]).unwrap();
        assert_eq!(checked.len(), 1);
        assert_eq!(checked[0], 1..5);
        assert!(checked_ranges(t, &[(range(2, 3), "x".into())]).is_none());
        assert!(
            checked_ranges(t, &[(range(1, 3), "x".into()), (range(1, 4), "y".into())]).is_none()
        );
    }
    #[test]
    fn resource_and_command_are_never_actions() {
        assert!(
            parse_edit(&json!({"documentChanges":[{"kind":"create","uri":"file:///tmp/x"}]}))
                .is_none()
        );
        assert!(
            parse_actions(&json!([{"title":"execute","command":"run"}]))
                .unwrap()
                .is_empty()
        );
        assert!(strict_local_uri("file://remote/share/x").is_none());
        assert!(strict_local_uri("file:///tmp/%2E%2E/x").is_none());
        assert!(strict_local_uri("file:///tmp/a%xx").is_none());
    }
}
