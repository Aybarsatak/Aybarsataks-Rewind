//! The video encoder: NVIDIA (NVENC), AMD (AMF), Intel (Quick Sync) or the CPU (x264).
//!
//! "Auto" runs the real capture pipeline (screen grab + encoder, a few frames) with
//! each encoder, the graphics card's own brand first, and keeps the first that works.
//! The CPU is the last resort: it works on every PC but costs a lot of CPU time.

use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Encoder {
    Nvidia,
    Amd,
    Intel,
    Cpu,
}

use Encoder::*;

pub const CHOICES: [&str; 5] = ["auto", "nvidia", "amd", "intel", "cpu"];

impl Encoder {
    pub fn id(self) -> &'static str {
        match self {
            Nvidia => "nvidia",
            Amd => "amd",
            Intel => "intel",
            Cpu => "cpu",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Nvidia => "NVIDIA (NVENC)",
            Amd => "AMD (AMF)",
            Intel => "Intel (Quick Sync)",
            Cpu => "CPU (x264, slower)",
        }
    }

    pub fn from_id(s: &str) -> Option<Self> {
        [Nvidia, Amd, Intel, Cpu].into_iter().find(|e| e.id() == s)
    }

    /// Filters after the screen grabber, whose frames are D3D11 textures on the GPU.
    /// NVENC and AMF take those directly.
    pub fn capture_filter(self) -> Option<&'static str> {
        match self {
            Nvidia | Amd => None,
            Intel => Some("hwmap=derive_device=qsv,format=qsv,vpp_qsv=format=nv12"),
            Cpu => Some("hwdownload,format=bgra,format=yuv420p"),
        }
    }

    /// Encoder options for recording. `q` is the quality setting (15 best ... 35 smallest).
    pub fn capture_args(self, q: u32, fps: u32) -> Vec<String> {
        let qs = q.to_string();
        let qp = (q + 2).min(51).to_string();
        let a: Vec<&str> = match self {
            Nvidia => vec![
                "-c:v", "h264_nvenc", "-preset", "p4", "-tune", "hq", "-profile:v", "high", "-rc", "vbr", "-cq", &qs, "-b:v", "0",
                "-maxrate", "40M", "-bufsize", "80M", "-spatial-aq", "1", "-forced-idr", "1",
            ],
            Amd => vec![
                "-c:v", "h264_amf", "-usage", "transcoding", "-quality", "balanced", "-profile:v", "high", "-rc", "cqp", "-qp_i", &qs,
                "-qp_p", &qp,
            ],
            Intel => vec!["-c:v", "h264_qsv", "-preset", "veryfast", "-profile:v", "high", "-q:v", &qs],
            Cpu => vec!["-c:v", "libx264", "-preset", "superfast", "-profile:v", "high", "-crf", &qs],
        };
        let g = fps.to_string();
        let mut v: Vec<String> = a.into_iter().map(String::from).collect();
        v.extend(["-g", &g, "-bf", "0"].map(String::from));
        v
    }

    /// Encoder options for exports: high constant quality, or a bitrate (kbit/s)
    /// when the file has to fit an upload size limit.
    pub fn export_args(self, kbps: Option<f64>) -> Vec<String> {
        let mut v: Vec<String> = match self {
            Nvidia => vec!["-c:v", "h264_nvenc", "-preset", "p5", "-profile:v", "high"],
            Amd => vec!["-c:v", "h264_amf", "-usage", "transcoding", "-quality", "quality", "-profile:v", "high"],
            Intel => vec!["-c:v", "h264_qsv", "-preset", "medium", "-profile:v", "high"],
            Cpu => vec!["-c:v", "libx264", "-preset", "medium", "-profile:v", "high"],
        }
        .into_iter()
        .map(String::from)
        .collect();
        match kbps {
            Some(k) => {
                let rate = format!("{k:.0}k");
                let max = format!("{:.0}k", k * 1.5);
                let buf = format!("{:.0}k", k * 2.0);
                match self {
                    Nvidia => v.extend(["-rc".into(), "vbr".into()]),
                    Amd => v.extend(["-rc".into(), "vbr_peak".into()]),
                    Intel | Cpu => {}
                }
                v.extend(["-b:v".into(), rate, "-maxrate".into(), max, "-bufsize".into(), buf]);
            }
            None => {
                let q: &[&str] = match self {
                    Nvidia => &["-rc", "vbr", "-cq", "19", "-b:v", "0", "-maxrate", "40M", "-bufsize", "80M"],
                    Amd => &["-rc", "cqp", "-qp_i", "18", "-qp_p", "20"],
                    Intel => &["-q:v", "19"],
                    Cpu => &["-crf", "19"],
                };
                v.extend(q.iter().map(|s| s.to_string()));
            }
        }
        v
    }

    /// Pixel format exports hand to the encoder.
    pub fn export_pix_fmt(self) -> &'static str {
        if self == Intel {
            "nv12"
        } else {
            "yuv420p"
        }
    }
}

/// What "auto" found, once it found something.
static FOUND: Mutex<Option<Encoder>> = Mutex::new(None);
/// Only one detection at a time.
static DETECTING: Mutex<()> = Mutex::new(());

/// The encoder for a setting: "auto" or an encoder id.
pub fn resolve(choice: &str, monitor: u32) -> Encoder {
    if let Some(e) = Encoder::from_id(choice) {
        return e;
    }
    let _one = DETECTING.lock().unwrap();
    if let Some(e) = *FOUND.lock().unwrap() {
        return e;
    }
    let order = order();
    for &e in &order {
        if works(e, monitor) {
            *FOUND.lock().unwrap() = Some(e);
            return e;
        }
    }
    // Nothing worked, probably the screen grab itself (e.g. the lock screen is up).
    // Use the card's own encoder for now and test again next time.
    order[0]
}

/// The graphics card's brand first, then the other GPU encoders, then the CPU.
fn order() -> Vec<Encoder> {
    let first = match crate::util::gpu_vendor() {
        0x1002 | 0x1022 => Amd,
        0x8086 => Intel,
        _ => Nvidia,
    };
    let mut v = vec![first];
    for e in [Nvidia, Amd, Intel, Cpu] {
        if !v.contains(&e) {
            v.push(e);
        }
    }
    v
}

/// Can this encoder take frames from the screen grabber? Encodes a few frames to nowhere.
fn works(e: Encoder, monitor: u32) -> bool {
    let mut c = crate::util::ffmpeg();
    c.args(["-loglevel", "error", "-f", "lavfi", "-i"]).arg(format!("ddagrab=output_idx={monitor}:framerate=30"));
    if let Some(f) = e.capture_filter() {
        c.args(["-vf", f]);
    }
    c.args(e.capture_args(23, 30)).args(["-frames:v", "5", "-f", "null", "-"]);
    c.stdout(Stdio::null()).stderr(Stdio::null());
    let Ok(mut child) = c.spawn() else { return false };
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if started.elapsed() < Duration::from_secs(15) => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}
