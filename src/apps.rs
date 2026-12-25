//! Which apps are making sound right now, and friendly names for processes.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use windows::core::{Interface, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

#[derive(Clone, Debug, Default)]
pub struct AudioApp {
    pub pid: u32,
    /// Lower-case executable name, e.g. "discord.exe". Used as the track id.
    pub exe: String,
    /// Friendly name, e.g. "Discord".
    pub label: String,
    /// It has sound open now, not just a moment ago.
    pub here: bool,
    /// Something is playing.
    active: bool,
    /// The programs that started it, the nearest first.
    above: Vec<u32>,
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

/// The files of every running program, in lower case.
pub fn running() -> HashSet<String> {
    processes().into_iter().map(|p| p.2.to_lowercase()).collect()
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

/// When a program was started, in Windows' own units.
fn started(pid: u32) -> Option<u64> {
    use windows::Win32::Foundation::FILETIME;
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut t = [FILETIME::default(); 4];
        let [a, b, c, d] = &mut t;
        let ok = GetProcessTimes(h, a, b, c, d).is_ok();
        let _ = CloseHandle(h);
        ok.then_some((t[0].dwHighDateTime as u64) << 32 | t[0].dwLowDateTime as u64)
    }
}

/// The programs that started this one, the nearest first.
fn above(pid: u32, parents: &HashMap<u32, u32>) -> Vec<u32> {
    let mut out = Vec::new();
    let (mut p, mut born) = (pid, started(pid));
    while let Some(&up) = parents.get(&p).filter(|up| **up != 0 && **up != p && out.len() < 16) {
        // Windows gives out numbers again: a "parent" that's younger is somebody else.
        let Some(t) = started(up).filter(|t| born.is_none_or(|b| *t <= b)) else { break };
        out.push(up);
        (p, born) = (up, Some(t));
    }
    out
}

/// Follows which programs have sound. That's asked all the time and hardly ever changes, so
/// everything that can be remembered is.
#[derive(Default)]
pub struct Sounds {
    devices: Vec<Output>,
    looked: Option<Instant>,
    /// Programs with sound now or a moment ago, and when that was. `None`: nothing to record,
    /// like Rewind itself.
    known: HashMap<u32, (Option<AudioApp>, Instant)>,
    /// Programs that are recorded together with what they started.
    whole: HashSet<u32>,
}

/// An output device.
struct Output {
    id: String,
    device: IMMDevice,
    sessions: IAudioSessionManager2,
    /// The only program that plays there, if Rewind doesn't hear it: once Rewind records a
    /// program, it has a sound session there as well.
    only: Option<u32>,
    /// Whether that one has the device to itself, and when Windows said so.
    asked: Option<(u32, Instant, bool)>,
}

impl Output {
    /// Does somebody have it to themselves? Then Windows lets nobody else open it.
    fn taken(&self) -> bool {
        const ASKING: windows::core::GUID = windows::core::GUID::from_u128(0x5a1f7c52_6f0b_4b0e_9d53_2f4c6e0f8a11);
        let ask = || unsafe {
            let c: IAudioClient = self.device.Activate(CLSCTX_ALL, None)?;
            let f = c.GetMixFormat()?;
            let r = c.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_SESSIONFLAGS_EXPIREWHENUNOWNED | AUDCLNT_SESSIONFLAGS_DISPLAY_HIDE, 200_000, 0, f, Some(&ASKING));
            CoTaskMemFree(Some(f as _));
            r
        };
        ask().is_err_and(|e| e.code() == AUDCLNT_E_DEVICE_IN_USE)
    }
}

