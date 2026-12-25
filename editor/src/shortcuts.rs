//! User overrides for built-in commands. Defaults and protected input keys remain authoritative.
use std::collections::{BTreeMap, HashSet};

use eframe::egui::{Key, KeyboardShortcut, Modifiers};

use crate::commands::{BUILTIN_COMMANDS, BUILTIN_SHORTCUTS, parse_shortcut, shortcut_label};

#[cfg(any(target_os = "macos", test))]
mod control_click;
#[cfg(target_os = "macos")]
pub(crate) use control_click::ControlClick;

pub(crate) type Overrides = BTreeMap<String, String>;

pub(crate) fn editable(id: &str) -> bool {
    BUILTIN_COMMANDS.iter().any(|c| c.0 == id)
        && !matches!(
            id,
            "edit.undo" | "edit.redo" | "edit.cut" | "edit.copy" | "edit.paste" | "edit.selectAll" | "workbench.quit"
        )
}

pub(crate) fn label<'a>(overrides: &'a Overrides, id: &str) -> &'a str {
    if let Some(saved) = overrides.get(id) {
        // Preserve pre-preview user settings without advertising system-owned shortcuts.
        if cfg!(target_os = "macos") && matches!(saved.as_str(), "Ctrl+H" | "Ctrl+Alt+H" | "Ctrl+M" | "Ctrl+Control+F") {
            return "";
        }
        return saved;
    }
    if default_available(overrides, id) { shortcut_label(id) } else { "" }
}

/// A pre-existing custom chord wins over defaults introduced during the Mac preview.
fn mac_changed_default(id: &str) -> bool {
    cfg!(target_os = "macos") && matches!(id, "edit.gotoLine" | "edit.replace" | "view.nextTab" | "view.previousTab" | "editor.triggerSuggest")
}

pub(crate) fn tab_cycle(id: &str) -> bool {
    matches!(id, "view.nextTab" | "view.previousTab")
}

pub(crate) fn default_available(overrides: &Overrides, id: &str) -> bool {
    !overrides.contains_key(id)
        && !(mac_changed_default(id)
            && overrides.values().any(|saved| saved == shortcut_label(id)))
}

pub(crate) fn native_hide(key: KeyboardShortcut) -> bool {
    cfg!(target_os = "macos") && key.logical_key == Key::H
        && key.modifiers.command && !key.modifiers.ctrl && !key.modifiers.shift
}

/// Rendering only: settings files and plugin manifests continue to use portable Ctrl/Alt notation.
pub(crate) fn shown<'a>(overrides: &'a Overrides, id: &str) -> std::borrow::Cow<'a, str> {
    native_label(label(overrides, id))
}

/// Keep translated existing hints, replacing the literal shortcut when changed.
pub(crate) fn tip<'a>(overrides: &Overrides, id: &str, text: std::borrow::Cow<'a, str>) -> std::borrow::Cow<'a, str> {
    // Translation packs use this original portable chord even when the Mac default differs.
    let default = match id { "edit.gotoLine" => "Ctrl+G", "editor.triggerSuggest" => "Ctrl+Space", _ => shortcut_label(id) };
    if cfg!(target_os = "macos") || overrides.contains_key(id) {
        let value = shown(overrides, id);
        if !default.is_empty() && value != default {
            if value.is_empty() {
                for (open, close) in [('(', ')'), ('（', '）')] {
                    if let Some((prefix, suffix)) = text.rsplit_once(open)
                        && suffix.ends_with(close)
                    {
                        return prefix.trim_end().to_owned().into();
                    }
                }
            }
            if text.contains(default) {
                return text.replace(default, &value).into();
            }
            // Some language packs localize the name of Shift or Ctrl in tooltips.
            for localized in [
                default.replace("Shift", "Maj"),
                default.replace("Shift", "Mayús"),
                default.replace("Ctrl", "Strg"),
            ] {
                if text.contains(&localized) {
                    return text.replace(&localized, &value).into();
                }
            }
        }
    }
    text
}

