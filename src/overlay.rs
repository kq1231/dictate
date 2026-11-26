//! Overlay window, tray icon and the Win32 message loop.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateFontIndirectW, HBRUSH, HFONT, LOGFONTW};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::config::Config;
use crate::hotkey::{self, HK_TOGGLE, HOTKEY_ID};
use crate::session::{self, Phase, Shared, StopFlag};

const TIMER_ID: usize = 1;
const TRAY_CB: u32 = WM_APP + 1;
const MENU_TOGGLE: usize = 100;
const MENU_QUIT: usize = 101;
const TRAY_UID: u32 = 1;
const OVERLAY_W: i32 = 660;
const OVERLAY_H: i32 = 170;
const TIMER_MS: u32 = 150;

/// Everything the UI thread owns or can reach.
pub struct App {
    pub hwnd: HWND,
    pub edit: HWND,
    pub shared: Arc<Shared>,
    pub config: Config,
    stop: Mutex<Option<StopFlag>>,
    last_phase: Mutex<Phase>,
    last_revision: Mutex<u64>,
    hotkey_source: Mutex<hotkey::HotkeySource>,
}

static APP: AtomicUsize = AtomicUsize::new(0);

fn app() -> Option<&'static App> {
    let p = APP.load(Ordering::SeqCst);
    (p != 0).then(|| unsafe { &*(p as *const App) })
}

fn overlay_text(snap: &session::Snapshot, hk: &str) -> Option<String> {
    match snap.phase {
        Phase::Idle => None,
        Phase::Starting => Some(
            "please wait \u{2014} initialising\u{2026}\r\n(you can speak once it says \u{25cf} dictating)"
                .to_string(),
        ),
        Phase::Transcribing => Some(format!("finalising\u{2026}\r\n{}", body(snap))),
        Phase::Recording => Some(format!(
            "\u{25cf} dictating \u{2014} {hk} to stop\r\n{}",
            body(snap)
        )),
    }
}

/// Finalized lines, with the live partial (if any) shown last.
fn body(snap: &session::Snapshot) -> String {
    let mut lines: Vec<String> = snap.finals.clone();
    if !snap.partial.is_empty() {
        lines.push(format!("\u{203a} {}", snap.partial));
    }
    if lines.is_empty() {
        "\u{2026}".to_string()
    } else {
        lines.join("\r\n")
    }
}

unsafe fn update_overlay(app: &App) {
    let snap = app.shared.snapshot();
    let mut last_phase = app.last_phase.lock().unwrap();
    if snap.phase == Phase::Idle {
        if *last_phase != Phase::Idle {
            let _ = ShowWindow(app.hwnd, SW_HIDE);
        }
        *last_phase = Phase::Idle;
        return;
    }
    let mut last_rev = app.last_revision.lock().unwrap();
    if snap.phase != *last_phase || snap.revision != *last_rev {
        let text =
            HSTRING::from(overlay_text(&snap, &app.config.hotkey.display).unwrap_or_default());
        let _ = SetWindowTextW(app.edit, &text);
        let scroll = SendMessageW(
            app.edit,
            WM_VSCROLL,
            WPARAM(7), // SB_BOTTOM
            LPARAM(0),
        );
        let _ = scroll;
        *last_rev = snap.revision;
    }
    if *last_phase == Phase::Idle {
        let _ = ShowWindow(app.hwnd, SW_SHOWNA);
    }
    *last_phase = snap.phase;
}

/// Hotkey / tray action: start when idle, otherwise stop the running session.
pub fn toggle(app: &App) {
    if app.shared.snapshot().phase == Phase::Idle {
        let stop = Arc::new(AtomicBool::new(false));
        *app.stop.lock().unwrap() = Some(Arc::clone(&stop));
        app.shared.begin();
        session::start(
            Arc::clone(&app.shared),
            stop,
            session::SessionConfig {
                lang: app.config.lang.clone(),
                settle: app.config.settle,
                hk_display: app.config.hotkey.display.clone(),
            },
            true,
        );
    } else if let Some(stop) = app.stop.lock().unwrap().take() {
        stop.store(true, Ordering::SeqCst);
    }
}

