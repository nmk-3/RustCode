//! JetBrains Kotlin LSP represents selected completions as a no-op edit plus a
//! server-local key. Do not run arbitrary commands or support workspace edits.
use super::*;
use std::path::Path;

pub(super) const COMMAND: &str = "jetbrains.kotlin.completion.apply";
const TIMEOUT: Duration = Duration::from_secs(5);
const MAX_INSERT_BYTES: usize = 4096;
const MAX_CALLBACK_IDS: usize = 1024;

fn has_fields(value: &Value, names: &[&str]) -> bool {
    value.as_object().is_some_and(|map| {
        map.len() == names.len() && names.iter().all(|name| map.contains_key(*name))
    })
}

fn position(value: &Value) -> Option<(u32, u32)> {
    if !has_fields(value, &["line", "character"]) {
        return None;
    }
    Some((
        value["line"].as_u64()?.try_into().ok()?,
        value["character"].as_u64()?.try_into().ok()?,
    ))
}

fn insertion_at(range: &Value) -> Option<(u32, u32)> {
    if !has_fields(range, &["start", "end"]) {
        return None;
    }
    let at = position(&range["start"])?;
    (position(&range["end"])? == at).then_some(at)
}

pub(super) fn valid_rpc_id(id: &Value) -> bool {
    id.as_i64().is_some()
        || id.as_u64().is_some()
        || id
            .as_str()
            .is_some_and(|name| name.len() <= 128 && !name.chars().any(char::is_control))
}

fn selected_key(item: &Value, at: (u32, u32)) -> Option<u64> {
    let command = &item["command"];
    let args = command["arguments"].as_array()?;
    let key = args.first()?.as_u64()?;
    let edit = &item["textEdit"];
    if command["command"] != COMMAND
        || args.len() != 1
        || key > (1_u64 << 53) - 1
        || item["data"]["KotlinCompletionItemKey"].as_u64() != Some(key)
        || item["data"]["configurationEntryId"] != "KotlinCompletionProvider"
        || item["label"].as_str().is_none_or(str::is_empty)
        || item
            .get("insertText")
            .is_some_and(|v| v.as_str() != Some(""))
        || item
            .get("additionalTextEdits")
            .is_some_and(|v| v.as_array().is_none_or(|a| !a.is_empty()))
        || item["insertTextFormat"] == 2
        || !has_fields(edit, &["insert", "replace", "newText"])
        || edit["newText"] != ""
        || insertion_at(&edit["insert"]) != Some(at)
        || insertion_at(&edit["replace"]) != Some(at)
    {
        return None;
    }
    Some(key)
}

/// Only a single, nonempty same-line insertion in a versioned document is accepted.
/// No resource operations, annotations, imports, other ranges, or other files.
pub(super) struct Insertion {
    uri: String,
    version: i32,
    at: (u32, u32),
    text: String,
}

impl Insertion {
    pub(super) fn read(params: &Value) -> Option<Self> {
        if !has_fields(params, &["edit"]) || !has_fields(&params["edit"], &["documentChanges"]) {
            return None;
        }
        let [change] = params["edit"]["documentChanges"].as_array()?.as_slice() else {
            return None;
        };
        if !has_fields(change, &["textDocument", "edits"]) {
            return None;
        }
        let document = &change["textDocument"];
        if !has_fields(document, &["uri", "version"]) {
            return None;
        }
        let uri = document["uri"].as_str()?;
        if uri.len() > 4096 || !uri.starts_with("file:") {
            return None;
        }
        let version = i32::try_from(document["version"].as_i64()?).ok()?;
        let [edit] = change["edits"].as_array()?.as_slice() else {
            return None;
        };
        if !has_fields(edit, &["range", "newText"]) {
            return None;
        }
        let at = insertion_at(&edit["range"])?;
        let text = edit["newText"].as_str()?;
        if text.is_empty() || text.len() > MAX_INSERT_BYTES || text.chars().any(|c|
            c.is_control() || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        {
            return None;
        }
        Some(Self {
            uri: uri.to_owned(),
            version,
            at,
            text: text.to_owned(),
        })
    }

    fn matches(&self, doc: &Doc, at: Pos) -> bool {
        let lines = LineIndex::new(&doc.sent);
        self.uri == text::path_to_uri(&doc.path)
            && self.version == doc.version
            && self.at == lines.lsp(at)
            && lines.pos(self.at.0, self.at.1) == at
    }
}

// Only simple ASCII identifier suffixes (possibly followed by empty parentheses for
// a callable) are supported. Fuzzy replacements, imports, snippets and ambiguous
// names are not guessed. The selected label is part of the authorization.
fn is_identifier_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn typed_prefix<'a>(lines: &LineIndex<'a>, at: Pos) -> Option<&'a str> {
    let line = lines.line(at.line.checked_sub(1)?);
    let caret = line
        .char_indices()
        .nth(at.col.checked_sub(1)?)
        .map_or(line.len(), |(b, _)| b);
    let before = &line[..caret];
    let byte = before
        .as_bytes()
        .iter()
        .rposition(|&b| !is_identifier_byte(b))
        .map_or(0, |i| i + 1);
    let prefix = before.get(byte..)?;
    let preceding = before[..byte].chars().next_back();
    if prefix.is_empty()
        || prefix.len() > 512
        || preceding.is_some_and(|c| c.is_alphanumeric() || c == '$' || c == '`')
    {
        return None;
    }
    Some(prefix)
}

