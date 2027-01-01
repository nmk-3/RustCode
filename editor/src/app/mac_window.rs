//! A red-window close parks the single root; an explicit Quit ends the application.
//! Never decide from a logic-only frame: eframe may still hold unconsumed text/IME.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Intent { Window, Quit }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Decision { Nothing, Prompt, Park, Exit }

#[derive(Default)]
pub(super) struct Lifecycle {
    pub(super) requested: Option<Intent>,
    pub(super) prompt: Option<Intent>,
    #[cfg(target_os = "macos")]
    pub(super) park_approved: bool,
    #[cfg(target_os = "macos")]
    pub(super) parked: bool,
    #[cfg(target_os = "macos")]
    first_visible_pass: bool,
}

impl Lifecycle {
    pub(super) fn request(&mut self, intent: Intent) {
        // Replayed native close events must not downgrade an explicit Quit.
        if self.requested != Some(Intent::Quit) { self.requested = Some(intent); }
    }
    /// None means that an input frame or the user's confirmation is still pending.
    fn quit_outcome(&self, confirmed: bool) -> Option<bool> {
        if confirmed { Some(true) }
        else if self.requested == Some(Intent::Quit) || self.prompt == Some(Intent::Quit) { None }
        else { Some(false) }
    }

    fn after_input(&mut self, blocked: bool, dirty: bool) -> Decision {
        match self.requested.take() {
            None => Decision::Nothing,
            Some(_) if blocked => Decision::Nothing,
            Some(intent) if dirty => { self.prompt = Some(intent); Decision::Prompt }
            Some(Intent::Window) => Decision::Park,
            Some(Intent::Quit) => Decision::Exit,
        }
    }
}

#[cfg(target_os = "macos")]
use super::{App, Dialog, PluginEvent, egui};

#[cfg(target_os = "macos")]
impl App {
    pub(super) fn can_park(&self) -> bool {
        self.finder_documents.as_ref().and_then(|d| d.window()).is_some()
    }

    pub(super) fn surface_for_close(&self, ctx: &egui::Context) {
        if let Some(window) = self.finder_documents.as_ref().and_then(|d| d.window()) {
            crate::macos_documents::surface(&window);
        }
        ctx.request_repaint();
    }

    pub(super) fn mac_window_logic(&mut self, ctx: &egui::Context) {
        let menu_quit = self.native_quit.as_ref().is_some_and(|q| q.take_request());
        let dock_quit = self.finder_documents.as_ref().is_some_and(|d| d.take_quit());
        // Consume both even if the menu and Dock sent the same request before this frame.
        let quit = menu_quit || dock_quit;
        let close_requested = ctx.input(|i| i.viewport().close_requested());
        if !quit && !close_requested && !self.mac_close.parked { return; }
        if !self.can_park() {
            if quit { self.request_native_menu_close(ctx); }
            self.guard_dirty_window_close(ctx);
            return;
        }
        if self.quit_confirmed { return; }
        if self.mac_close.parked {
            if quit {
                // There cannot be a dirty document in a parked shell.
                self.confirm_close(ctx);
                return;
            }
            let command = self.native_menus.as_ref().and_then(|m| m.take_parked_command());
            let finder_wake = self.finder_documents.as_ref().is_some_and(|d| d.take_wake());
            if finder_wake || command.is_some() {
                if let Some(menus) = &self.native_menus { menus.suspend(); }
                self.mac_close.parked = false;
                self.mac_close.first_visible_pass = true;
                self.start_plugins(ctx);
                self.apply_theme(ctx);
                self.emit(PluginEvent::Startup);
                self.surface_for_close(ctx);
                // If Finder supplied a document concurrently, let that request win. Never replay
                // a parked action after focus changes or after a plug-in opens a modal.
                if !finder_wake && let Some(id) = command && !self.modal_open(ctx)
                    && !self.explorer.delete_dialog_open() && !self.is_composing()
                    && self.native_menus.as_ref().is_some_and(|menus| menus.root_is_interactive())
                {
                    self.run_command(id, Some(ctx));
                }
            } else {
                if close_requested {
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                }
                return;
            }
        }
        if quit { self.request_native_menu_close(ctx); }
        if close_requested {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if self.mac_close.first_visible_pass { return; } // a hidden logic-only pass may replay its Close
            if !self.modal_open(ctx) && !self.explorer.delete_dialog_open() && !self.is_composing() {
                self.mac_close.request(Intent::Window);
                self.surface_for_close(ctx);
            }
        }
    }

    pub(super) fn reply_to_native_quit_if_decided(&self) {
        if let Some(d) = &self.finder_documents
            && let Some(accepted) = self.mac_close.quit_outcome(self.quit_confirmed)
        { d.finish_quit_reply(accepted); }
    }

    pub(super) fn finish_native_close_frame(&mut self, ctx: &egui::Context) {
        self.mac_close.first_visible_pass = false;
        if self.mac_close.requested.is_none() { return; }
        let blocked = self.modal_open(ctx) || self.explorer.delete_dialog_open() || self.is_composing();
        if !blocked { self.preserve_unavailable_docs(); }
        let dirty = (0..self.docs.len()).any(|i| self.changed_after_save(i));
        match self.mac_close.after_input(blocked, dirty) {
            Decision::Nothing => {}
            Decision::Prompt => { self.dialog = Some(Dialog::Quit); ctx.request_repaint(); }
            Decision::Park => self.park_window(ctx),
            Decision::Exit => self.confirm_close(ctx),
        }
    }

