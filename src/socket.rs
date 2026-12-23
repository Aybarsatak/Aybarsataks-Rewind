//! A small WebSocket client on Windows' own HTTP library, so the program doesn't grow for it.
//! One thread waits in `receive`; any thread may `send` or `close`.

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::Mutex;

use anyhow::{anyhow, bail, Result};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Networking::WinHttp::*;

/// Nothing at all for this long means the line is dead. (Medal's chat says something every
/// 25 seconds.)
const SILENCE_MS: i32 = 70_000;
const BIGGEST: usize = 8 << 20;

struct Handle(AtomicPtr<c_void>);

impl Handle {
    fn new(h: *mut c_void) -> Result<Self> {
        if h.is_null() {
            return Err(windows::core::Error::from_win32().into());
        }
        Ok(Self(AtomicPtr::new(h)))
    }

    fn get(&self) -> *mut c_void {
        self.0.load(Ordering::SeqCst)
    }

    fn close(&self) {
        let h = self.0.swap(null_mut(), Ordering::SeqCst);
        if !h.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(h);
            }
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.close();
    }
}

pub struct Socket {
    // Dropped in this order: the line itself before what it came from.
    line: Handle,
    _connect: Handle,
    _session: Handle,
    sending: Mutex<()>,
}

impl Socket {
    /// Connect to a wss:// address (or ws:// on this PC, for tests).
    pub fn connect(url: &str) -> Result<Self> {
        let (secure, rest) = match (url.strip_prefix("wss://"), url.strip_prefix("ws://")) {
            (Some(r), _) => (true, r),
            (_, Some(r)) if r.starts_with("127.0.0.1:") => (false, r),
            _ => bail!("not a safe address"),
        };
        let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
        let (host, port) = match host.split_once(':') {
            Some((h, p)) => (h, p.parse()?),
            None => (host, 443u16),
        };
        unsafe {
            let session = Handle::new(WinHttpOpen(&HSTRING::from(crate::upload::USER_AGENT), WINHTTP_ACCESS_TYPE_NO_PROXY, PCWSTR::null(), PCWSTR::null(), 0))?;
            WinHttpSetTimeouts(session.get(), 10_000, 12_000, 15_000, SILENCE_MS)?;
            let connect = Handle::new(WinHttpConnect(session.get(), &HSTRING::from(host), port, 0))?;
            let flags = WINHTTP_FLAG_ESCAPE_DISABLE | if secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
            let request = Handle::new(WinHttpOpenRequest(connect.get(), w!("GET"), &HSTRING::from(format!("/{path}")), PCWSTR::null(), PCWSTR::null(), null(), flags))?;
            WinHttpSetOption(Some(request.get()), WINHTTP_OPTION_UPGRADE_TO_WEB_SOCKET, None)?;
            WinHttpSendRequest(request.get(), None, None, 0, 0, 0)?;
            WinHttpReceiveResponse(request.get(), null_mut())?;
            let (mut code, mut len) = (0u32, 4u32);
            WinHttpQueryHeaders(request.get(), WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, PCWSTR::null(), Some(&mut code as *mut u32 as _), &mut len, null_mut())?;
            if code != 101 {
                bail!("the server answered {code}");
            }
            let line = Handle::new(WinHttpWebSocketCompleteUpgrade(request.get(), None))?;
            Ok(Self { line, _connect: connect, _session: session, sending: Mutex::new(()) })
        }
    }

    pub fn send(&self, text: &str) -> Result<()> {
        let _one = self.sending.lock().unwrap();
        let r = unsafe { WinHttpWebSocketSend(self.line.get(), WINHTTP_WEB_SOCKET_UTF8_MESSAGE_BUFFER_TYPE, Some(text.as_bytes())) };
        if r != 0 {
            return Err(anyhow!("the connection is gone ({r})"));
        }
        Ok(())
    }

    /// The next message. None: the connection has ended.
    pub fn receive(&self) -> Option<String> {
        let mut all = Vec::new();
        let mut buf = vec![0u8; 16 << 10];
        loop {
            let (mut n, mut kind) = (0u32, WINHTTP_WEB_SOCKET_BUFFER_TYPE(0));
            let r = unsafe { WinHttpWebSocketReceive(self.line.get(), buf.as_mut_ptr() as _, buf.len() as u32, &mut n, &mut kind) };
            if r != 0 || kind == WINHTTP_WEB_SOCKET_CLOSE_BUFFER_TYPE || all.len() + n as usize > BIGGEST {
                return None;
            }
            all.extend_from_slice(&buf[..n as usize]);
            if kind == WINHTTP_WEB_SOCKET_UTF8_MESSAGE_BUFFER_TYPE {
                return Some(String::from_utf8_lossy(&all).into_owned());
            }
            if kind == WINHTTP_WEB_SOCKET_BINARY_MESSAGE_BUFFER_TYPE {
                all.clear(); // Medal only sends text
            }
        }
    }

    /// End the connection; a waiting `receive` returns.
    pub fn close(&self) {
        unsafe {
            let _ = WinHttpWebSocketShutdown(self.line.get(), WINHTTP_WEB_SOCKET_SUCCESS_CLOSE_STATUS.0 as u16, None, 0);
        }
        self.line.close();
    }
}