fn suffix_for<'a>(label: &'a str, kind: u8, prefix: &str) -> Option<(&'a str, bool)> {
    if label.len() > 512
        || !label
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
        || !label.bytes().all(is_identifier_byte)
    {
        return None;
    }
    let suffix = label.strip_prefix(prefix)?;
    let callable = matches!(kind, 2..=4);
    (!suffix.is_empty() || callable).then_some((suffix, callable))
}

fn matches_suffix(insert: &str, suffix: &str, callable: bool) -> bool {
    insert
        .strip_prefix(suffix)
        .is_some_and(|rest| (!suffix.is_empty() && rest.is_empty()) || (callable && rest == "()"))
}

pub(super) struct OfferContext<'a> {
    request: RequestId,
    generation: u64,
    version: i32,
    at: Pos,
    utf16: (u32, u32),
    prefix: &'a str,
}

impl<'a> OfferContext<'a> {
    pub(super) fn new(server: &Server, id: RequestId, pending: &Pending,
        lines: &LineIndex<'a>, at: Pos) -> Option<Self>
    {
        if !server.capabilities.kotlin_apply || server.kotlin.latest != Some(id)
            || server.kotlin.seen.len() >= MAX_CALLBACK_IDS
        { return None; }
        let version = pending.kotlin_version?;
        let utf16 = position(&pending.params["position"])?;
        if lines.lsp(at) != utf16 || lines.pos(utf16.0, utf16.1) != at { return None; }
        Some(Self { request:id, generation:server.generation, version, at, utf16,
            prefix:typed_prefix(lines,at)? })
    }

    pub(super) fn offer(&self, raw: &Value) -> Option<Arc<KotlinOffer>> {
        let key=selected_key(raw,self.utf16)?;
        let label=raw["label"].as_str()?;
        let kind=raw["kind"].as_u64().and_then(|value|u8::try_from(value).ok()).unwrap_or(0);
        let (suffix,callable)=suffix_for(label,kind,self.prefix)?;
        Some(Arc::new(KotlinOffer {
            key,request:self.request,generation:self.generation,version:self.version,
            at:self.at,suffix:suffix.to_owned(),callable,
        }))
    }
}

struct Selected {
    id: RequestId,
    doc: String,
    version: i32,
    at: Pos,
    source: Arc<String>,
    suffix: String,
    callable: bool,
    deadline: Instant,
    reply: Option<(Value, Insertion)>,
    used: bool,
    cancelled: bool,
}

impl Selected {
    fn matches(&self, server: &Server, doc: &Doc) -> bool {
        doc.kind == ServerKind::Kotlin
            && server.ready
            && server.capabilities.kotlin_apply
            && doc.opened == Some(server.generation)
            && doc.version == self.version
            && Arc::ptr_eq(&doc.sent, &self.source)
            && Arc::ptr_eq(&doc.text, &self.source)
            && !self.cancelled
            && Instant::now() < self.deadline
    }
}

#[derive(Default)]
pub(super) struct State {
    pub(super) latest: Option<RequestId>,
    selected: Option<Selected>,
    seen: BTreeSet<String>,
}

impl State {
    pub(super) fn active(&self) -> bool {
        self.selected.is_some()
    }

