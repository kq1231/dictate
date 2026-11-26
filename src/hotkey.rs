//! Global hotkey: a WH_KEYBOARD_LL hook on its own thread (robust against
//! software that swallows combos before hotkey dispatch), with RegisterHotKey
//! as a fallback. Matches are posted to the main window as `HK_TOGGLE`.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, RegisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, PostMessageW, PostThreadMessageW, SetWindowsHookExW,
    UnhookWindowsHookEx, KBDLLHOOKSTRUCT, MSG, WH_KEYBOARD_LL, WM_QUIT,
};

use crate::config::{mod_bit_for_vk, Hotkey};

pub const HOTKEY_ID: i32 = 1;
pub const HK_TOGGLE: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 2;

const WM_KEYDOWN: u32 = 0x0100;
const WM_SYSKEYDOWN: u32 = 0x0104;
const WM_KEYUP: u32 = 0x0101;
const WM_SYSKEYUP: u32 = 0x0105;

static WANT: AtomicU32 = AtomicU32::new(0);
static VK: AtomicU32 = AtomicU32::new(0);
static MODS_NOW: AtomicU8 = AtomicU8::new(0);
static KEY_HELD: AtomicBool = AtomicBool::new(false);
static ARMED: AtomicBool = AtomicBool::new(true);
static TARGET: AtomicUsize = AtomicUsize::new(0);
static THREAD_ID: AtomicU32 = AtomicU32::new(0);

/// Active hotkey source, so shutdown can stop the hook thread.
pub enum HotkeySource {
    Hook,
    Registered,
}

impl HotkeySource {
    pub fn shutdown(&self) {
        if let HotkeySource::Hook = self {
            let tid = THREAD_ID.load(Ordering::SeqCst);
            if tid != 0 {
                unsafe {
                    let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
                }
            }
        }
    }
}

/// Install the hook; on failure register a classic hotkey instead.
pub fn install(hwnd: HWND, hk: &Hotkey) -> Result<HotkeySource, String> {
    install_hook(hwnd, hk).map(|()| HotkeySource::Hook)
}

unsafe extern "system" fn ll_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 {
        let msg = wp.0 as u32;
        let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
        if down || up {
            let k = &*(lp.0 as *const KBDLLHOOKSTRUCT);
            let vk = k.vkCode;
            let bit = mod_bit_for_vk(vk);
            let trigger = VK.load(Ordering::SeqCst);
            if bit != 0 {
                let mut now = MODS_NOW.load(Ordering::SeqCst);
                now = if down { now | bit } else { now & !bit };
                MODS_NOW.store(now, Ordering::SeqCst);
                if now == 0 && !KEY_HELD.load(Ordering::SeqCst) {
                    ARMED.store(true, Ordering::SeqCst);
                }
            } else if down && vk == trigger {
                KEY_HELD.store(true, Ordering::SeqCst);
                if MODS_NOW.load(Ordering::SeqCst) as u32 == WANT.load(Ordering::SeqCst) {
                    let fresh = ARMED.swap(false, Ordering::SeqCst);
                    // Stale = we think the key is held but the system says it
                    // is not (an up event was swallowed elsewhere): recover.
                    let stale = !fresh && (GetAsyncKeyState(vk as i32) as u16 & 0x8000) == 0;
                    if fresh || stale {
                        let hwnd = HWND(TARGET.load(Ordering::SeqCst) as *mut core::ffi::c_void);
                        let _ = PostMessageW(hwnd, HK_TOGGLE, WPARAM(0), LPARAM(0));
                    }
                    // Swallow the trigger key either way so it never reaches
                    // (or repeats into) the focused application.
                    return LRESULT(1);
                }
            } else if up && vk == trigger {
                KEY_HELD.store(false, Ordering::SeqCst);
                if MODS_NOW.load(Ordering::SeqCst) == 0 {
                    ARMED.store(true, Ordering::SeqCst);
                }
            }
        }
    }
    CallNextHookEx(None, code, wp, lp)
}

fn install_hook(hwnd: HWND, hk: &Hotkey) -> Result<(), String> {
    WANT.store(hk.mods as u32, Ordering::SeqCst);
    VK.store(hk.vk, Ordering::SeqCst);
    TARGET.store(hwnd.0 as usize, Ordering::SeqCst);
    MODS_NOW.store(0, Ordering::SeqCst);
    KEY_HELD.store(false, Ordering::SeqCst);
    ARMED.store(true, Ordering::SeqCst);
    let (tx, rx) = mpsc::channel::<Result<(), String>>();
    thread::spawn(move || unsafe {
        THREAD_ID.store(GetCurrentThreadId(), Ordering::SeqCst);
        let hmod = GetModuleHandleW(None).expect("module handle");
        match SetWindowsHookExW(WH_KEYBOARD_LL, Some(ll_proc), HINSTANCE(hmod.0), 0) {
            Ok(h) => {
                let _ = tx.send(Ok(()));
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, HWND::default(), 0, 0).0 > 0 {}
                let _ = UnhookWindowsHookEx(h);
            }
            Err(e) => {
                let _ = tx.send(Err(e.to_string()));
            }
        }
    });
    match rx.recv_timeout(Duration::from_secs(5)) {
        Ok(r) => r,
        Err(_) => Err("hook thread did not respond".to_string()),
    }
}

/// Fallback for machines where the low-level hook is unavailable.
pub fn register_fallback(hk: &Hotkey) -> Result<(), String> {
    let mut m = HOT_KEY_MODIFIERS(0);
    if hk.has_ctrl() {
        m |= MOD_CONTROL;
    }
    if hk.has_alt() {
        m |= MOD_ALT;
    }
    if hk.has_shift() {
        m |= MOD_SHIFT;
    }
    if hk.has_win() {
        m |= MOD_WIN;
    }
    unsafe { RegisterHotKey(HWND::default(), HOTKEY_ID, m, hk.vk) }.map_err(|e| e.to_string())
}
