//! The connected monitors: size, rotation, refresh rate, and whether Windows HDR is
//! on for each one (with the brightness numbers needed to convert HDR correctly).

use windows::core::Interface;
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
    pub hdr_supported: bool,
    /// Windows HDR is on for this monitor right now.
    pub hdr: bool,
    /// Brightness of plain white in SDR apps while HDR is on (nits).
    pub white_nits: f32,
    pub peak_nits: f32,
}

impl Display {
    pub fn label(&self) -> String {
        format!("Monitor {}", self.index + 1)
    }
}

fn wstr(w: &[u16]) -> String {
    String::from_utf16_lossy(&w[..w.iter().position(|&c| c == 0).unwrap_or(w.len())])
}

struct PathInfo {
    device: String,
    name: String,
    hdr_supported: bool,
    white_nits: f32,
}

/// What Windows' display settings say about each active monitor.
fn path_infos() -> Vec<PathInfo> {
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
            let header = |t, size: usize| DISPLAYCONFIG_DEVICE_INFO_HEADER { r#type: t, size: size as u32, adapterId: p.targetInfo.adapterId, id: p.targetInfo.id };
            let mut tgt = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
            tgt.header = header(DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>());
            let name = if DisplayConfigGetDeviceInfo(&mut tgt.header) == 0 { wstr(&tgt.monitorFriendlyDeviceName) } else { String::new() };
            let mut col = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO::default();
            col.header = header(DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO, size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>());
            let hdr_supported = DisplayConfigGetDeviceInfo(&mut col.header) == 0 && col.Anonymous.value & 1 != 0;
            let mut white = DISPLAYCONFIG_SDR_WHITE_LEVEL::default();
            white.header = header(DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>());
            // The value is in thousandths of 80 nits.
            let white_nits = if DisplayConfigGetDeviceInfo(&mut white.header) == 0 && white.SDRWhiteLevel > 0 { white.SDRWhiteLevel as f32 / 1000.0 * 80.0 } else { 200.0 };
            out.push(PathInfo { device: wstr(&src.viewGdiDeviceName), name, hdr_supported, white_nits });
        }
    }
    out
}

/// Every monitor on the desktop, the first graphics card's first (FFmpeg's order).
pub fn list() -> Vec<Display> {
    let infos = path_infos();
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
                        let (mut hdr, mut peak) = (false, 0.0);
                        if let Ok(d1) = output.cast::<IDXGIOutput6>().and_then(|o6| o6.GetDesc1()) {
                            hdr = d1.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
                            peak = d1.MaxLuminance;
                        }
                        let mut dm = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
                        let hz = if EnumDisplaySettingsW(windows::core::PCWSTR(d.DeviceName.as_ptr()), ENUM_CURRENT_SETTINGS, &mut dm).as_bool() { dm.dmDisplayFrequency } else { 60 };
                        let info = infos.iter().find(|i| i.device == device);
                        out.push(Display {
                            index: out.len() as u32,
                            adapter: a,
                            output: o,
                            name: info.map(|i| i.name.clone()).unwrap_or_default(),
                            device,
                            w: (r.right - r.left) as u32,
                            h: (r.bottom - r.top) as u32,
                            x: r.left,
                            y: r.top,
                            rotated: d.Rotation != DXGI_MODE_ROTATION_IDENTITY && d.Rotation != DXGI_MODE_ROTATION_UNSPECIFIED,
                            hz,
                            primary: r.left == 0 && r.top == 0,
                            hdr_supported: info.map(|i| i.hdr_supported).unwrap_or(false) || hdr,
                            hdr,
                            white_nits: info.map(|i| i.white_nits).unwrap_or(200.0),
                            peak_nits: if peak > 80.0 { peak } else { 1000.0 },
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

/// Notices when monitors change: HDR switched on or off, another resolution, the SDR
/// brightness slider, a monitor plugged in. Cheap enough to ask every couple of seconds.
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
            } else if self.last.iter().any(|d| d.hdr) {
                let infos = path_infos();
                for d in &mut self.last {
                    if let Some(i) = infos.iter().find(|i| i.device == d.device) {
                        d.white_nits = i.white_nits;
                    }
                }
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
