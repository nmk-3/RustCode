//! Protect unsaved text during Windows signout/shutdown, which winit does not
//! currently expose as an egui close event. Windows can still force a shutdown.
use std::cell::Cell;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

const SUBCLASS_ID: usize = 0x5255_5354;
const WM_QUERYENDSESSION: u32 = 0x0011;
const WM_NCDESTROY: u32 = 0x0082;
type Procedure = Option<unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM, usize, usize) -> LRESULT>;

#[link(name = "comctl32")]
unsafe extern "system" {
    fn SetWindowSubclass(hwnd: HWND, callback: Procedure, id: usize, data: usize) -> i32;
    fn RemoveWindowSubclass(hwnd: HWND, callback: Procedure, id: usize) -> i32;
    fn DefSubclassProc(hwnd: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT;
}
#[link(name = "user32")]
unsafe extern "system" {
    fn ShutdownBlockReasonCreate(hwnd: HWND, reason: *const u16) -> i32;
    fn ShutdownBlockReasonDestroy(hwnd: HWND) -> i32;
}

thread_local! {
    static STATE: Cell<(usize, bool)> = const { Cell::new((0, false)) };
}
fn block_shutdown(message: u32, dirty: bool) -> bool {
    message == WM_QUERYENDSESSION && dirty
}

unsafe extern "system" fn on_message(hwnd: HWND, message: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
    let (window, dirty) = STATE.get();
    if window == hwnd as usize && block_shutdown(message, dirty) {
        return 0;
    }
    if message == WM_NCDESTROY {
        // SAFETY: called on the owning GUI thread for our own subclass and HWND.
        unsafe {
            ShutdownBlockReasonDestroy(hwnd);
            if window == hwnd as usize {
                STATE.set((0, false));
            }
            RemoveWindowSubclass(hwnd, Some(on_message), SUBCLASS_ID);
        }
    }
    // SAFETY: forward unhandled messages through the native subclass chain.
    unsafe { DefSubclassProc(hwnd, message, wp, lp) }
}

pub(super) fn has_unsaved(app: &super::App) -> bool {
    !app.quit_confirmed && ((0..app.docs.len()).any(|i| app.changed_after_save(i)) || app.is_composing())
}

pub(super) fn sync(window: Option<&std::sync::Arc<winit::window::Window>>, dirty: bool) {
    let Some(window) = window else { return };
    let Ok(handle) = window.window_handle() else { return };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else { return };
    let hwnd = handle.hwnd.get() as HWND;
    let (old, was_dirty) = STATE.get();
    if old != hwnd as usize {
        // SAFETY: the eframe window is alive and this is its owning GUI thread.
        if unsafe { SetWindowSubclass(hwnd, Some(on_message), SUBCLASS_ID, 0) } == 0 {
            return;
        }
    }
    STATE.set((hwnd as usize, dirty));
    if old == hwnd as usize && dirty == was_dirty { return; }
    let reason: Vec<u16> = "RustCode has unsaved changes. Save or discard them before shutting down.\0"
        .encode_utf16().collect();
    // SAFETY: valid HWND and a terminated UTF-16 reason, on the owning thread.
    unsafe {
        if dirty { ShutdownBlockReasonCreate(hwnd, reason.as_ptr()); }
        else { ShutdownBlockReasonDestroy(hwnd); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clean_and_empty_tabs_do_not_block_but_a_hidden_dirty_tab_does() {
        let mut app = super::super::App::with_settings(crate::settings::Settings::default());
        assert!(!has_unsaved(&app));
        app.new_file();
        assert!(!has_unsaved(&app));
        let first = app.active_text_doc().unwrap();
        app.docs[first].text.push_str("unsaved");
        app.new_file();
        assert!(has_unsaved(&app));
        app.quit_confirmed = true;
        assert!(!has_unsaved(&app)); // explicit discard is the user's decision
    }

    #[test]
    fn dirty_documents_block_only_the_session_query() {
        assert!(block_shutdown(WM_QUERYENDSESSION, true));
        assert!(!block_shutdown(WM_QUERYENDSESSION, false));
        assert!(!block_shutdown(WM_NCDESTROY, true));
    }
}
