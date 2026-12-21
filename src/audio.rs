//! Audio capture into disk-backed rings.
//!
//! Sources:
//! - per-app capture (Windows "process loopback"): one app's sound, whichever
//!   output device it plays on (SteelSeries Sonar channels, headphones...)
//! - "everything except Rewind": the whole PC mix without Rewind's own sounds
//! - the default microphone
//!
//! Each ring is a temporary file of raw 16-bit PCM, so long buffers cost almost
//! no RAM. Every packet is stamped on the performance-counter clock, so all
//! tracks line up exactly with the video.

use std::fs::File;
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::core::{implement, Interface, IUnknown, HRESULT, PCWSTR};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

pub const RATE: u32 = 48_000;

pub struct AudioRing {
    pub channels: u16,
    inner: Mutex<Inner>,
}

struct Inner {
    file: File,
    cap: u64,            // capacity in frames
    origin: Option<u64>, // QPC time (100ns) of frame index 0
    written: u64,        // absolute index of the next frame to write
    valid_from: u64,     // frames before this index are silence
}

impl AudioRing {
    pub fn new(path: &Path, channels: u16, seconds: u64) -> std::io::Result<Self> {
        const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
        const FILE_ATTRIBUTE_TEMPORARY: u32 = 0x100;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
            .attributes(FILE_ATTRIBUTE_TEMPORARY)
            .open(path)?;
        Ok(Self {
            channels,
            inner: Mutex::new(Inner { file, cap: RATE as u64 * seconds, origin: None, written: 0, valid_from: 0 }),
        })
    }

    fn frame_bytes(&self) -> u64 {
        self.channels as u64 * 2
    }

    /// Write `frames` frames (or silence) at the ring's write position.
    fn put(&self, r: &mut Inner, samples: Option<&[i16]>, frames: u64) {
        static ZERO: [u8; 65536] = [0; 65536];
        let fb = self.frame_bytes();
        let bytes: &[u8] = match samples {
            Some(s) => unsafe { std::slice::from_raw_parts(s.as_ptr() as *const u8, s.len() * 2) },
            None => &[],
        };
        let mut done = 0u64;
        while done < frames {
            let slot = r.written % r.cap;
            let n = (frames - done).min(r.cap - slot).min(if samples.is_none() { ZERO.len() as u64 / fb } else { u64::MAX });
            let chunk = match samples {
                Some(_) => &bytes[(done * fb) as usize..((done + n) * fb) as usize],
                None => &ZERO[..(n * fb) as usize],
            };
            let _ = r.file.seek_write(chunk, slot * fb);
            r.written += n;
            done += n;
        }
    }

    /// Append one packet whose first frame was captured at `qpc` (100ns units).
    pub fn push(&self, qpc: u64, samples: Option<&[i16]>, frames: u32) {
        let mut r = self.inner.lock().unwrap();
        let origin = *r.origin.get_or_insert(qpc);
        let actual = ((qpc.saturating_sub(origin)) as u128 * RATE as u128 / 10_000_000) as u64;
        let diff = actual as i64 - r.written as i64;
        let tolerance = (RATE / 33) as i64; // ~30ms: ignore jitter and tiny clock drift
        if diff > r.cap as i64 {
            r.written = actual;
            r.valid_from = actual;
        } else if diff > tolerance {
            // Gap (nothing was playing): fill with silence.
            self.put(&mut r, None, diff as u64);
        } else if diff < -tolerance {
            r.written = actual;
            r.valid_from = r.valid_from.min(actual);
        }
        self.put(&mut r, samples, frames as u64);
    }

