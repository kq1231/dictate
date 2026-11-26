//! Hidden-console child process whose screen buffer is read as an event stream.
//!
//! nemo-speech prints interim partials only when stderr is a terminal, and its
//! terminal renderer rewrites lines in place, so nothing can be piped. The
//! engine is therefore started with its own hidden console and this module
//! polls that console's screen buffer, turning changed rows into events.

use std::fs::OpenOptions;
use std::os::windows::io::AsRawHandle;
#[cfg(test)]
use std::sync::mpsc;
const CP_UTF8: u32 = 65001;
use std::thread;
use std::time::Duration;

use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_TIMEOUT};
use windows::Win32::System::Console::{
    AttachConsole, FreeConsole, GetConsoleScreenBufferInfo, ReadConsoleOutputCharacterW,
    SetConsoleCP, SetConsoleOutputCP, CONSOLE_SCREEN_BUFFER_INFO, COORD,
};
use windows::Win32::System::Threading::STARTF_USESHOWWINDOW;
use windows::Win32::System::Threading::{
    CreateProcessW, GetExitCodeProcess, TerminateProcess, WaitForSingleObject, CREATE_NEW_CONSOLE,
    CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT, PROCESS_INFORMATION, STARTUPINFOEXW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

const POLL: Duration = Duration::from_millis(25);
const ROWS_BACK: i16 = 80;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The engine announced the microphone is open.
    Ready,
    /// Interim hypothesis for the utterance in flight.
    Partial(String),
    /// A finalized utterance.
    Final(String),
}

/// A child process with a private hidden console.
pub struct ConsoleChild {
    process: HANDLE,
}

impl ConsoleChild {
    /// `command_line` is passed to CreateProcessW verbatim.
    pub fn spawn(
        command_line: &str,
        on_event: impl FnMut(Event) + Send + 'static,
    ) -> std::io::Result<Self> {
        unsafe {
            let mut startup = STARTUPINFOEXW::default();
            startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
            startup.StartupInfo.dwFlags = STARTF_USESHOWWINDOW;
            startup.StartupInfo.wShowWindow = SW_HIDE.0 as u16;
            let mut cmdline: Vec<u16> = command_line.encode_utf16().chain(Some(0)).collect();
            let env = environment_block();
            let mut pi = PROCESS_INFORMATION::default();
            CreateProcessW(
                PCWSTR::null(),
                PWSTR(cmdline.as_mut_ptr()),
                None,
                None,
                false,
                CREATE_NEW_CONSOLE | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT,
                Some(env.as_ptr().cast()),
                PCWSTR::null(),
                &startup.StartupInfo,
                &mut pi,
            )
            .map_err(std::io::Error::other)?;
            CloseHandle(pi.hThread)?;
            let pid = pi.dwProcessId;
            let process = pi.hProcess;
            thread::spawn(move || watch_console(pid, on_event));
            Ok(ConsoleChild { process })
        }
    }

    pub fn try_wait(&mut self) -> std::io::Result<Option<i32>> {
        if unsafe { WaitForSingleObject(self.process, 0) } == WAIT_TIMEOUT {
            return Ok(None);
        }
        let mut code = 0u32;
        unsafe { GetExitCodeProcess(self.process, &mut code) }.map_err(std::io::Error::other)?;
        Ok(Some(code as i32))
    }

    pub fn kill(&mut self) -> std::io::Result<()> {
        unsafe { TerminateProcess(self.process, 1) }.map_err(std::io::Error::other)
    }
}

impl Drop for ConsoleChild {
    fn drop(&mut self) {
        let _ = self.kill();
        unsafe {
            let _ = CloseHandle(self.process);
        }
    }
}

/// `KEY=VALUE\0...\0` block for CreateProcessW.
fn environment_block() -> Vec<u16> {
    let mut block: Vec<u16> = Vec::new();
    for (k, v) in std::env::vars_os() {
        if k.to_string_lossy().eq_ignore_ascii_case("NO_COLOR") {
            continue;
        }
        block.extend(k.encode_wide());
        block.push(b'=' as u16);
        block.extend(v.encode_wide());
        block.push(0);
    }
    block.extend("NO_COLOR=1\0".encode_utf16());
    block.push(0);
    block
}

