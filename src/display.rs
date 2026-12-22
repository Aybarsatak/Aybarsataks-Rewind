//! The connected monitors: name, size, rotation and refresh rate.

use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::{EnumDisplaySettingsW, DEVMODEW, ENUM_CURRENT_SETTINGS};

#[derive(Clone, Debug, PartialEq)]
pub struct Display {
    /// Position in Rewind's list (what the "monitor" setting stores).
    pub index: u32,
    /// Graphics card and output number in DXGI.
    pub adapter: u32,
    pub output: u32,
    /// "\\.\DISPLAY1"
    pub device: String,
    /// The monitor's own name, e.g. "DELL S2721DGF".
    pub name: String,
    /// Size as you see it (after rotation).
    pub w: u32,
    pub h: u32,
    pub x: i32,
    pub y: i32,
    pub rotated: bool,
    pub hz: u32,
    pub primary: bool,
}

impl Display {
    pub fn label(&self) -> String {
        format!("Monitor {}", self.index + 1)
    }
}

fn wstr(w: &[u16]) -> String {
    String::from_utf16_lossy(&w[..w.iter().position(|&c| c == 0).unwrap_or(w.len())])
}

/// The name each active monitor gives itself, by device.
fn names() -> Vec<(String, String)> {
    let mut out = Vec::new();
    unsafe {
        let (mut np, mut nm) = (0u32, 0u32);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm) != ERROR_SUCCESS {
            return out;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
        if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut np, paths.as_mut_ptr(), &mut nm, modes.as_mut_ptr(), None) != ERROR_SUCCESS {
            return out;
        }
        for p in &paths[..np as usize] {
            let mut src = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
            src.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
            src.header.size = size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
            src.header.adapterId = p.sourceInfo.adapterId;
            src.header.id = p.sourceInfo.id;
            if DisplayConfigGetDeviceInfo(&mut src.header) != 0 {
                continue;
            }
            let mut tgt = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
            tgt.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
            tgt.header.size = size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
            tgt.header.adapterId = p.targetInfo.adapterId;
            tgt.header.id = p.targetInfo.id;
            let name = if DisplayConfigGetDeviceInfo(&mut tgt.header) == 0 { wstr(&tgt.monitorFriendlyDeviceName) } else { String::new() };
            out.push((wstr(&src.viewGdiDeviceName), name));
        }
    }
    out
}

/// Every monitor on the desktop, the first graphics card's first (FFmpeg's order).
pub fn list() -> Vec<Display> {
    let names = names();
    let mut out: Vec<Display> = Vec::new();
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else { return out };
        let mut a = 0;
        while let Ok(adapter) = factory.EnumAdapters1(a) {
            let mut o = 0;
            while let Ok(output) = adapter.EnumOutputs(o) {
                if let Ok(d) = output.GetDesc() {
                    if d.AttachedToDesktop.as_bool() {
                        let r = d.DesktopCoordinates;
                        let device = wstr(&d.DeviceName);
                        let mut dm = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
                        let hz = if EnumDisplaySettingsW(windows::core::PCWSTR(d.DeviceName.as_ptr()), ENUM_CURRENT_SETTINGS, &mut dm).as_bool() { dm.dmDisplayFrequency } else { 60 };
                        out.push(Display {
                            index: out.len() as u32,
                            adapter: a,
                            output: o,
                            name: names.iter().find(|(d, _)| *d == device).map(|(_, n)| n.clone()).unwrap_or_default(),
                            device,
                            w: (r.right - r.left) as u32,
                            h: (r.bottom - r.top) as u32,
                            x: r.left,
                            y: r.top,
                            rotated: d.Rotation != DXGI_MODE_ROTATION_IDENTITY && d.Rotation != DXGI_MODE_ROTATION_UNSPECIFIED,
                            hz,
                            primary: r.left == 0 && r.top == 0,
                        });
                    }
                }
                o += 1;
            }
            a += 1;
        }
    }
    out
}

/// Notices when monitors change: another resolution, a monitor plugged in. Cheap enough to ask every couple of seconds.
pub struct Watch {
    factory: Option<IDXGIFactory1>,
    last: Vec<Display>,
}

impl Watch {
    pub fn new() -> Self {
        Self { factory: unsafe { CreateDXGIFactory1().ok() }, last: list() }
    }

    pub fn poll(&mut self) -> &[Display] {
        unsafe {
            if self.factory.as_ref().is_none_or(|f| !f.IsCurrent().as_bool()) {
                self.factory = CreateDXGIFactory1().ok();
                self.last = list();
            }
        }
        &self.last
    }
}

/// The monitor a setting points at (the first one if it was unplugged).
pub fn get(index: u32) -> Option<Display> {
    let mut l = list();
    if l.is_empty() {
        return None;
    }
    let i = if (index as usize) < l.len() { index as usize } else { 0 };
    Some(l.swap_remove(i))
}

/// Output size for a quality setting: the short side becomes `lines`, never scaled up.
pub fn target_size(w: u32, h: u32, lines: u32) -> (u32, u32) {
    let short = w.min(h);
    if short <= lines {
        return (w / 2 * 2, h / 2 * 2);
    }
    let f = lines as f64 / short as f64;
    let even = |v: u32| ((v as f64 * f / 2.0).round() as u32 * 2).max(2);
    (even(w), even(h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quality_sizes() {
        assert_eq!(target_size(2560, 1440, 1440), (2560, 1440));
        assert_eq!(target_size(2560, 1440, 1080), (1920, 1080));
        assert_eq!(target_size(2560, 1440, 720), (1280, 720));
        assert_eq!(target_size(1920, 1080, 480), (854, 480));
        assert_eq!(target_size(1920, 1080, 1440), (1920, 1080)); // never scaled up
        assert_eq!(target_size(1080, 1920, 720), (720, 1280)); // portrait
        assert_eq!(target_size(3440, 1440, 1080), (2580, 1080)); // ultrawide
    }

    #[test]
    fn lists_this_pc() {
        let l = list();
        for d in &l {
            println!("{d:?}");
        }
    }
}
