//! Reads the words in a picture of Rewind's own recording, with the decoder and the text
//! recognition that come with Windows. A second Rewind does it, a small one that runs with the
//! lowest priority: a game never waits for it, and all it needs is gone once it's closed.

use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Write};
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Threading::*;

use crate::util;

/// Rewind starts itself with this to read.
pub const FLAG: &str = "--read-screen";

/// How wide a whole picture is while it's read. Letters have to be about 10 dots high.
const WIDTH: usize = 1280;

/// Words that stand together. Everything is in parts of the picture's size.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Text {
    /// How high the letters are, and where the middle is.
    pub h: f32,
    pub x: f32,
    pub y: f32,
    pub text: String,
}

/// Which part of which picture to read: left, top, right and bottom, from 0 to 1.
#[derive(Serialize, Deserialize)]
struct Ask {
    file: PathBuf,
    area: [f32; 4],
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Answer {
    Texts(Vec<Text>),
    Error { error: String },
}

// ---------- the side that asks ----------

pub struct Eyes {
    child: Child,
    to: ChildStdin,
    from: Receiver<String>,
}

impl Eyes {
    pub fn open() -> Result<Self> {
        use std::os::windows::process::CommandExt;
        let mut c = Command::new(std::env::current_exe()?);
        c.arg(FLAG).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(IDLE_PRIORITY_CLASS.0 | CREATE_NO_WINDOW.0);
        let mut child = c.spawn().context("couldn't start the reader")?;
        util::tie_to_app(&child);
        let (to, out) = (child.stdin.take().context("no way in")?, child.stdout.take().context("no way out")?);
        let (tx, from) = channel();
        std::thread::spawn(move || {
            for l in BufReader::new(out).lines().map_while(|l| l.ok()) {
                if tx.send(l).is_err() {
                    break;
                }
            }
        });
        Ok(Self { child, to, from })
    }

    /// What's written in the first picture of a piece of the recording. `on` is asked every now
    /// and then whether to go on waiting: a game that needs the whole PC comes first.
    pub fn read(&mut self, file: &Path, area: [f32; 4], on: impl Fn() -> bool) -> Result<Vec<Text>> {
        writeln!(self.to, "{}", serde_json::to_string(&Ask { file: file.into(), area })?).context("the reader is gone")?;
        let t = Instant::now();
        while on() {
            match self.from.recv_timeout(Duration::from_millis(100)) {
                Ok(l) => {
                    return match serde_json::from_str(&l)? {
                        Answer::Texts(t) => Ok(t),
                        Answer::Error { error } => bail!("{error}"),
                    }
                }
                Err(RecvTimeoutError::Timeout) if t.elapsed() < Duration::from_secs(30) => {}
                Err(_) => bail!("the reader doesn't answer"),
            }
        }
        bail!("not needed any more")
    }
}

impl Drop for Eyes {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// ---------- the side that reads ----------

/// Read what's asked for until there's nobody any more to ask.
pub fn main() {
    unsafe {
        let me = GetCurrentProcess();
        let _ = SetPriorityClass(me, IDLE_PRIORITY_CLASS);
        // Slow and frugal is fine, on the small cores if there are some.
        let eco = PROCESS_POWER_THROTTLING_STATE { Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION, ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED, StateMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED };
        let _ = SetProcessInformation(me, ProcessPowerThrottling, &eco as *const _ as _, std::mem::size_of_val(&eco) as u32);
    }
    let mut reader = Reader::new();
    for l in std::io::stdin().lock().lines().map_while(|l| l.ok()) {
        let r = serde_json::from_str::<Ask>(&l).map_err(anyhow::Error::from).and_then(|a| match &mut reader {
            Ok(r) => r.file(&a.file, a.area),
            Err(e) => bail!("{e:#}"),
        });
        let a = match r {
            Ok(t) => Answer::Texts(t),
            Err(e) => Answer::Error { error: format!("{e:#}") },
        };
        let mut out = std::io::stdout().lock();
        if writeln!(out, "{}", serde_json::to_string(&a).unwrap_or_default()).and_then(|_| out.flush()).is_err() {
            break;
        }
    }
}

struct Reader {
    engine: OcrEngine,
    decoder: Option<Decoder>,
}

impl Reader {
    fn new() -> Result<Self> {
        unsafe {
            use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
            RoInitialize(RO_INIT_MULTITHREADED)?;
            MFStartup(MF_VERSION, MFSTARTUP_LITE).context("Windows' media features are missing")?;
        }
        Ok(Self { engine: engine()?, decoder: None })
    }