    pub(super) fn finish(&mut self, link: &Link) -> Option<LspEvent> {
        link.disarm_selected_edit();
        let mut selected = self.selected.take()?;
        if let Some((id, _)) = selected.reply.take() {
            link.reply_selected_edit(id, false);
        }
        Some(LspEvent::KotlinDone { id: selected.id })
    }
}

impl LanguageService {
    fn kotlin_trusted(&self) -> bool {
        self.enabled
            && self
                .root
                .as_deref()
                .is_some_and(|root| self.scope.same_root(root) && self.trust.trusted_now(root))
    }

    pub(crate) fn select_kotlin_completion(
        &mut self,
        path: &Path,
        offer: &KotlinOffer,
        at: Pos,
        source: Arc<String>,
    ) -> Option<RequestId> {
        if !self.kotlin_trusted() || !self.scope.contains_now(path) || offer.at != at {
            return None;
        }
        let key = text::key(path);
        let doc = self.docs.get(&key)?;
        let server = self.servers.get_mut(&ServerKind::Kotlin)?;
        if doc.kind != ServerKind::Kotlin
            || !server.ready
            || !server.capabilities.kotlin_apply
            || doc.opened != Some(server.generation)
            || server.generation != offer.generation
            || doc.version != offer.version
            || !Arc::ptr_eq(&doc.sent, &source)
            || !Arc::ptr_eq(&doc.text, &source)
            || server.kotlin.latest != Some(offer.request)
            || server.kotlin.active()
            || server.kotlin.seen.len() >= MAX_CALLBACK_IDS
        {
            return None;
        }
        // The key is ephemeral: once selected it cannot be reused, even on failure.
        server.kotlin.latest = None;
        let id = self.next_id;
        self.next_id += 1;
        server.kotlin.selected = Some(Selected {
            id,
            doc: key,
            version: offer.version,
            at,
            source,
            suffix: offer.suffix.clone(),
            callable: offer.callable,
            deadline: Instant::now() + TIMEOUT,
            reply: None,
            used: false,
            cancelled: false,
        });
        if !server.link.selected_completion(id, offer.key) {
            server.kotlin.selected = None;
            server.link.disarm_selected_edit();
            return None;
        }
        self.repaint_after(TIMEOUT);
        Some(id)
    }

    /// Keep a cancelled command fenced until its response or retirement. The server's
    /// applyEdit callback has no command request ID, so a late callback may not be
    /// mistaken for a subsequent selected command.
    pub(crate) fn cancel_kotlin_completion(&mut self, id: RequestId) {
        let Some(server) = self.servers.get_mut(&ServerKind::Kotlin) else {
            return;
        };
        let Some(selected) = server
            .kotlin
            .selected
            .as_mut()
            .filter(|s| s.id == id && !s.cancelled)
        else {
            return;
        };
        selected.cancelled = true;
        server.link.disarm_selected_edit();
        if let Some((id, _)) = selected.reply.take() {
            server.link.reply_selected_edit(id, false);
        }
        server.link.notify("$/cancelRequest", json!({"id":id}));
        self.events.push(LspEvent::KotlinDone { id });
    }

    pub(super) fn poll_kotlin_completion(&mut self) {
        let Some(server) = self.servers.get(&ServerKind::Kotlin) else {
            return;
        };
        let Some(selected) = server.kotlin.selected.as_ref().filter(|s| !s.cancelled) else {
            return;
        };
        let valid = self.kotlin_trusted()
            && Instant::now() < selected.deadline
            && (selected.used && selected.reply.is_none()
                || self.docs.get(&selected.doc).is_some_and(|doc| {
                    selected.matches(server, doc) && self.scope.contains_now(&doc.path)
                }));
        if !valid {
            self.cancel_kotlin_completion(selected.id);
        }
    }

