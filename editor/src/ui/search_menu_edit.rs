//! A menu click may edit only the search field that owned the click.
//! Do not send synthetic input to egui's other widgets or a background document.
use eframe::egui::{self, Event, Id, Key, Modifiers, TextEdit};

#[derive(Clone, Copy)]
pub(crate) enum Command {
    Cut, Copy, Paste, Undo, Redo, SelectAll,
}

impl Command {
    pub(crate) fn from_id(id: &str) -> Option<Self> {
        Some(match id {
            "edit.cut" => Self::Cut,
            "edit.copy" => Self::Copy,
            "edit.paste" => Self::Paste,
            "edit.undo" => Self::Undo,
            "edit.redo" => Self::Redo,
            "edit.selectAll" => Self::SelectAll,
            _ => return None,
        })
    }

    pub(crate) fn available(self, ctx: &egui::Context, id: Id) -> bool {
        // TextEdit must have rendered before, and a copy/cut needs a selection.
        egui::text_edit::TextEditState::load(ctx, id).is_some_and(|state| {
            !matches!(self, Self::Cut | Self::Copy)
                || state.cursor.char_range().is_some_and(|range| !range.is_empty())
        })
    }

    pub(crate) fn needs_selection(self) -> bool { matches!(self, Self::Cut | Self::Copy) }

    pub(crate) fn event(self) -> Result<Option<Event>, String> {
        self.event_with(|| crate::plugin::api::read_clipboard_text(16 * 1024 * 1024).map_err(|e| e.message))
    }

    pub(crate) fn event_with(self, clipboard: impl FnOnce() -> Result<String, String>) -> Result<Option<Event>, String> {
        Ok(match self {
            Self::Cut => Some(Event::Cut),
            Self::Copy => Some(Event::Copy),
            Self::Paste => {
                let text = clipboard()?;
                if text.is_empty() { return Ok(None); }
                if text.len() > 16 * 1024 * 1024 {
                    return Err(crate::i18n::t("The clipboard content is too large").into_owned());
                }
                Some(Event::Paste(if text.contains("\r\n") { text.replace("\r\n", "\n") } else { text }))
            }
            _ => {
                let mac = cfg!(target_os = "macos");
                let key = match self { Self::Undo => Key::Z, Self::Redo if !mac => Key::Y, Self::Redo => Key::Z, _ => Key::A };
                let modifiers = Modifiers { ctrl: !mac, mac_cmd: mac, command: true, shift: mac && matches!(self, Self::Redo), ..Modifiers::NONE };
                Some(Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers })
            }
        })
    }
}

fn composition_key(field: Id) -> Id { field.with("search-menu-composing") }

pub(crate) fn composing(ctx: &egui::Context, id: Id) -> bool {
    ctx.data(|data| data.get_temp::<bool>(composition_key(id)).unwrap_or(false))
}

fn track_composition(ui: &egui::Ui, id: Id) {
    let focused = ui.memory(|m| m.has_focus(id));
    let mut marked = focused && composing(ui.ctx(), id);
    if focused {
        ui.input(|i| {
            for event in &i.raw.events {
                if let Event::Ime(ime) = event {
                    marked = matches!(ime, egui::ImeEvent::Preedit { text, .. } if !text.is_empty());
                }
            }
        });
    }
    ui.ctx().data_mut(|data| {
        if marked { data.insert_temp(composition_key(id), true); }
        else { data.remove::<bool>(composition_key(id)); }
    });
}

#[derive(Clone)]
enum Staged {
    #[cfg(target_os = "macos")]
    Native(Command),
    Event(Event),
}

fn event_key(field: Id) -> Id {
    field.with("native-search-edit")
}

#[cfg(target_os = "macos")]
pub(crate) fn stage(ctx: &egui::Context, id: Id, command: Command) {
    ctx.data_mut(|data| data.insert_temp(event_key(id), Some(Staged::Native(command))));
}

pub(crate) fn stage_event(ctx: &egui::Context, id: Id, event: Event) {
    ctx.data_mut(|data| data.insert_temp(event_key(id), Some(Staged::Event(event))));
}

pub(crate) fn clear(ctx: &egui::Context, id: Id) {
    ctx.data_mut(|data| data.remove::<Option<Staged>>(event_key(id)));
}

pub(crate) fn show(ui: &mut egui::Ui, id: Id, edit: TextEdit<'_>) -> egui::text_edit::TextEditOutput {
    track_composition(ui, id);
    let staged = ui.ctx().data_mut(|data| data.remove_temp::<Option<Staged>>(event_key(id)).flatten());
    let event = if !composing(ui.ctx(), id) && ui.memory(|m| m.has_focus(id) && m.top_modal_layer().is_none()) {
        match staged {
            Some(Staged::Event(event)) => Some(event),
            #[cfg(target_os = "macos")]
            Some(Staged::Native(command)) if command.available(ui.ctx(), id) => command.event().ok().flatten(),
            _ => None,
        }
    } else { None };
    if let Some(event) = event
        && !composing(ui.ctx(), id)
        && ui.memory(|m| m.has_focus(id) && m.top_modal_layer().is_none())
    {
        // The dispatcher already rejected concurrent editing input. Temporarily isolate
        // this single event while drawing the target widget, then restore the original
        // vector exactly. Even if TextEdit consumes or rearranges events, no synthesized
        // input survives for the document, another field, or a later UI pass.
        let original = ui.input_mut(|i| std::mem::replace(&mut i.events, vec![event]));
        let output = edit.show(ui);
        ui.input_mut(|i| i.events = original);
        return output;
    }
    edit.show(ui)
}
