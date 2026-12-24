//! Finder sends an Open Documents Apple event, not command-line arguments.
//! Observe will-finish-launching so a cold-start event can precede App::new.
//! Reopen ('rapp') restores our single root window. winit keeps its own AppKit delegate.
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Weak;

use winit::window::Window;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

use eframe::egui;
use objc2::rc::Retained;
use objc2::runtime::NSObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSApplication, NSApplicationWillFinishLaunchingNotification, NSView};
use objc2_foundation::{
    NSAppleEventDescriptor, NSAppleEventManager, NSAppleEventManagerSuspensionID,
    NSNotification, NSNotificationCenter, NSURL,
};

const CORE: u32 = u32::from_be_bytes(*b"aevt");
const OPEN_DOCUMENTS: u32 = u32::from_be_bytes(*b"odoc");
const QUIT: u32 = u32::from_be_bytes(*b"quit");
const USER_CANCELED: i32 = -128;
const REOPEN: u32 = u32::from_be_bytes(*b"rapp");
const DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");
const ERROR_NUMBER: u32 = u32::from_be_bytes(*b"errn");
const MAX_PENDING_FILES: usize = 64;

fn local_path(url: &NSURL) -> Option<PathBuf> {
    if !url.isFileURL()
        || url.host().is_some_and(|s| {
            let host = s.to_string();
            !host.is_empty() && !host.eq_ignore_ascii_case("localhost")
        })
    {
        return None;
    }
    let path = if url.isFileReferenceURL() {
        url.filePathURL()?.to_file_path()
    } else {
        url.to_file_path()
    };
    path.filter(|p| p.is_absolute())
}

// Validate the whole event first. File contents are read later by the normal editor path.
fn decode(event: &NSAppleEventDescriptor, space: usize) -> Result<Vec<PathBuf>, i32> {
    let list = event
        .paramDescriptorForKeyword(DIRECT_OBJECT)
        .ok_or(-1701)?;
    if list.descriptorType() != u32::from_be_bytes(*b"list") {
        return Err(-1703); // errAEWrongDataType
    }
    let count = list.numberOfItems();
    if count < 1 || count as usize > space {
        return Err(-50); // paramErr
    }
    (1..=count)
        .map(|i| {
            let url = list
                .descriptorAtIndex(i)
                .and_then(|item| item.fileURLValue())
                .ok_or(-1703)?;
            local_path(&url).ok_or(-1703)
        })
        .collect()
}

#[derive(Default)]
struct State {
    pending: RefCell<VecDeque<PathBuf>>,
    ctx: RefCell<Option<egui::Context>>,
    installed: Cell<bool>,
    window: RefCell<Weak<Window>>,
    reopen_installed: Cell<bool>,
    wake: Cell<bool>,
    quit_pending: Cell<bool>,
    // At most one sender may wait for the Save/Discard/Cancel decision.
    quit_reply: Cell<Option<NSAppleEventManagerSuspensionID>>,
}

/// AppKit panels run nested event loops; never replay a command after the panel closes.
pub(crate) fn native_panel_owns_input(window: &Window) -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return true; };
    let Ok(handle) = window.window_handle() else { return true; };
    let RawWindowHandle::AppKit(raw) = handle.as_raw() else { return true; };
    // SAFETY: winit's borrowed Mac window handle contains a live NSView on its main thread.
    let Some(root) = (unsafe { raw.ns_view.cast::<NSView>().as_ref() }).window() else { return true; };
    let app = NSApplication::sharedApplication(mtm);
    app.modalWindow().is_some() || root.attachedSheet().is_some()
        || app.keyWindow().is_some_and(|key| !std::ptr::eq(&*key, &*root))
}

/// Reach the real NSWindow even while eframe only runs logic for its hidden root.
pub(crate) fn surface(window: &Window) {
    if let Some(mtm) = MainThreadMarker::new() {
        let app = NSApplication::sharedApplication(mtm);
        if app.isHidden() { app.unhide(None); }
    }
    window.set_visible(true);
    window.set_minimized(false);
    window.focus_window();
    window.request_redraw();
}

fn cancel_reply(reply: Option<&NSAppleEventDescriptor>) {
    if let Some(reply) = reply {
        reply.setParamDescriptor_forKeyword(&NSAppleEventDescriptor::descriptorWithInt32(USER_CANCELED), ERROR_NUMBER);
    }
}

