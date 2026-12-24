//! Bridge the native macOS menu bar to RustCode's existing command dispatcher.
//! Installing submenus must not replace winit's application menu, delegate, or safe Quit target.
use std::cell::{Cell, RefCell};

use eframe::egui;
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSApplication, NSEventModifierFlags, NSMenu, NSMenuItem, NSView, NSWindow};
use objc2_foundation::NSString;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::app::App;
use crate::commands::AppAction;
use crate::i18n;
use crate::shortcuts::{self, Overrides};
use crate::ui::menus::{Entry, MENUS, NativeMenuContext};

struct TargetState {
    root: Retained<NSWindow>,
    ctx: egui::Context,
    pending: Cell<Option<usize>>,
    parked: Cell<bool>,
    // The application's original menu auto-enables system items. Validate only
    // our Settings item against the same desired state as the custom submenus.
    settings_tag: Cell<Option<isize>>,
    settings_enabled: Cell<bool>,
}

define_class!(
    // SAFETY: NSObject has no additional subclassing requirements. AppKit sends menu actions on the main thread.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[name = "RustCodeMainMenuTarget"]
    #[ivars = TargetState]
    struct MenuTarget;
    impl MenuTarget {
        // Every item with this action is an NSMenuItem created by NativeMenus.
        #[unsafe(method(validateMenuItem:))]
        fn validate_menu_item(&self, sender: &NSMenuItem) -> bool {
            let state = self.ivars();
            state.settings_tag.get() == Some(sender.tag()) && state.settings_enabled.get()
                && self.root_is_interactive()
        }

        #[unsafe(method(rustCodeSelectMenuItem:))]
        fn select(&self, sender: &NSMenuItem) {
            let state = self.ivars();
            let interactive = if state.parked.get() { self.parked_is_interactive() } else { self.root_is_interactive() };
            if !sender.isEnabled() || state.pending.get().is_some() || !interactive {
                return;
            }
            if let Ok(index) = usize::try_from(sender.tag()) {
                state.pending.set(Some(index));
                state.ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
        }
    }
);

impl MenuTarget {
    /// Only the active app with no other window, sheet or modal may reopen its parked root.
    fn parked_is_interactive(&self) -> bool {
        let root = &self.ivars().root;
        let app = NSApplication::sharedApplication(self.mtm());
        app.isActive() && !root.isVisible() && !root.isMiniaturized() && app.keyWindow().is_none()
            && app.modalWindow().is_none() && root.attachedSheet().is_none()
    }

    /// Validate both when clicked and when dispatched: native panels can run nested
    /// event loops, and focus can move or the root can disappear between frames.
    fn root_is_interactive(&self) -> bool {
        let root = &self.ivars().root;
        let app = NSApplication::sharedApplication(self.mtm());
        app.isActive() && root.isVisible() && !root.isMiniaturized()
            && app.modalWindow().is_none() && root.attachedSheet().is_none()
            && app.keyWindow().is_some_and(|w| std::ptr::eq(&*w, &**root))
            // winit's NSView implements NSTextInputClient for all egui text fields,
            // not just document editors. Don't dismiss a sidebar/SCM preedit either.
            && !root.firstResponder().is_some_and(|r| {
                r.respondsToSelector(sel!(hasMarkedText))
                    // SAFETY: NSTextInputClient declares -hasMarkedText as BOOL with no arguments.
                    && unsafe { msg_send![&*r, hasMarkedText] }
            })
    }
}

// Do not run arbitrary editor commands against the replacement idle session.
fn parked_command(id: &str) -> bool {
    matches!(id, "file.new" | "file.open")
}

struct CommandItem {
    id: &'static str,
    label: &'static str,
    item: Retained<NSMenuItem>,
    enabled: Cell<bool>,
    checked: Cell<bool>,
}

impl CommandItem {
    fn set_enabled(&self, value: bool) {
        if self.enabled.replace(value) != value {
            self.item.setEnabled(value);
        }
    }
}

const FULLSCREEN_ID: &str = "mac.window.toggleFullScreen";
const MINIMIZE_ID: &str = "mac.window.minimize";
const ZOOM_ID: &str = "mac.window.zoom";

impl CommandItem {
    fn new(mtm: MainThreadMarker, target: &MenuTarget, index: usize, id: &'static str, label: &'static str) -> Self {
        let item = NSMenuItem::new(mtm);
        item.setTag(index as isize);
        item.setEnabled(false);
        // Only OS window operations have native equivalents. All editor commands
        // still use eframe as their sole keyboard dispatcher.
        let equivalent = match id {
            FULLSCREEN_ID => Some(("f", NSEventModifierFlags::Control | NSEventModifierFlags::Command)),
            MINIMIZE_ID => Some(("m", NSEventModifierFlags::Command)),
            _ => None,
        };
        if let Some((key, flags)) = equivalent {
            item.setKeyEquivalent(&NSString::from_str(key));
            item.setKeyEquivalentModifierMask(flags);
        }
        // SAFETY: the target's selector takes this NSMenuItem and is retained by NativeMenus.
        unsafe {
            item.setAction(Some(sel!(rustCodeSelectMenuItem:)));
            item.setTarget(Some(target));
        }
        Self { id, label, item, enabled: Cell::new(false), checked: Cell::new(false) }
    }
}

// Use the customary macOS order and symbols, but don't register a second key equivalent.
fn symbol_hint(hint: &str) -> String {
    let (mut ctrl, mut option, mut shift, mut cmd) = (false, false, false, false);
    let mut key = "";
    for part in hint.split('+') {
        match part {
            "Control" => ctrl = true,
            "Option" => option = true,
            "Shift" => shift = true,
            "Cmd" => cmd = true,
            part => key = part,
        }
    }
    if key.is_empty() { return hint.to_owned(); }
    let mut out = String::new();
    for (has, symbol) in [(ctrl, '⌃'), (option, '⌥'), (shift, '⇧'), (cmd, '⌘')] {
        if has { out.push(symbol); }
    }
    out.push_str(match key {
        "Up" => "↑", "Down" => "↓", "Left" => "←", "Right" => "→",
        "Tab" => "⇥", "Enter" => "↩", "Backspace" => "⌫", "Delete" => "⌦",
        "Esc" | "Escape" => "⎋",
        _ => key,
    });
    out
}

struct AppSettingsMenu {
    menu: Retained<NSMenu>,
    separator: Retained<NSMenuItem>,
    index: usize,
}

struct Group {
    label: &'static str,
    header: Retained<NSMenuItem>,
    submenu: Retained<NSMenu>,
}

impl Group {
    fn new(label: &'static str, mtm: MainThreadMarker) -> Self {
        let title = NSString::from_str(&i18n::t_dyn(label));
        let header = NSMenuItem::new(mtm);
        header.setTitle(&title);
        let submenu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &title);
        submenu.setAutoenablesItems(false);
        header.setSubmenu(Some(&submenu));
        Self { label, header, submenu }
    }
}

