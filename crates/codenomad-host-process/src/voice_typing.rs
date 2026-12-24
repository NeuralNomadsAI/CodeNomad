//! Windows' voice typing, opened by its Win+H shortcut into whatever field has the focus.
#![cfg(windows)]

use std::mem::size_of;
use windows_sys::Win32::{
    System::Threading::GetCurrentProcessId,
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
            SendInput, VIRTUAL_KEY, VK_CONTROL, VK_H, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
        },
        WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
    },
};

/// The `HWND` in front, when it is one of this process's windows.
pub fn foreground_window() -> Option<isize> {
    let mut owner = 0;
    // SAFETY: these calls take no pointer but `owner`, which outlives its call.
    let (front, own) = unsafe {
        let front = GetForegroundWindow();
        GetWindowThreadProcessId(front, &mut owner);
        (front, GetCurrentProcessId())
    };
    (owner == own).then_some(front as isize)
}

/// Sends Win+H, which opens voice typing or closes it.
///
/// `None` sends nothing and asks for another try: a held modifier would change the shortcut, and
/// another application in front would receive it. `Some(false)` is Windows refusing the input.
pub fn open_voice_typing() -> Option<bool> {
    let modifiers = [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN];
    let mut owner = 0;
    // SAFETY: these calls take no pointer but `owner`, which outlives its call.
    let ready = unsafe {
        GetWindowThreadProcessId(GetForegroundWindow(), &mut owner);
        owner == GetCurrentProcessId()
            && modifiers
                .iter()
                .all(|key| GetAsyncKeyState(i32::from(*key)) >= 0)
    };
    if !ready {
        return None;
    }
    let chord = [
        key(VK_LWIN, 0),
        key(VK_H, 0),
        key(VK_H, KEYEVENTF_KEYUP),
        key(VK_LWIN, KEYEVENTF_KEYUP),
    ];
    let sent = send(&chord);
    if sent != 0 && sent < chord.len() {
        // Never leave a key down.
        send(&chord[2..]);
    }
    Some(sent == chord.len())
}

fn key(key: VIRTUAL_KEY, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn send(inputs: &[INPUT]) -> usize {
    // SAFETY: the pointer and count describe `inputs`, and the size is that of one `INPUT`.
    unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            size_of::<INPUT>() as i32,
        ) as usize
    }
}
