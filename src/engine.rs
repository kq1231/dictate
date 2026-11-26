//! The `nemo-speech` engine process: live streaming and one-shot WAV jobs.

use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use crate::console::ConsoleChild;
use crate::session::Shared;
use crate::text;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// A running `nemo-speech transcribe --live`, watched through its console.
pub struct LiveEngine {
    child: ConsoleChild,
}

impl LiveEngine {
    pub fn spawn(exe: &Path, lang: &str, shared: Arc<Shared>) -> std::io::Result<Self> {
        let line = format!("\"{}\" transcribe --live -l {}", exe.display(), lang);
        let target = Arc::clone(&shared);
        let child = ConsoleChild::spawn(&line, move |event| target.on_event(event))?;
        Ok(LiveEngine { child })
    }

    pub fn try_wait(&mut self) -> std::io::Result<Option<i32>> {
        self.child.try_wait()
    }

    pub fn kill(self) {}
}

/// Full, authoritative transcript of a finished recording.
pub fn transcribe_wav(exe: &Path, wav: &Path, lang: &str) -> Option<String> {
    let mut cmd = Command::new(exe);
    cmd.arg("transcribe")
        .arg(wav)
        .args(["-l", lang, "--quiet"])
        .env("NO_COLOR", "1")
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().ok()?;
    let stdout = child.stdout.take();
    let reader = thread::spawn(move || {
        let mut out = Vec::new();
        if let Some(mut s) = stdout {
            let _ = s.read_to_end(&mut out);
        }
        out
    });
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() < Duration::from_secs(180) => {
                thread::sleep(Duration::from_millis(100));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let out = reader.join().unwrap_or_default();
    let text = String::from_utf8_lossy(&out);
    let text = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('['))
        .collect::<Vec<_>>()
        .join(" ");
    let text = text::clean_text(&text).trim().to_string();
    (!text.is_empty()).then_some(text)
}