impl Sounds {
    /// The programs whose sound should be recorded right now.
    pub fn now(&mut self, ignored: impl Fn(&str) -> bool) -> Vec<AudioApp> {
        if self.looked.is_none_or(|t| t.elapsed() > Duration::from_secs(3)) {
            self.looked = Some(Instant::now());
            if let Err(e) = self.find_devices() {
                eprintln!("sound devices: {e}");
            }
        }
        let open = self.sessions();
        let fresh: Vec<u32> = open.keys().copied().filter(|p| self.known.get(p).is_none_or(|(a, _)| a.as_ref().is_some_and(|a| !a.here && exe_path(*p).is_some_and(|f| file_name(&f) != a.exe)))).collect();
        if !fresh.is_empty() {
            let all = processes();
            let parents: HashMap<u32, u32> = all.iter().map(|(id, parent, _)| (*id, *parent)).collect();
            for pid in fresh {
                self.known.insert(pid, (who(pid, above(pid, &parents), &all), Instant::now()));
            }
        }
        for (pid, (app, seen)) in self.known.iter_mut() {
            let now = open.get(pid);
            if now.is_some() {
                *seen = Instant::now();
            }
            if let Some(a) = app {
                (a.here, a.active) = (now.is_some(), now == Some(&true));
            }
        }
        // Programs close their sound and open it again; don't let go at once.
        self.known.retain(|_, (_, seen)| seen.elapsed() < Duration::from_secs(60));
        let mut all: Vec<AudioApp> = self.known.values().filter_map(|(a, _)| a.clone()).collect();
        all.sort_by_key(|a| a.pid);
        let chosen = choose(&all, &mut self.whole);
        all.retain(|a| chosen.contains(&a.pid) && !ignored(&a.exe));
        all
    }

    /// The programs that have a sound device to themselves, as of the last `now`. Some players can
    /// ask for that, like Spotify with its "Exclusive Mode". Then other programs can't play
    /// there, and Windows gives nobody the sound to record.
    pub fn alone(&mut self, ignored: impl Fn(&str) -> bool) -> Vec<String> {
        let mut out = Vec::new();
        for o in &mut self.devices {
            let Some(pid) = o.only else {
                o.asked = None;
                continue;
            };
            let Some((Some(a), _)) = self.known.get(&pid) else { continue };
            if ignored(&a.exe) {
                continue;
            }
            let yes = match o.asked {
                Some((p, at, yes)) if p == pid && at.elapsed() < Duration::from_secs(20) => yes,
                _ => o.taken(),
            };
            if o.asked.is_none_or(|(p, at, _)| p != pid || at.elapsed() >= Duration::from_secs(20)) {
                o.asked = Some((pid, Instant::now(), yes));
            }
            if yes && !out.contains(&a.label) {
                out.push(a.label.clone());
            }
        }
        out
    }

    fn find_devices(&mut self) -> windows::core::Result<()> {
        unsafe {
            let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let list = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            let mut now = Vec::new();
            for i in 0..list.GetCount()? {
                let Ok(d) = list.Item(i) else { continue };
                let id = d.GetId().map(|p| {
                    let s = p.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(p.0 as _));
                    s
                });
                let Ok(id) = id else { continue };
                match self.devices.iter().position(|o| o.id == id) {
                    Some(k) => now.push(self.devices.swap_remove(k)),
                    None => now.extend(d.Activate(CLSCTX_ALL, None).ok().map(|sessions| Output { id, device: d, sessions, only: None, asked: None })),
                }
            }
            self.devices = now;
        }
        Ok(())
    }

    /// Every program with a sound session on any output device, and whether it plays.
    fn sessions(&mut self) -> HashMap<u32, bool> {
        let mut open: HashMap<u32, bool> = HashMap::new();
        for o in &mut self.devices {
            let mut playing = HashSet::new();
            unsafe {
                let Ok(list) = o.sessions.GetSessionEnumerator() else {
                    self.looked = None; // that device is gone
                    continue;
                };
                for j in 0..list.GetCount().unwrap_or(0) {
                    let Ok(c) = list.GetSession(j) else { continue };
                    let state = c.GetState().unwrap_or_default();
                    let Ok(c) = c.cast::<IAudioSessionControl2>() else { continue };
                    if state == AudioSessionStateExpired || c.IsSystemSoundsSession() == windows::Win32::Foundation::S_OK {
                        continue;
                    }
                    if let Some(pid) = c.GetProcessId().ok().filter(|p| *p != 0) {
                        *open.entry(pid).or_default() |= state == AudioSessionStateActive;
                        if state == AudioSessionStateActive {
                            playing.insert(pid);
                        }
                    }
                }
            }
            o.only = playing.iter().next().copied().filter(|p| playing.len() == 1 && *p != std::process::id());
        }
        open
    }
}