    fn file(&mut self, file: &Path, area: [f32; 4]) -> Result<Vec<Text>> {
        let video = first_picture(std::fs::File::open(file)?)?;
        if self.decoder.is_none() {
            self.decoder = Some(Decoder::new().context("Windows can't decode the recording")?);
        }
        let p = self.decoder.as_mut().unwrap().picture(&video);
        let p = p.inspect_err(|_| self.decoder = None)?;
        let s = p.part(area);
        read(&self.engine, &s)
    }
}

/// The languages Windows can read are the ones the user has installed. For words in Latin
/// letters any of those will do.
fn engine() -> Result<OcrEngine> {
    if let Ok(e) = OcrEngine::TryCreateFromUserProfileLanguages() {
        return Ok(e);
    }
    let all = OcrEngine::AvailableRecognizerLanguages()?;
    all.into_iter().find_map(|l| OcrEngine::TryCreateFromLanguage(&l).ok()).context("Windows can't read text on this PC. Add English in Windows' language settings, with its optional language features")
}

/// A gray picture.
#[derive(Clone)]
struct Picture {
    w: usize,
    h: usize,
    dots: Vec<u8>,
}

impl Picture {
    /// A part of it, smaller if it's larger than needed for reading.
    fn part(&self, area: [f32; 4]) -> Picture {
        let at = |v: f32, n: usize| ((v.clamp(0.0, 1.0) * n as f32) as usize).min(n);
        let (x0, x1, y0, y1) = (at(area[0], self.w), at(area[2], self.w), at(area[1], self.h), at(area[3], self.h));
        let (x1, y1) = (x1.max(x0 + 16).min(self.w), y1.max(y0 + 16).min(self.h));
        let (fw, fh) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
        let k = (WIDTH as f32 / self.w as f32).min(1.0);
        let (w, h) = (((fw as f32 * k) as usize).max(1), ((fh as f32 * k) as usize).max(1));
        if (w, h) == (fw, fh) {
            let dots = (y0..y1).flat_map(|y| &self.dots[y * self.w + x0..y * self.w + x1]).copied().collect();
            return Picture { w, h, dots };
        }
        // Every new dot is the average of the old ones it covers. First across, then down.
        let spans = |from: usize, len: usize, n: usize| -> Vec<(usize, Vec<u32>)> {
            (0..n).map(|i| {
                let (a, b) = (i as f32 * len as f32 / n as f32, (i + 1) as f32 * len as f32 / n as f32);
                let (first, last) = (a as usize, (b.ceil() as usize).min(len));
                let parts: Vec<f32> = (first..last).map(|j| (b.min(j as f32 + 1.0) - a.max(j as f32)).max(0.0) / (b - a)).collect();
                (from + first, parts.iter().map(|p| (p * 256.0).round() as u32).collect())
            }).collect()
        };
        let (across, down) = (spans(x0, fw, w), spans(y0, fh, h));
        let mut dots = vec![0u8; w * h];
        let mut row = vec![0u32; w];
        for (y, (first, parts)) in down.iter().enumerate() {
            row.fill(0);
            for (j, part) in parts.iter().enumerate() {
                let line = &self.dots[(first + j) * self.w..(first + j + 1) * self.w];
                for (r, (x, ps)) in row.iter_mut().zip(&across) {
                    *r += part * (line[*x..x + ps.len()].iter().zip(ps).map(|(d, p)| *d as u32 * p).sum::<u32>() >> 8);
                }
            }
            for (d, r) in dots[y * w..].iter_mut().zip(&row) {
                *d = (r >> 8).min(255) as u8;
            }
        }
        Picture { w, h, dots }
    }
}

fn read(engine: &OcrEngine, p: &Picture) -> Result<Vec<Text>> {
    let d = DataWriter::new()?;
    d.WriteBytes(&p.dots)?;
    let b = SoftwareBitmap::CreateCopyFromBuffer(&d.DetachBuffer()?, BitmapPixelFormat::Gray8, p.w as i32, p.h as i32)?;
    let mut out = Vec::new();
    for l in engine.RecognizeAsync(&b)?.get()?.Lines()? {
        let mut words = Vec::new();
        for w in l.Words()? {
            let r = w.BoundingRect()?;
            words.push(([r.X, r.Y, r.X + r.Width, r.Y + r.Height], w.Text()?.to_string()));
        }
        out.extend(together(words, p.w as f32, p.h as f32));
    }
    Ok(out)
}

/// What Windows calls a line may be several things that only happen to be next to each other.
fn together(words: Vec<([f32; 4], String)>, w: f32, h: f32) -> Vec<Text> {
    let mut out: Vec<([f32; 4], String)> = Vec::new();
    for (r, t) in words {
        match out.last_mut() {
            Some((b, all)) if r[0] - b[2] < 2.0 * (b[3] - b[1]).max(r[3] - r[1]) => {
                *b = [b[0].min(r[0]), b[1].min(r[1]), b[2].max(r[2]), b[3].max(r[3])];
                *all += " ";
                *all += &t;
            }
            _ => out.push((r, t)),
        }
    }
    out.into_iter().map(|(b, text)| Text { h: (b[3] - b[1]) / h, x: (b[0] + b[2]) / 2.0 / w, y: (b[1] + b[3]) / 2.0 / h, text }).collect()
}

/// The first complete picture of a piece of the recording (MPEG-TS), as H.264. Reads no more
/// of the file than it has to.
fn first_picture(mut f: impl Read) -> Result<Vec<u8>> {
    let mut part = vec![0u8; 188 * 512];
    let (mut n, mut pid) = (0, None);
    let mut out: Vec<u8> = Vec::new();
    loop {
        let r = f.read(&mut part[n..])?;
        n += r;
        for p in part[..n - n % 188].chunks(188) {
            ensure!(p[0] == 0x47, "it's no recording");
            let (begins, id) = (p[1] & 0x40 != 0, (p[1] as u16 & 31) << 8 | p[2] as u16);
            if p[3] & 0x10 == 0 {
                continue; // nothing in it
            }
            let at = if p[3] & 0x20 != 0 { 5 + p[4] as usize } else { 4 };
            let Some(data) = p.get(at..) else { continue };
            if begins && pid == Some(id) {
                return Ok(out); // the next picture begins
            }
            if begins && pid.is_none() && data.len() > 9 && data[..3] == [0, 0, 1] && data[3] & 0xf0 == 0xe0 {
                pid = Some(id);
                out.extend(data.get(9 + data[8] as usize..).unwrap_or(&[]));
            } else if pid == Some(id) {
                out.extend(data);
            }
        }
        part.copy_within(n - n % 188..n, 0);
        n %= 188;
        if r == 0 {
            ensure!(!out.is_empty(), "there's no picture in it");
            return Ok(out);
        }
        ensure!(out.len() < 32 << 20, "the picture is too large");
    }
}

/// Windows' own H.264 decoder.
struct Decoder {
    t: IMFTransform,
}

impl Decoder {
    fn new() -> Result<Self> {
        unsafe {
            let t: IMFTransform = CoCreateInstance(&CLSID_MSH264DecoderMFT, None, CLSCTX_INPROC_SERVER)?;
            let kind = MFCreateMediaType()?;
            kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            kind.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            t.SetInputType(0, &kind, 0)?;
            let d = Self { t };
            d.gray()?;
            d.t.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            Ok(d)
        }
    }

