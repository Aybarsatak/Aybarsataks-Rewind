use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::OnceLock;

use windows::core::PCWSTR;
use windows::Win32::Foundation::HANDLE;

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Performance-counter time in 100ns units (same clock WASAPI stamps packets with).
pub fn qpc_hns() -> u64 {
    use windows::Win32::System::Performance::*;
    static FREQ: OnceLock<i64> = OnceLock::new();
    let f = *FREQ.get_or_init(|| {
        let mut f = 0i64;
        unsafe {
            let _ = QueryPerformanceFrequency(&mut f);
        }
        f
    });
    let mut c = 0i64;
    unsafe {
        let _ = QueryPerformanceCounter(&mut c);
    }
    ((c as i128 * 10_000_000) / f as i128) as u64
}

pub fn qpc_secs() -> f64 {
    qpc_hns() as f64 / 1e7
}

/// "Rewind", or "Rewind-<name>" when REWIND_PROFILE is set (a separate copy for
/// testing: its own data folder, sign-ins, autostart entry and single-instance lock).
pub fn app_id() -> String {
    match std::env::var("REWIND_PROFILE") {
        Ok(p) if !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric()) => format!("Rewind-{p}"),
        _ => "Rewind".into(),
    }
}

pub fn data_dir() -> PathBuf {
    PathBuf::from(std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into())).join(app_id())
}

/// Windows Credential Manager entry for an upload account, e.g. "Rewind/Medal".
pub fn cred_target(service: &str) -> String {
    format!("{}/{service}", app_id())
}

fn known_folder(id: &windows::core::GUID, fallback: &str) -> PathBuf {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    unsafe {
        if let Ok(p) = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as _));
            if !s.is_empty() {
                return PathBuf::from(s);
            }
        }
    }
    PathBuf::from(std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into())).join(fallback)
}

pub fn videos_dir() -> PathBuf {
    known_folder(&windows::Win32::UI::Shell::FOLDERID_Videos, "Videos")
}