fn file_name(path: &str) -> String {
    std::path::Path::new(path).file_name().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// What a program with sound is, unless it's nothing to record: Rewind itself, its window.
fn who(pid: u32, above: Vec<u32>, all: &[(u32, u32, String)]) -> Option<AudioApp> {
    let own = std::process::id();
    if pid == own || above.contains(&own) {
        return None;
    }
    // Protected games don't say where they are, only what they're called.
    let path = exe_path(pid).or_else(|| all.iter().find(|p| p.0 == pid).map(|p| p.2.clone()))?;
    let exe = file_name(&path);
    (!exe.is_empty() && exe != "audiodg.exe").then(|| AudioApp { pid, label: friendly_name(&path), exe, above, ..Default::default() })
}

/// Which of them to record. Windows puts what a program started into its recording as well, so
/// with one for each the sound of a game would be there twice: once more as "Steam". The
/// launcher is left out then. If the other one is busy itself, say with a call, both stay
/// together (`whole`), so nothing gets lost.
fn choose(all: &[AudioApp], whole: &mut HashSet<u32>) -> Vec<u32> {
    let up = |a: &AudioApp| a.above.iter().find(|p| all.iter().any(|b| b.pid == **p)).copied();
    let mut todo: Vec<&AudioApp> = all.iter().filter(|a| up(a).is_none()).collect();
    let mut out = Vec::new();
    while let Some(a) = todo.pop() {
        let alone = all.iter().filter(|b| b.above.contains(&a.pid)).all(|b| b.exe == a.exe);
        if alone || (!crate::games::launcher(&a.exe) && (a.active || whole.contains(&a.pid))) {
            // Once nothing it started has sound any more, that's over.
            if alone {
                whole.remove(&a.pid);
            } else {
                whole.insert(a.pid);
            }
            out.push(a.pid);
        } else {
            todo.extend(all.iter().filter(|b| up(b) == Some(a.pid)));
        }
    }
    whole.retain(|p| out.contains(p));
    out
}

/// Does the window cover its whole monitor (exclusive or borderless fullscreen)?
/// Games run like that; a maximized browser or chat app doesn't (it leaves the taskbar).
/// The monitor a window is on, by Windows' name for it, and which part of it the window
/// covers: left, top, right and bottom, from 0 to 1. A game in full screen covers all of it.
unsafe fn place(hwnd: HWND) -> Option<(String, [f32; 4])> {
    use windows::Win32::Foundation::{POINT, RECT};
    use windows::Win32::Graphics::Gdi::{ClientToScreen, GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST};
    use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
    let mut mi = MONITORINFOEXW { monitorInfo: MONITORINFO { cbSize: std::mem::size_of::<MONITORINFOEXW>() as u32, ..Default::default() }, ..Default::default() };
    if !GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut mi as *mut _ as *mut MONITORINFO).as_bool() {
        return None;
    }
    let m = mi.monitorInfo.rcMonitor;
    let (mut r, mut p) = (RECT::default(), POINT::default());
    GetClientRect(hwnd, &mut r).ok()?;
    let _ = ClientToScreen(hwnd, &mut p);
    let part = |v: i32, from: i32, to: i32| ((v - from) as f32 / (to - from).max(1) as f32).clamp(0.0, 1.0);
    let n = mi.szDevice.iter().position(|c| *c == 0).unwrap_or(mi.szDevice.len());
    Some((String::from_utf16_lossy(&mi.szDevice[..n]), [part(p.x, m.left, m.right), part(p.y, m.top, m.bottom), part(p.x + r.right, m.left, m.right), part(p.y + r.bottom, m.top, m.bottom)]))
}

