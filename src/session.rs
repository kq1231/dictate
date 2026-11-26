//! Dictation session: shared engine state and the stop/settle state machine.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::console::Event;

use crate::capture::{self, Pcm};
use crate::clipboard;
use crate::config::nemo_exe;
use crate::engine::{self, LiveEngine};
use crate::text;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    Idle,
    Starting,
    Recording,
    Transcribing,
}

struct State {
    phase: Phase,
    finals: Vec<String>,
    partial: String,
    /// A partial arrived that no final has accounted for yet.
    pending_partial: bool,
}

/// State shared between the engine reader thread, the session thread and the UI.
pub struct Shared {
    state: Mutex<State>,
    /// Bumped on every transcript change; lets the UI skip redundant repaints.
    revision: AtomicU64,
}

/// Read-only view for the UI.
pub struct Snapshot {
    pub phase: Phase,
    pub finals: Vec<String>,
    pub partial: String,
    pub revision: u64,
}

impl Default for Shared {
    fn default() -> Self {
        Shared {
            state: Mutex::new(State {
                phase: Phase::Idle,
                finals: Vec::new(),
                partial: String::new(),
                pending_partial: false,
            }),
            revision: AtomicU64::new(0),
        }
    }
}

impl Shared {
    pub fn begin(&self) {
        let mut s = self.state.lock().unwrap();
        s.phase = Phase::Starting;
        s.finals.clear();
        s.partial.clear();
        s.pending_partial = false;
        self.bump();
    }

    pub fn snapshot(&self) -> Snapshot {
        let s = self.state.lock().unwrap();
        Snapshot {
            phase: s.phase,
            finals: s.finals.clone(),
            partial: s.partial.clone(),
            revision: self.revision.load(Ordering::SeqCst),
        }
    }

    /// Text to paste: finalized utterances as flowing text.
    pub fn transcript(&self) -> String {
        self.state
            .lock()
            .unwrap()
            .finals
            .join(" ")
            .trim()
            .to_string()
    }

    fn final_count(&self) -> usize {
        self.state.lock().unwrap().finals.len()
    }

    fn pending_partial(&self) -> bool {
        self.state.lock().unwrap().pending_partial
    }

    pub fn on_event(&self, event: Event) {
        let mut s = self.state.lock().unwrap();
        match event {
            Event::Final(t) => {
                let t = text::clean_text(t.trim()).trim().to_string();
                if t.is_empty() {
                    return;
                }
                s.finals.push(t);
                s.partial.clear();
                s.pending_partial = false;
            }
            Event::Partial(t) => {
                s.partial = t;
                s.pending_partial = true;
            }
            Event::Ready => {
                if s.phase == Phase::Starting {
                    s.phase = Phase::Recording;
                } else {
                    return;
                }
            }
        }
        drop(s);
        self.bump();
    }

    pub fn set_phase(&self, phase: Phase) {
        self.state.lock().unwrap().phase = phase;
        self.bump();
    }

    fn bump(&self) {
        self.revision.fetch_add(1, Ordering::SeqCst);
    }
}

/// Decides when the live engine has nothing left to add after stop.
///
/// * a final arrived since stop, then nothing for `settle` -> done
/// * nothing arrived at all for `settle` -> done (already finalized)
/// * a partial is still unfinalized -> keep waiting for its final, up to `max`
pub struct Settle {
    settle: Duration,
    max: Duration,
    started: Option<Instant>,
    seen: usize,
    last_new: Option<Instant>,
}

impl Settle {
    pub fn new(settle: Duration, max: Duration) -> Self {
        Settle {
            settle,
            max,
            started: None,
            seen: 0,
            last_new: None,
        }
    }

    pub fn start(&mut self, now: Instant, finals: usize) {
        self.started = Some(now);
        self.seen = finals;
    }

    /// Returns true when the engine may be killed.
    pub fn is_done(&mut self, now: Instant, finals: usize, pending_partial: bool) -> bool {
        let Some(started) = self.started else {
            return true;
        };
        if finals > self.seen {
            self.seen = finals;
            self.last_new = Some(now);
            return false;
        }
        if now.duration_since(started) >= self.max {
            return true;
        }
        match self.last_new {
            Some(t) => now.duration_since(t) >= self.settle,
            None => !pending_partial && now.duration_since(started) >= self.settle,
        }
    }
}

pub struct SessionConfig {
    pub lang: String,
    pub settle: Duration,
    pub hk_display: String,
}

/// Stop signal for the running session.
pub type StopFlag = Arc<AtomicBool>;