pub fn pictures_dir() -> PathBuf {
    known_folder(&windows::Win32::UI::Shell::FOLDERID_Pictures, "Pictures")
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

pub fn modified_ms(m: &std::fs::Metadata) -> u64 {
    m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Replace a file in one step, so a crash or power cut can't leave half of it.
pub fn write_atomic(path: &Path, data: &[u8]) {
    let tmp = path.with_extension("tmp");
    let ok = (|| -> std::io::Result<()> {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if let Err(e) = ok {
        log(&format!("couldn't save {}: {e}", path.display()));
    }
}

/// A pipe with room for `size` bytes, so big video frames go through in few steps.
pub fn big_pipe(size: usize) -> std::io::Result<(std::os::windows::io::OwnedHandle, std::fs::File)> {
    use std::os::windows::io::FromRawHandle;
    let (mut r, mut w) = (HANDLE::default(), HANDLE::default());
    unsafe {
        windows::Win32::System::Pipes::CreatePipe(&mut r, &mut w, None, size as u32)?;
        Ok((std::os::windows::io::OwnedHandle::from_raw_handle(r.0), std::fs::File::from_raw_handle(w.0)))
    }
}

/// Is the app in front a fullscreen one (a game, most likely)?
pub fn game_in_front() -> bool {
    crate::apps::front().is_some_and(|f| f.full)
}

/// Let background work (archiving) step aside for everything else on the PC.
pub fn low_priority_thread() {
    use windows::Win32::System::Threading::*;
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
    }
}

/// Run a child process only when nothing else needs the CPU.
pub fn lower_priority(child: &Child) {
    use windows::Win32::System::Threading::{SetPriorityClass, IDLE_PRIORITY_CLASS};
    unsafe {
        let _ = SetPriorityClass(HANDLE(child.as_raw_handle() as _), IDLE_PRIORITY_CLASS);
    }
}

/// "2026-07" for a time in milliseconds.
pub fn year_month(ms: u64) -> String {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    let t = ms * 10_000 + 116_444_736_000_000_000;
    let ft = FILETIME { dwLowDateTime: t as u32, dwHighDateTime: (t >> 32) as u32 };
    let mut st = SYSTEMTIME::default();
    unsafe {
        let _ = windows::Win32::System::Time::FileTimeToSystemTime(&ft, &mut st);
    }
    format!("{:04}-{:02}", st.wYear, st.wMonth)
}

/// Open a web page in the default browser.
pub fn open_url(url: &str) -> bool {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    if !(url.starts_with("https://") || url.starts_with("http://127.0.0.1:")) {
        return false;
    }
    // Automatic tests note the address instead of opening a browser.
    #[cfg(feature = "live-ui")]
    if let Ok(f) = std::env::var("REWIND_OPENED") {
        return std::fs::write(f, url).is_ok();
    }
    let (op, u) = (wide("open"), wide(url));
    unsafe { ShellExecuteW(None, PCWSTR(op.as_ptr()), PCWSTR(u.as_ptr()), None, None, SW_SHOWNORMAL).0 as isize > 32 }
}

// ---------- problem log (kept small, shown in the feedback form's diagnostics) ----------

/// Take the user's folder and name out of a text.
pub fn scrub(s: &str) -> String {
    let mut o = s.to_string();
    if let Ok(home) = std::env::var("USERPROFILE") {
        for h in [home.clone(), home.replace('\\', "/")] {
            o = o.replace(&h, "~");
        }
    }
    o
}

pub fn log(text: &str) {
    use std::io::Write;
    eprintln!("{text}");
    let p = data_dir().join("rewind.log");
    if p.metadata().is_ok_and(|m| m.len() > 200_000) {
        let _ = std::fs::rename(&p, p.with_extension("old.log"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
        let _ = writeln!(f, "{}  {}", local_stamp(), scrub(text));
    }
}

pub fn recent_log(lines: usize) -> String {
    let t = std::fs::read_to_string(data_dir().join("rewind.log")).unwrap_or_default();
    let all: Vec<&str> = t.lines().collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

pub fn windows_version() -> String {
    use windows::Win32::System::Registry::*;
    let get = |name: &str| -> String {
        let (k, n) = (wide(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"), wide(name));
        let mut buf = [0u16; 128];
        let mut size = 256u32;
        unsafe {
            if RegGetValueW(HKEY_LOCAL_MACHINE, PCWSTR(k.as_ptr()), PCWSTR(n.as_ptr()), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as _), Some(&mut size)).is_err() {
                return String::new();
            }
        }
        String::from_utf16_lossy(&buf[..buf.iter().position(|c| *c == 0).unwrap_or(0)])
    };
    let build = get("CurrentBuildNumber");
    let eleven = build.parse::<u32>().is_ok_and(|b| b >= 22000);
    format!("Windows {} {} (build {build})", if eleven { "11" } else { "10" }, get("DisplayVersion"))
}

pub fn gpu_name() -> String {
    use windows::Win32::Graphics::Dxgi::*;
    unsafe {
        CreateDXGIFactory1::<IDXGIFactory1>()
            .ok()
            .and_then(|f| f.EnumAdapters1(0).ok())
            .and_then(|a| a.GetDesc1().ok())
            .map(|d| String::from_utf16_lossy(&d.Description).trim_end_matches('\0').to_string())
            .unwrap_or_default()
    }
}

pub fn local_stamp() -> String {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02} {:02}-{:02}-{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

pub fn ffmpeg_path() -> PathBuf {
    static P: OnceLock<PathBuf> = OnceLock::new();
    P.get_or_init(|| {
        if let Ok(exe) = std::env::current_exe() {
            let p = exe.with_file_name("ffmpeg.exe");
            if p.exists() {
                return p;
            }
        }
        if let Ok(la) = std::env::var("LOCALAPPDATA") {
            let p = PathBuf::from(&la).join(r"Microsoft\WinGet\Links\ffmpeg.exe");
            if p.exists() {
                return p;
            }
            // winget's Gyan.FFmpeg package: Packages\Gyan.FFmpeg_*\ffmpeg-*\bin\ffmpeg.exe
            let pk = PathBuf::from(&la).join(r"Microsoft\WinGet\Packages");
            for e in std::fs::read_dir(pk).into_iter().flatten().flatten() {
                if e.file_name().to_string_lossy().starts_with("Gyan.FFmpeg") {
                    for f in std::fs::read_dir(e.path()).into_iter().flatten().flatten() {
                        let p = f.path().join(r"bin\ffmpeg.exe");
                        if p.exists() {
                            return p;
                        }
                    }
                }
            }
        }
        PathBuf::from("ffmpeg")
    })
    .clone()
}

pub fn ffmpeg() -> Command {
    let mut c = Command::new(ffmpeg_path());
    c.creation_flags(CREATE_NO_WINDOW);
    c.arg("-hide_banner").arg("-nostdin");
    c
}

/// PCI vendor id of the graphics card the screen grabber uses (0x10DE NVIDIA,
/// 0x1002 AMD, 0x8086 Intel), or 0 if unknown.
pub fn gpu_vendor() -> u32 {
    use windows::Win32::Graphics::Dxgi::*;
    unsafe {
        CreateDXGIFactory1::<IDXGIFactory1>()
            .ok()
            .and_then(|f| f.EnumAdapters1(0).ok())
            .and_then(|a| a.GetDesc1().ok())
            .map(|d| d.VendorId)
            .unwrap_or(0)
    }
}

/// FFmpeg that reads its input from stdin.
pub fn ffmpeg_stdin() -> Command {
    let mut c = Command::new(ffmpeg_path());
    c.creation_flags(CREATE_NO_WINDOW);
    c.arg("-hide_banner");
    c
}

pub fn kill(pid: u32) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, pid) {
            let _ = TerminateProcess(h, 1);
            let _ = CloseHandle(h);
        }
    }
}

/// Put text on the Windows clipboard.
pub fn set_clipboard(text: &str) -> bool {
    use windows::Win32::Foundation::{HANDLE, HGLOBAL};
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    const CF_UNICODETEXT: u32 = 13;
    let w = wide(text);
    unsafe {
        for _ in 0..10 {
            if OpenClipboard(None).is_ok() {
                let _ = EmptyClipboard();
                let ok = (|| -> Option<()> {
                    let h: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2).ok()?;
                    let p = GlobalLock(h) as *mut u16;
                    if p.is_null() {
                        return None;
                    }
                    std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
                    let _ = GlobalUnlock(h);
                    SetClipboardData(CF_UNICODETEXT, Some(HANDLE(h.0))).ok()?;
                    Some(())
                })()
                .is_some();
                let _ = CloseClipboard();
                return ok;
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
    }
    false
}

/// Put a file on the clipboard, the way Explorer does, so it can be pasted into a chat.
pub fn set_clipboard_file(path: &Path) -> bool {
    // Test builds can write it down instead, so that testing leaves the clipboard alone.
    #[cfg(feature = "live-ui")]
    if let Ok(f) = std::env::var("REWIND_CLIPPED") {
        return std::fs::write(f, path.to_string_lossy().as_bytes()).is_ok();
    }
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    use windows::Win32::UI::Shell::DROPFILES;
    const CF_HDROP: u32 = 15;
    let mut names = wide(&path.to_string_lossy());
    names.push(0); // the list ends with an empty name
    let head = std::mem::size_of::<DROPFILES>();
    unsafe {
        for _ in 0..10 {
            if OpenClipboard(None).is_err() {
                std::thread::sleep(std::time::Duration::from_millis(30));
                continue;
            }
            let _ = EmptyClipboard();
            let ok = (|| -> Option<()> {
                let h = GlobalAlloc(GMEM_MOVEABLE, head + names.len() * 2).ok()?;
                let p = GlobalLock(h) as *mut u8;
                if p.is_null() {
                    return None;
                }
                (p as *mut DROPFILES).write_unaligned(DROPFILES { pFiles: head as u32, fWide: true.into(), ..Default::default() });
                std::ptr::copy_nonoverlapping(names.as_ptr() as *const u8, p.add(head), names.len() * 2);
                let _ = GlobalUnlock(h);
                SetClipboardData(CF_HDROP, Some(HANDLE(h.0))).ok()?;
                Some(())
            })()
            .is_some();
            let _ = CloseClipboard();
            return ok;
        }
    }
    false
}

/// Start Rewind (hidden in the tray) when Windows starts, or stop doing so.
pub fn set_autostart(on: bool) {
    use windows::Win32::System::Registry::*;
    let key = wide(r"Software\Microsoft\Windows\CurrentVersion\Run");
    let name = wide(&app_id());
    unsafe {
        let mut hk = HKEY::default();
        if RegCreateKeyW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), &mut hk).is_err() {
            return;
        }
        if on {
            let exe = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
            let val = wide(&format!("\"{exe}\" --tray"));
            let bytes = std::slice::from_raw_parts(val.as_ptr() as *const u8, val.len() * 2);
            let _ = RegSetValueExW(hk, PCWSTR(name.as_ptr()), None, REG_SZ, Some(bytes));
        } else {
            let _ = RegDeleteValueW(hk, PCWSTR(name.as_ptr()));
        }
        let _ = RegCloseKey(hk);
    }
}

/// Save a secret (an upload login) in Windows Credential Manager.
pub fn cred_write(target: &str, user: &str, secret: &str) -> bool {
    use windows::Win32::Security::Credentials::*;
    let t = wide(target);
    let u = wide(user);
    let blob = secret.as_bytes();
    let cred = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: windows::core::PWSTR(t.as_ptr() as _),
        UserName: windows::core::PWSTR(u.as_ptr() as _),
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: blob.as_ptr() as _,
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        ..Default::default()
    };
    unsafe { CredWriteW(&cred, 0).is_ok() }
}

/// Read a secret saved with `cred_write`: (user, secret).
pub fn cred_read(target: &str) -> Option<(String, String)> {
    use windows::Win32::Security::Credentials::*;
    let t = wide(target);
    unsafe {
        let mut p: *mut CREDENTIALW = std::ptr::null_mut();
        CredReadW(PCWSTR(t.as_ptr()), CRED_TYPE_GENERIC, None, &mut p).ok()?;
        let c = &*p;
        let user = c.UserName.to_string().unwrap_or_default();
        let secret = String::from_utf8_lossy(std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize)).into_owned();
        CredFree(p as _);
        Some((user, secret))
    }
}

pub fn cred_delete(target: &str) {
    use windows::Win32::Security::Credentials::*;
    let t = wide(target);
    unsafe {
        let _ = CredDeleteW(PCWSTR(t.as_ptr()), CRED_TYPE_GENERIC, None);
    }
}

/// Put a child process in a job that is killed when Rewind exits (even on a crash).
pub fn tie_to_app(child: &Child) {
    use windows::Win32::System::JobObjects::*;
    static JOB: OnceLock<isize> = OnceLock::new();
    let job = *JOB.get_or_init(|| unsafe {
        let Ok(job) = CreateJobObjectW(None, PCWSTR::null()) else { return 0 };
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let _ = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const _,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        job.0 as isize
    });
    if job != 0 {
        unsafe {
            let _ = AssignProcessToJobObject(HANDLE(job as _), HANDLE(child.as_raw_handle() as _));
        }
    }
}

/// How many bytes are free on the disk a folder is on.
pub fn free_space(dir: &Path) -> Option<u64> {
    let d = wide(&dir.to_string_lossy());
    let mut free = 0;
    unsafe { windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(PCWSTR(d.as_ptr()), Some(&mut free), None, None) }.ok()?;
    Some(free)
}

/// Move files to the Recycle Bin (recoverable), not a permanent delete.
pub fn recycle(paths: &[PathBuf]) -> bool {
    use windows::Win32::UI::Shell::*;
    if paths.is_empty() {
        return true;
    }
    let mut from: Vec<u16> = Vec::new();
    for p in paths {
        from.extend(p.to_string_lossy().encode_utf16());
        from.push(0);
    }
    from.push(0);
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI).0 as u16,
        ..Default::default()
    };
    unsafe { SHFileOperationW(&mut op) == 0 }
}