/// Does this program still run? Looks once and lets go again: some games' protection
/// doesn't like it when another program holds on to them.
pub fn alive(pid: u32) -> bool {
    unsafe {
        match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            Ok(h) => {
                let mut code = 0;
                let ok = GetExitCodeProcess(h, &mut code).is_ok();
                let _ = CloseHandle(h);
                !ok || code == windows::Win32::Foundation::STILL_ACTIVE.0 as u32
            }
            // It may simply not tell.
            Err(_) => processes().iter().any(|p| p.0 == pid),
        }
    }
}

/// The program in front.
pub struct Front {
    pub pid: u32,
    pub path: String,
    /// Its file's name in lower case.
    pub exe: String,
    pub title: String,
    /// It fills its whole monitor, like games do.
    pub full: bool,
    /// Which monitor it's on, and which part of that it covers (see `place`).
    pub device: String,
    pub area: [f32; 4],
}

/// A game that's only played by a test (see Cargo.toml).
#[cfg(feature = "live-ui")]
pub fn stage() -> Option<serde_json::Value> {
    let b = std::fs::read(std::env::var("REWIND_STAGE").ok()?).unwrap_or_default();
    Some(serde_json::from_slice(&b).unwrap_or_default())
}

/// What's in front right now, unless it's Windows' own desktop or Rewind.
pub fn front() -> Option<Front> {
    #[cfg(feature = "live-ui")]
    if let Some(v) = stage() {
        let path = v["path"].as_str()?.to_string();
        let exe = path.rsplit('\\').next()?.to_lowercase();
        let device = crate::display::get(0).map(|d| d.device).unwrap_or_default();
        return Some(Front { pid: v["pid"].as_u64()? as u32, path, exe, title: v["title"].as_str().unwrap_or_default().into(), full: true, device, area: [0.0, 0.0, 1.0, 1.0] });
    }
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
        let (device, area) = place(hwnd).unwrap_or((String::new(), [0.0, 0.0, 1.0, 1.0]));
        Some(Front { pid, path, exe, title: String::from_utf16_lossy(&title[..n]), full: area == [0.0, 0.0, 1.0, 1.0], device, area })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_sound_is_recorded_twice() {
        let app = |pid: u32, exe: &str, active: bool, above: &[u32]| AudioApp { pid, exe: exe.into(), active, above: above.to_vec(), here: true, ..Default::default() };
        let pick = |all: &[AudioApp], whole: &mut HashSet<u32>| {
            let mut l = choose(all, whole);
            l.sort();
            l
        };
        let once = |all: &[AudioApp]| pick(all, &mut HashSet::new());
        assert_eq!(once(&[app(1, "steam.exe", false, &[9])]), [1]);
        assert_eq!(once(&[app(1, "steam.exe", true, &[]), app(2, "cs2.exe", true, &[1])]), [2]);
        assert_eq!(once(&[app(1, "steam.exe", false, &[]), app(2, "steamwebhelper.exe", true, &[1]), app(3, "cs2.exe", true, &[8, 1])]), [2, 3]);
        assert_eq!(once(&[app(1, "steam.exe", false, &[]), app(2, "start.exe", false, &[1]), app(3, "game.exe", true, &[2, 1])]), [3]);
        // The same program twice: the upper one has it all.
        assert_eq!(once(&[app(1, "discord.exe", false, &[]), app(2, "discord.exe", true, &[1]), app(3, "brave.exe", true, &[])]), [1, 3]);
        // In a call, then something is started from there: together, also when the call is over.
        let mut w = HashSet::new();
        assert_eq!(pick(&[app(1, "talk.exe", true, &[]), app(2, "game.exe", true, &[1])], &mut w), [1]);
        assert_eq!(pick(&[app(1, "talk.exe", false, &[]), app(2, "game.exe", true, &[1])], &mut w), [1]);
        assert_eq!(pick(&[app(1, "talk.exe", false, &[])], &mut w), [1]);
        assert_eq!(pick(&[app(1, "talk.exe", false, &[]), app(3, "game.exe", true, &[1])], &mut w), [3]);
    }
}
