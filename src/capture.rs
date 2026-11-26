//! Microphone capture (WASAPI -> 16 kHz mono s16) and WAV writing.
//!
//! dictate records the mic itself from the instant the hotkey is pressed, so
//! the full session audio is available for a complete re-transcription.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use windows::core::GUID;
use windows::Win32::Media::Audio::{
    eCapture, eConsole, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator,
    AUDCLNT_SHAREMODE_SHARED, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED,
};

pub const TARGET_RATE: u32 = 16000;

const CLSID_MMDEVICE_ENUMERATOR: GUID = GUID::from_u128(0xBCDE_0395_E52F_467C_8E3D_C457_9291_692E);
const GUID_SUBFORMAT_FLOAT: GUID = GUID::from_u128(0x0000_0003_0000_0010_8000_00AA_0038_9B71);
const GUID_SUBFORMAT_PCM: GUID = GUID::from_u128(0x0000_0001_0000_0010_8000_00AA_0038_9B71);

/// Shared 16 kHz mono sample buffer.
#[derive(Default)]
pub struct Pcm {
    buf: Mutex<Vec<i16>>,
}

impl Pcm {
    pub fn samples(&self) -> Vec<i16> {
        self.buf.lock().unwrap().clone()
    }
}

/// Capture the default microphone on a background thread until `stop` is set.
pub fn start(stop: Arc<AtomicBool>) -> Arc<Pcm> {
    let pcm = Arc::new(Pcm::default());
    let target = Arc::clone(&pcm);
    thread::spawn(move || {
        if let Err(e) = run_capture(&target, &stop) {
            eprintln!("[warn] mic capture unavailable: {e} (live transcript only)");
        }
    });
    pcm
}

/// Device mix format narrowed to what this module can decode.
struct MixFormat {
    rate: u32,
    channels: usize,
    bytes_per_sample: usize,
    is_float: bool,
}

unsafe fn read_mix_format(fmt: *const WAVEFORMATEX) -> Result<MixFormat, String> {
    let tag = std::ptr::addr_of!((*fmt).wFormatTag).read_unaligned();
    let bits = std::ptr::addr_of!((*fmt).wBitsPerSample).read_unaligned();
    let rate = std::ptr::addr_of!((*fmt).nSamplesPerSec).read_unaligned();
    let channels = std::ptr::addr_of!((*fmt).nChannels).read_unaligned() as usize;
    let is_float = match tag {
        0x0003 => true,
        0x0001 => false,
        0xFFFE => {
            let sub = std::ptr::addr_of!((*fmt.cast::<WAVEFORMATEXTENSIBLE>()).SubFormat)
                .read_unaligned();
            if sub == GUID_SUBFORMAT_FLOAT {
                true
            } else if sub == GUID_SUBFORMAT_PCM {
                false
            } else {
                return Err(format!("unsupported mix format ({rate} Hz, {channels} ch)"));
            }
        }
        _ => return Err(format!("unsupported mix format (tag {tag:#06x})")),
    };
    let bits_ok = if is_float { bits == 32 } else { bits == 16 };
    if !bits_ok || channels == 0 {
        return Err(format!(
            "unsupported mix format ({rate} Hz, {channels} ch, {bits} bits)"
        ));
    }
    Ok(MixFormat {
        rate,
        channels,
        bytes_per_sample: (bits / 8) as usize,
        is_float,
    })
}

/// Linear resampler from the device rate to TARGET_RATE.
struct Resampler {
    step: f64,
    pos: f64,
    last: f32,
}

impl Resampler {
    fn new(input_rate: u32) -> Self {
        Resampler {
            step: input_rate as f64 / TARGET_RATE as f64,
            pos: 0.0,
            last: 0.0,
        }
    }

    fn push(&mut self, x: f32, out: &mut Vec<i16>) {
        while self.pos < 1.0 {
            let s = self.last + (x - self.last) * self.pos as f32;
            out.push((s.clamp(-1.0, 1.0) * 32767.0) as i16);
            self.pos += self.step;
        }
        self.pos -= 1.0;
        self.last = x;
    }
}