    pub(super) fn receive_kotlin_edit(&mut self, kind: ServerKind, id: Value, edit: Insertion) {
        let trusted = self.kotlin_trusted();
        let Some(server) = self.servers.get_mut(&kind) else {
            return;
        };
        if !valid_rpc_id(&id)
            || server.kotlin.seen.len() >= MAX_CALLBACK_IDS
            || !server.kotlin.seen.insert(id.to_string())
        {
            server.link.reply_selected_edit(id, false);
            return;
        }
        let Some(selected) = server.kotlin.selected.as_ref() else {
            server.link.reply_selected_edit(id, false);
            return;
        };
        let valid = kind == ServerKind::Kotlin
            && matches_suffix(&edit.text, &selected.suffix, selected.callable)
            && trusted
            && !selected.used
            && self.docs.get(&selected.doc).is_some_and(|doc| {
                selected.matches(server, doc)
                    && self.scope.contains_now(&doc.path)
                    && edit.matches(doc, selected.at)
            });
        if !valid {
            server.link.reply_selected_edit(id, false);
            return;
        }
        let selected = server.kotlin.selected.as_mut().unwrap();
        selected.used = true;
        selected.reply = Some((id, edit));
        self.events.push(LspEvent::KotlinEdit { id: selected.id });
    }

    /// Recheck the authorization after draining the transport inbox, then ACK only
    /// if the editor synchronously applied the insertion and recorded undo.
    pub(crate) fn apply_selected_kotlin(
        &mut self,
        id: RequestId,
        apply: impl FnOnce(&str) -> bool,
    ) {
        let trusted = self.kotlin_trusted();
        let Some(server) = self.servers.get_mut(&ServerKind::Kotlin) else {
            return;
        };
        let Some(selected) = server.kotlin.selected.as_ref().filter(|s| s.id == id) else {
            return;
        };
        let valid = trusted
            && self.docs.get(&selected.doc).is_some_and(|doc| {
                selected.matches(server, doc) && self.scope.contains_now(&doc.path)
            });
        let selected = server.kotlin.selected.as_mut().unwrap();
        if let Some((request, edit)) = selected.reply.take() {
            server
                .link
                .reply_selected_edit(request, valid && apply(&edit.text));
        }
    }