/// Convert key tokens in known built-in hints, retaining localized key names such as Entrée.
pub(crate) fn native_hint(mut text: std::borrow::Cow<'_, str>) -> std::borrow::Cow<'_, str> {
    if cfg!(target_os = "macos") {
        // Most hints contain only one modifier. Don't allocate for the absent ones.
        for (from, to) in [("Ctrl+", "Cmd+"), ("Strg+", "Cmd+"), ("Alt+", "Option+")] {
            if text.contains(from) { text = text.replace(from, to).into(); }
        }
    }
    text
}

pub(crate) fn command_title(id: &str) -> String {
    BUILTIN_COMMANDS
        .iter()
        .find(|c| c.0 == id)
        .map_or_else(|| id.to_owned(), |c| crate::i18n::t_dyn(c.1))
}

/// Native text fields, terminal, OS keys and editor navigation must not be intercepted.
pub(crate) fn protected_keys() -> HashSet<KeyboardShortcut> {
    let mut keys: HashSet<_> = [
        "Ctrl+C",
        "Ctrl+X",
        "Ctrl+V",
        "Ctrl+A",
        "Ctrl+Z",
        "Ctrl+Y",
        "Ctrl+Shift+Z",
        "Ctrl+Shift+C",
        "Ctrl+Shift+V",
        "Alt+F4",
        "F3",
        "Shift+F3",
        "Alt+C",
        "Alt+W",
        "Alt+R",
        "Ctrl+Alt+Enter",
    ]
    .into_iter()
    .filter_map(parse_shortcut)
    .collect();
    #[cfg(target_os = "macos")]
    keys.extend(["Cmd+Q", "Cmd+H", "Cmd+Alt+H", "Cmd+G", "Cmd+Space"].into_iter().filter_map(parse_shortcut));
    for key in [
        Key::ArrowLeft,
        Key::ArrowRight,
        Key::ArrowUp,
        Key::ArrowDown,
        Key::Home,
        Key::End,
        Key::PageUp,
        Key::PageDown,
        Key::Backspace,
        Key::Delete,
        Key::Enter,
        Key::Tab,
    ] {
        keys.insert(KeyboardShortcut::new(Modifiers::COMMAND, key));
        keys.insert(KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::SHIFT, key));
    }
    keys
}

pub(crate) fn display(key: KeyboardShortcut) -> String {
    let ctrl = key.modifiers.command;
    let physical = cfg!(target_os = "macos") && key.modifiers.ctrl;
    let shift = key.modifiers.shift;
    let alt = key.modifiers.alt;
    let name = key.logical_key.name();
    let mut label = String::with_capacity(name.len() + 5 * usize::from(ctrl) + 8 * usize::from(physical) + 6 * usize::from(shift) + 4 * usize::from(alt));
    if ctrl { label.push_str("Ctrl+"); }
    if physical { label.push_str("Control+"); }
    if shift { label.push_str("Shift+"); }
    if alt { label.push_str("Alt+"); }
    label.push_str(name);
    label
}

/// Keep the settings/plugin notation portable, but distinguish Command and physical Control on screen.
pub(crate) fn native_label(label: &str) -> std::borrow::Cow<'_, str> {
    if !cfg!(target_os = "macos")
        || !label.split('+').any(|part| part.eq_ignore_ascii_case("ctrl") || part.eq_ignore_ascii_case("alt"))
    {
        return label.into();
    }
    let mut out = String::with_capacity(label.len() + 3);
    for (i, part) in label.split('+').enumerate() {
        if i != 0 { out.push('+'); }
        out.push_str(if part.eq_ignore_ascii_case("ctrl") { "Cmd" }
            else if part.eq_ignore_ascii_case("alt") { "Option" } else { part });
    }
    out.into()
}

/// AltGr and macOS Option may be text input. Only count text or composition associated with this key.
pub(crate) fn text_producing_chord(mods: Modifiers, following: &[eframe::egui::Event]) -> bool {
    use eframe::egui::{Event, ImeEvent};
    mods.alt && (cfg!(target_os = "macos") || mods.ctrl || mods.command)
        && following.iter().take_while(|e| !matches!(e, Event::Key { pressed: true, .. })).any(|event| {
            matches!(event, Event::Text(s) | Event::Ime(ImeEvent::Commit(s) | ImeEvent::Preedit { text: s, .. }) if !s.is_empty())
        })
}