    /// Choose the format whose first part is the picture in gray.
    unsafe fn gray(&self) -> Result<()> {
        for i in 0.. {
            let k = self.t.GetOutputAvailableType(0, i)?;
            if k.GetGUID(&MF_MT_SUBTYPE)? == MFVideoFormat_NV12 {
                self.t.SetOutputType(0, &k, 0)?;
                break;
            }
        }
        Ok(())
    }

    fn picture(&mut self, h264: &[u8]) -> Result<Picture> {
        unsafe {
            let b = MFCreateMemoryBuffer(h264.len() as u32)?;
            let mut p = std::ptr::null_mut();
            b.Lock(&mut p, None, None)?;
            std::ptr::copy_nonoverlapping(h264.as_ptr(), p, h264.len());
            b.Unlock()?;
            b.SetCurrentLength(h264.len() as u32)?;
            let s = MFCreateSample()?;
            s.AddBuffer(&b)?;
            s.SetSampleTime(0)?;
            s.SetSampleDuration(166_667)?;
            self.t.ProcessInput(0, &s, 0)?;
            // There's only this one, so don't wait for more.
            self.t.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?;
            let out = self.out();
            self.t.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0)?;
            out
        }
    }

    unsafe fn out(&self) -> Result<Picture> {
        for _ in 0..5 {
            let info = self.t.GetOutputStreamInfo(0)?;
            let s = MFCreateSample()?;
            s.AddBuffer(&MFCreateMemoryBuffer(info.cbSize.max(1))?)?;
            let mut o = [MFT_OUTPUT_DATA_BUFFER { pSample: ManuallyDrop::new(Some(s)), ..Default::default() }];
            let mut status = 0;
            let r = self.t.ProcessOutput(0, &mut o, &mut status);
            let s = ManuallyDrop::take(&mut o[0].pSample);
            drop(ManuallyDrop::take(&mut o[0].pEvents));
            match r {
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => self.gray()?,
                Err(e) => return Err(e.into()),
                Ok(()) => return self.copy(&s.context("no picture came")?),
            }
        }
        bail!("no picture came")
    }

