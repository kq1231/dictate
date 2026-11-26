//! Command-line / environment configuration.

use std::path::PathBuf;
use std::time::Duration;

pub const LANG_DEFAULT: &str = "auto";
pub const HOTKEY_DEFAULT: &str = "ctrl+alt+d";
pub const SETTLE_DEFAULT_MS: u64 = 120;
pub const SETTLE_MAX_MS: u64 = 2000;

const MODF_CTRL: u8 = 1;
const MODF_ALT: u8 = 2;
const MODF_SHIFT: u8 = 4;
const MODF_WIN: u8 = 8;

#[derive(Clone)]
pub struct Config {
    pub lang: String,
    pub hotkey: Hotkey,
    pub settle: Duration,
}

impl Config {
    pub fn from_env() -> Self {
        Config {
            lang: language(),
            hotkey: hotkey_spec(),
            settle: Duration::from_millis(settle_ms()),
        }
    }
}

#[derive(Clone)]
pub struct Hotkey {
    pub mods: u8,
    pub vk: u32,
    pub display: String,
}

impl Hotkey {
    pub fn has_ctrl(&self) -> bool {
        self.mods & MODF_CTRL != 0
    }
    pub fn has_alt(&self) -> bool {
        self.mods & MODF_ALT != 0
    }
    pub fn has_shift(&self) -> bool {
        self.mods & MODF_SHIFT != 0
    }
    pub fn has_win(&self) -> bool {
        self.mods & MODF_WIN != 0
    }
}

pub fn mod_bit_for_vk(vk: u32) -> u8 {
    match vk {
        0x10 | 0xA0 | 0xA1 => MODF_SHIFT,
        0x11 | 0xA2 | 0xA3 => MODF_CTRL,
        0x12 | 0xA4 | 0xA5 => MODF_ALT,
        0x5B | 0x5C => MODF_WIN,
        _ => 0,
    }
}

fn key_display(vk: u32) -> String {
    if (0x30..=0x39).contains(&vk) || (0x41..=0x5A).contains(&vk) {
        char::from_u32(vk).unwrap_or('?').to_string()
    } else if (0x70..=0x87).contains(&vk) {
        format!("F{}", vk - 0x70 + 1)
    } else {
        format!("VK{vk:#04x}")
    }
}

/// Parse "ctrl+shift+d", "f9", "alt+f2", "win+d" style specs.
pub fn parse_hotkey(s: &str) -> Option<Hotkey> {
    let mut mods = 0u8;
    let mut vk = None;
    for part in s.split(['+', ' ', '\t']).filter(|p| !p.is_empty()) {
        let p = part.to_ascii_lowercase();
        match p.as_str() {
            "ctrl" | "control" => mods |= MODF_CTRL,
            "alt" => mods |= MODF_ALT,
            "shift" => mods |= MODF_SHIFT,
            "win" | "windows" => mods |= MODF_WIN,
            _ => {
                let key = parse_key(&p)?;
                vk = Some(key);
            }
        }
    }
    let vk = vk?;
    // A bare letter/digit as a global hotkey would fire on normal typing.
    if mods == 0 && !(0x70..=0x87).contains(&vk) {
        return None;
    }
    let mut display = String::new();
    for (bit, name) in [
        (MODF_CTRL, "Ctrl+"),
        (MODF_ALT, "Alt+"),
        (MODF_SHIFT, "Shift+"),
        (MODF_WIN, "Win+"),
    ] {
        if mods & bit != 0 {
            display.push_str(name);
        }
    }
    display.push_str(&key_display(vk));
    Some(Hotkey { mods, vk, display })
}

fn parse_key(p: &str) -> Option<u32> {
    let bytes = p.as_bytes();
    if bytes.len() == 1 {
        return bytes[0]
            .is_ascii_alphanumeric()
            .then(|| bytes[0].to_ascii_uppercase() as u32);
    }
    if bytes[0] == b'f' && bytes[1..].iter().all(|b| b.is_ascii_digit()) {
        return p[1..]
            .parse::<u32>()
            .ok()
            .filter(|n| (1..=24).contains(n))
            .map(|n| 0x70 + n - 1);
    }
    None
}

fn env_or_arg(name: &str, arg_index: usize) -> Option<String> {
    let from_env = std::env::var(name).ok();
    let from_arg = std::env::args().nth(arg_index);
    from_env
        .into_iter()
        .chain(from_arg)
        .map(|s| s.trim().to_string())
        .find(|s| !s.is_empty())
}

fn hotkey_spec() -> Hotkey {
    let raw = env_or_arg("DICTATE_HOTKEY", 2).unwrap_or_else(|| HOTKEY_DEFAULT.to_string());
    parse_hotkey(&raw).unwrap_or_else(|| {
        eprintln!(
            "unparseable hotkey '{raw}' (examples: ctrl+alt+d, ctrl+shift+d, f9); using default"
        );
        parse_hotkey(HOTKEY_DEFAULT).expect("default hotkey parses")
    })
}

fn language() -> String {
    env_or_arg("DICTATE_LANG", 1).unwrap_or_else(|| LANG_DEFAULT.to_string())
}

/// Quiet window after the last final before we consider the engine settled.
fn settle_ms() -> u64 {
    std::env::var("DICTATE_SETTLE_MS")
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .filter(|ms| (20..=SETTLE_MAX_MS).contains(ms))
        .unwrap_or(SETTLE_DEFAULT_MS)
}

pub fn nemo_exe() -> PathBuf {
    if let Ok(p) = std::env::var("NEMO_SPEECH_EXE") {
        let p = PathBuf::from(p);
        if p.is_file() {
            return p;
        }
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let p = PathBuf::from(&local)
            .join("Programs")
            .join("NeMoSpeech")
            .join("bin")
            .join("nemo-speech.exe");
        if p.is_file() {
            return p;
        }
    }
    PathBuf::from("nemo-speech.exe")
}
