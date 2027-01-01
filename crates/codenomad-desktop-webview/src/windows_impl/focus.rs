//! A click in the host must take keyboard focus back from its WebView2 child.
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    UI::{
        Input::KeyboardAndMouse::{GetFocus, SetFocus},
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            IsChild, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_NCDESTROY, WM_POINTERDOWN,
        },
    },
};

pub(super) fn watch(parent: HWND) {
    // SAFETY: the owner is on this UI thread. The procedure and ID identify a single
    // hook even when several parked previews share this window. It holds no view state.
    unsafe {
        let _ = SetWindowSubclass(parent, Some(host_input), 0, 0);
    }
}

unsafe extern "system" fn host_input(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    // SAFETY: the subclass runs on the window thread. Only a press delivered to
    // the host itself can reclaim focus, before Rune dispatches it to a control.
    unsafe {
        match msg {
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_POINTERDOWN
                if IsChild(hwnd, GetFocus()).as_bool() =>
            {
                let _ = SetFocus(Some(hwnd));
            }
            WM_NCDESTROY => {
                let _ = RemoveWindowSubclass(hwnd, Some(host_input), id);
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}