    unsafe fn copy(&self, s: &IMFSample) -> Result<Picture> {
        let kind = self.t.GetOutputCurrentType(0)?;
        let size = kind.GetUINT64(&MF_MT_FRAME_SIZE)?;
        let (w, full) = ((size >> 32) as usize, size as u32 as usize);
        let stride = kind.GetUINT32(&MF_MT_DEFAULT_STRIDE).map(|s| s as i32 as usize).unwrap_or(w);
        // The height is a multiple of 16; what's below the real picture is left out.
        let mut area = [0u8; std::mem::size_of::<MFVideoArea>()];
        let h = match kind.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, &mut area, None) {
            Ok(()) => (*(area.as_ptr() as *const MFVideoArea)).Area.cy as usize,
            Err(_) => full,
        };
        let h = if h == 0 { full } else { h.min(full) };
        let b = s.ConvertToContiguousBuffer()?;
        let (mut p, mut len) = (std::ptr::null_mut(), 0);
        b.Lock(&mut p, None, Some(&mut len))?;
        let all = std::slice::from_raw_parts(p, len as usize);
        let dots = (0..h).map(|y| all.get(y * stride..y * stride + w)).collect::<Option<Vec<_>>>().map(|l| l.concat());
        b.Unlock()?;
        Ok(Picture { w, h, dots: dots.context("the picture is incomplete")? })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_smaller_part() {
        let p = Picture { w: 2560, h: 100, dots: (0..2560 * 100).map(|i| if i % 2560 < 1280 { 10 } else { 250 }).collect() };
        let s = p.part([0.0, 0.0, 1.0, 1.0]);
        assert_eq!((s.w, s.h, s.dots.len()), (1280, 50, 64000));
        // Rounding may take one away.
        assert!((9..=10).contains(&s.dots[5]) && (248..=250).contains(&s.dots[1279]) && (9..=10).contains(&s.dots[639]) && (248..=250).contains(&s.dots[640]));
        let s = p.part([0.5, 0.2, 0.75, 0.7]);
        assert_eq!((s.w, s.h), (320, 25));
        assert!(s.dots.iter().all(|d| *d > 247));
        let small = Picture { w: 640, h: 360, dots: vec![7; 640 * 360] };
        let s = small.part([0.0, 0.0, 0.5, 0.5]);
        assert_eq!((s.w, s.h, s.dots.iter().all(|d| *d == 7)), (320, 180, true));
        assert_eq!((small.part([0.9, 0.9, 0.9, 0.9]).w, small.part([1.0, 1.0, 1.0, 1.0]).dots.len()), (16, 1));
    }