/// Start a session on a background thread. `stop` is signalled to end it.
pub fn start(shared: Arc<Shared>, stop: StopFlag, cfg: SessionConfig, rescue: bool) {
    thread::spawn(move || run(shared, stop, cfg, rescue));
}

fn run(shared: Arc<Shared>, stop: StopFlag, cfg: SessionConfig, rescue: bool) {
    let cap_stop = Arc::new(AtomicBool::new(false));
    let pcm = if rescue {
        Some(capture::start(Arc::clone(&cap_stop)))
    } else {
        None
    };

    let mut engine = match LiveEngine::spawn(&nemo_exe(), &cfg.lang, Arc::clone(&shared)) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("[error] launch nemo-speech: {e}");
            cap_stop.store(true, Ordering::SeqCst);
            shared.set_phase(Phase::Idle);
            return;
        }
    };
    println!("[recording]  speak now, {} to stop", cfg.hk_display);

    let mut exited_early = false;
    while !stop.load(Ordering::SeqCst) {
        match engine.try_wait() {
            Ok(Some(_)) => {
                exited_early = true;
                break;
            }
            Ok(None) => thread::sleep(Duration::from_millis(40)),
            Err(_) => {
                exited_early = true;
                break;
            }
        }
    }
    if exited_early {
        eprintln!("[warn] nemo-speech exited early (check engine/model setup)");
    }

    shared.set_phase(Phase::Transcribing);
    let mut settle = Settle::new(
        cfg.settle,
        Duration::from_millis(crate::config::SETTLE_MAX_MS),
    );
    settle.start(Instant::now(), shared.final_count());
    let exited = 'wait: loop {
        let exited = matches!(engine.try_wait(), Ok(Some(_)));
        let done = settle.is_done(
            Instant::now(),
            shared.final_count(),
            shared.pending_partial(),
        );
        if exited || done {
            break 'wait exited;
        }
        thread::sleep(Duration::from_millis(10));
    };
    let _ = exited;
    engine.kill();

    cap_stop.store(true, Ordering::SeqCst);
    if pcm.is_some() {
        thread::sleep(Duration::from_millis(60));
    }

    let live = shared.transcript();
    let text = if !live.is_empty() {
        live
    } else if let Some(pcm) = &pcm {
        rescue_transcribe(pcm, &cfg.lang)
    } else {
        String::new()
    };

    shared.set_phase(Phase::Idle);
    if text.is_empty() {
        println!("[empty] nothing recognised");
    } else {
        clipboard::paste_text(&text);
        println!("[pasted] {text}");
    }
}

/// The live engine produced nothing; transcribe the whole recording instead.
fn rescue_transcribe(pcm: &Pcm, lang: &str) -> String {
    let samples = pcm.samples();
    if samples.len() as u32 <= capture::TARGET_RATE / 2 {
        return String::new();
    }
    let wav: PathBuf = std::env::temp_dir().join(format!("dictate-{}.wav", std::process::id()));
    let secs = samples.len() as f32 / capture::TARGET_RATE as f32;
    let text = match capture::write_wav(&wav, &samples) {
        Ok(()) => {
            println!("[transcribe] rescuing {:.1}s recording…", secs);
            let text = engine::transcribe_wav(&nemo_exe(), &wav, lang);
            if text.is_none() {
                eprintln!("[warn] recording transcribe failed");
            }
            text
        }
        Err(e) => {
            eprintln!("[warn] wav write failed: {e}");
            None
        }
    };
    let _ = std::fs::remove_file(&wav);
    text.unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn watcher() -> (Settle, Instant) {
        let mut s = Settle::new(Duration::from_millis(100), Duration::from_millis(2000));
        let t0 = Instant::now();
        s.start(t0, 3);
        (s, t0)
    }

    #[test]
    fn quiet_engine_settles_after_grace() {
        let (mut s, t0) = watcher();
        assert!(!s.is_done(t0 + Duration::from_millis(50), 3, false));
        assert!(s.is_done(t0 + Duration::from_millis(100), 3, false));
    }

    #[test]
    fn new_final_restarts_debounce() {
        let (mut s, t0) = watcher();
        assert!(!s.is_done(t0 + Duration::from_millis(80), 4, false));
        assert!(!s.is_done(t0 + Duration::from_millis(150), 4, false));
        assert!(s.is_done(t0 + Duration::from_millis(180), 4, false));
    }

    #[test]
    fn unfinalized_partial_waits_for_final_or_cap() {
        let (mut s, t0) = watcher();
        assert!(!s.is_done(t0 + Duration::from_millis(500), 3, true));
        assert!(!s.is_done(t0 + Duration::from_millis(1500), 3, true));
        assert!(s.is_done(t0 + Duration::from_millis(2100), 3, true));
    }
}