fn to_mono(frame: &[u8], fmt: &MixFormat) -> f32 {
    let sum: f32 = frame
        .chunks_exact(fmt.bytes_per_sample)
        .map(|c| {
            if fmt.is_float {
                f32::from_le_bytes([c[0], c[1], c[2], c[3]])
            } else {
                i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0
            }
        })
        .sum();
    sum / fmt.channels as f32
}

fn run_capture(pcm: &Pcm, stop: &AtomicBool) -> Result<(), String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&CLSID_MMDEVICE_ENUMERATOR, None, CLSCTX_ALL)
                .map_err(|e| format!("CoCreateInstance: {e}"))?;
        let device = enumerator
            .GetDefaultAudioEndpoint(eCapture, eConsole)
            .map_err(|e| format!("no capture device: {e}"))?;
        let client: IAudioClient = device
            .Activate(CLSCTX_ALL, None)
            .map_err(|e| format!("activate audio client: {e}"))?;
        let fmt = client
            .GetMixFormat()
            .map_err(|e| format!("mix format: {e}"))?;
        let format = read_mix_format(fmt);
        let init = client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 2_000_000, 0, fmt, None);
        CoTaskMemFree(Some(fmt.cast()));
        let format = format?;
        init.map_err(|e| format!("audio client init: {e}"))?;

        let capture: IAudioCaptureClient = client
            .GetService()
            .map_err(|e| format!("capture client: {e}"))?;
        client.Start().map_err(|e| format!("audio start: {e}"))?;
        let result = capture_loop(pcm, stop, &capture, &format);
        let _ = client.Stop();
        result
    }
}

fn capture_loop(
    pcm: &Pcm,
    stop: &AtomicBool,
    capture: &IAudioCaptureClient,
    format: &MixFormat,
) -> Result<(), String> {
    unsafe {
        let mut resampler = Resampler::new(format.rate);
        let frame_bytes = format.channels * format.bytes_per_sample;
        while !stop.load(Ordering::SeqCst) {
            let mut packets = capture.GetNextPacketSize().unwrap_or(0);
            while packets > 0 {
                let mut data: *mut u8 = std::ptr::null_mut();
                let mut frames = 0u32;
                let mut flags = 0u32;
                if capture
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, None)
                    .is_err()
                {
                    return Err("capture buffer lost".to_string());
                }
                if frames > 0 && !data.is_null() {
                    let raw = std::slice::from_raw_parts(data, frames as usize * frame_bytes);
                    let mut out = Vec::with_capacity(frames as usize + 16);
                    for frame in raw.chunks_exact(frame_bytes) {
                        resampler.push(to_mono(frame, format), &mut out);
                    }
                    pcm.buf.lock().unwrap().extend_from_slice(&out);
                }
                let _ = capture.ReleaseBuffer(frames);
                packets = capture.GetNextPacketSize().unwrap_or(0);
            }
            if !stop.load(Ordering::SeqCst) {
                thread::sleep(Duration::from_millis(8));
            }
        }
        Ok(())
    }
}

/// Write 16 kHz mono PCM16 with a 44-byte RIFF header.
pub fn write_wav(path: &Path, pcm: &[i16]) -> std::io::Result<()> {
    use std::io::Write;
    let data_len = (pcm.len() * 2) as u32;
    let mut h = Vec::with_capacity(44 + data_len as usize);
    h.extend_from_slice(b"RIFF");
    h.extend_from_slice(&(36 + data_len).to_le_bytes());
    h.extend_from_slice(b"WAVEfmt ");
    h.extend_from_slice(&16u32.to_le_bytes());
    h.extend_from_slice(&1u16.to_le_bytes());
    h.extend_from_slice(&1u16.to_le_bytes());
    h.extend_from_slice(&TARGET_RATE.to_le_bytes());
    h.extend_from_slice(&(TARGET_RATE * 2).to_le_bytes());
    h.extend_from_slice(&2u16.to_le_bytes());
    h.extend_from_slice(&16u16.to_le_bytes());
    h.extend_from_slice(b"data");
    h.extend_from_slice(&data_len.to_le_bytes());
    let mut f = std::fs::File::create(path)?;
    f.write_all(&h)?;
    for s in pcm {
        f.write_all(&s.to_le_bytes())?;
    }
    f.flush()
}