impl State {
    fn wake_window(&self) {
        self.wake.set(true);
        let window = self.window.borrow().upgrade();
        if let Some(window) = window {
            // A visible root can still be behind another application or on another Space.
            if !native_panel_owns_input(&window) {
                surface(&window);
            }
            window.request_redraw();
        }
        if let Some(ctx) = self.ctx.borrow().as_ref() {
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
    }
}

define_class!(
    // SAFETY: NSObject adds no subclassing requirements; callbacks run on AppKit's main thread.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[name = "RustCodeOpenDocumentsTarget"]
    #[ivars = State]
    struct Target;

    impl Target {
        #[unsafe(method(willLaunch:))]
        fn will_launch(&self, _notification: &NSNotification) {
            // SAFETY: openDocuments:reply: below has the Foundation event-handler signature.
            unsafe {
                NSAppleEventManager::sharedAppleEventManager().setEventHandler_andSelector_forEventClass_andEventID(
                    self, sel!(openDocuments:reply:), CORE, OPEN_DOCUMENTS,
                );
            }
            self.ivars().installed.set(true);
        }

        #[unsafe(method(reopenApplication:reply:))]
        fn reopen(&self, _event: &NSAppleEventDescriptor, _reply: Option<&NSAppleEventDescriptor>) {
            self.ivars().wake_window();
        }

        // The Dock's ordinary Quit sends kAEQuitApplication, not our menu item's action.
        // Never terminate from this callback: an editor frame still has to consume queued input.
        #[unsafe(method(quitApplication:reply:))]
        fn quit(&self, _event: &NSAppleEventDescriptor, reply: Option<&NSAppleEventDescriptor>) {
            let state = self.ivars();
            let Some(window) = state.window.borrow().upgrade() else { cancel_reply(reply); return; };
            if state.quit_pending.get() || state.quit_reply.get().is_some() || native_panel_owns_input(&window) {
                cancel_reply(reply);
                return;
            }
            if reply.is_some() {
                let id = NSAppleEventManager::sharedAppleEventManager().suspendCurrentAppleEvent();
                if id.is_null() { cancel_reply(reply); return; }
                state.quit_reply.set(Some(id));
            }
            state.quit_pending.set(true);
            // An ordered-out root may not get a redraw until surfaced; never lose the request.
            if window.is_visible() == Some(false) || window.is_minimized() == Some(true) {
                surface(&window);
            }
            if let Some(ctx) = state.ctx.borrow().as_ref() { ctx.request_repaint_of(egui::ViewportId::ROOT); }
            window.request_redraw();
        }

        #[unsafe(method(openDocuments:reply:))]
        fn receive(&self, event: &NSAppleEventDescriptor, reply: Option<&NSAppleEventDescriptor>) {
            let state = self.ivars();
            let queued = decode(event, MAX_PENDING_FILES).and_then(|files| {
                // Descriptor coercion can reenter the main loop. Recheck capacity after decoding.
                let mut pending = state.pending.try_borrow_mut().map_err(|_| -50)?;
                if files.len() > MAX_PENDING_FILES.saturating_sub(pending.len()) { return Err(-50); }
                pending.extend(files);
                Ok(())
            });
            if let Err(code) = queued {
                if let Some(reply) = reply {
                    reply.setParamDescriptor_forKeyword(&NSAppleEventDescriptor::descriptorWithInt32(code), ERROR_NUMBER);
                }
                return;
            }
            state.wake_window();
        }
    }
);

pub(crate) struct Documents(Retained<Target>);

impl Documents {
    pub(crate) fn observe_launch() -> Self {
        let mtm = MainThreadMarker::new().expect("AppKit requires the main thread");
        let this = Target::alloc(mtm).set_ivars(State::default());
        // SAFETY: designated NSObject initializer. The observer stays alive while registered;
        // the selector takes exactly one NSNotification and returns void.
        unsafe {
            let target: Retained<Target> = msg_send![super(this), init];
            NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                &target,
                sel!(willLaunch:),
                Some(NSApplicationWillFinishLaunchingNotification),
                None,
            );
            Self(target)
        }
    }

    pub(crate) fn connect(&self, cc: &eframe::CreationContext<'_>) {
        let state = self.0.ivars();
        state.ctx.replace(Some(cc.egui_ctx.clone()));
        if let Some(window) = cc.winit_window() {
            state.window.replace(std::sync::Arc::downgrade(window));
            // Install after AppKit has finished launching, before allowing any window to park.
            // SAFETY: target is retained and implements Foundation's two-argument event handler.
            unsafe {
                NSAppleEventManager::sharedAppleEventManager().setEventHandler_andSelector_forEventClass_andEventID(
                    &self.0, sel!(reopenApplication:reply:), CORE, REOPEN,
                );
                NSAppleEventManager::sharedAppleEventManager().setEventHandler_andSelector_forEventClass_andEventID(
                    &self.0, sel!(quitApplication:reply:), CORE, QUIT,
                );
            }
            state.reopen_installed.set(true);
        }
    }

    pub(crate) fn window(&self) -> Option<std::sync::Arc<Window>> {
        let state = self.0.ivars();
        (state.installed.get() && state.reopen_installed.get()).then(|| state.window.borrow().upgrade()).flatten()
    }

