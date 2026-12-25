//! Rewind's own pop-up ("Rewind clipped your last 5 minutes"): a small picture on top of
//! everything, in the theme's colors. It never takes the focus or a click away from a
//! game, and it's left out of recordings and screenshots. Drawn by hand, so it costs
//! next to nothing and is gone from memory once it has faded.
//!
//! Everything here runs on the window's thread.

use std::cell::RefCell;

use serde_json::Value;
use windows::core::{w, BOOL, HSTRING};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::*;

type Rgb = [f32; 3];

/// The theme's colors (from the page) as this pop-up uses them.
struct Look {
    bg: Rgb,
    line: Rgb,
    text: Rgb,
    muted: Rgb,
    round: bool,
}

fn look(chrome: &Value) -> Look {
    let c = |k: &str, d: (u8, u8, u8)| {
        let (r, g, b) = crate::ui::rgb(&chrome[k]).unwrap_or(d);
        [r as f32, g as f32, b as f32]
    };
    let (bg, text) = (c("bg", (22, 23, 26)), c("text", (236, 237, 240)));
    let mix = |a: Rgb, b: Rgb, t: f32| std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t);
    Look { line: mix(c("line", (43, 45, 51)), text, 0.16), muted: mix(text, bg, 0.36), bg, text, round: chrome["round"] == true }
}

struct Shown {
    hwnd: HWND,
    pos: POINT,
    size: SIZE,
    /// The finished picture, kept while it fades in and out.
    dc: HDC,
    bmp: HBITMAP,
    since: std::time::Instant,
    secs: f32,
    fade: f32,
    click: Option<Box<dyn Fn()>>,
}

impl Drop for Shown {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(self.bmp.into());
        }
    }
}

thread_local!(static NOW: RefCell<Option<Shown>> = const { RefCell::new(None) });

/// Show a pop-up at the top right of the screen in use, instead of any earlier one.
/// With `click` it can be clicked; without, clicks go through to whatever is below.
pub fn show(title: &str, text: &str, chrome: &Value, secs: f32, click: Option<Box<dyn Fn()>>) {
    if let Err(e) = unsafe { open(title, text, &look(chrome), secs, click) } {
        crate::util::log(&format!("pop-up: {e}"));
    }
}

unsafe fn open(title: &str, text: &str, look: &Look, secs: f32, click: Option<Box<dyn Fn()>>) -> windows::core::Result<()> {
    close();
    let mon = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY);
    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = GetMonitorInfoW(mon, &mut mi);
    let (mut dpi, mut dpi_y) = (96, 96);
    let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
    let (dc, bmp, size) = picture(title, text, look, dpi as f32 / 96.0, (mi.rcWork.right - mi.rcWork.left) / 2)?;
    let gap = (18 * dpi / 96) as i32;
    let pos = POINT { x: mi.rcWork.right - size.cx - gap, y: mi.rcWork.top + gap };

    let instance = GetModuleHandleW(None)?.into();
    static CLASS: std::sync::Once = std::sync::Once::new();
    CLASS.call_once(|| {
        let c = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: instance, lpszClassName: w!("RewindPopup"), hCursor: LoadCursorW(None, IDC_HAND).unwrap_or_default(), ..Default::default() };
        RegisterClassW(&c);
    });
    let mut ex = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
    if click.is_none() {
        ex |= WS_EX_TRANSPARENT;
    }
    // Its name is what a screen reader reads out.
    let name = HSTRING::from(format!("{title}. {text}"));
    let made = CreateWindowExW(ex, w!("RewindPopup"), &name, WS_POPUP, pos.x, pos.y, size.cx, size.cy, None, None, Some(instance), None);
    let mut animate = BOOL(1);
    let _ = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut animate as *mut BOOL as _), Default::default());
    let shown = Shown { hwnd: made.clone().unwrap_or_default(), pos, size, dc, bmp, since: std::time::Instant::now(), secs, fade: if animate.as_bool() { 0.16 } else { 0.0 }, click };
    let hwnd = made?;
    // The next clip shouldn't show the pop-up of this one.
    #[cfg(feature = "live-ui")]
    let hide = std::env::var("REWIND_POPUP_SEEN").is_err(); // tests look at it with a screenshot
    #[cfg(not(feature = "live-ui"))]
    let hide = true;
    if hide {
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
    }
    shown.paint();
    NOW.with(|n| *n.borrow_mut() = Some(shown));
    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    SetTimer(Some(hwnd), 1, 15, None);
    Ok(())
}

fn close() {
    if let Some(s) = NOW.with(|n| n.borrow_mut().take()) {
        unsafe {
            let _ = DestroyWindow(s.hwnd);
        }
    }
}