    #[test]
    fn words_next_to_each_other() {
        let w = |x: f32, len: f32, t: &str| ([x, 100.0, x + len, 120.0], t.to_string());
        let l = together(vec![w(100.0, 60.0, "DOUBLE"), w(170.0, 40.0, "KILL"), w(900.0, 50.0, "12:30")], 1000.0, 500.0);
        assert_eq!(l.iter().map(|t| t.text.as_str()).collect::<Vec<_>>(), ["DOUBLE KILL", "12:30"]);
        assert_eq!((l[0].h, l[0].x, l[0].y), (0.04, 0.155, 0.22));
    }

    #[test]
    fn only_the_first_picture() {
        let packet = |id: u16, begins: bool, data: &[u8]| {
            let mut p = vec![0x47, (id >> 8) as u8 | if begins { 0x40 } else { 0 }, id as u8, 0x30, (183 - data.len()) as u8];
            p.resize(188 - data.len(), 0xff);
            p.extend(data);
            p
        };
        let pes = |d: &[u8]| [&[0, 0, 1, 0xe0, 0, 0, 0x80, 0x80, 5, 1, 2, 3, 4, 5], d].concat();
        let ts = [packet(0, true, &[9; 20]), packet(256, true, &pes(b"one")), packet(300, true, &[0, 0, 1, 0xc0, 7]), packet(256, false, b"two"), packet(256, true, &pes(b"three"))].concat();
        assert_eq!(first_picture(&ts[..]).unwrap(), b"onetwo");
        assert_eq!(first_picture(&ts[..188 * 4]).unwrap(), b"onetwo");
        assert!(first_picture(&ts[..188]).is_err() && first_picture(&b"something else"[..]).is_err() && first_picture(&[1u8; 400][..]).is_err());
    }

    /// `REWIND_REAL_PIECE=<a .ts of the recording>`: what's written in it, and how long that takes.
    #[test]
    #[ignore]
    fn real_piece() {
        let mut r = Reader::new().unwrap();
        let f = PathBuf::from(std::env::var("REWIND_REAL_PIECE").unwrap());
        r.file(&f, [0.0, 0.0, 1.0, 1.0]).unwrap().iter().for_each(|t| println!("{t:?}"));
        let ms = |t: Instant| t.elapsed().as_secs_f64() * 1000.0;
        for area in [[0.0, 0.0, 1.0, 1.0], [0.14, 0.03, 0.86, 0.85], [0.2, 0.05, 0.8, 0.8]] {
            for _ in 0..3 {
                let t = Instant::now();
                let v = first_picture(std::fs::File::open(&f).unwrap()).unwrap();
                let a = ms(t);
                let p = r.decoder.as_mut().unwrap().picture(&v).unwrap();
                let b = ms(t);
                let s = p.part(area);
                let c = ms(t);
                let n = read(&r.engine, &s).unwrap().len();
                println!("file {a:.1}, decode {:.1}, smaller {:.1}, read {:.1} ms: {n} texts", b - a, c - b, ms(t) - c);
            }
        }
    }
}
