//! Clipboard access and pasting into the focused application.

use std::thread;
use std::time::Duration;

use windows::core::HSTRING;
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND, LPARAM, WPARAM};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP,
    VIRTUAL_KEY, VK_CONTROL,
};

const CF_UNICODETEXT: u32 = 13;
const MAX_CLIPBOARD_UNITS: usize = 2_000_000;

fn clipboard_open() -> bool {
    for _ in 0..10 {
        unsafe {
            if OpenClipboard(HWND::default()).is_ok() {
                return true;
            }
        }
        thread::sleep(Duration::from_millis(15));
    }
    false
}

/// Caller must hold the clipboard; closes it before returning.
fn with_clipboard<T>(f: impl FnOnce() -> T) -> Option<T> {
    if !clipboard_open() {
        return None;
    }
    let out = f();
    unsafe {
        let _ = CloseClipboard();
    }
    Some(out)
}

pub fn get() -> Option<String> {
    unsafe {
        with_clipboard(|| {
            let h = GetClipboardData(CF_UNICODETEXT).ok()?;
            let hg = HGLOBAL(h.0);
            let ptr = GlobalLock(hg) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let mut units = Vec::new();
            let mut p = ptr;
            while *p != 0 && units.len() < MAX_CLIPBOARD_UNITS {
                units.push(*p);
                p = p.add(1);
            }
            let _ = GlobalUnlock(hg);
            String::from_utf16(&units).ok()
        })
        .flatten()
    }
}

pub fn set(text: &str) -> bool {
    unsafe {
        with_clipboard(|| {
            let _ = EmptyClipboard();
            let mut units: Vec<u16> = text.encode_utf16().collect();
            units.push(0);
            let bytes = units.len() * 2;
            let hg = GlobalAlloc(GMEM_MOVEABLE, bytes).ok()?;
            let ptr = GlobalLock(hg);
            if ptr.is_null() {
                return None;
            }
            std::ptr::copy_nonoverlapping(units.as_ptr(), ptr as *mut u16, units.len());
            let _ = GlobalUnlock(hg);
            SetClipboardData(CF_UNICODETEXT, HANDLE(hg.0)).ok()?;
            Some(())
        })
        .map(|r| r.is_some())
        .unwrap_or(false)
    }
}

/// Put `text` on the clipboard, Ctrl+V into the focused window, then restore
/// the previous clipboard contents.
pub fn paste_text(text: &str) {
    let old = get();
    if !set(text) {
        eprintln!("[error] clipboard unavailable");
        return;
    }
    // Let the user release the hotkey combo before Ctrl+V is injected,
    // otherwise Alt/Shift can still be held (Ctrl+Alt+V...).
    thread::sleep(Duration::from_millis(200));
    send_ctrl_v();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(400));
        if let Some(old) = old {
            set(&old);
        }
    });
}

fn key_input(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if up {
                    KEYEVENTF_KEYUP
                } else {
                    KEYBD_EVENT_FLAGS(0)
                },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn send_ctrl_v() {
    let v = VIRTUAL_KEY(0x56);
    let inputs = [
        key_input(VK_CONTROL, false),
        key_input(v, false),
        key_input(v, true),
        key_input(VK_CONTROL, true),
    ];
    unsafe {
        let _ = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

#[allow(dead_code)]
fn _layout(_: LPARAM, _: WPARAM) -> HSTRING {
    HSTRING::new()
}
