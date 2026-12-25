//! The clip sound: the built-in one, or one the user picked.
//!
//! It has to be heard the moment the key goes down, so nothing is loaded or opened at
//! that point: a waiting thread already holds the decoded sound and an audio stream
//! with its buffer filled, and only has to press "start". While it waits it uses no CPU.
//! Rewind's own sounds are never recorded (it only records other apps).

use anyhow::{anyhow, bail, Result};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::*;

use crate::config::Config;
use crate::util;

const BUILT_IN: &[u8] = include_bytes!("../assets/clip-sound.wav");
const RATE: u32 = 48_000;

/// The sound as stereo 16-bit samples at the chosen volume, and a counter that
/// tells the player it changed.
static SOUND: Mutex<(Vec<i16>, u64)> = Mutex::new((Vec::new(), 0));
static GO: AtomicIsize = AtomicIsize::new(0);
static ENABLED: AtomicBool = AtomicBool::new(true);
/// Clock times (100 ns) of the last trigger and of the first sample reaching the
/// audio engine, for the self-test.
static ASKED_AT: AtomicU64 = AtomicU64::new(0);
static STARTED_AT: AtomicU64 = AtomicU64::new(0);

fn dir() -> PathBuf {
    util::data_dir().join("sounds")
}

pub fn custom_path() -> PathBuf {
    dir().join("custom.wav")
}

/// Samples of a 48 kHz stereo 16-bit WAV file.
fn parse_wav(b: &[u8]) -> Option<Vec<i16>> {
    if b.len() < 12 || &b[..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        return None;
    }
    let (mut at, mut ok) = (12, false);
    while at + 8 <= b.len() {
        let size = u32::from_le_bytes(b[at + 4..at + 8].try_into().ok()?) as usize;
        let body = &b[at + 8..(at + 8).saturating_add(size).min(b.len())];
        match &b[at..at + 4] {
            b"fmt " if body.len() >= 16 => {
                let n = |i: usize| u16::from_le_bytes([body[i], body[i + 1]]);
                ok = n(2) == 2 && u32::from_le_bytes(body[4..8].try_into().ok()?) == RATE && n(14) == 16;
            }
            b"data" if ok => return Some(body.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect()),
            _ => {}
        }
        at += 8 + size + (size & 1);
    }
    None
}

/// Drop the silence at the start (MP3s have ~50 ms of it), which would be heard as lag.
fn trim_start(s: Vec<i16>) -> Vec<i16> {
    let peak = s.iter().map(|v| v.unsigned_abs()).max().unwrap_or(0);
    let gate = (peak / 100).max(30);
    let first = s.iter().position(|v| v.unsigned_abs() > gate).unwrap_or(0) / 2;
    // Keep 1 ms before it so the attack isn't cut.
    s[first.saturating_sub(RATE as usize / 1000) * 2..].to_vec()
}

/// Load the chosen sound at the chosen volume, ready to play.
pub fn prepare(cfg: &Config) {
    let custom = if cfg.custom_sound { std::fs::read(custom_path()).ok().and_then(|b| parse_wav(&b)) } else { None };
    let vol = cfg.sound_volume as f32 / 100.0;
    let samples = trim_start(custom.or_else(|| parse_wav(BUILT_IN)).unwrap_or_default());
    let mut s = SOUND.lock().unwrap();
    s.0 = samples.into_iter().map(|v| (v as f32 * vol) as i16).collect();
    s.1 += 1;
    drop(s);
    ENABLED.store(cfg.beep, Ordering::Relaxed);
    start_player();
    ring(RELOAD);
}

/// Use a sound file the user picked (any common format, first 5 seconds).
pub fn set_custom(src: &Path) -> Result<()> {
    let _ = std::fs::create_dir_all(dir());
    let tmp = dir().join("custom.tmp.wav");
    let ok = util::ffmpeg()
        .args(["-loglevel", "error", "-y", "-i"])
        .arg(src)
        .args(["-vn", "-t", "5", "-ar", "48000", "-ac", "2", "-c:a", "pcm_s16le"])
        .arg(&tmp)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !ok || std::fs::read(&tmp).ok().and_then(|b| parse_wav(&b)).is_none_or(|s| s.is_empty()) {
        let _ = std::fs::remove_file(&tmp);
        bail!("couldn't read that sound file");
    }
    std::fs::rename(&tmp, custom_path())?;
    Ok(())
}

const PLAY: usize = 0;
const RELOAD: usize = 1;
static RELOAD_EV: AtomicIsize = AtomicIsize::new(0);

fn ring(which: usize) {
    let h = if which == PLAY { &GO } else { &RELOAD_EV }.load(Ordering::Acquire);
    if h != 0 {
        unsafe {
            let _ = SetEvent(HANDLE(h as _));
        }
    }
}

/// Play now (if the clip sound is on). Returns immediately; safe to call from the
/// hotkey handler.
pub fn play() {
    if ENABLED.load(Ordering::Relaxed) {
        play_always();
    }
}

/// Play now, even if the clip sound is off (the Test button).
pub fn play_always() {
    ASKED_AT.store(util::qpc_hns(), Ordering::Release);
    ring(PLAY);
}

/// Milliseconds from the last trigger until its first sample was playing.
pub fn last_latency_ms() -> Option<f64> {
    let (a, s) = (ASKED_AT.load(Ordering::Acquire), STARTED_AT.load(Ordering::Acquire));
    (a != 0 && s > a).then(|| (s - a) as f64 / 1e4)
}

/// Was the last trigger too long ago to play something for it now? There may have been no
/// speakers in the meantime, and a sound out of nowhere only confuses.
fn late() -> bool {
    util::qpc_hns().saturating_sub(ASKED_AT.load(Ordering::Acquire)) > 20_000_000
}

