# Installing and building dictate

Everything needed for a fresh Windows machine. Read the "Known pitfalls"
notes — they are easy to miss and each one cost real time.

## 1. Rust toolchain

Install rustup (via winget or <https://rustup.rs>):

```powershell
winget install --id Rustlang.Rustup -e --silent
```

**Pitfall — use the GNU-hosted toolchain unless MSVC Build Tools are installed.**
The default `stable` toolchain targets `x86_64-pc-windows-msvc`, which
requires Visual Studio Build Tools with the "C++ build tools" workload
(a multi-GB download). If Build Tools are absent, `link.exe` fails or,
worse, Git Bash's coreutils `link` command gets picked up and fails with
`link: extra operand '<object file>'`.

With MinGW available (see step 2), install the GNU-hosted toolchain and
make it the default:

```powershell
rustup default stable-x86_64-pc-windows-gnu
```

This installs both the host toolchain and the matching
`x86_64-pc-windows-gnu` target, so `cargo build --release` works without
any `--target` flag.

## 2. MinGW (linker)

A WinLibs MinGW64 toolchain is used as the linker. If it was installed
via winget (`BrechtSanders.WinLibs.POSIX.UCRT`), the package lives under
`%LOCALAPPDATA%\Microsoft\WinGet\Packages\...` — **a path containing the
username's space**.

**Pitfall — GCC resolves its own prefix through the real path.** When the
MinGW install path contains a space, `ld.exe` fails with:

```
cannot find C:/Users/<First> : No such file or directory
cannot find Ullah/.../default-manifest.o
```

Creating a junction (`mklink /J`) does **not** help: GCC dereferences
junctions back to the spaced path. Make a **real copy** at a space-free
location instead:

```powershell
robocopy 'C:\Users\<You>\AppData\Local\Microsoft\WinGet\Packages\BrechtSanders.WinLibs.POSIX.UCRT_Microsoft.Winget.Source_8wekyb3d8bbwe\mingw64' 'C:\mingw64' /E /MT:16
```

Then put `C:\mingw64\bin` on `PATH` (ahead of the winget copy).

**Pitfall — Git Bash hijacks `link.exe`.** Git Bash ships a coreutils
`link` on its `PATH`. It shadows MSVC's `link.exe`, so any build attempt
with the MSVC target fails with `link: extra operand ...`. The GNU
toolchain avoids this by calling `x86_64-w64-mingw32-gcc` instead.

## 3. Build

```bash
cargo build --release
```

Expected build time: ~1.5–2 minutes from clean (LTO is `fat`).
The binary lands at `target/release/dictate.exe`.

Deploy it to a stable location (the Startup shortcut must not point into
`target/`):

```powershell
$dir = "$env:LOCALAPPDATA\Programs\dictate"
New-Item -ItemType Directory -Force $dir | Out-Null
Copy-Item target\release\dictate.exe $dir\dictate.exe -Force
```

## 4. nemo-speech engine

Install NVIDIA's [NeMo-Speech.cpp](https://github.com/NVIDIA/NeMo-Speech.cpp)
prebuilt CLI:

```powershell
irm https://github.com/NVIDIA/NeMo-Speech.cpp/raw/main/scripts/install.ps1 | iex
```

It installs to `%LOCALAPPDATA%\Programs\NeMoSpeech\bin\nemo-speech.exe`
and adds it to the user `PATH` (open a new terminal afterwards). dictate
finds it there automatically; `NEMO_SPEECH_EXE` overrides the path.

## 5. Model

The model (~700 MB, Nemotron 3.5 ASR streaming 0.6B q8_0 GGUF) is
normally fetched automatically:

```powershell
nemo-speech pull nemotron-3.5
```

**Pitfall — `pull` can download 0 bytes and fail SHA-256 verification**
(`downloaded artifact failed size or SHA-256 verification ... actual
size unavailable`). This happened on a fresh machine where the internal
curl produced nothing; only a `.lock` file appeared under
`%LOCALAPPDATA%\NeMoSpeech\models`. Work around it by downloading
manually, then re-running `pull` so it verifies and fetches the remaining
(tokenizer etc.) files.

Manual download with visible progress:

```bash
MODEL_DIR="$LOCALAPPDATA/NeMoSpeech/models/nvidia/nemotron-3.5-asr-streaming-0.6b/1c8deaecc64b91f034d73e08dd8b64625eb3395d"
mkdir -p "$MODEL_DIR"
curl -L -o "$MODEL_DIR/nemotron-3.5-asr-streaming-0.6b.q8_0.gguf" \
  "https://huggingface.co/nvidia/nemotron-3.5-asr-streaming-0.6b/resolve/1c8deaecc64b91f034d73e08dd8b64625eb3395d/nemotron-3.5-asr-streaming-0.6b.q8_0.gguf"
```

**Pitfall — download the pinned revision, not `main`.** The tool pins a
specific revision; `resolve/main` can serve a newer file whose size and
SHA-256 differ and verification will fail. The pinned values at the time
of writing:

- Size: `741548352` bytes
- SHA-256: `a5c435f294eea8f88ce68dd27b8c3bfea7f777cb2fbba04fcd30eaa555f429ae`
- Revision: `1c8deaecc64b91f034d73e08dd8b64625eb3395d`

Verify after downloading:

```bash
sha256sum "$MODEL_DIR/nemotron-3.5-asr-streaming-0.6b.q8_0.gguf"
```

Then finish the install (fetches tokenizer files and re-verifies):

```powershell
nemo-speech pull nemotron-3.5
```

## 6. Run / autostart

```powershell
Start-Process "$env:LOCALAPPDATA\Programs\dictate\dictate.exe"
```

Launch at login: create `dictate.lnk` in the Startup folder
(`shell:startup`, `%APPDATA%\Microsoft\Windows\Start Menu\Programs\Startup`)
pointing at the deployed exe. PowerShell:

```powershell
$ws = New-Object -ComObject WScript.Shell
$sc = $ws.CreateShortcut([Environment]::GetFolderPath('Startup') + '\dictate.lnk')
$sc.TargetPath = "$env:LOCALAPPDATA\Programs\dictate\dictate.exe"
$sc.WorkingDirectory = "$env:LOCALAPPDATA\Programs\dictate"
$sc.Save()
```

## Checklist for a fresh machine

1. `winget install --id Rustlang.Rustup -e --silent`
2. `rustup default stable-x86_64-pc-windows-gnu`
3. Copy WinLibs MinGW to `C:\mingw64`, put `C:\mingw64\bin` on `PATH`
4. `cargo build --release`
5. Deploy exe to `%LOCALAPPDATA%\Programs\dictate`
6. Install NeMo-Speech.cpp via `install.ps1`
7. `nemo-speech pull nemotron-3.5` (manual curl fallback if it fails)
8. Startup shortcut in `shell:startup`
9. Press `Ctrl+Alt+D` and speak