    pub(crate) fn begin_parking(&self) {
        // Old Dock clicks are not a request to reopen this newly closed window.
        self.0.ivars().wake.set(self.has_pending());
    }

    /// Consume once, rechecking native ownership in case a sheet opened after the event.
    pub(crate) fn take_quit(&self) -> bool {
        self.0.ivars().quit_pending.replace(false)
            && self.window().is_some_and(|w| !native_panel_owns_input(&w))
    }

    pub(crate) fn finish_quit_reply(&self, accepted: bool) {
        // An AppKit panel can deliver an event from inside an editor frame, after logic ran.
        if self.0.ivars().quit_pending.get() { return; }
        let Some(id) = self.0.ivars().quit_reply.take() else { return; };
        let manager = NSAppleEventManager::sharedAppleEventManager();
        // SAFETY: a nonnull ID from this manager, only for events with replies. Taking the
        // ID before resuming ensures that reentrant requests cannot complete the same one twice.
        unsafe {
            if !accepted { cancel_reply(Some(&manager.replyAppleEventForSuspensionID(id))); }
            manager.resumeWithSuspensionID(id);
        }
    }

    pub(crate) fn take_wake(&self) -> bool {
        self.0.ivars().wake.replace(false)
    }

    pub(crate) fn has_pending(&self) -> bool {
        !self.0.ivars().pending.borrow().is_empty()
    }

    pub(crate) fn next(&self) -> Option<PathBuf> {
        self.0.ivars().pending.borrow_mut().pop_front()
    }
}

impl Drop for Documents {
    fn drop(&mut self) {
        if self.0.ivars().reopen_installed.get() {
            NSAppleEventManager::sharedAppleEventManager().removeEventHandlerForEventClass_andEventID(CORE, QUIT);
            self.0.ivars().quit_pending.set(false);
            self.finish_quit_reply(false);
            NSAppleEventManager::sharedAppleEventManager().removeEventHandlerForEventClass_andEventID(CORE, REOPEN);
        }
        if self.0.ivars().installed.get() {
            NSAppleEventManager::sharedAppleEventManager()
                .removeEventHandlerForEventClass_andEventID(CORE, OPEN_DOCUMENTS);
        }
        // SAFETY: the observer is still alive; both installation and removal run on the main thread.
        unsafe { NSNotificationCenter::defaultCenter().removeObserver(&self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_foundation::NSString;

    fn file_event(files: &[PathBuf]) -> Retained<NSAppleEventDescriptor> {
        let event = NSAppleEventDescriptor::appleEventWithEventClass_eventID_targetDescriptor_returnID_transactionID(
            CORE, OPEN_DOCUMENTS, None, -1, 0,
        );
        let list = NSAppleEventDescriptor::listDescriptor();
        for (i, path) in files.iter().enumerate() {
            let url = NSURL::from_file_path(path).unwrap();
            list.insertDescriptor_atIndex(
                &NSAppleEventDescriptor::descriptorWithFileURL(&url),
                i as isize + 1,
            );
        }
        event.setParamDescriptor_forKeyword(&list, DIRECT_OBJECT);
        event
    }

    #[test]
    fn malformed_item_rejects_a_whole_batch_without_opening_the_first_file() {
        let name = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join("first.rs");
        let event = file_event(&[name]);
        let list = event.paramDescriptorForKeyword(DIRECT_OBJECT).unwrap();
        list.insertDescriptor_atIndex(&NSAppleEventDescriptor::listDescriptor(), 2);
        event.setParamDescriptor_forKeyword(&list, DIRECT_OBJECT);
        assert!(decode(&event, MAX_PENDING_FILES).is_err());

        event.setParamDescriptor_forKeyword(
            &NSAppleEventDescriptor::descriptorWithInt32(7),
            DIRECT_OBJECT,
        );
        assert!(decode(&event, MAX_PENDING_FILES).is_err());
    }

    #[test]
    fn accepts_local_document_paths_in_order_and_bounds_each_batch() {
        let dir = std::env::temp_dir().canonicalize().unwrap();
        let names = [dir.join("日本語 % #.txt"), dir.join("second.rs")];
        let event = file_event(&names);
        assert_eq!(decode(&event, 2).unwrap(), names);
        assert!(decode(&event, 1).is_err());
        assert!(decode(&file_event(&[]), MAX_PENDING_FILES).is_err());
        let local = NSURL::from_file_path(&names[0]).unwrap();
        assert_eq!(local_path(&local).as_deref(), Some(names[0].as_path()));
        for remote in [
            "https://example.invalid/file",
            "file://example.invalid/tmp/file",
        ] {
            let url = NSURL::URLWithString(&NSString::from_str(remote)).unwrap();
            assert!(local_path(&url).is_none());
        }
    }
}