/// Attach to the child's console and report row changes until it is gone.
fn watch_console(pid: u32, mut on_event: impl FnMut(Event)) {
    // A process has at most one console: leave ours (the launching terminal)
    // before joining the child's.
    unsafe {
        let _ = FreeConsole();
    }
    let mut attached = false;
    for _ in 0..200 {
        let err = unsafe { AttachConsole(pid) };
        if err.is_ok() {
            attached = true;
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }
    if !attached {
        return;
    }
    let screen = OpenOptions::new().read(true).share_mode(3).open("CONOUT$");
    // The engine writes UTF-8; the console must decode it as such or every
    // non-ASCII character is mangled before we can read it.
    unsafe {
        let _ = SetConsoleOutputCP(CP_UTF8);
        let _ = SetConsoleCP(CP_UTF8);
    }
    if let Ok(screen) = screen {
        let mut parser = ScreenParser::default();
        loop {
            let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
            if unsafe { GetConsoleScreenBufferInfo(HANDLE(screen.as_raw_handle()), &mut info) }
                .is_err()
            {
                break;
            }
            let rows = read_rows(&screen, info);
            for event in parser.feed(&rows) {
                on_event(event);
            }
            thread::sleep(POLL);
        }
    }
}

fn read_rows(screen: &std::fs::File, info: CONSOLE_SCREEN_BUFFER_INFO) -> Vec<String> {
    let handle = HANDLE(screen.as_raw_handle());
    let first = (info.dwCursorPosition.Y - ROWS_BACK).max(0);
    let width = info.dwSize.X.max(1) as u32;
    let mut rows = Vec::new();
    for y in first..=info.dwCursorPosition.Y {
        let mut buf = vec![0u16; width as usize];
        let mut read = 0u32;
        let ok = unsafe {
            ReadConsoleOutputCharacterW(handle, &mut buf, COORD { X: 0, Y: y }, &mut read)
        };
        let text = if ok.is_ok() {
            String::from_utf16_lossy(&buf[..read as usize])
        } else {
            String::new()
        };
        rows.push(text.trim_end().to_string());
    }
    rows
}

/// Turns screen snapshots into semantic events.
///
/// The renderer writes a final as a `Final  m:ss.s - m:ss.s` header followed
/// by indented text rows; the partial is a `  > text` row at the cursor.
/// Finals are keyed by their header timestamp so screen scrolls and in-place
/// redraws are not reported twice.
#[derive(Default)]
struct ScreenParser {
    ready: bool,
    seen_finals: Vec<String>,
    last_partial: String,
}

impl ScreenParser {
    fn feed(&mut self, rows: &[String]) -> Vec<Event> {
        let mut events = Vec::new();
        let mut i = 0;
        while i < rows.len() {
            if !self.ready && rows[i].trim_start().starts_with("LIVE") {
                self.ready = true;
                events.push(Event::Ready);
            }
            if let Some(time) = header_time(&rows[i]) {
                let mut text = Vec::new();
                let mut j = i + 1;
                while j < rows.len() && rows[j].starts_with("  ") && !rows[j].trim().is_empty() {
                    text.push(rows[j].trim().to_string());
                    j += 1;
                }
                let text = text.join(" ");
                if !text.is_empty() && !self.seen_finals.contains(&time) {
                    self.seen_finals.push(time);
                    events.push(Event::Final(text));
                }
                i = j;
                continue;
            }
            i += 1;
        }
        let cursor_row = rows.iter().rev().find(|r| !r.trim().is_empty());
        if let Some(text) = cursor_row.and_then(|r| r.trim_start().strip_prefix("> ")) {
            let text = text.trim();
            if !text.is_empty() && text != self.last_partial {
                self.last_partial = text.to_string();
                events.push(Event::Partial(text.to_string()));
            }
        }
        events
    }
}

/// End timestamp of a final header row, e.g. `Final      0:01.2 - 0:03.4`.
fn header_time(row: &str) -> Option<String> {
    let rest = row.trim_start().strip_prefix("Final")?;
    let (_, time) = rest.split_once(" - ")?;
    let time = time.trim();
    (!time.is_empty()).then(|| time.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_header_partial_and_final() {
        let mut p = ScreenParser::default();
        assert_eq!(
            p.feed(&rows(&[
                "",
                "  LIVE  Mic",
                "  48 kHz microphone - Ctrl-C to stop",
                ""
            ])),
            vec![Event::Ready]
        );
        assert_eq!(
            p.feed(&rows(&["", "  LIVE  Mic", "  > hello wor"])),
            vec![Event::Partial("hello wor".into())]
        );
        let final_screen = rows(&["", "Final      0:01.2 - 0:03.4", "  hello world"]);
        assert_eq!(
            p.feed(&final_screen),
            vec![Event::Final("hello world".into())]
        );
        assert_eq!(p.feed(&final_screen), Vec::<Event>::new());
    }

    #[test]
    #[ignore]
    fn reads_a_hidden_console() {
        let (tx, rx) = mpsc::channel();
        let script = "echo.& echo   LIVE  Mic& echo   ^> hello wor& ping -n 2 127.0.0.1 >nul& echo.& echo Final      0:01.2 - 0:03.4& echo   hello world& ping -n 4 127.0.0.1 >nul";
        let mut child = ConsoleChild::spawn(&format!("cmd /c \"{script}\""), move |e| {
            let _ = tx.send(e);
        })
        .unwrap();
        let mut got = Vec::new();
        while child.try_wait().unwrap().is_none() {
            if let Ok(e) = rx.recv_timeout(Duration::from_millis(100)) {
                got.push(e);
            }
        }
        assert_eq!(
            got,
            vec![
                Event::Ready,
                Event::Partial("hello wor".into()),
                Event::Final("hello world".into())
            ]
        );
    }
}