pub(crate) fn captured(modifiers: Modifiers, key: Key) -> KeyboardShortcut {
    let modifiers = Modifiers {
        command: modifiers.command || (!cfg!(target_os = "macos") && modifiers.ctrl),
        ctrl: cfg!(target_os = "macos") && modifiers.ctrl,
        alt: modifiers.alt,
        shift: modifiers.shift,
        ..Modifiers::NONE
    };
    KeyboardShortcut::new(modifiers, key)
}

/// Ctrl や Shift そのものは、割り当てるキーにしない(押すたびにコマンドが動いてしまう)。
pub(crate) fn is_modifier_key(key: Key) -> bool {
    matches!(
        key,
        Key::ShiftLeft | Key::ShiftRight | Key::ControlLeft | Key::ControlRight
            | Key::AltLeft | Key::AltRight | Key::SuperLeft | Key::SuperRight
    )
}

/// A settings entry has one key, strictly normalized, not a sequence or malformed chord.
fn parse_user(value: &str) -> Option<KeyboardShortcut> {
    if value.len() > 64 {
        return None;
    }
    let key = parse_shortcut(value)?;
    let modifiers = key.modifiers;
    let part_count = value.split('+').try_fold(0usize, |count, part| {
        (!part.trim().is_empty()).then_some(count + 1)
    })?;
    if part_count != 1 + usize::from(modifiers.command) + usize::from(modifiers.ctrl) + usize::from(modifiers.alt) + usize::from(modifiers.shift) {
        return None;
    }
    if matches!(
        key.logical_key,
        Key::Escape | Key::Enter | Key::Tab | Key::Backspace | Key::Delete
    ) && !modifiers.command
        && !modifiers.ctrl
        && !modifiers.alt
    {
        return None;
    }
    Some(key)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Conflict {
    Invalid,
    Protected,
    Command(String),
    Plugin(String),
}

/// macOS owns Command+Tab for switching applications, not editor tabs.
pub(crate) fn native_app_switch(key: KeyboardShortcut) -> bool {
    cfg!(target_os = "macos") && key.logical_key == Key::Tab && key.modifiers.command
}

/// Only these exact chords are claimed by the native Window and View menus.
pub(crate) fn native_window_key(key: KeyboardShortcut) -> bool {
    let m = key.modifiers;
    cfg!(target_os = "macos") && m.command && !m.shift && !m.alt
        && matches!((key.logical_key, m.ctrl), (Key::M, false) | (Key::F, true))
}

/// OS/backend-owned chords must not be advertised as RustCode shortcuts.
pub(crate) fn backend_consumed(key: KeyboardShortcut) -> bool {
    native_app_switch(key) || native_window_key(key) || (cfg!(windows)
        && ((key.logical_key == Key::Insert && (key.modifiers.command || key.modifiers.shift))
            || (key.logical_key == Key::Delete && key.modifiers.shift)))
}

/// Keep other built-in default keys reserved even after reassignment, so every individual reset
/// is always possible and plugin registrations stay deterministic.
pub(crate) fn validate(
    id: &str,
    value: &str,
    overrides: &Overrides,
    plugins: &[(KeyboardShortcut, String)],
) -> Result<KeyboardShortcut, Conflict> {
    validate_binding(id, value, overrides, plugins, false)
}

/// Keep the old built-in chord reserved for new bindings and plugins, but preserve
/// an explicit saved choice for users who intentionally changed Spotlight.
fn native_spotlight_key(key: KeyboardShortcut) -> bool {
    cfg!(target_os = "macos") && key.logical_key == Key::Space
        && key.modifiers.command && !key.modifiers.ctrl && !key.modifiers.alt && !key.modifiers.shift
}

fn validate_binding(id: &str, value: &str, overrides: &Overrides, plugins: &[(KeyboardShortcut, String)], loading: bool)
    -> Result<KeyboardShortcut, Conflict>
{
    if !editable(id) {
        return Err(Conflict::Protected);
    }
    let key = parse_user(value).ok_or(Conflict::Invalid)?;
    if let Some((_, other)) = BUILTIN_SHORTCUTS
        .iter()
        .find(|(binding, other)| *binding == key && *other != id)
        && !(loading && mac_changed_default(other))
    {
        return Err(Conflict::Command((*other).to_owned()));
    }
    static PROTECTED: std::sync::LazyLock<HashSet<KeyboardShortcut>> = std::sync::LazyLock::new(protected_keys);
    if parse_shortcut(shortcut_label(id)) != Some(key)
        && !(loading && (native_hide(key) || native_spotlight_key(key)))
        && PROTECTED.iter().any(|protected| {
            protected.logical_key == key.logical_key
                && if cfg!(target_os = "macos") && matches!(protected.logical_key, Key::G | Key::H | Key::Space) {
                    key.modifiers.ctrl == protected.modifiers.ctrl && key.modifiers.command == protected.modifiers.command && key.modifiers.matches_exact(protected.modifiers)
                } else {
                    key.modifiers.matches_logically(protected.modifiers)
                }
        })
    {
        return Err(Conflict::Protected);
    }
    if backend_consumed(key) && !(loading && native_window_key(key)) {
        return Err(Conflict::Protected);
    }
    if key.logical_key == Key::Escape
        || (key.modifiers.alt && matches!(key.logical_key, Key::F4 | Key::Tab | Key::Space))
        || (key.modifiers.alt && key.modifiers.command && key.logical_key == Key::Delete)
        || matches!(key.logical_key, Key::Copy | Key::Cut | Key::Paste)
    {
        return Err(Conflict::Protected);
    }
    if let Some((other, _)) = overrides
        .iter()
        .find(|(other, text)| other.as_str() != id && parse_user(text) == Some(key))
    {
        return Err(Conflict::Command(other.clone()));
    }
    if let Some((_, other)) = plugins.iter().find(|(binding, _)| *binding == key) {
        return Err(Conflict::Plugin(other.clone()));
    }
    Ok(key)
}

pub(crate) fn assign(
    overrides: &mut Overrides,
    id: &str,
    value: &str,
    plugins: &[(KeyboardShortcut, String)],
) -> Result<(), Conflict> {
    let key = validate(id, value, overrides, plugins)?;
    if parse_shortcut(shortcut_label(id)) == Some(key) {
        overrides.remove(id);
    } else {
        overrides.insert(id.to_owned(), display(key));
    }
    Ok(())
}

pub(crate) fn sanitize(overrides: &mut Overrides) {
    if overrides.is_empty() {
        return;
    }
    for (id, value) in std::mem::take(overrides) {
        if let Ok(key) = validate_binding(&id, &value, overrides, &[], true)
            && parse_shortcut(shortcut_label(&id)) != Some(key)
        {
            overrides.insert(id, display(key));
        }
    }
}

pub(crate) fn custom_bindings(overrides: &Overrides) -> impl Iterator<Item = (KeyboardShortcut, &str)> + Clone {
    overrides
        .iter()
        .filter_map(|(id, text)| { let key = parse_user(text)?; (!native_hide(key) && !native_window_key(key)).then_some((key, id.as_str())) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn native_window_chords_reserve_only_exact_keys_and_keep_legacy_settings() {
        for chord in ["Cmd+M", "Control+Cmd+F"] {
            let key = parse_user(chord).unwrap();
            assert!(backend_consumed(key));
            assert_eq!(validate("file.save", chord, &Overrides::new(), &[]), Err(Conflict::Protected));
            let mut legacy = Overrides::from([("file.save".to_owned(), chord.to_owned())]);
            sanitize(&mut legacy);
            assert_eq!(legacy["file.save"], display(key));
            assert_eq!(label(&legacy, "file.save"), "");
            assert_eq!(custom_bindings(&legacy).count(), 0);
        }
        for chord in ["Cmd+F", "Control+F", "Cmd+Shift+M", "Cmd+Control+M", "Cmd+Control+Shift+F", "Cmd+Alt+M"] {
            assert!(!native_window_key(parse_user(chord).unwrap()), "{chord}");
        }
    }

    #[test]
    fn normalized_and_mixed_case_shortcuts_round_trip_without_accepting_extra_parts() {
        for text in ["Ctrl+Shift+Alt+K", "ctrl + SHIFT + aLt + k", "F10", "Shift+F8", "Alt+Space"] {
            let key = parse_user(text).unwrap();
            assert_eq!(parse_user(&display(key)), Some(key));
        }
        for invalid in ["Ctrl++K", "Ctrl+Ctrl+K", "Ctrl+K+L", "Ctrl+K+", "Ctrl+ +K"] {
            assert!(parse_user(invalid).is_none(), "{invalid}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_capture_and_persistence_keep_command_and_physical_control_distinct() {
        let cmd = Modifiers::COMMAND | Modifiers::MAC_CMD;
        for (pressed, stored, shown) in [
            (cmd, "Ctrl+K", "Cmd+K"),
            (Modifiers::CTRL, "Control+K", "Control+K"),
            (cmd | Modifiers::CTRL, "Ctrl+Control+K", "Cmd+Control+K"),
        ] {
            let key = captured(pressed, Key::K);
            assert_eq!(display(key), stored);
            assert_eq!(parse_user(stored), Some(key));
            assert_eq!(native_label(stored), shown);
        }
        assert_eq!(validate("file.new", "Cmd+Q", &Overrides::new(), &[]), Err(Conflict::Protected));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn preexisting_mac_overrides_survive_new_defaults_and_hide_is_never_advertised() {
        let mut values = Overrides::from([
            ("file.new".into(), "Control+G".into()), ("file.open".into(), "Ctrl+Alt+F".into()),
            ("file.save".into(), "Ctrl+Alt+H".into()),
        ]);
        let original = values.clone();
        sanitize(&mut values);
        assert_eq!(values, original);
        assert_eq!(shown(&values, "file.new"), "Control+G");
        assert_eq!(shown(&values, "file.open"), "Cmd+Option+F");
        assert_eq!(shown(&values, "edit.gotoLine"), "");
        assert_eq!(tip(&values, "edit.gotoLine", "Go to line (Ctrl+G)".into()), "Go to line");
        assert_eq!(shown(&values, "edit.replace"), "");
        assert_eq!(shown(&values, "file.save"), "");
        assert!(custom_bindings(&values).all(|(_, id)| id != "file.save"));
        values.remove("file.new");
        assert_eq!(shown(&values, "edit.gotoLine"), "Control+G");
        assert!(matches!(validate("file.new", "Ctrl+Alt+F", &Overrides::new(), &[]), Err(Conflict::Command(_))));
        assert_eq!(validate("file.save", "Cmd+H", &Overrides::new(), &[]), Err(Conflict::Protected));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_tab_shortcuts_use_physical_control_and_preserve_existing_assignments() {
        let mut values = Overrides::from([
            ("file.new".into(), "Control+Tab".into()),
            ("file.open".into(), "Control+Shift+Tab".into()),
            ("view.nextTab".into(), "Ctrl+Tab".into()),
        ]);
        sanitize(&mut values);
        assert_eq!(values.len(), 2);
        assert_eq!(shown(&values, "file.new"), "Control+Tab");
        assert_eq!(shown(&values, "file.open"), "Control+Shift+Tab");
        assert_eq!(shown(&values, "view.nextTab"), "");
        assert_eq!(shown(&values, "view.previousTab"), "");
        values.clear();
        assert_eq!(shown(&values, "view.nextTab"), "Control+Tab");
        assert_eq!(shown(&values, "view.previousTab"), "Control+Shift+Tab");
        for id in ["file.new", "view.nextTab", "view.previousTab"] {
            for chord in ["Cmd+Tab", "Cmd+Shift+Tab"] {
                assert_eq!(validate(id, chord, &values, &[]), Err(Conflict::Protected));
                assert!(backend_consumed(parse_user(chord).unwrap()));
            }
        }
        assign(&mut values, "view.nextTab", "Control+Tab", &[]).unwrap();
        assert!(values.is_empty());
    }

    #[test]
    fn trigger_suggest_uses_its_platform_default_and_resets() {
        let id = "editor.triggerSuggest";
        let default = if cfg!(target_os = "macos") { "Ctrl+Shift+Space" } else { "Ctrl+Space" };
        let expected_label = if cfg!(target_os = "macos") { "Cmd+Shift+Space" } else { "Ctrl+Space" };
        let mut values = Overrides::new();
        assert_eq!(shortcut_label(id), default);
        assert_eq!(shown(&values, id), expected_label);
        assert!(BUILTIN_SHORTCUTS.iter().any(|(key, command)| *command == id && Some(*key) == parse_shortcut(default)));
        assign(&mut values, id, "Ctrl+Alt+K", &[]).unwrap();
        assert_eq!(label(&values, id), "Ctrl+Alt+K");
        sanitize(&mut values);
        assert_eq!(label(&values, id), "Ctrl+Alt+K");
        assign(&mut values, id, default, &[]).unwrap();
        assert!(values.is_empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_suggest_migration_keeps_explicit_bindings_and_reserves_spotlight() {
        let id = "editor.triggerSuggest";
        let mut values = Overrides::from([
            ("file.new".into(), "Ctrl+Shift+Space".into()),
            (id.into(), "Ctrl+Space".into()),
        ]);
        let original = values.clone();
        sanitize(&mut values);
        assert_eq!(values, original);
        assert_eq!(shown(&values, id), "Cmd+Space");
        assert!(custom_bindings(&values).any(|(key, command)| command == id && key == parse_shortcut("Ctrl+Space").unwrap()));
        values.remove(id);
        assert_eq!(shown(&values, id), "");
        assert_eq!(tip(&values, id, "Suggest (Ctrl+Space)".into()), "Suggest");
        values.clear();
        assert_eq!(shown(&values, id), "Cmd+Shift+Space");
        assert_eq!(tip(&values, id, "Suggest (Ctrl+Space)".into()), "Suggest (Cmd+Shift+Space)");
        assert!(protected_keys().contains(&parse_shortcut("Cmd+Space").unwrap()));
        assert_eq!(validate(id, "Cmd+Space", &values, &[]), Err(Conflict::Protected));
        assert_eq!(validate(id, "Ctrl+Shift+Space", &values, &[]), Ok(parse_shortcut("Ctrl+Shift+Space").unwrap()));
        // A physical Control shortcut was a separate, explicit opt-in before this change.
        values.insert(id.into(), "Control+Space".into());
        sanitize(&mut values);
        assert_eq!(shown(&values, id), "Control+Space");
    }

    #[test]
    fn shortcut_overrides_validate_and_restore_defaults() {
        let mut values = Overrides::new();
        assert_eq!(label(&values, "file.save"), "Ctrl+S");
        assert_eq!(
            assign(&mut values, "file.save", "Ctrl+O", &[]),
            Err(Conflict::Command("file.open".into()))
        );
        assert_eq!(
            assign(&mut values, "file.save", "Ctrl+C", &[]),
            Err(Conflict::Protected)
        );
        assert_eq!(assign(&mut values, "file.save", "A", &[]), Err(Conflict::Invalid));
        assert_eq!(
            assign(&mut values, "file.save", "Ctrl+K+L", &[]),
            Err(Conflict::Invalid)
        );
        let plugin = [(parse_shortcut("Ctrl+Alt+K").unwrap(), "plugin.p.test".into())];
        assert_eq!(
            assign(&mut values, "file.save", "Ctrl+Alt+K", &plugin),
            Err(Conflict::Plugin("plugin.p.test".into()))
        );
        assign(&mut values, "file.save", "Ctrl+Alt+K", &[]).unwrap();
        assert_eq!(label(&values, "file.save"), "Ctrl+Alt+K");
        assert_eq!(
            assign(&mut values, "file.saveAll", "Ctrl+Alt+K", &[]),
            Err(Conflict::Command("file.save".into()))
        );
        assign(&mut values, "file.save", "Ctrl+S", &[]).unwrap();
        assert!(values.is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn native_windows_clipboard_aliases_cannot_replace_a_working_binding() {
        let mut values = Overrides::new();
        for key in ["Ctrl+Insert", "Ctrl+Alt+Insert", "Alt+Shift+Insert", "Alt+Shift+Delete"] {
            assert_eq!(assign(&mut values, "file.save", key, &[]), Err(Conflict::Protected), "{key}");
        }
        assert_eq!(label(&values, "file.save"), "Ctrl+S");
    }

    #[test]
    fn shortcut_settings_ignore_invalid_and_duplicate_manual_values() {
        let mut values = Overrides::from([
            ("file.save".into(), "Ctrl+Alt+K".into()),
            ("file.saveAll".into(), "Ctrl+Alt+K".into()),
            ("not.a.command".into(), "F9".into()),
            ("edit.copy".into(), "F9".into()),
            ("file.new".into(), "N".into()),
        ]);
        sanitize(&mut values);
        assert_eq!(values.len(), 1);
        assert_eq!(label(&values, "file.save"), "Ctrl+Alt+K");
    }
}
