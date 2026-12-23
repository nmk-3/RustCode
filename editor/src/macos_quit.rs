//! The default AppKit Quit item targets `terminate:`, bypassing window-close confirmation.
//! Retarget only that item (including its Command-Q key equivalent), not winit's app delegate.
use std::cell::Cell;
use std::io;

use eframe::egui;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::NSApplication;

pub(crate) struct QuitState {
    ctx: egui::Context,
    pending: Cell<bool>,
    window: std::sync::Weak<winit::window::Window>,
}

define_class!(
    // SAFETY: NSObject has no additional subclassing requirements. AppKit calls the action on the main thread.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[name = "RustCodeQuitMenuTarget"]
    #[ivars = QuitState]
    pub(crate) struct QuitTarget;

    impl QuitTarget {
        // Standard AppKit target/action signature: void action(id sender).
        #[unsafe(method(rustCodeRequestQuit:))]
        fn request_quit(&self, _sender: &AnyObject) {
            let state = self.ivars();
            let window = state.window.upgrade();
            if window.as_ref().is_some_and(|w| crate::macos_documents::native_panel_owns_input(w)) { return; }
            if !state.pending.replace(true) {
                if let Some(window) = window
                    && (window.is_visible() == Some(false) || window.is_minimized() == Some(true)) {
                    crate::macos_documents::surface(&window);
                }
                state.ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Minimized(false));
                state.ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
        }
    }
);

impl QuitTarget {
    pub(crate) fn take_request(&self) -> bool {
        self.ivars().pending.replace(false)
    }

    pub(crate) fn install(cc: &eframe::CreationContext<'_>) -> io::Result<Retained<Self>> {
        let mtm = MainThreadMarker::new().ok_or_else(|| io::Error::other("RustCode must start on the main thread"))?;
        // winit installs the application menu before issuing its first NewEvents/Resumed.
        let app_menu = NSApplication::sharedApplication(mtm)
            .mainMenu()
            .filter(|bar| bar.numberOfItems() > 0)
            .and_then(|bar| bar.itemAtIndex(0))
            .and_then(|app| app.submenu())
            .ok_or_else(|| io::Error::other("Cannot install safe Quit: application menu unavailable"))?;
        let item = (0..app_menu.numberOfItems())
            .filter_map(|index| app_menu.itemAtIndex(index))
            .find(|item| item.action() == Some(sel!(terminate:)))
            .ok_or_else(|| io::Error::other("Cannot install safe Quit: expected Quit item not found"))?;
        let this = Self::alloc(mtm).set_ivars(QuitState {
            ctx: cc.egui_ctx.clone(), pending: Cell::new(false),
            window: cc.winit_window().map(std::sync::Arc::downgrade).unwrap_or_default(),
        });
        // SAFETY: NSObject's designated initializer; the action has the signature declared above.
        // NSMenuItem's target is weak. App owns the strong reference for its entire lifetime.
        unsafe {
            let target: Retained<Self> = msg_send![super(this), init];
            item.setAction(Some(sel!(rustCodeRequestQuit:)));
            item.setTarget(Some(&target));
            Ok(target)
        }
    }
}
