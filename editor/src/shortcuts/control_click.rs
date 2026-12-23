//! Normalize macOS Control + primary click before egui builds widget responses.
//! A real secondary gesture always wins; the primary gesture must never also select or drag.
use eframe::egui::{Event, PointerButton, Pos2, RawInput};

#[derive(Default)]
pub(crate) struct ControlClick {
    press: Option<Pos2>,
    swallowing_primary: bool,
    secondary_down: bool,
}

impl ControlClick {
    pub(crate) fn normalize(&mut self, input: &mut RawInput) {
        // On focus loss discard pending clicks rather than inventing a release in a new window.
        if !input.focused {
            self.press = None;
            self.secondary_down = false;
        }
        let mut i = 0;
        while i < input.events.len() {
            match input.events[i] {
                Event::WindowFocused(false) | Event::PointerGone => {
                    self.press = None;
                    self.secondary_down = false;
                }
                Event::PointerButton { button: PointerButton::Secondary, pressed, .. } => {
                    self.secondary_down = pressed;
                    self.press = None;
                }
                Event::PointerButton { button: PointerButton::Primary, pressed: true, pos, modifiers } => {
                    self.swallowing_primary = modifiers.ctrl;
                    self.press = (modifiers.ctrl && input.focused && !self.secondary_down).then_some(pos);
                    if self.swallowing_primary {
                        input.events.remove(i);
                        continue;
                    }
                }
                Event::PointerMoved(pos) if self.press.is_some_and(|p| p.distance(pos) > 6.0) => {
                    self.press = None;
                }
                Event::PointerButton { button: PointerButton::Primary, pressed: false, pos, modifiers }
                    if std::mem::take(&mut self.swallowing_primary) =>
                {
                    // Pair as a secondary click on release, even if Control has since been released.
                    // Never leave the synthetic button pressed across frames or on a focus change.
                    if let Some(start) = self.press.take().filter(|s| s.distance(pos) <= 6.0) {
                        input.events[i] = Event::PointerButton { pos: start, button: PointerButton::Secondary, pressed: true, modifiers };
                        i += 1;
                        input.events.insert(i, Event::PointerButton { pos, button: PointerButton::Secondary, pressed: false, modifiers });
                    } else {
                        input.events.remove(i);
                        continue;
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Modifiers, pos2};
    use PointerButton::{Primary, Secondary};

    fn event(button: PointerButton, pressed: bool, modifiers: Modifiers) -> Event {
        Event::PointerButton { pos: pos2(12.0, 9.0), button, pressed, modifiers }
    }

    fn run(state: &mut ControlClick, events: Vec<Event>) -> Vec<(PointerButton, bool)> {
        let mut input = RawInput { focused: true, events, ..Default::default() };
        state.normalize(&mut input);
        input.events.into_iter().filter_map(|e| match e {
            Event::PointerButton { button, pressed, .. } => Some((button, pressed)), _ => None,
        }).collect()
    }

    #[test]
    fn release_uses_button_from_press_not_latest_modifiers() {
        let mut state = ControlClick::default();
        assert!(run(&mut state, vec![event(Primary, true, Modifiers::CTRL)]).is_empty());
        assert_eq!(run(&mut state, vec![event(Primary, false, Modifiers::NONE)]), [(Secondary, true), (Secondary, false)]);
        assert_eq!(run(&mut state, vec![event(Primary, true, Modifiers::MAC_CMD), event(Primary, false, Modifiers::CTRL)]), [(Primary, true), (Primary, false)]);
    }

    #[test]
    fn focus_loss_and_drag_do_not_open_menus() {
        for cancel in [Event::WindowFocused(false), Event::PointerGone, Event::PointerMoved(pos2(48.0, 9.0))] {
            let mut state = ControlClick::default();
            assert!(run(&mut state, vec![event(Primary, true, Modifiers::CTRL), cancel, event(Primary, false, Modifiers::NONE)]).is_empty());
        }
    }

    #[test]
    fn native_secondary_click_is_preserved_and_not_duplicated() {
        for secondary_first in [true, false] {
            let mut state = ControlClick::default();
            let mut events = vec![event(Primary, true, Modifiers::CTRL), event(Secondary, true, Modifiers::CTRL)];
            if secondary_first { events.swap(0, 1); }
            events.extend([event(Primary, false, Modifiers::NONE), event(Secondary, false, Modifiers::CTRL)]);
            assert_eq!(run(&mut state, events), [(Secondary, true), (Secondary, false)]);
        }
    }
}
