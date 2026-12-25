//! The video encoder: NVIDIA (NVENC), AMD (AMF), Intel (Quick Sync) or the CPU (x264).
//!
//! "Auto" runs the real capture pipeline (screen grab + encoder, a few frames) with
//! each encoder, the graphics card's own brand first, and keeps the first that works.
//! The CPU is the last resort: it works on every PC but costs a lot of CPU time.

use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::grab::Colors;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Encoder {
    Nvidia,
    Amd,
    Intel,
    Cpu,
}

use Encoder::*;

/// Where the frames come from.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Feed {
    /// FFmpeg's own zero-copy grabber, for a plain monitor (its output number).
    Desktop(u32),
    /// Rewind's grabber (see grab.rs), as raw frames through a pipe. `twin`: in place of
    /// FFmpeg's, so the video should be of the same kind, and both join into one clip.
    Raw { w: u32, h: u32, twin: bool },
}

impl Feed {
    fn kind(&self) -> usize {
        match self {
            Feed::Desktop(_) => 0,
            Feed::Raw { .. } => 1,
        }
    }
}

pub const CHOICES: [&str; 5] = ["auto", "nvidia", "amd", "intel", "cpu"];

/// Says exactly which colors a picture has, so players show them right.
use crate::render::SDR_TAGS;
/// What NVIDIA's encoder makes of the screen's own pixels.
const SCREEN_TAGS: &[&str] = &["-color_range", "tv", "-colorspace", "bt470bg", "-color_primaries", "bt709", "-color_trc", "iec61966-2-1"];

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

    /// Can Rewind's grabber make exactly the kind of video that FFmpeg's makes with this
    /// encoder? Known for NVIDIA only.
    pub fn has_twin(self) -> bool {
        self == Nvidia
    }

    /// The colors Rewind's own grabber should make for this encoder.
    pub fn colors(self, feed: &Feed) -> Colors {
        match feed {
            Feed::Raw { twin: true, .. } if self.has_twin() => Colors::Bt601,
            _ => Colors::Bt709,
        }
    }

    fn tags(self, feed: &Feed) -> &'static [&'static str] {
        if self.colors(feed) == Colors::Bt601 { SCREEN_TAGS } else { SDR_TAGS }
    }

    /// Everything FFmpeg needs before the encoder: the input, and filters for it.
    pub fn input_args(self, feed: &Feed, fps: u32) -> Vec<String> {
        let mut v: Vec<String> = Vec::new();
        match feed {
            Feed::Desktop(output) => {
                v.extend(["-f".into(), "lavfi".into(), "-i".into(), format!("ddagrab=output_idx={output}:framerate={fps}:draw_mouse=1")]);
                // The frames are D3D11 textures on the GPU; NVENC and AMF take those directly.
                let f = match self {
                    Nvidia | Amd => None,
                    Intel => Some("hwmap=derive_device=qsv,format=qsv,vpp_qsv=format=nv12"),
                    Cpu => Some("hwdownload,format=bgra,scale=out_color_matrix=bt709:out_range=tv,format=yuv420p"),
                };
                if let Some(f) = f {
                    v.extend(["-vf".into(), f.into()]);
                }
            }
            Feed::Raw { w, h, .. } => {
                v.extend(["-threads", "1", "-probesize", "32", "-analyzeduration", "0"].map(String::from));
                // Without these, FFmpeg "converts" every frame from unknown colors to the
                // same ones, which costs a whole processor core.
                v.extend(self.tags(feed).iter().map(|s| s.to_string()));
                v.extend(["-f", "rawvideo", "-pixel_format", "nv12"].map(String::from));
                v.extend(["-video_size".into(), format!("{w}x{h}"), "-framerate".into(), fps.to_string()]);
                v.extend(["-i", "pipe:0", "-fps_mode", "passthrough"].map(String::from));
            }
        }
        v
    }

    /// Encoder options for recording. `q` is the quality setting (15 best ... 35 smallest).
    pub fn capture_args(self, feed: &Feed, q: u32, fps: u32) -> Vec<String> {
        let qs = q.to_string();
        let qp = (q + 2).min(51).to_string();
        let mut a: Vec<&str> = match self {
            Nvidia => vec![
                "-c:v", "h264_nvenc", "-preset", "p4", "-tune", "hq", "-profile:v", "high",
                "-rc", "vbr", "-cq", &qs, "-b:v", "0", "-maxrate", "40M", "-bufsize", "80M", "-spatial-aq", "1", "-forced-idr", "1",
            ],
            Amd => vec![
                "-c:v", "h264_amf", "-usage", "transcoding", "-quality", "balanced", "-profile:v", "high", "-rc", "cqp", "-qp_i", &qs, "-qp_p", &qp,
            ],
            Intel => vec!["-c:v", "h264_qsv", "-preset", "veryfast", "-profile:v", "high", "-q:v", &qs],
            Cpu => vec!["-c:v", "libx264", "-preset", "superfast", "-profile:v", "high", "-crf", &qs, "-pix_fmt", "yuv420p"],
        };
        if let Feed::Raw { .. } = feed {
            a.extend(self.tags(feed));
        }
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

    /// Encoder options for archived clips: HEVC, much smaller, still good to watch.
    pub fn shrink_args(self, hdr: bool) -> Vec<String> {
        let v: &[&str] = match self {
            Nvidia => &["-c:v", "hevc_nvenc", "-preset", "p6", "-rc", "vbr", "-cq", "30", "-b:v", "0"],
            Amd => &["-c:v", "hevc_amf", "-usage", "transcoding", "-quality", "quality", "-rc", "cqp", "-qp_i", "28", "-qp_p", "30"],
            Intel => &["-c:v", "hevc_qsv", "-preset", "slow", "-q:v", "28"],
            Cpu => &["-c:v", "libx265", "-preset", "fast", "-crf", "28", "-x265-params", "log-level=error"],
        };
        let mut v: Vec<String> = v.iter().map(|s| s.to_string()).collect();
        if hdr && self != Cpu {
            v.extend(["-profile:v".into(), "main10".into()]);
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

/// What "auto" found for each kind of feed, once it found something.
static FOUND: Mutex<[Option<Encoder>; 2]> = Mutex::new([None; 2]);
/// Only one detection at a time.
static DETECTING: Mutex<()> = Mutex::new(());

/// The encoder for a setting: "auto" or an encoder id.
pub fn resolve(choice: &str, feed: &Feed) -> Encoder {
    if let Some(e) = Encoder::from_id(choice) {
        return e;
    }
    let _one = DETECTING.lock().unwrap();
    let found = *FOUND.lock().unwrap();
    // A graphics card that takes FFmpeg's own pictures takes ordinary ones as well.
    if let Some(e) = found[feed.kind()].or(found[0].filter(|e| *e != Cpu)) {
        return e;
    }
    let order = order();
    for &e in &order {
        match works(e, feed) {
            Some(true) => {
                FOUND.lock().unwrap()[feed.kind()] = Some(e);
                return e;
            }
            Some(false) => {}
            // No picture yet: nothing on the screen changes (nobody is there), which says
            // nothing about the encoder. Going on would blame the good ones for it.
            None => break,
        }
    }
    // Nothing worked, probably the screen grab itself (e.g. the lock screen is up).
    // Use the card's own encoder for now and test again next time.
    order[0]
}

/// What was found doesn't work any more (another driver, say): look again next time.
pub fn forget() {
    *FOUND.lock().unwrap() = [None; 2];
}

/// While `now` stands in for the graphics card's own encoder: does that one work again?
/// Then it's found again next time.
pub fn recovered(now: Encoder) -> bool {
    let best = order()[0];
    if best == now {
        return true; // it does already
    }
    let ok = works(best, &Feed::Raw { w: 1280, h: 720, twin: false }) == Some(true);
    if ok {
        forget();
    }
    ok
}

/// The encoder for exports and conversions.
pub fn for_export(choice: &str) -> Encoder {
    resolve(choice, &Feed::Raw { w: 1280, h: 720, twin: false })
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

/// Can this encoder take such frames? Encodes a few of them to nowhere. None = there was
/// no answer in time, because no frames came.
fn works(e: Encoder, feed: &Feed) -> Option<bool> {
    let mut c = crate::util::ffmpeg();
    c.args(["-loglevel", "error"]);
    match feed {
        Feed::Desktop(_) => {
            c.args(e.input_args(feed, 30));
        }
        Feed::Raw { w, h, .. } => {
            c.args(["-f", "lavfi", "-i"]).arg(format!("color=black:s={w}x{h}:r=30,format=nv12"));
        }
    }
    c.args(e.capture_args(feed, 23, 30)).args(["-frames:v", "5", "-f", "null", "-"]);
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let Ok(mut child) = c.spawn() else { return Some(false) };
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status.success()),
            Ok(None) if started.elapsed() < Duration::from_secs(15) => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}