pub(crate) struct NativeMenus {
    bar: Retained<NSMenu>,
    groups: Vec<Group>,
    items: Vec<CommandItem>,
    // NSMenuItem.target is weak. Keep the target alive until our submenus are removed.
    target: Retained<MenuTarget>,
    context: RefCell<NativeMenuContext>,
    revision: Cell<Option<u64>>,
    overrides: RefCell<Overrides>,
    app_settings: Option<AppSettingsMenu>,
    fullscreen: Cell<Option<bool>>,
    windows_menu: Option<Retained<NSMenu>>,
    excluded_while_parked: Cell<bool>,
}

impl NativeMenus {
    pub(crate) fn install(cc: &eframe::CreationContext<'_>) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let window = cc.winit_window()?;
        let handle = window.window_handle().ok()?;
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else { return None };
        // SAFETY: winit's borrowed AppKitWindowHandle promises a valid NSView on this
        // thread for the window handle's lifetime; window() returns an owned reference.
        let root = unsafe { handle.ns_view.cast::<NSView>().as_ref() }.window()?;
        let app = NSApplication::sharedApplication(mtm);
        let bar = app.mainMenu()?;
        // Don't install over an absent/incomplete application menu; retain the egui fallback.
        if bar.numberOfItems() == 0 { return None; }
        let app_menu = bar.itemAtIndex(0)?.submenu()?;
        let this = MenuTarget::alloc(mtm).set_ivars(TargetState {
            root, ctx: cc.egui_ctx.clone(), pending: Cell::new(None), parked: Cell::new(false),
            settings_tag: Cell::new(None), settings_enabled: Cell::new(false),
        });
        // SAFETY: NSObject initializer; all Rust ivars were set in the allocation above.
        let target: Retained<MenuTarget> = unsafe { msg_send![super(this), init] };
        let mut items = Vec::new();
        // Place Settings under the Application menu, after the standard About divider.
        // Leave unfamiliar/system menus intact and keep the File entry as the fallback.
        let standard_about = (0..app_menu.numberOfItems())
            .find(|&i| app_menu.itemAtIndex(i).is_some_and(|item| item.action() == Some(sel!(orderFrontStandardAboutPanel:))));
        let app_settings = standard_about.and_then(|about| {
            let slot = about + 1;
            if slot >= app_menu.numberOfItems() { return None; }
            let divider = app_menu.itemAtIndex(slot)?;
            if !divider.isSeparatorItem() { return None; }
            let index = items.len();
            let command = CommandItem::new(mtm, &target, index, "view.settings", i18n::mark("Settings"));
            let separator = NSMenuItem::separatorItem(mtm);
            target.ivars().settings_tag.set(Some(index as isize));
            app_menu.insertItem_atIndex(&command.item, slot + 1);
            app_menu.insertItem_atIndex(&separator, slot + 2);
            items.push(command);
            Some(AppSettingsMenu { menu: app_menu.clone(), separator, index })
        });
        let mut groups = Vec::with_capacity(MENUS.len() + 1);
        let mut windows_menu = None;
        for &(label, entries) in MENUS {
            if label == "Help" && app.windowsMenu().is_none() {
                let group = Group::new(i18n::mark("Window"), mtm);
                for (id, title) in [(MINIMIZE_ID, i18n::mark("Minimize")), (ZOOM_ID, i18n::mark("Zoom"))] {
                    let command = CommandItem::new(mtm, &target, items.len(), id, title);
                    group.submenu.addItem(&command.item);
                    items.push(command);
                }
                windows_menu = Some(group.submenu.clone());
                groups.push(group);
            }
            let group = Group::new(label, mtm);
            let submenu = &group.submenu;
            let mut separator_pending = false;
            for &entry in entries {
                match entry {
                    Entry::Separator => separator_pending = true,
                    // Quit already belongs to the application menu (and uses RustCode's safe target).
                    Entry::Item("workbench.quit", _) => {}
                    Entry::Item("view.settings", _) if app_settings.is_some() => {}
                    Entry::Item("help.about", _) if standard_about.is_some() => {}
                    Entry::Item(id, label) => {
                        if separator_pending && submenu.numberOfItems() > 0 {
                            submenu.addItem(&NSMenuItem::separatorItem(mtm));
                        }
                        separator_pending = false;
                        let command = CommandItem::new(mtm, &target, items.len(), id, label);
                        submenu.addItem(&command.item);
                        items.push(command);
                    }
                }
            }
            if label == "View" {
                submenu.addItem(&NSMenuItem::separatorItem(mtm));
                let command = CommandItem::new(mtm, &target, items.len(), FULLSCREEN_ID, i18n::mark("Enter Full Screen"));
                submenu.addItem(&command.item);
                items.push(command);
            }
            groups.push(group);
        }
        // Leave all pre-existing/system-owned items intact and in their relative order.
        for (n, group) in groups.iter().enumerate() {
            bar.insertItem_atIndex(&group.header, (n + 1) as isize);
        }
        // AppKit owns the window list, checkmarks, titles and restore actions;
        // never synthesize a second "current window" item.
        if let Some(menu) = &windows_menu { app.setWindowsMenu(Some(menu)); }
        Some(Self {
            windows_menu, excluded_while_parked: Cell::new(false),
            bar, groups, items, target, context: RefCell::default(), revision: Cell::new(None),
            overrides: RefCell::default(), app_settings, fullscreen: Cell::new(None),
        })
    }

