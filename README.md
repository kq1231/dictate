# dictate

Global-hotkey dictation overlay for Windows, backed by
[NeMo-Speech.cpp](https://github.com/NVIDIA/NeMo-Speech.cpp) live streaming.

Press the hotkey (default `Ctrl+Alt+D`) anywhere: a small always-on-top
window (never focus-stealing) appears at the bottom of the screen showing
the live transcript while you speak. Press it again (or left-click the
tray icon) to stop; the final transcript is put on the clipboard and
pasted with `Ctrl+V` into the app that had focus. Right-click the tray
icon to start/stop or quit.

## Installation

See [INSTALL.md](INSTALL.md). Short version:

```powershell
# 1. Build (Rust + MinGW, see INSTALL.md for toolchain details)
cargo build --release

# 2. Install the nemo-speech engine
irm https://github.com/NVIDIA/NeMo-Speech.cpp/raw/main/scripts/install.ps1 | iex

# 3. Download the model (see progress; ~700 MB)
nemo-speech pull nemotron-3.5
```

## Configuration

| Setting  | Env var           | CLI arg        | Default       |
| -------- | ----------------- | -------------- | ------------- |
| Language | `DICTATE_LANG`    | first argument | `auto`        |
| Hotkey   | `DICTATE_HOTKEY`  | second arg     | `ctrl+alt+d`  |
| Settle   | `DICTATE_SETTLE_MS` | —            | `120` ms      |

Hotkey examples: `ctrl+shift+d`, `f9`, `alt+f2`, `win+d`. A bare letter
or digit is rejected (it would fire on normal typing).

The engine binary is resolved as: `NEMO_SPEECH_EXE` env var, then
`%LOCALAPPDATA%\Programs\NeMoSpeech\bin\nemo-speech.exe`, then `nemo-speech.exe`
on `PATH`.

`DICTATE_SETTLE_MS` is the quiet window that ends a session (20–2000 ms).