    pub(super) fn park_window(&mut self, ctx: &egui::Context) {
        let Some(window) = self.finder_documents.as_ref().and_then(|d| d.window()) else {
            // Native window disappeared: do not discard the current session.
            self.mac_close = Lifecycle::default();
            return;
        };
        let mut idle = self.idle_window_state();
        if let Some(menus) = &self.native_menus { menus.begin_parking(); }
        idle.native_menus = self.native_menus.take();
        idle.native_quit = self.native_quit.take();
        idle.finder_documents = self.finder_documents.take();
        idle.mac_close.parked = true;
        if let Some(d) = &idle.finder_documents { d.begin_parking(); }
        // Drop document buffers, group edit/undo state, terminal sessions, watchers, LSP
        // and plug-in jobs exactly as on normal exit. The replacement has no workspace
        // and does not start plug-ins or restore old files until actually requested.
        *self = idle;
        ctx.memory_mut(|mem| {
            if let Some(id) = mem.focused() { mem.surrender_focus(id); }
            // Group/widget IDs restart in the new window. A stale text field's undo
            // stack must not bring discarded content back into a newly opened field.
            mem.data.remove_by_type::<egui::text_edit::TextEditState>();
            mem.reset_areas();
        });
        if window.fullscreen().is_some() {
            window.set_fullscreen(None);
        }
        window.set_visible(false);
        ctx.request_repaint();
    }
}

// Keep only process-wide preferences/history and the existing updater. The old window's
// documents, undo buffers, project, terminal and plug-in jobs must not survive Discard.
impl super::App {
    fn idle_window_state(&mut self) -> Self {
        let mut idle = Self::with_settings(self.settings.clone());
        idle.updates = std::mem::take(&mut self.updates);
        idle.recent_files = std::mem::take(&mut self.recent_files);
        idle.settings_file = std::mem::take(&mut self.settings_file);
        idle.settings_broken = self.settings_broken;
        idle.settings_edited = self.settings_edited;
        idle.settings_unsaved = self.settings_unsaved;
        idle
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_shell_has_no_discarded_document_or_workspace_and_retains_settings_state() {
        let mut h = super::super::tests::Harness::new();
        h.text("unsaved window contents");
        assert!(h.app.changed_after_save(0));
        h.app.settings_broken = true;
        h.app.recent_files.push("kept-for-reopen".to_owned());
        let idle = h.app.idle_window_state();
        assert!(idle.docs.is_empty());
        assert!(!idle.quit_confirmed);
        assert!(idle.settings_broken);
        assert_eq!(idle.recent_files.last().map(String::as_str), Some("kept-for-reopen"));
        assert!(idle.groups.iter().all(|g| g.tabs.is_empty()));
    }

    #[test]
    fn ordinary_close_parks_but_command_q_exits_and_wins_over_duplicate_window_close() {
        let mut lifecycle = Lifecycle::default();
        lifecycle.request(Intent::Window);
        assert_eq!(lifecycle.after_input(false, false), Decision::Park);
        lifecycle.request(Intent::Quit);
        lifecycle.request(Intent::Window);
        assert_eq!(lifecycle.after_input(false, false), Decision::Exit);
        assert_eq!(lifecycle.after_input(false, false), Decision::Nothing);
    }

    #[test]
    fn dirty_after_final_input_needs_confirmation_for_the_right_action() {
        for intent in [Intent::Window, Intent::Quit] {
            let mut lifecycle = Lifecycle::default();
            lifecycle.request(intent);
            assert_eq!(lifecycle.after_input(false, true), Decision::Prompt);
            assert_eq!(lifecycle.prompt, Some(intent));
            // Dismissed prompts and failed saves are not a queued quit.
            lifecycle.prompt = None;
            assert_eq!(lifecycle.after_input(false, true), Decision::Nothing);
        }
    }

    #[test]
    fn external_quit_reply_waits_for_unsaved_decision_and_cancel_never_acknowledges_exit() {
        let mut lifecycle = Lifecycle::default();
        lifecycle.request(Intent::Quit);
        assert_eq!(lifecycle.quit_outcome(false), None);
        assert_eq!(lifecycle.after_input(false, true), Decision::Prompt);
        assert_eq!(lifecycle.quit_outcome(false), None);
        lifecycle.prompt = None; // Cancel
        assert_eq!(lifecycle.quit_outcome(false), Some(false));
        lifecycle.request(Intent::Quit);
        assert_eq!(lifecycle.after_input(true, false), Decision::Nothing); // modal/IME
        assert_eq!(lifecycle.quit_outcome(false), Some(false));
        assert_eq!(lifecycle.quit_outcome(true), Some(true));
    }

    #[test]
    fn requests_under_composition_or_another_modal_are_not_replayed() {
        for intent in [Intent::Window, Intent::Quit] {
            let mut lifecycle = Lifecycle::default();
            lifecycle.request(intent);
            assert_eq!(lifecycle.after_input(true, false), Decision::Nothing);
            assert_eq!(lifecycle.after_input(false, false), Decision::Nothing);
        }
    }
}