    /// Stop accepting commands while an editor confirmation/close is pending.
    pub(crate) fn suspend(&self) {
        self.target.ivars().pending.take();
        self.target.ivars().parked.set(false);
        self.target.ivars().settings_enabled.set(false);
        for item in &self.items { item.set_enabled(false); }
    }

    pub(crate) fn begin_parking(&self) {
        self.target.ivars().pending.take();
        self.target.ivars().parked.set(true);
        let root = &self.target.ivars().root;
        if self.windows_menu.is_some() && !root.isExcludedFromWindowsMenu() {
            root.setExcludedFromWindowsMenu(true);
            self.excluded_while_parked.set(true);
        }
        self.target.ivars().settings_enabled.set(false);
        for item in &self.items { item.set_enabled(parked_command(item.id)); }
    }

    pub(crate) fn take_parked_command(&self) -> Option<&'static str> {
        let index = self.target.ivars().pending.take()?;
        let item = self.items.get(index)?;
        (self.target.ivars().parked.get() && self.target.parked_is_interactive() && parked_command(item.id))
            .then_some(item.id)
    }

    pub(crate) fn root_is_interactive(&self) -> bool {
        self.target.root_is_interactive()
    }

    fn restore_window_list_membership(&self) {
        if self.excluded_while_parked.replace(false) {
            self.target.ivars().root.setExcludedFromWindowsMenu(false);
        }
    }

    fn sync_titles(&self, overrides: &Overrides, fullscreen: bool) {
        let fullscreen_changed = self.fullscreen.replace(Some(fullscreen)) != Some(fullscreen);
        let revision = i18n::revision();
        let new_language = self.revision.replace(Some(revision)) != Some(revision);
        let mut saved = self.overrides.borrow_mut();
        if !new_language && !fullscreen_changed && *saved == *overrides { return; }
        if new_language {
            for group in &self.groups {
                let title = NSString::from_str(&i18n::t_dyn(group.label));
                group.submenu.setTitle(&title);
                group.header.setTitle(&title);
            }
        }
        for item in &self.items {
            if item.id == FULLSCREEN_ID {
                if new_language || fullscreen_changed {
                    let text = if fullscreen { i18n::t("Exit Full Screen") } else { i18n::t("Enter Full Screen") };
                    item.item.setTitle(&NSString::from_str(&text));
                }
                continue;
            }
            // Another command can claim a Mac default: compare effective hints, not map entries.
            if !new_language && shortcuts::label(&saved, item.id) == shortcuts::label(overrides, item.id) {
                continue;
            }
            let mut text = i18n::t_dyn(item.label);
            if item.id == "view.settings" && self.app_settings.is_some() {
                text.push('…');
            }
            let hint = shortcuts::shown(overrides, item.id);
            // Visual hint only: registering a second OS-level accelerator would steal keys.
            if !hint.is_empty() {
                text.push_str("    ");
                text.push_str(&symbol_hint(&hint));
            }
            item.item.setTitle(&NSString::from_str(&text));
        }
        saved.clone_from(overrides);
    }
}