/// Open an Explorer window on `folder` with `files` highlighted.
pub fn reveal(folder: &Path, files: &[PathBuf]) {
    use windows::Win32::System::Com::*;
    use windows::Win32::UI::Shell::*;
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let f = wide(&folder.to_string_lossy());
        let fp = ILCreateFromPathW(PCWSTR(f.as_ptr()));
        if fp.is_null() {
            let _ = Command::new("explorer").arg(folder).spawn();
            return;
        }
        use windows::Win32::UI::Shell::Common::ITEMIDLIST;
        let items: Vec<*const ITEMIDLIST> = files
            .iter()
            .map(|p| {
                let w = wide(&p.to_string_lossy());
                ILCreateFromPathW(PCWSTR(w.as_ptr())) as *const ITEMIDLIST
            })
            .filter(|p| !p.is_null())
            .collect();
        let ok = SHOpenFolderAndSelectItems(fp, Some(&items), 0).is_ok();
        for i in &items {
            ILFree(Some(*i));
        }
        ILFree(Some(fp));
        if !ok {
            let _ = Command::new("explorer").arg(folder).spawn();
        }
    }
}

/// Returns false if another copy of Rewind is already running (and asks that copy
/// to show its window).
pub fn single_instance() -> bool {
    use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows::Win32::System::Threading::{CreateMutexW, OpenEventW, SetEvent, EVENT_MODIFY_STATE};
    let name = wide(&format!("Local\\{}.SingleInstance", app_id()));
    unsafe {
        let h = CreateMutexW(None, true, PCWSTR(name.as_ptr()));
        let already = GetLastError() == ERROR_ALREADY_EXISTS;
        std::mem::forget(h);
        if already {
            let ev = wide(&format!("Local\\{}.Open", app_id()));
            if let Ok(e) = OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(ev.as_ptr())) {
                let _ = SetEvent(e);
            }
        }
        !already
    }
}

