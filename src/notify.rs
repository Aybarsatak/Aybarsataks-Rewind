//! Windows notifications, shown from Rewind's tray icon.

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Shell::*;

fn copy(to: &mut [u16], s: &str) {
    let w: Vec<u16> = s.encode_utf16().take(to.len() - 1).collect();
    to[..w.len()].copy_from_slice(&w);
}

/// `tray` is the tray icon's hidden window.
pub fn show(tray: isize, title: &str, text: &str) {
    let mut d = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: HWND(tray as _),
        uID: 1, // Rewind has one tray icon, and tray-icon numbers them from 1
        uFlags: NIF_INFO,
        // Quiet: the clip sound is Rewind's sound. Held back during games by Windows itself.
        dwInfoFlags: NIIF_USER | NIIF_LARGE_ICON | NIIF_NOSOUND | NIIF_RESPECT_QUIET_TIME,
        ..Default::default()
    };
    copy(&mut d.szInfoTitle, title);
    copy(&mut d.szInfo, text);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
    }
}