    /// Read `frames` frames starting at QPC time `start` (100ns). Missing audio is silence.
    pub fn read(&self, start: u64, frames: u64) -> Vec<i16> {
        let ch = self.channels as usize;
        let fb = self.frame_bytes();
        let r = self.inner.lock().unwrap();
        let mut out = vec![0i16; frames as usize * ch];
        let Some(origin) = r.origin else { return out };
        let first = ((start as i128 - origin as i128) * RATE as i128 / 10_000_000) as i64;
        let lo = (r.written.saturating_sub(r.cap)).max(r.valid_from) as i64;
        let hi = r.written as i64;
        let a = first.max(lo);
        let b = (first + frames as i64).min(hi);
        let mut idx = a;
        while idx < b {
            let slot = idx as u64 % r.cap;
            let n = ((b - idx) as u64).min(r.cap - slot);
            let off = (idx - first) as usize * ch;
            let dst = unsafe {
                std::slice::from_raw_parts_mut(out[off..off + n as usize * ch].as_mut_ptr() as *mut u8, n as usize * ch * 2)
            };
            let mut got = 0usize;
            while got < dst.len() {
                match r.file.seek_read(&mut dst[got..], slot * fb + got as u64) {
                    Ok(0) | Err(_) => break,
                    Ok(k) => got += k,
                }
            }
            idx += n as i64;
        }
        out
    }
}

pub enum Source {
    Mic,
    /// One app (and its child processes).
    App(u32),
}

/// Capture forever (until `stop`), reconnecting on device changes and errors.
pub fn spawn_capture(ring: Arc<AudioRing>, src: Source, stop: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        while !stop.load(Ordering::Relaxed) {
            let res = unsafe {
                match src {
                    Source::Mic => capture_mic(&ring, &stop),
                    Source::App(pid) => capture_process(&ring, pid, true, &stop),
                }
            };
            if let Err(e) = res {
                eprintln!("audio capture error: {e}");
                for _ in 0..20 {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        }
    });
}

fn pcm_format(ch: u16) -> WAVEFORMATEX {
    WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: ch,
        nSamplesPerSec: RATE,
        nAvgBytesPerSec: RATE * ch as u32 * 2,
        nBlockAlign: ch * 2,
        wBitsPerSample: 16,
        cbSize: 0,
    }
}

/// Drain every waiting packet into the ring.
unsafe fn drain(cap: &IAudioCaptureClient, ring: &AudioRing) -> windows::core::Result<()> {
    let ch = ring.channels as usize;
    loop {
        if cap.GetNextPacketSize()? == 0 {
            return Ok(());
        }
        let mut data: *mut u8 = std::ptr::null_mut();
        let mut frames = 0u32;
        let mut fl = 0u32;
        let mut qpc = 0u64;
        cap.GetBuffer(&mut data, &mut frames, &mut fl, None, Some(&mut qpc as *mut u64))?;
        if qpc == 0 {
            // Some sources don't stamp packets: assume the packet just finished playing.
            qpc = crate::util::qpc_hns().saturating_sub(frames as u64 * 10_000_000 / RATE as u64);
        }
        let silent = fl & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
        let samples = if silent || data.is_null() {
            None
        } else {
            Some(std::slice::from_raw_parts(data as *const i16, frames as usize * ch))
        };
        ring.push(qpc, samples, frames);
        cap.ReleaseBuffer(frames)?;
    }
}

unsafe fn default_mic_id(en: &IMMDeviceEnumerator) -> String {
    match en.GetDefaultAudioEndpoint(eCapture, eConsole).and_then(|d| d.GetId()) {
        Ok(p) => {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as _));
            s
        }
        Err(_) => String::new(),
    }
}

unsafe fn capture_mic(ring: &AudioRing, stop: &AtomicBool) -> windows::core::Result<()> {
    let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let dev = en.GetDefaultAudioEndpoint(eCapture, eConsole)?;
    let id = default_mic_id(&en);
    let client: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
    let fmt = pcm_format(ring.channels);
    let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, &fmt, None)?;
    let cap: IAudioCaptureClient = client.GetService()?;
    client.Start()?;
    let mut last_check = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(10));
        drain(&cap, ring)?;
        if last_check.elapsed() > Duration::from_secs(2) {
            last_check = Instant::now();
            if default_mic_id(&en) != id {
                break; // default mic changed: reconnect to the new one
            }
        }
    }
    let _ = client.Stop();
    Ok(())
}