/// Call `f` whenever a second launch of Rewind asks this one to show its window.
pub fn on_open_request(f: impl Fn() + Send + 'static) {
    on_signal("Open", f);
}

/// Call `f` when the uninstaller asks the running Rewind to quit.
pub fn on_quit_request(f: impl Fn() + Send + 'static) {
    on_signal("Quit", f);
}

/// Ask a running Rewind to quit, and wait (up to 15 s) until it has.
pub fn quit_running() {
    use windows::Win32::System::Threading::{OpenEventW, OpenMutexW, SetEvent, EVENT_MODIFY_STATE, SYNCHRONIZATION_SYNCHRONIZE};
    let ev = wide(&format!("Local\\{}.Quit", app_id()));
    let mx = wide(&format!("Local\\{}.SingleInstance", app_id()));
    unsafe {
        if let Ok(e) = OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(ev.as_ptr())) {
            let _ = SetEvent(e);
            let _ = windows::Win32::Foundation::CloseHandle(e);
        }
        for _ in 0..75 {
            match OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, PCWSTR(mx.as_ptr())) {
                Ok(h) => {
                    let _ = windows::Win32::Foundation::CloseHandle(h);
                    std::thread::sleep(std::time::Duration::from_millis(200));
                }
                Err(_) => return,
            }
        }
    }
}