impl Drop for NativeMenus {
    fn drop(&mut self) {
        let app = NSApplication::sharedApplication(self.target.mtm());
        if let Some(ours) = &self.windows_menu
            && app.windowsMenu().is_some_and(|current| std::ptr::eq(&*current, &**ours))
        {
            app.setWindowsMenu(None);
        }
        self.restore_window_list_membership();
        if let Some(settings) = &self.app_settings {
            let item = &self.items[settings.index].item;
            if settings.menu.indexOfItem(item) >= 0 { settings.menu.removeItem(item); }
            if settings.menu.indexOfItem(&settings.separator) >= 0 { settings.menu.removeItem(&settings.separator); }
        }
        for group in &self.groups {
            if self.bar.indexOfItem(&group.header) >= 0 { self.bar.removeItem(&group.header); }
        }
    }
}

impl App {
    /// Dispatch native clicks at the same point as in-window menu actions, not in an AppKit callback.
    pub(crate) fn update_native_menus(&mut self, ctx: &egui::Context, actions: &mut Vec<AppAction>) {
        let Some(menus) = &self.native_menus else { return };
        // Clicks arrive between frames. A file drop, deferred action or tab switch may
        // already have changed the intended document, workspace or terminal this frame.
        if menus.context.borrow_mut().refresh(
            self.menu_input_destination(ctx), self.terminal.active_number(), self.explorer.root(),
        ) {
            menus.target.ivars().pending.take();
        }
        menus.restore_window_list_membership();
        let fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        menus.sync_titles(&self.settings.shortcut_overrides, fullscreen);
        let available = !self.modal_open(ctx) && !self.explorer.delete_dialog_open()
            && !self.is_composing() && !self.quit_confirmed && !ctx.input(|i| i.viewport().close_requested());
        let terminal_focus = self.terminal.has_focus();
        let search_field = self.native_search_field(ctx);
        let other_focus = search_field.is_some() || self.typing_elsewhere(ctx) || terminal_focus;
        let menu_enabled = self.menu_enabled();
        let enabled = |id| {
            if !available || (fullscreen && matches!(id, MINIMIZE_ID | ZOOM_ID)) { return false; }
            if other_focus && crate::ui::menus::targets_editor(id) {
                // Only the six ordinary text operations are valid in search/replacement
                // fields. Line/format/navigation commands must stay disabled.
                return !terminal_focus && search_field.is_some_and(|field|
                    crate::ui::search_menu_edit::Command::from_id(id).is_some_and(|command| command.available(ctx, field)));
            }
            menu_enabled(id)
        };
        for item in &menus.items {
            let value = enabled(item.id);
            if item.id == "view.settings" && menus.app_settings.is_some() {
                menus.target.ivars().settings_enabled.set(value);
            }
            item.set_enabled(value);
            let checked = self.menu_checked(item.id).unwrap_or(false);
            if item.checked.replace(checked) != checked { item.item.setState(isize::from(checked)); }
        }
        // Read and clear even if blocked. Never run a stale click after Cancel/IME or after
        // another action in this frame that might open a confirmation or switch the document.
        if let Some(item) = menus.target.ivars().pending.take().and_then(|i| menus.items.get(i))
            && actions.is_empty() && enabled(item.id) && menus.root_is_interactive()
        {
            let id = item.id;
            if id == FULLSCREEN_ID {
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!fullscreen));
            } else if id == MINIMIZE_ID {
                menus.target.ivars().root.performMiniaturize(None);
            } else if id == ZOOM_ID {
                menus.target.ivars().root.performZoom(None);
            } else if search_field.is_some() && let Some(command) = crate::ui::search_menu_edit::Command::from_id(id) {
                self.queue_native_search_edit(ctx, command);
            } else {
                actions.push(AppAction::RunCommand(id.into()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_hints_use_modifier_symbols_without_changing_the_binding() {
        assert_eq!(symbol_hint("Cmd+Shift+Z"), "⇧⌘Z");
        assert_eq!(symbol_hint("Control+Shift+Tab"), "⌃⇧⇥");
        assert_eq!(symbol_hint("Cmd+Option+F"), "⌥⌘F");
        assert_eq!(symbol_hint("Option+Right"), "⌥→");
        assert_eq!(symbol_hint("F12"), "F12");
        assert_eq!(symbol_hint(""), "");
    }

    #[test]
    fn parked_menu_only_allows_file_new_and_open() {
        let ids: Vec<_> = MENUS.iter().flat_map(|(_, entries)| entries.iter()).filter_map(|item|
            if let Entry::Item(id, _) = *item && parked_command(id) { Some(id) } else { None }
        ).collect();
        assert_eq!(ids, ["file.new", "file.open"]);
    }
}
