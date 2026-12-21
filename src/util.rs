use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::OnceLock;

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::HANDLE;

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn wide(s: &str) -> Vec<u16> {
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

pub fn videos_dir() -> PathBuf {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Videos, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    unsafe {
        if let Ok(p) = SHGetKnownFolderPath(&FOLDERID_Videos, KF_FLAG_DEFAULT, None) {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as _));
            if !s.is_empty() {
                return PathBuf::from(s);
            }
        }
    }
    PathBuf::from(std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into())).join("Videos")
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

/// Monitors in the order FFmpeg's screen grabber numbers them: (label, width, height).
pub fn monitors() -> Vec<(String, i32, i32)> {
    use windows::Win32::Graphics::Dxgi::*;
    let mut out = Vec::new();
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else { return out };
        let Ok(adapter) = factory.EnumAdapters1(0) else { return out };
        let mut i = 0;
        while let Ok(o) = adapter.EnumOutputs(i) {
            if let Ok(d) = o.GetDesc() {
                let r = d.DesktopCoordinates;
                let (w, h) = (r.right - r.left, r.bottom - r.top);
                let main = r.left == 0 && r.top == 0;
                out.push((format!("Monitor {} ({w}×{h}{})", i + 1, if main { ", main" } else { "" }), w, h));
            }
            i += 1;
        }
    }
    out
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

/// Play a WAV file without blocking.
pub fn play_wav(path: &Path) {
    use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_FILENAME, SND_NODEFAULT};
    let w = wide(&path.to_string_lossy());
    unsafe {
        let _ = PlaySoundW(PCWSTR(w.as_ptr()), None, SND_FILENAME | SND_ASYNC | SND_NODEFAULT);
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

pub fn beep() {
    use windows::Win32::System::Diagnostics::Debug::MessageBeep;
    use windows::Win32::UI::WindowsAndMessaging::MB_ICONASTERISK;
    unsafe {
        let _ = MessageBeep(MB_ICONASTERISK);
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

#[allow(dead_code)]
pub fn pwstr_to_string(p: PWSTR) -> String {
    unsafe { p.to_string().unwrap_or_default() }
}