impl Shown {
    fn paint(&self) {
        let t = self.since.elapsed().as_secs_f32();
        let a = if self.fade > 0.0 { (t / self.fade).min((self.secs - t) / self.fade).clamp(0.0, 1.0) } else { 1.0 };
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, SourceConstantAlpha: (a * 255.0) as u8, AlphaFormat: AC_SRC_ALPHA as u8, ..Default::default() };
        unsafe {
            let _ = UpdateLayeredWindow(self.hwnd, None, Some(&self.pos), Some(&self.size), Some(self.dc), Some(&POINT::default()), COLORREF(0), Some(&blend), ULW_ALPHA);
        }
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            let next = NOW.with(|n| {
                let n = n.borrow();
                let s = n.as_ref().filter(|s| s.hwnd == hwnd)?;
                let t = s.since.elapsed().as_secs_f32();
                if t >= s.secs {
                    return None;
                }
                s.paint();
                // Faded in: nothing to do until it fades out.
                let still = t >= s.fade && t < s.secs - s.fade;
                Some(if still { ((s.secs - s.fade - t) * 1000.0) as u32 + 1 } else { 15 })
            });
            match next {
                Some(ms) => {
                    SetTimer(Some(hwnd), 1, ms, None);
                }
                None => close(),
            }
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_LBUTTONUP | WM_RBUTTONUP => {
            let click = NOW.with(|n| n.borrow_mut().as_mut().and_then(|s| s.click.take()));
            close();
            if let (Some(f), true) = (click, msg == WM_LBUTTONUP) {
                f();
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// How much of a pixel lies inside an edge that is `d` pixels away (negative = inside).
fn cover(d: f32) -> f32 {
    (0.5 - d).clamp(0.0, 1.0)
}

/// A picture in memory that Windows can draw on.
unsafe fn canvas(dc: HDC, w: i32, h: i32) -> windows::core::Result<(HBITMAP, *mut [u8; 4])> {
    let bi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
    let mut bits = std::ptr::null_mut();
    let bmp = CreateDIBSection(Some(dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0)?;
    SelectObject(dc, bmp.into());
    Ok((bmp, bits as _))
}

/// Text is drawn this many times bigger and scaled down: smoother than Windows' own.
const FINE: i32 = 4;

/// Draw the whole pop-up. `k` is the screen's scale (1.0 = 100%).
unsafe fn picture(title: &str, text: &str, look: &Look, k: f32, max_w: i32) -> windows::core::Result<(HDC, HBITMAP, SIZE)> {
    let px = |v: f32| (v * k).round() as i32;
    let font = |size: f32, weight: i32| {
        CreateFontW(-(size * k * FINE as f32).round() as i32, 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, 0, w!("Segoe UI"))
    };
    let dc = CreateCompatibleDC(None);
    let lines = [(title, font(15.0, 600), 21.0), (text, font(13.0, 400), 19.0)];
    let mut utf: Vec<Vec<u16>> = lines.iter().map(|l| l.0.encode_utf16().collect()).collect();
    let mut wide = 0;
    for (l, u) in lines.iter().zip(&utf) {
        SelectObject(dc, l.1.into());
        let mut s = SIZE::default();
        let _ = GetTextExtentPoint32W(dc, u, &mut s);
        wide = wide.max(s.cx / FINE + 1);
    }
    let (pad, icon, gap) = (px(14.0), px(30.0), px(12.0));
    let left = pad + icon + gap;
    let text_w = (wide + px(2.0)).min(px(460.0)).min(max_w - left - pad).max(px(60.0));
    let body = lines.iter().filter(|l| !l.0.is_empty()).map(|l| px(l.2)).sum::<i32>();
    let size = SIZE { cx: left + text_w + px(18.0), cy: (body + 2 * px(12.0)).max(icon + 2 * pad) };
    let (w, h) = (size.cx as usize, size.cy as usize);
    let top = (size.cy - body) / 2;
    let split = (top + px(lines[0].2)) as usize;

    // Text first, white on black: its brightness then says how much of each pixel it covers.
    let mut ink = vec![0f32; w * h];
    let big = canvas(dc, text_w * FINE, body * FINE);
    if let Ok((bmp, bits)) = &big {
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, COLORREF(0xffffff));
        let mut y = 0;
        for (l, u) in lines.iter().zip(&mut utf).filter(|(_, u)| !u.is_empty()) {
            SelectObject(dc, l.1.into());
            let mut r = RECT { left: 0, top: y, right: text_w * FINE, bottom: y + px(l.2) * FINE };
            y = r.bottom;
            DrawTextW(dc, u, &mut r, DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS);
        }
        let _ = GdiFlush();
        let from = std::slice::from_raw_parts(*bits, (text_w * FINE * body * FINE) as usize);
        for (i, p) in from.iter().enumerate() {
            let (x, y) = (i as i32 % (text_w * FINE) / FINE + left, i as i32 / (text_w * FINE) / FINE + top);
            ink[y as usize * w + x as usize] += p[1] as f32 / (255 * FINE * FINE) as f32;
        }
        SelectObject(dc, GetStockObject(SYSTEM_FONT));
        for l in &lines {
            let _ = DeleteObject(l.1.into());
        }
        let done = canvas(dc, size.cx, size.cy);
        let _ = DeleteObject((*bmp).into());
        if let Ok((bmp, bits)) = done {
            paint(std::slice::from_raw_parts_mut(bits, w * h), &ink, look, k, (w, h), split, (pad as f32, icon as f32));
            return Ok((dc, bmp, size));
        }
    }
    let _ = DeleteDC(dc);
    Err(big.err().unwrap_or_else(windows::core::Error::from_win32))
}

/// Put panel, icon and text together.
fn paint(out: &mut [[u8; 4]], ink: &[f32], look: &Look, k: f32, (w, h): (usize, usize), split: usize, (pad, icon): (f32, f32)) {
    let radius = if look.round { 9.0 * k } else { 2.0 * k };
    let (cx, cy, r) = (pad + icon / 2.0, h as f32 / 2.0, icon / 2.0);
    let over = |a: &mut Rgb, b: Rgb, t: f32| (0..3).for_each(|i| a[i] += (b[i] - a[i]) * t);
    for (i, p) in out.iter_mut().enumerate() {
        let (x, y) = ((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
        // Distance to the rounded edge.
        let (qx, qy) = ((x - w as f32 / 2.0).abs() - w as f32 / 2.0 + radius, (y - h as f32 / 2.0).abs() - h as f32 / 2.0 + radius);
        let edge = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - radius;
        let mut c = look.bg;
        over(&mut c, look.line, 1.0 - cover(edge + k.max(1.0)));
        // Rewind's icon.
        let d = (x - cx).hypot(y - cy);
        for (color, size) in [([240.0, 240.0, 245.0], 1.0), ([20.0, 21.0, 27.0], 0.62), ([255.0, 77.0, 94.0], 0.42)] {
            over(&mut c, color, cover(d - r * size));
        }
        over(&mut c, if i / w >= split { look.muted } else { look.text }, ink[i].min(1.0));
        let a = cover(edge);
        *p = [(c[2] * a) as u8, (c[1] * a) as u8, (c[0] * a) as u8, (a * 255.0) as u8];
    }
}

/// "5 minutes", "1 minute", "48 seconds", "2 min 35 s", "1 h 12 min".
pub fn spoken(secs: f64) -> String {
    let s = secs.round().max(1.0) as u64;
    let n = |v: u64, w: &str| format!("{v} {w}{}", if v == 1 { "" } else { "s" });
    match s {
        0..=59 => n(s, "second"),
        3600.. => format!("{} h {} min", s / 3600, s % 3600 / 60),
        _ if s % 60 == 0 => n(s / 60, "minute"),
        _ => format!("{} min {} s", s / 60, s % 60),
    }
}

/// The headline for a saved clip. `asked`: the clip length in the settings (0 = the
/// whole session); `got`: how long the clip really is (less, soon after starting).
pub fn clipped(asked: u32, got: f64) -> String {
    match asked {
        0 => format!("Rewind clipped the whole session, {}", spoken(got)),
        60 if got > 58.0 => "Rewind clipped your last minute".into(),
        a if got > a as f64 - 2.0 => format!("Rewind clipped your last {}", spoken(a as f64)),
        _ => format!("Rewind clipped your last {}", spoken(got)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headline() {
        for (asked, got, want) in [
            (300, 299.4, "your last 5 minutes"),
            (300, 48.2, "your last 48 seconds"),
            (300, 155.0, "your last 2 min 35 s"),
            (60, 59.7, "your last minute"),
            (30, 30.4, "your last 30 seconds"),
            (0, 4330.0, "the whole session, 1 h 12 min"),
        ] {
            assert_eq!(clipped(asked, got), format!("Rewind clipped {want}"));
        }
    }

    #[test]
    fn drawn() {
        let look = look(&serde_json::json!({ "bg": "#16171a", "text": "#ecedf0", "line": "#2b2d33", "round": true }));
        for (k, name) in [(1.0, "100"), (1.5, "150")] {
            unsafe {
                let (dc, bmp, size) = picture("Rewind clipped your last 5 minutes", "Rocket League", &look, k, 900).unwrap();
                let mut d = DIBSECTION::default();
                GetObjectW(bmp.into(), size_of::<DIBSECTION>() as i32, Some(&mut d as *mut _ as _));
                let (w, h) = (size.cx as usize, size.cy as usize);
                let px = std::slice::from_raw_parts(d.dsBm.bmBits as *const [u8; 4], w * h);
                assert_eq!(px[0][3], 0, "corners are cut off");
                assert_eq!(px[h / 2 * w + w - 6][3], 255, "the rest isn't see-through");
                assert_eq!(px[h / 2 * w + (29.0 * k) as usize], [94, 77, 255, 255], "the icon's red dot");
                assert!(px.iter().filter(|p| p[0] > 200 && p[1] > 200).count() > 300, "there's text");
                if let Ok(dir) = std::env::var("REWIND_TEST_OUT") {
                    let mut o = format!("P6 {w} {h} 255\n").into_bytes();
                    px.iter().for_each(|p| o.extend([p[2], p[1], p[0]]));
                    std::fs::write(format!("{dir}/popup{name}.ppm"), o).unwrap();
                }
                let _ = DeleteDC(dc);
                let _ = DeleteObject(bmp.into());
            }
        }
    }
}