// #[implement] also answers IAgileObject/IMarshal, which ActivateAudioInterfaceAsync requires.
#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Activated(Mutex<Option<std::sync::mpsc::Sender<()>>>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Activated_Impl {
    fn ActivateCompleted(&self, _op: windows::core::Ref<'_, IActivateAudioInterfaceAsyncOperation>) -> windows::core::Result<()> {
        if let Some(tx) = self.0.lock().unwrap().take() {
            let _ = tx.send(());
        }
        Ok(())
    }
}

/// Memory layout of a PROPVARIANT holding a BLOB (VT_BLOB = 65).
#[repr(C)]
struct BlobVariant {
    vt: u16,
    r1: u16,
    r2: u16,
    r3: u16,
    cb: u32,
    _pad: u32,
    data: *mut u8,
}

unsafe fn activate_process_loopback(pid: u32, include: bool) -> windows::core::Result<IAudioClient> {
    let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: if include {
                    PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE
                } else {
                    PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE
                },
            },
        },
    };
    let pv = BlobVariant {
        vt: 65,
        r1: 0,
        r2: 0,
        r3: 0,
        cb: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
        _pad: 0,
        data: &mut params as *mut _ as *mut u8,
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let handler: IActivateAudioInterfaceCompletionHandler = Activated(Mutex::new(Some(tx))).into();
    let op = ActivateAudioInterfaceAsync(
        VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
        &IAudioClient::IID,
        Some(&pv as *const BlobVariant as *const PROPVARIANT),
        &handler,
    )?;
    rx.recv_timeout(Duration::from_secs(5)).map_err(|_| windows::core::Error::from(HRESULT(0x8000_000Au32 as i32)))?;
    let mut hr = HRESULT(0);
    let mut unk: Option<IUnknown> = None;
    op.GetActivateResult(&mut hr, &mut unk)?;
    hr.ok()?;
    unk.ok_or_else(|| windows::core::Error::from(HRESULT(0x8000_4005u32 as i32)))?.cast()
}

unsafe fn capture_process(ring: &AudioRing, pid: u32, include: bool, stop: &AtomicBool) -> windows::core::Result<()> {
    let client = activate_process_loopback(pid, include)?;
    let fmt = pcm_format(ring.channels);
    let flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM;
    client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, &fmt, None)?;
    let ev = CreateEventW(None, false, false, PCWSTR::null())?;
    client.SetEventHandle(ev)?;
    let cap: IAudioCaptureClient = client.GetService()?;
    client.Start()?;
    let res = (|| {
        while !stop.load(Ordering::Relaxed) {
            // Wake on new audio, or every 100ms regardless.
            let _ = WaitForSingleObject(ev, 100);
            drain(&cap, ring)?;
        }
        Ok(())
    })();
    let _ = client.Stop();
    let _ = CloseHandle(ev);
    res
}

/// Stream raw PCM (s16le) of a ring range to a file in 10-second chunks, mixing
/// several rings together. Returns the peak sample level (0 = complete silence).
pub fn write_range(path: &Path, rings: &[Arc<AudioRing>], start_hns: u64, frames: u64, channels: u16) -> std::io::Result<i32> {
    use std::io::Write;
    let mut f = std::io::BufWriter::with_capacity(1 << 20, File::create(path)?);
    let chunk = RATE as u64 * 10;
    let mut peak = 0i32;
    let mut done = 0u64;
    while done < frames {
        let n = chunk.min(frames - done);
        let at = start_hns + done * 10_000_000 / RATE as u64;
        let mut mix: Vec<i32> = vec![0; n as usize * channels as usize];
        for r in rings {
            let s = r.read(at, n);
            for (m, v) in mix.iter_mut().zip(s) {
                *m += v as i32;
            }
        }
        let mut bytes = Vec::with_capacity(mix.len() * 2);
        for m in mix {
            let v = m.clamp(i16::MIN as i32, i16::MAX as i32);
            peak = peak.max(v.abs());
            bytes.extend_from_slice(&(v as i16).to_le_bytes());
        }
        f.write_all(&bytes)?;
        done += n;
    }
    f.flush()?;
    Ok(peak)
}
