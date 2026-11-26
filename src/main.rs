//! Global-hotkey dictation overlay for Windows, backed by NeMo-Speech.cpp --live.
//!
//! The hotkey (default Ctrl+Alt+D) anywhere: a small always-on-top (never
//! focus-stealing) window appears at the bottom of the screen showing the live
//! transcript while you speak. Press it again (or left-click the tray icon) to
//! stop; the final transcript is put on the clipboard and pasted with Ctrl+V
//! into the app that had focus. Right-click the tray icon to start/stop or quit.
//!
//! Override the combo with env DICTATE_HOTKEY or the second command-line
//! argument, e.g. "ctrl+shift+d", "ctrl+alt+d", "f9". Language: "auto" by
//! default; override with DICTATE_LANG or the first command-line argument.
//! DICTATE_SETTLE_MS (default 120) is the quiet window that ends a session.

mod capture;
mod clipboard;
mod config;
mod console;
mod engine;
mod hotkey;
mod overlay;
mod session;
mod text;

fn main() {
    overlay::run(config::Config::from_env());
}