fn start_player() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        unsafe {
            for slot in [&GO, &RELOAD_EV] {
                if let Ok(h) = CreateEventW(None, false, false, PCWSTR::null()) {
                    slot.store(h.0 as isize, Ordering::Release);
                }
            }
        }
        std::thread::spawn(|| unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
            // A trigger that found the stream broken is played on the next one.
            let mut again = false;
            loop {
                if let Err(e) = serve(&mut again) {
                    eprintln!("clip sound: {e}");
                    // No speakers right now. They may be back in a moment, or not for hours: a
                    // player like Spotify can have them to itself.
                    again &= !late();
                    let _ = WaitForSingleObject(HANDLE(RELOAD_EV.load(Ordering::Acquire) as _), if again { 100 } else { 3000 });
                }
            }
        });
    });
}

unsafe fn speakers(en: &IMMDeviceEnumerator) -> Result<IMMDevice> {
    // A test can't take away the real ones, so it says which others to use.
    #[cfg(feature = "live-ui")]
    if let Some(n) = std::env::var("REWIND_TEST_SPEAKERS").ok().and_then(|n| n.parse().ok()) {
        return Ok(en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?.Item(n)?);
    }
    Ok(en.GetDefaultAudioEndpoint(eRender, eConsole)?)
}

unsafe fn device_id(en: &IMMDeviceEnumerator) -> Result<String> {
    let p = speakers(en)?.GetId()?;
    let s = p.to_string().unwrap_or_default();
    CoTaskMemFree(Some(p.0 as _));
    Ok(s)
}

/// Hold one audio stream open on the default speakers and play on demand, until the
/// speakers or the sound change.
unsafe fn serve(again: &mut bool) -> Result<()> {
    let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let id = device_id(&en)?;
    let client: IAudioClient = speakers(&en)?.Activate(CLSCTX_ALL, None)?;
    let fmt = WAVEFORMATEX { wFormatTag: WAVE_FORMAT_PCM as u16, nChannels: 2, nSamplesPerSec: RATE, nAvgBytesPerSec: RATE * 4, nBlockAlign: 4, wBitsPerSample: 16, cbSize: 0 };
    let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 400_000, 0, &fmt, None)?; // 40 ms buffer
    let need = CreateEventW(None, false, false, PCWSTR::null())?;
    struct Close(HANDLE);
    impl Drop for Close {
        fn drop(&mut self) {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(self.0);
            }
        }
    }
    let _close = Close(need);
    client.SetEventHandle(need)?;
    let render: IAudioRenderClient = client.GetService()?;
    let clock: IAudioClock = client.GetService()?;
    let cap = client.GetBufferSize()?;
    let (sound, version) = SOUND.lock().unwrap().clone();
    let total = sound.len() / 2;

    // Copy up to `room` frames from position `at`; silence after the end.
    let fill = |at: usize, room: u32| -> Result<usize> {
        if room == 0 {
            return Ok(at);
        }
        let p = render.GetBuffer(room)? as *mut i16;
        let dst = std::slice::from_raw_parts_mut(p, room as usize * 2);
        let n = (total.saturating_sub(at)).min(room as usize);
        dst[..n * 2].copy_from_slice(&sound[at * 2..(at + n) * 2]);
        dst[n * 2..].fill(0);
        render.ReleaseBuffer(room, 0)?;
        Ok(at + n)
    };
    let mut at = fill(0, cap)?;
    let go = HANDLE(GO.load(Ordering::Acquire) as _);
    let reload = HANDLE(RELOAD_EV.load(Ordering::Acquire) as _);
    loop {
        if !std::mem::take(again) {
            let w = WaitForMultipleObjects(&[go, reload], false, 5000);
            if w.0 == WAIT_OBJECT_0.0 + 1 || SOUND.lock().unwrap().1 != version {
                *again = w == WAIT_OBJECT_0;
                return Ok(()); // new sound or volume
            }
            if w != WAIT_OBJECT_0 {
                if device_id(&en)? != id {
                    return Ok(()); // other speakers now
                }
                continue;
            }
        }
        if late() {
            continue;
        }
        if let Err(e) = client.Start() {
            *again = true;
            return Err(anyhow!("couldn't start: {e}"));
        }
        let mut stamped = false;
        loop {
            // More room, or pressed again: start over at once.
            let w = WaitForMultipleObjects(&[go, need], false, 200);
            if w == WAIT_OBJECT_0 {
                client.Stop()?;
                client.Reset()?;
                at = fill(0, cap)?;
                client.Start()?;
                stamped = false;
                continue;
            }
            let (mut pos, mut when) = (0u64, 0u64);
            if !stamped && clock.GetPosition(&mut pos, Some(&mut when)).is_ok() && pos > 0 {
                let played = pos as f64 / clock.GetFrequency()?.max(1) as f64;
                STARTED_AT.store(when.saturating_sub((played * 1e7) as u64), Ordering::Release);
                stamped = true;
            }
            let queued = client.GetCurrentPadding()?;
            if at >= total && queued == 0 {
                break;
            }
            if at < total {
                at = fill(at, cap - queued)?;
            }
        }
        std::thread::sleep(Duration::from_millis(30));
        client.Stop()?;
        client.Reset()?;
        at = fill(0, cap)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_sound_starts_at_once() {
        let raw = parse_wav(BUILT_IN).expect("built-in sound is 48 kHz stereo 16-bit");
        let cut = trim_start(raw.clone());
        assert!(raw.len() - cut.len() > RATE as usize / 25 * 2, "its 50 ms of leading silence is gone");
        let first = cut.iter().position(|v| v.unsigned_abs() > 200).unwrap() / 2;
        assert!(first < RATE as usize / 200, "sound begins within 5 ms, not {first} samples");
    }
}
