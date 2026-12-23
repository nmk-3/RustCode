//! User overrides for built-in commands. Defaults and protected input keys remain authoritative.
use std::collections::{BTreeMap, HashSet};

use eframe::egui::{Key, KeyboardShortcut, Modifiers};

use crate::commands::{BUILTIN_COMMANDS, BUILTIN_SHORTCUTS, parse_shortcut, shortcut_label};

pub(crate) type Overrides = BTreeMap<String, String>;

pub(crate) fn editable(id: &str) -> bool {
    BUILTIN_COMMANDS.iter().any(|c| c.0 == id)
        && !matches!(
            id,
            "edit.undo" | "edit.redo" | "edit.cut" | "edit.copy" | "edit.paste" | "edit.selectAll" | "workbench.quit"
        )
}

pub(crate) fn label<'a>(overrides: &'a Overrides, id: &str) -> &'a str {
    overrides.get(id).map_or_else(|| shortcut_label(id), String::as_str)
}

/// Keep translated existing hints, replacing the literal shortcut when changed.
pub(crate) fn tip<'a>(overrides: &Overrides, id: &str, text: std::borrow::Cow<'a, str>) -> std::borrow::Cow<'a, str> {
    if let Some(value) = overrides.get(id) {
        let default = shortcut_label(id);
        if !default.is_empty() {
            if text.contains(default) {
                return text.replace(default, value).into();
            }
            // Some language packs localize the name of Shift or Ctrl in tooltips.
            for localized in [
                default.replace("Shift", "Maj"),
                default.replace("Shift", "Mayús"),
                default.replace("Ctrl", "Strg"),
            ] {
                if text.contains(&localized) {
                    return text.replace(&localized, value).into();
                }
            }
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
    keys.insert(KeyboardShortcut::new(Modifiers::COMMAND, Key::Q));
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
    if cfg!(target_os = "macos") && let Some(rest) = label.strip_prefix("Ctrl+") {
        return format!("Cmd+{rest}").into();
    }
    label.into()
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

/// Windows egui-winit emits a clipboard event, not a pressed key, for these aliases.
pub(crate) fn backend_consumed(key: KeyboardShortcut) -> bool {
    cfg!(windows)
        && ((key.logical_key == Key::Insert && (key.modifiers.command || key.modifiers.shift))
            || (key.logical_key == Key::Delete && key.modifiers.shift))
}

/// Keep other built-in default keys reserved even after reassignment, so every individual reset
/// is always possible and plugin registrations stay deterministic.
pub(crate) fn validate(
    id: &str,
    value: &str,
    overrides: &Overrides,
    plugins: &[(KeyboardShortcut, String)],
) -> Result<KeyboardShortcut, Conflict> {
    if !editable(id) {
        return Err(Conflict::Protected);
    }
    let key = parse_user(value).ok_or(Conflict::Invalid)?;
    if let Some((_, other)) = BUILTIN_SHORTCUTS
        .iter()
        .find(|(binding, other)| *binding == key && *other != id)
    {
        return Err(Conflict::Command((*other).to_owned()));
    }
    static PROTECTED: std::sync::LazyLock<HashSet<KeyboardShortcut>> = std::sync::LazyLock::new(protected_keys);
    if parse_shortcut(shortcut_label(id)) != Some(key)
        && PROTECTED.iter().any(|protected| {
            protected.logical_key == key.logical_key && key.modifiers.matches_logically(protected.modifiers)
        })
    {
        return Err(Conflict::Protected);
    }
    if backend_consumed(key) {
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
        let _ = assign(overrides, &id, &value, &[]);
    }
}

pub(crate) fn custom_bindings(overrides: &Overrides) -> impl Iterator<Item = (KeyboardShortcut, &str)> + Clone {
    overrides
        .iter()
        .filter_map(|(id, text)| Some((parse_user(text)?, id.as_str())))
}

#[cfg(test)]
mod tests {
    use super::*;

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
