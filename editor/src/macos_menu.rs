//! Bridge the native macOS menu bar to RustCode's existing command dispatcher.
//! Installing submenus must not replace winit's application menu, delegate, or safe Quit target.
use std::cell::{Cell, RefCell};

use eframe::egui;
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSApplication, NSMenu, NSMenuItem, NSView, NSWindow};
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
        #[unsafe(method(rustCodeSelectMenuItem:))]
        fn select(&self, sender: &NSMenuItem) {
            let state = self.ivars();
            if !sender.isEnabled() || state.pending.get().is_some() || !self.root_is_interactive() {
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

struct Group {
    label: &'static str,
    header: Retained<NSMenuItem>,
    submenu: Retained<NSMenu>,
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
        let bar = NSApplication::sharedApplication(mtm).mainMenu()?;
        // Don't install over an absent/incomplete application menu; retain the egui fallback.
        if bar.numberOfItems() == 0 { return None; }
        bar.itemAtIndex(0)?.submenu()?;
        let this = MenuTarget::alloc(mtm).set_ivars(TargetState {
            root, ctx: cc.egui_ctx.clone(), pending: Cell::new(None),
        });
        // SAFETY: NSObject initializer; all Rust ivars were set in the allocation above.
        let target: Retained<MenuTarget> = unsafe { msg_send![super(this), init] };
        let mut items = Vec::new();
        let mut groups = Vec::with_capacity(MENUS.len());
        for &(label, entries) in MENUS {
            let title = NSString::from_str(&i18n::t_dyn(label));
            let header = NSMenuItem::new(mtm);
            header.setTitle(&title);
            let submenu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &title);
            submenu.setAutoenablesItems(false);
            for &entry in entries {
                match entry {
                    Entry::Separator => submenu.addItem(&NSMenuItem::separatorItem(mtm)),
                    // Quit already belongs to the application menu (and uses RustCode's safe target).
                    Entry::Item("workbench.quit", _) => {}
                    Entry::Item(id, label) => {
                        let item = NSMenuItem::new(mtm);
                        item.setTag(items.len() as isize);
                        item.setEnabled(false); // Fail closed until the first UI state snapshot.
                        // Empty key equivalents are deliberate. Keep eframe's actual shortcuts,
                        // remaps, clipboard, IME, and terminal routing as the sole keyboard path.
                        item.setKeyEquivalent(&NSString::from_str(""));
                        // SAFETY: signature is declared above; target is retained by NativeMenus.
                        unsafe {
                            item.setAction(Some(sel!(rustCodeSelectMenuItem:)));
                            item.setTarget(Some(&target));
                        }
                        submenu.addItem(&item);
                        items.push(CommandItem { id, label, item, enabled: Cell::new(false), checked: Cell::new(false) });
                    }
                }
            }
            header.setSubmenu(Some(&submenu));
            groups.push(Group { label, header, submenu });
        }
        // Leave all pre-existing/system-owned items intact and in their relative order.
        for (n, group) in groups.iter().enumerate() {
            bar.insertItem_atIndex(&group.header, (n + 1) as isize);
        }
        Some(Self { bar, groups, items, target, context: RefCell::default(), revision: Cell::new(None), overrides: RefCell::default() })
    }

    /// Stop accepting commands when the last window is ordered out into the Dock.
    pub(crate) fn suspend(&self) {
        self.target.ivars().pending.take();
        for item in &self.items { item.set_enabled(false); }
    }

    pub(crate) fn root_is_interactive(&self) -> bool {
        self.target.root_is_interactive()
    }

    fn sync_titles(&self, overrides: &Overrides) {
        let revision = i18n::revision();
        let new_language = self.revision.replace(Some(revision)) != Some(revision);
        let mut saved = self.overrides.borrow_mut();
        if !new_language && *saved == *overrides { return; }
        if new_language {
            for group in &self.groups {
                let title = NSString::from_str(&i18n::t_dyn(group.label));
                group.submenu.setTitle(&title);
                group.header.setTitle(&title);
            }
        }
        for item in &self.items {
            // Another command can claim a Mac default: compare effective hints, not map entries.
            if !new_language && shortcuts::label(&saved, item.id) == shortcuts::label(overrides, item.id) {
                continue;
            }
            let mut text = i18n::t_dyn(item.label);
            let hint = shortcuts::shown(overrides, item.id);
            // Visual hint only: registering a second OS-level accelerator would steal keys.
            if !hint.is_empty() {
                text.push_str("    ");
                text.push_str(&hint);
            }
            item.item.setTitle(&NSString::from_str(&text));
        }
        saved.clone_from(overrides);
    }
}

impl Drop for NativeMenus {
    fn drop(&mut self) {
        for group in &self.groups {
            if self.bar.indexOfItem(&group.header) >= 0 { self.bar.removeItem(&group.header); }
        }
    }
}

impl App {
    /// Dispatch native clicks at the same point as in-window menu actions, not in an AppKit callback.
    pub(crate) fn update_native_menus(&self, ctx: &egui::Context, actions: &mut Vec<AppAction>) {
        let Some(menus) = &self.native_menus else { return };
        // Clicks arrive between frames. A file drop, deferred action or tab switch may
        // already have changed the intended document, workspace or terminal this frame.
        if menus.context.borrow_mut().refresh(
            self.menu_input_destination(ctx), self.terminal.active_number(), self.explorer.root(),
        ) {
            menus.target.ivars().pending.take();
        }
        menus.sync_titles(&self.settings.shortcut_overrides);
        let available = !self.modal_open(ctx) && !self.explorer.delete_dialog_open()
            && !self.is_composing() && !self.quit_confirmed && !ctx.input(|i| i.viewport().close_requested());
        let other_focus = self.typing_elsewhere(ctx) || self.terminal.has_focus();
        let menu_enabled = self.menu_enabled();
        let enabled = |id| available && menu_enabled(id)
            && (!other_focus || !crate::ui::menus::targets_editor(id));
        for item in &menus.items {
            item.set_enabled(enabled(item.id));
            let checked = self.menu_checked(item.id).unwrap_or(false);
            if item.checked.replace(checked) != checked { item.item.setState(isize::from(checked)); }
        }
        // Read and clear even if blocked. Never run a stale click after Cancel/IME or after
        // another action in this frame that might open a confirmation or switch the document.
        if let Some(item) = menus.target.ivars().pending.take().and_then(|i| menus.items.get(i))
            && actions.is_empty() && enabled(item.id) && menus.root_is_interactive()
        {
            actions.push(AppAction::RunCommand(item.id.into()));
        }
    }
}
