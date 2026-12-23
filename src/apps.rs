//! Which apps are making sound right now, and friendly names for processes.

use std::collections::{HashMap, HashSet};

use windows::core::{Interface, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

#[derive(Clone, Debug)]
pub struct AudioApp {
    pub pid: u32,
    /// Lower-case executable name, e.g. "discord.exe". Used as the track id.
    pub exe: String,
    /// Friendly name, e.g. "Discord".
    pub label: String,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn exe_path(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(h);
        ok.then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }
}

/// "Brave Browser", "Discord", "Counter-Strike 2"... from the exe's version info.
pub fn friendly_name(path: &str) -> String {
    use windows::Win32::Storage::FileSystem::*;
    let stem = std::path::Path::new(path)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let fallback = {
        let mut c = stem.chars();
        match c.next() {
            Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
            None => "App".into(),
        }
    };
    unsafe {
        let p = wide(path);
        let size = GetFileVersionInfoSizeW(PCWSTR(p.as_ptr()), None);
        if size == 0 {
            return fallback;
        }
        let mut data = vec![0u8; size as usize];
        if GetFileVersionInfoW(PCWSTR(p.as_ptr()), None, size, data.as_mut_ptr() as _).is_err() {
            return fallback;
        }
        let mut ptr: *mut std::ffi::c_void = std::ptr::null_mut();
        let mut len = 0u32;
        let q = wide("\\VarFileInfo\\Translation");
        let mut langs: Vec<(u16, u16)> = Vec::new();
        if VerQueryValueW(data.as_ptr() as _, PCWSTR(q.as_ptr()), &mut ptr, &mut len).as_bool() && len >= 4 {
            let t = std::slice::from_raw_parts(ptr as *const u16, (len / 2) as usize);
            for pair in t.chunks(2) {
                if pair.len() == 2 {
                    langs.push((pair[0], pair[1]));
                }
            }
        }
        langs.push((0x0409, 0x04b0));
        for (l, c) in langs {
            for key in ["FileDescription", "ProductName"] {
                let q = wide(&format!("\\StringFileInfo\\{l:04x}{c:04x}\\{key}"));
                if VerQueryValueW(data.as_ptr() as _, PCWSTR(q.as_ptr()), &mut ptr, &mut len).as_bool() && len > 1 {
                    let s = String::from_utf16_lossy(std::slice::from_raw_parts(ptr as *const u16, len as usize - 1));
                    let s = s.trim().to_string();
                    if !s.is_empty() && s.len() < 60 {
                        return s;
                    }
                }
            }
        }
    }
    fallback
}

/// Every running program: its id, who started it, and its file's name.
fn processes() -> Vec<(u32, u32, String)> {
    let mut l = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return l };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        if Process32FirstW(snap, &mut e).is_ok() {
            loop {
                let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
                l.push((e.th32ProcessID, e.th32ParentProcessID, String::from_utf16_lossy(&e.szExeFile[..n])));
                if Process32NextW(snap, &mut e).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    l
}

fn is_descendant(pid: u32, ancestor: u32, parents: &HashMap<u32, u32>) -> bool {
    let mut p = pid;
    for _ in 0..16 {
        if p == ancestor {
            return true;
        }
        match parents.get(&p) {
            Some(&pp) if pp != 0 && pp != p => p = pp,
            _ => return false,
        }
    }
    false
}

/// Every process that currently has an audio session on any output device
/// (excluding Rewind itself and its editor window).
pub fn audio_apps(own_pid: u32) -> Vec<AudioApp> {
    let mut pids: HashSet<u32> = HashSet::new();
    unsafe {
        let Ok(en) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else { return Vec::new() };
        let Ok(devs) = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else { return Vec::new() };
        let n = devs.GetCount().unwrap_or(0);
        for i in 0..n {
            let Ok(dev) = devs.Item(i) else { continue };
            let Ok(mgr) = dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
            let Ok(list) = mgr.GetSessionEnumerator() else { continue };
            let count = list.GetCount().unwrap_or(0);
            for j in 0..count {
                let Ok(ctl) = list.GetSession(j) else { continue };
                if matches!(ctl.GetState(), Ok(s) if s == AudioSessionStateExpired) {
                    continue;
                }
                let Ok(ctl2) = ctl.cast::<IAudioSessionControl2>() else { continue };
                if ctl2.IsSystemSoundsSession() == windows::Win32::Foundation::S_OK {
                    continue;
                }
                if let Ok(pid) = ctl2.GetProcessId() {
                    if pid != 0 {
                        pids.insert(pid);
                    }
                }
            }
        }
    }
    let parents: HashMap<u32, u32> = processes().into_iter().map(|(id, parent, _)| (id, parent)).collect();
    let mut out = Vec::new();
    for pid in pids {
        if is_descendant(pid, own_pid, &parents) {
            continue;
        }
        let Some(path) = exe_path(pid) else { continue };
        let exe = std::path::Path::new(&path)
            .file_name()
            .map(|s| s.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if exe.is_empty() || exe == "audiodg.exe" {
            continue;
        }
        out.push(AudioApp { pid, label: friendly_name(&path), exe });
    }
    out
}

/// Does the window cover its whole monitor (exclusive or borderless fullscreen)?
/// Games run like that; a maximized browser or chat app doesn't (it leaves the taskbar).
unsafe fn is_fullscreen(hwnd: HWND) -> bool {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
    let mut r = RECT::default();
    if GetWindowRect(hwnd, &mut r).is_err() {
        return false;
    }
    let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
    let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    if !GetMonitorInfoW(mon, &mut mi).as_bool() {
        return false;
    }
    let m = mi.rcMonitor;
    r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom
}

/// The program in front.
pub struct Front {
    pub path: String,
    /// Its file's name in lower case.
    pub exe: String,
    pub title: String,
    /// It fills its whole monitor, like games do.
    pub full: bool,
}

/// What's in front right now, unless it's Windows' own desktop or Rewind.
pub fn front() -> Option<Front> {
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, GetWindowTextW};
    // Protected games don't say where they are, only what they're called.
    let file = |pid: u32| exe_path(pid).or_else(|| processes().into_iter().find(|p| p.0 == pid).map(|p| p.2));
    let name = |path: &str| std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().to_lowercase());
    unsafe {
        let hwnd = GetForegroundWindow();
        let owner = |h: HWND| {
            let mut pid = 0u32;
            GetWindowThreadProcessId(h, Some(&mut pid));
            pid
        };
        let mut pid = owner(hwnd);
        if pid == 0 || pid == std::process::id() {
            return None;
        }
        let mut path = file(pid)?;
        let mut exe = name(&path)?;
        if exe == "applicationframehost.exe" {
            // Store apps sit inside a window of Windows; what's inside it is the program.
            let class = wide("Windows.UI.Core.CoreWindow");
            pid = owner(FindWindowExW(Some(hwnd), None, PCWSTR(class.as_ptr()), PCWSTR::null()).ok()?);
            path = file(pid)?;
            exe = name(&path)?;
        }
        if ["explorer.exe", "searchhost.exe", "shellexperiencehost.exe", "applicationframehost.exe"].contains(&exe.as_str()) {
            return None;
        }
        let mut title = [0u16; 256];
        let n = GetWindowTextW(hwnd, &mut title).max(0) as usize;
        Some(Front { path, exe, title: String::from_utf16_lossy(&title[..n]), full: is_fullscreen(hwnd) })
    }
}