unsafe fn tray_menu(hwnd: HWND, app: &App) {
    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let Ok(menu) = CreatePopupMenu() else {
        return;
    };
    let label = format!("Dictate: start / stop ({})", app.config.hotkey.display);
    let _ = AppendMenuW(menu, MF_STRING, MENU_TOGGLE, &HSTRING::from(label));
    let _ = AppendMenuW(menu, MF_STRING, MENU_QUIT, w!("Quit"));
    let _ = SetForegroundWindow(hwnd);
    let sel = TrackPopupMenuEx(
        menu,
        (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
        pt.x,
        pt.y,
        hwnd,
        None,
    )
    .0 as usize;
    let _ = DestroyMenu(menu);
    match sel {
        MENU_QUIT => {
            PostQuitMessage(0);
        }
        MENU_TOGGLE => toggle(app),
        _ => {}
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(app) = app() else {
        return DefWindowProcW(hwnd, msg, wp, lp);
    };
    match msg {
        WM_HOTKEY if wp.0 as i32 == HOTKEY_ID => {
            toggle(app);
            LRESULT(0)
        }
        HK_TOGGLE => {
            toggle(app);
            LRESULT(0)
        }
        TRAY_CB => {
            match lp.0 as u32 & 0xffff {
                0x0201 => toggle(app),          // WM_LBUTTONDOWN
                0x0205 => tray_menu(hwnd, app), // WM_RBUTTONUP
                _ => {}
            }
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_ID => {
            update_overlay(app);
            LRESULT(0)
        }
        WM_DESTROY => {
            if let Some(stop) = app.stop.lock().unwrap().take() {
                stop.store(true, Ordering::SeqCst);
            }
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn register_class(hinstance: HINSTANCE) {
    let wc = WNDCLASSW {
        lpfnWndProc: Some(wndproc),
        hInstance: hinstance,
        lpszClassName: w!("DictateOverlay"),
        hIcon: unsafe { LoadIconW(HINSTANCE::default(), IDI_APPLICATION) }.unwrap_or_default(),
        hCursor: HCURSOR::default(),
        hbrBackground: HBRUSH(6usize as *mut _),
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassW(&wc);
    }
}

unsafe fn create_window(hinstance: HINSTANCE) -> (HWND, HWND) {
    let hwnd = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        w!("DictateOverlay"),
        w!("dictate"),
        WS_POPUP | WS_BORDER,
        0,
        0,
        OVERLAY_W,
        OVERLAY_H,
        None,
        None,
        hinstance,
        None,
    )
    .expect("create window");
    let edit = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        w!("EDIT"),
        w!(""),
        WS_CHILD | WS_VISIBLE | WS_VSCROLL | WINDOW_STYLE((ES_MULTILINE | ES_READONLY) as u32),
        10,
        10,
        OVERLAY_W - 32,
        OVERLAY_H - 32,
        hwnd,
        None,
        hinstance,
        None,
    )
    .expect("create edit");
    (hwnd, edit)
}

unsafe fn apply_font(edit: HWND) {
    // Segoe UI at a readable size so Devanagari/Urdu script renders well.
    let mut lf = LOGFONTW {
        lfHeight: -20,
        lfWeight: 400,
        ..Default::default()
    };
    let face: Vec<u16> = "Segoe UI\0".encode_utf16().collect();
    for (slot, ch) in lf.lfFaceName.iter_mut().zip(face) {
        *slot = ch;
    }
    let hfont: HFONT = CreateFontIndirectW(&lf);
    let _ = SendMessageW(edit, WM_SETFONT, WPARAM(hfont.0 as usize), LPARAM(1));
}

unsafe fn place_bottom_centre(hwnd: HWND) {
    let mut wa = RECT::default();
    let _ = SystemParametersInfoW(
        SPI_GETWORKAREA,
        0,
        Some(&mut wa as *mut RECT as *mut _),
        SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
    );
    let w = (wa.right - wa.left).min(OVERLAY_W + 40);
    let _ = SetWindowPos(
        hwnd,
        HWND::default(),
        wa.left + ((wa.right - wa.left) - w) / 2,
        wa.bottom - OVERLAY_H - 48,
        w,
        OVERLAY_H,
        SWP_NOZORDER,
    );
}

unsafe fn tray_icon(hwnd: HWND, tip: &str) -> bool {
    let mut nid = tray_data(hwnd);
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = TRAY_CB;
    nid.hIcon = LoadIconW(HINSTANCE::default(), IDI_APPLICATION).unwrap_or_default();
    let units: Vec<u16> = tip.encode_utf16().take(127).collect();
    for (slot, ch) in nid.szTip.iter_mut().zip(units) {
        *slot = ch;
    }
    Shell_NotifyIconW(NIM_ADD, &nid).as_bool()
}

unsafe fn tray_data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_UID,
        ..Default::default()
    }
}

/// Install the hotkey, hook up the tray and run until quit.
pub fn run(config: Config) {
    let shared = Arc::new(Shared::default());
    let hk = config.hotkey.clone();
    unsafe {
        let hmod = GetModuleHandleW(None).expect("module handle");
        let hinstance: HINSTANCE = hmod.into();
        register_class(hinstance);
        let (hwnd, edit) = create_window(hinstance);
        apply_font(edit);
        place_bottom_centre(hwnd);

        let app = Box::new(App {
            hwnd,
            edit,
            shared: Arc::clone(&shared),
            config,
            stop: Mutex::new(None),
            last_phase: Mutex::new(Phase::Idle),
            last_revision: Mutex::new(u64::MAX),
            hotkey_source: Mutex::new(hotkey::HotkeySource::Registered),
        });
        let lang = app.config.lang.clone();
        APP.store(Box::into_raw(app) as usize, Ordering::SeqCst);

        if tray_icon(hwnd, &format!("dictate  ({})", hk.display)) {
            println!("tray icon added");
        } else {
            println!("tray icon failed (continuing without)");
        }

        install_hotkey(hwnd, &hk);
        SetTimer(hwnd, TIMER_ID, TIMER_MS, None);

        println!(
            "dictate ready  |  {} = start/stop  |  lang={}",
            hk.display, lang
        );
        println!("tray icon: right-click to start/stop or quit");
        println!("override hotkey with env DICTATE_HOTKEY or 2nd argument (e.g. ctrl+shift+d, f9)");

        let mut msg = MSG::default();
        loop {
            let got = GetMessageW(&mut msg, HWND::default(), 0, 0);
            if got.0 <= 0 {
                break;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        if let Some(app) = crate::overlay::app() {
            if let Some(stop) = app.stop.lock().unwrap().take() {
                stop.store(true, Ordering::SeqCst);
            }
            app.hotkey_source.lock().unwrap().shutdown();
        }
        let _ = Shell_NotifyIconW(NIM_DELETE, &tray_data(hwnd));
    }
}

unsafe fn install_hotkey(hwnd: HWND, hk: &crate::config::Hotkey) {
    match hotkey::install(hwnd, hk) {
        Ok(source) => {
            if let Some(app) = app() {
                *app.hotkey_source.lock().unwrap() = source;
            }
            println!("hotkey {} active (low-level hook)", hk.display);
        }
        Err(e) => {
            eprintln!("low-level hook unavailable ({e}); falling back to RegisterHotKey");
            match hotkey::register_fallback(hk) {
                Ok(()) => {
                    if let Some(app) = app() {
                        *app.hotkey_source.lock().unwrap() = hotkey::HotkeySource::Registered;
                    }
                    println!("hotkey {} active (RegisterHotKey)", hk.display);
                }
                Err(e) => {
                    eprintln!(
                        "could not register {} (in use by another app?): {e}",
                        hk.display
                    );
                }
            }
        }
    }
}