    pub(super) fn finish_kotlin_response(&mut self, kind: ServerKind, id: RequestId) -> bool {
        let Some(server) = self.servers.get_mut(&kind) else {
            return false;
        };
        if !server.kotlin.selected.as_ref().is_some_and(|s| s.id == id) {
            return false;
        }
        self.events.extend(server.kotlin.finish(&server.link));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(line: u32, character: u32) -> Value {
        let at = json!({"line":line,"character":character});
        json!({"start":at,"end":at})
    }

    fn item() -> Value {
        json!({
            "label":"greet",
            "textEdit":{"insert":range(0,5),"replace":range(0,5),"newText":""},
            "command":{"command":COMMAND,"arguments":[12],"title":"Apply Completion"},
            "data":{"KotlinCompletionItemKey":12,"configurationEntryId":"KotlinCompletionProvider"}
        })
    }

    fn edit(uri: &str, version: i32, r: Value, new_text: &str) -> Value {
        json!({"edit":{"documentChanges":[{
            "textDocument":{"uri":uri,"version":version},
            "edits":[{"range":r,"newText":new_text}]
        }]}})
    }

    #[test]
    fn only_exact_selected_key_and_noop_at_caret_are_supported() {
        let valid = item();
        assert_eq!(selected_key(&valid, (0, 5)), Some(12));
        assert_eq!(selected_key(&valid, (0, 6)), None);
        for (path, value) in [
            ("/command/command", json!("other.execute")),
            ("/command/arguments", json!([12, 13])),
            ("/command/arguments", json!(["12"])),
            ("/command/arguments", json!([-1])),
            ("/command/arguments", json!([9_007_199_254_740_992_u64])),
            ("/data/KotlinCompletionItemKey", json!(13)),
            ("/data/configurationEntryId", json!("other")),
            ("/textEdit/insert/end/character", json!(6)),
            ("/textEdit/replace/start/character", json!(1)),
            ("/textEdit/newText", json!("instead")),
        ] {
            let mut altered = valid.clone();
            *altered.pointer_mut(path).unwrap() = value;
            assert_eq!(selected_key(&altered, (0, 5)), None, "{path}");
        }
        let mut extra = valid.clone();
        extra["additionalTextEdits"] = json!([{"range":range(0,0),"newText":"import foo"}]);
        assert!(selected_key(&extra, (0, 5)).is_none());
        extra = valid;
        extra["insertTextFormat"] = json!(2);
        assert!(selected_key(&extra, (0, 5)).is_none());
    }

    #[test]
    fn selected_label_controls_the_exact_suffix() {
        let lines = LineIndex::new("😀gre");
        assert_eq!(typed_prefix(&lines, Pos { line: 1, col: 5 }), Some("gre"));
        assert_eq!(suffix_for("greet", 3, "gre"), Some(("et", true)));
        assert_eq!(suffix_for("greet", 6, "gre"), Some(("et", false)));
        assert_eq!(suffix_for("greet", 3, "Gre"), None);
        assert_eq!(suffix_for("greet()", 3, "gre"), None);
        assert_eq!(suffix_for("greet", 6, "greet"), None);
        assert_eq!(
            typed_prefix(&LineIndex::new("日本gre"), Pos { line: 1, col: 6 }),
            None
        );
        assert_eq!(
            typed_prefix(&LineIndex::new("`gre"), Pos { line: 1, col: 5 }),
            None
        );
        assert!(!matches_suffix("evil", "et", true));
        assert!(!matches_suffix("et();danger()", "et", true));
        assert!(!matches_suffix("et()", "et", false));
        assert!(matches_suffix("et()", "et", true));
        assert!(matches_suffix("et", "et", true));
        assert!(matches_suffix("()", "", true));
        assert!(!matches_suffix("", "", true));
    }

    #[test]
    fn bounded_decoder_creates_opaque_offer_only_for_qualified_kotlin() {
        let lines=LineIndex::new("😀gre");
        let at=Pos{line:1,col:5};
        let mut raw=item();
        raw["kind"]=json!(3);
        assert!(protocol::completion(json!([raw.clone()]),&lines,true,at).0.is_empty());
        let context=OfferContext { request:7,generation:9,version:4,at,utf16:(0,5),prefix:"gre" };
        let (items,_) = protocol::completion_with_kotlin(json!([raw.clone()]),&lines,true,at,Some(&context),false);
        let [found] = items.as_slice() else { panic!("missing qualified Kotlin offer") };
        let offer=found.kotlin_offer.as_ref().unwrap();
        assert_eq!(offer.suffix,"et");
        assert!(offer.callable);
        assert!(found.insert_text.is_empty());
        raw["data"]["KotlinCompletionItemKey"]=json!(999);
        assert!(protocol::completion_with_kotlin(json!([raw]),&lines,true,at,Some(&context),false).0.is_empty());
    }

    #[test]
    fn callback_rejects_all_but_one_versioned_nonempty_insertion() {
        let valid = edit("file:///Main.kt", 4, range(0, 5), "et()");
        assert!(Insertion::read(&valid).is_some());
        let mut variants = vec![];
        let mut malformed = valid.clone();
        malformed["edit"]["changes"] = json!({"file:///Other.kt":[]});
        variants.push(malformed);
        let mut malformed = valid.clone();
        malformed["edit"]["documentChanges"]
            .as_array_mut()
            .unwrap()
            .push(json!({"kind":"create","uri":"file:///Other.kt"}));
        variants.push(malformed);
        let mut malformed = valid.clone();
        malformed["edit"]["documentChanges"][0]["edits"]
            .as_array_mut()
            .unwrap()
            .push(json!({"range":range(0,0),"newText":"import foo"}));
        variants.push(malformed);
        let mut malformed = valid.clone();
        malformed["edit"]["documentChanges"][0]["textDocument"]["version"] = Value::Null;
        variants.push(malformed);
        let mut malformed = valid.clone();
        malformed["edit"]["documentChanges"][0]["edits"][0]["range"]["end"]["character"] = json!(6);
        variants.push(malformed);
        let mut malformed = valid.clone();
        malformed["edit"]["documentChanges"][0]["edits"][0]["annotationId"] = json!("review");
        variants.push(malformed);
        for text in [
            "",
            "\n",
            "\0",
            "\u{202e}",
            &"x".repeat(MAX_INSERT_BYTES + 1),
        ] {
            variants.push(edit("file:///Main.kt", 4, range(0, 5), text));
        }
        variants.push(edit(
            "https://example.invalid/file.kt",
            4,
            range(0, 5),
            "et()",
        ));
        for malformed in variants {
            assert!(Insertion::read(&malformed).is_none(), "{malformed}");
        }
    }

    fn fixture() -> (
        tempfile::TempDir,
        PathBuf,
        LanguageService,
        Receiver<Value>,
        KotlinOffer,
        Arc<String>,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let path = root.join("Main.kt");
        let source = Arc::new("😀gre".to_owned());
        std::fs::write(&path, source.as_str()).unwrap();
        let (link, outbound) = process::test_selected_link();
        let mut service = LanguageService::default();
        service.enabled = true;
        service.root = Some(root.clone());
        service.scope.reset(Some(&root));
        service.trust.grant(&root).unwrap();
        service.next_id = 20;
        service.docs.insert(
            text::key(&path),
            Doc {
                path: path.clone(),
                kind: ServerKind::Kotlin,
                language: "kotlin",
                text: source.clone(),
                sent: source.clone(),
                previous: source.clone(),
                version: 4,
                latest_diagnostic_version: None,
                opened: Some(9),
                changed: None,
                pull_due: None,
                pull_retried: false,
                pull_timeout_retried: false,
                pull_failed: false,
            },
        );
        service.servers.insert(
            ServerKind::Kotlin,
            Server {
                name: "fake Kotlin",
                generation: 9,
                link,
                ready: true,
                started: Instant::now(),
                capabilities: Capabilities {
                    kotlin_apply: true,
                    ..Capabilities::default()
                },
                pending: HashMap::new(),
                pull: None,
                pull_timeout: None,
                kotlin: State {
                    latest: Some(7),
                    selected: None,
                    seen: BTreeSet::new(),
                },
                progress: BTreeMap::new(),
                quiescent: true,
                unhealthy: false,
            },
        );
        let offer = KotlinOffer {
            key: 12,
            request: 7,
            generation: 9,
            version: 4,
            at: Pos { line: 1, col: 5 },
            suffix: "et".into(),
            callable: true,
        };
        (tmp, path, service, outbound, offer, source)
    }

    #[test]
    fn fresh_selected_key_exact_utf16_and_one_shot_ack_after_apply() {
        let (_tmp, path, mut service, outbound, offer, source) = fixture();
        for stale in [
            KotlinOffer {
                generation: 8,
                ..offer.clone()
            },
            KotlinOffer {
                version: 3,
                ..offer.clone()
            },
            KotlinOffer {
                request: 6,
                ..offer.clone()
            },
            KotlinOffer {
                at: Pos { line: 1, col: 4 },
                ..offer.clone()
            },
        ] {
            assert!(
                service
                    .select_kotlin_completion(&path, &stale, offer.at, source.clone())
                    .is_none()
            );
        }
        assert!(
            service
                .select_kotlin_completion(
                    &path,
                    &offer,
                    offer.at,
                    Arc::new(source.as_str().to_owned())
                )
                .is_none()
        );
        assert!(outbound.try_recv().is_err());
        let id = service
            .select_kotlin_completion(&path, &offer, offer.at, source.clone())
            .unwrap();
        assert_eq!(
            outbound.try_recv().unwrap(),
            json!({
                "jsonrpc":"2.0","id":id,"method":"workspace/executeCommand",
                "params":{"command":COMMAND,"arguments":[12]},
            })
        );
        assert!(
            service
                .select_kotlin_completion(&path, &offer, offer.at, source)
                .is_none()
        );
        let uri = text::path_to_uri(&path);
        for (wrong, raw) in [
            edit("file:///Other.kt", 4, range(0, 5), "et()"),
            edit(&uri, 3, range(0, 5), "et()"),
            edit(&uri, 4, range(0, 4), "et()"), // UTF-16 mismatch
            edit(&uri, 4, range(0, 1), "et()"), // inside surrogate pair
            edit(&uri, 4, range(0, 5), "other()"), // exact position but wrong candidate
            edit(&uri, 4, range(0, 5), "et();danger()"), // extra content
        ]
        .into_iter()
        .enumerate()
        {
            service.receive_kotlin_edit(
                ServerKind::Kotlin,
                json!(70 + wrong),
                Insertion::read(&raw).unwrap(),
            );
            assert_eq!(outbound.try_recv().unwrap()["result"]["applied"], false);
        }
        let raw = edit(&uri, 4, range(0, 5), "et()");
        service.receive_kotlin_edit(
            ServerKind::Kotlin,
            json!(70),
            Insertion::read(&raw).unwrap(),
        );
        assert_eq!(outbound.try_recv().unwrap()["result"]["applied"], false); // duplicate ID never becomes valid

        service.receive_kotlin_edit(
            ServerKind::Kotlin,
            json!(89),
            Insertion::read(&raw).unwrap(),
        );
        assert!(outbound.try_recv().is_err()); // don't acknowledge before the editor applies
        service.receive_kotlin_edit(
            ServerKind::Kotlin,
            json!(90),
            Insertion::read(&raw).unwrap(),
        );
        assert_eq!(outbound.try_recv().unwrap()["result"]["applied"], false);
        let mut applied = 0;
        service.apply_selected_kotlin(id, |text| {
            assert_eq!(text, "et()");
            assert!(outbound.try_recv().is_err());
            applied += 1;
            true
        });
        assert_eq!(applied, 1);
        assert_eq!(
            outbound.try_recv().unwrap(),
            json!({"jsonrpc":"2.0","id":89,"result":{"applied":true}})
        );
        service.apply_selected_kotlin(id, |_| panic!("replayed"));
        assert!(service.finish_kotlin_response(ServerKind::Kotlin, id));
    }

    #[test]
    fn stale_source_and_timeout_do_not_apply_and_cancel_fences_late_callback() {
        let (_tmp, path, mut service, outbound, offer, source) = fixture();
        let id = service
            .select_kotlin_completion(&path, &offer, offer.at, source.clone())
            .unwrap();
        outbound.try_recv().unwrap();
        let uri = text::path_to_uri(&path);
        let raw = edit(&uri, 4, range(0, 5), "et()");
        service.receive_kotlin_edit(
            ServerKind::Kotlin,
            json!(71),
            Insertion::read(&raw).unwrap(),
        );
        // Source changed after the callback was delivered but before applying it.
        service.docs.get_mut(&text::key(&path)).unwrap().text = Arc::new("😀great".into());
        service.apply_selected_kotlin(id, |_| panic!("stale text applied"));
        assert_eq!(outbound.try_recv().unwrap()["result"]["applied"], false);
        service
            .servers
            .get_mut(&ServerKind::Kotlin)
            .unwrap()
            .kotlin
            .selected
            .as_mut()
            .unwrap()
            .deadline = Instant::now() - Duration::from_secs(1);
        service.poll_kotlin_completion();
        assert_eq!(outbound.try_recv().unwrap()["method"], "$/cancelRequest");
        service.receive_kotlin_edit(
            ServerKind::Kotlin,
            json!(72),
            Insertion::read(&raw).unwrap(),
        );
        assert_eq!(outbound.try_recv().unwrap()["result"]["applied"], false);
        assert!(service.servers[&ServerKind::Kotlin].kotlin.active());
        assert!(service.finish_kotlin_response(ServerKind::Kotlin, id));
        assert!(!service.servers[&ServerKind::Kotlin].kotlin.active());
    }

    #[test]
    fn response_or_close_before_application_cannot_edit() {
        for close in [false, true] {
            let (_tmp, path, mut service, outbound, offer, source) = fixture();
            let id = service
                .select_kotlin_completion(&path, &offer, offer.at, source)
                .unwrap();
            outbound.try_recv().unwrap();
            service.receive_kotlin_edit(
                ServerKind::Kotlin,
                json!(71),
                Insertion::read(&edit(&text::path_to_uri(&path), 4, range(0, 5), "et()")).unwrap(),
            );
            if close {
                service.did_close(&path);
                assert_eq!(
                    outbound.try_recv().unwrap()["method"],
                    "textDocument/didClose"
                );
                service.apply_selected_kotlin(id, |_| panic!("closed document applied"));
            } else {
                assert!(service.finish_kotlin_response(ServerKind::Kotlin, id));
                service.apply_selected_kotlin(id, |_| panic!("command finished"));
            }
            assert_eq!(outbound.try_recv().unwrap()["result"]["applied"], false);
        }
    }
}
