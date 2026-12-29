# dictate

Press a hotkey anywhere in Windows, speak, and press it again. Your words land in the app you were using.

While you talk, a small window at the bottom of the screen shows the transcript live. It never takes focus, so your cursor stays where it was. Speech recognition runs on your own machine through [NeMo-Speech.cpp](https://github.com/NVIDIA/NeMo-Speech.cpp), so your voice isn't sent to a transcription service.

It is written in Rust, and its only direct dependency is the `windows` crate.

## Using it

1. Press `Ctrl+Alt+D` and start speaking.
2. Press it again, or left-click the tray icon, to stop.
3. dictate pastes the text into the focused app, then puts your old clipboard text back.

Right-click the tray icon to start, stop or quit.

## Install

[INSTALL.md](INSTALL.md) covers a fresh Windows machine from start to finish, including the pitfalls that cost me real time. If you already have Rust and MinGW:

```powershell
cargo build --release
irm https://github.com/NVIDIA/NeMo-Speech.cpp/raw/main/scripts/install.ps1 | iex
nemo-speech pull nemotron-3.5
```

The last command downloads a speech model of about 700 MB.

## Settings

| Setting | Environment variable | Argument | Default |
| :-- | :-- | :-- | :-- |
| Language | `DICTATE_LANG` | first | `auto` |
| Hotkey | `DICTATE_HOTKEY` | second | `ctrl+alt+d` |
| Quiet time that ends a session, 20 to 2000 ms | `DICTATE_SETTLE_MS` | none | `120` |

Hotkeys such as `ctrl+shift+d`, `f9` and `alt+f2` work. A bare letter or digit is rejected, because it would fire while you type.

dictate looks for the speech engine in `NEMO_SPEECH_EXE`, then in `%LOCALAPPDATA%\Programs\NeMoSpeech\bin`, then on your `PATH`.

## How it works

- **Live text from a program that won't pipe it.** The engine only prints partial results to a real terminal, and it rewrites lines in place. dictate gives it a hidden console and reads that console's screen buffer (`console.rs`).
- **A recording as a safety net.** dictate records the microphone itself from the moment you press the hotkey. If the live engine returns nothing, it transcribes the whole recording instead (`session.rs`).
- **A hotkey other apps can't swallow.** It uses a low-level keyboard hook, with `RegisterHotKey` as the fallback (`hotkey.rs`).