fn on_signal(what: &str, f: impl Fn() + Send + 'static) {
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject, INFINITE};
    let ev = wide(&format!("Local\\{}.{what}", app_id()));
    let Ok(h) = (unsafe { CreateEventW(None, false, false, PCWSTR(ev.as_ptr())) }) else { return };
    let raw = h.0 as isize;
    std::thread::spawn(move || loop {
        unsafe { WaitForSingleObject(HANDLE(raw as _), INFINITE) };
        f();
    });
}

pub fn pct_encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

pub fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = |c: u8| (c as char).to_digit(16);
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A plain file name with no path parts, safe to join onto our folders.
pub fn safe_name(s: &str) -> bool {
    !s.is_empty() && !s.contains(['/', '\\', ':']) && !s.contains("..")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// In a window station of its own, which has its own clipboard, so what the user copied
    /// stays. Needs a process of its own: `cargo test --release clipboard -- --ignored`
    #[test]
    #[ignore]
    fn clipboard_text_and_files() {
        use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
        use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
        use windows::Win32::Foundation::HGLOBAL;
        use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
        #[link(name = "user32")]
        unsafe extern "system" {
            fn CreateWindowStationW(name: *const u16, flags: u32, access: u32, security: *const std::ffi::c_void) -> isize;
            fn SetProcessWindowStation(station: isize) -> i32;
        }
        unsafe {
            let station = CreateWindowStationW(std::ptr::null(), 0, 0x37F, std::ptr::null());
            assert!(station != 0 && SetProcessWindowStation(station) != 0, "no window station of its own");
            assert!(OpenClipboard(None).is_ok() && GetClipboardData(13).is_err(), "this one starts empty");
            let _ = CloseClipboard();

            let p = Path::new(r"C:\Clips\Größe ü – 日本 (Discord).mp4");
            assert!(set_clipboard_file(p));
            OpenClipboard(None).unwrap();
            let h = GetClipboardData(15).unwrap();
            let mut b = [0u16; 300];
            assert_eq!(DragQueryFileW(HDROP(h.0), u32::MAX, None), 1, "exactly one file");
            let n = DragQueryFileW(HDROP(h.0), 0, Some(&mut b)) as usize;
            assert_eq!(String::from_utf16_lossy(&b[..n]), p.to_string_lossy());
            let _ = CloseClipboard();

            assert!(set_clipboard("https://medal.tv/ü"));
            OpenClipboard(None).unwrap();
            assert!(GetClipboardData(15).is_err(), "the file is gone");
            let h = HGLOBAL(GetClipboardData(13).unwrap().0);
            let t = GlobalLock(h) as *const u16;
            let n = (0..100).take_while(|&i| *t.add(i) != 0).count();
            assert_eq!(String::from_utf16_lossy(std::slice::from_raw_parts(t, n)), "https://medal.tv/ü");
            let _ = GlobalUnlock(h);
            let _ = CloseClipboard();
        }
    }
}
