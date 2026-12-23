//! Global hotkeys on their own high-priority thread, so a busy window can never delay
//! them. The clip sound is triggered right in the key handler.

use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Key {
    Clip,
    Screenshot,
    /// Remember this moment without saving a clip.
    Mark,
}

const KEYS: [Key; 3] = [Key::Clip, Key::Screenshot, Key::Mark];

struct Set {
    key: Key,
    /// Empty = no hotkey.
    text: String,
    reply: Sender<Result<(), String>>,
}

pub struct Hotkeys {
    tx: Mutex<Sender<Set>>,
    thread: u32,
}

/// Is this something Rewind can use as a hotkey?
pub fn parse(s: &str) -> Option<HotKey> {
    s.parse().ok()
}

impl Hotkeys {
    /// `pressed` runs on the hotkey thread, the instant a key goes down.
    pub fn start(pressed: impl Fn(Key) + Send + Sync + 'static) -> Self {
        let (tx, rx) = channel::<Set>();
        let (id_tx, id_rx) = channel();
        std::thread::spawn(move || run(rx, id_tx, pressed));
        Self { tx: Mutex::new(tx), thread: id_rx.recv().unwrap_or(0) }
    }

    /// Register `text` for `key` (replacing the old one), or remove it when empty.
    /// On failure the old hotkey keeps working.
    pub fn set(&self, key: Key, text: &str) -> Result<(), String> {
        let (reply, done) = channel();
        let _ = self.tx.lock().unwrap().send(Set { key, text: text.trim().into(), reply });
        unsafe {
            let _ = PostThreadMessageW(self.thread, WM_APP, WPARAM(0), LPARAM(0));
        }
        done.recv_timeout(Duration::from_secs(3)).unwrap_or_else(|_| Err("the hotkey thread didn't answer".into()))
    }
}

fn run(rx: Receiver<Set>, ready: Sender<u32>, pressed: impl Fn(Key) + Send + Sync + 'static) {
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
        // Make sure this thread has a message queue before anyone posts to it.
        let mut m = MSG::default();
        let _ = PeekMessageW(&mut m, None, WM_USER, WM_USER, PM_NOREMOVE);
        let _ = ready.send(GetCurrentThreadId());
        let Ok(manager) = GlobalHotKeyManager::new() else {
            for s in rx {
                let _ = s.reply.send(Err("Windows refused to set up hotkeys".into()));
            }
            return;
        };
        let ids: Arc<[AtomicU32; 3]> = Arc::default();
        let i2 = ids.clone();
        GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
            if e.state != HotKeyState::Pressed {
                return;
            }
            for (i, k) in KEYS.into_iter().enumerate() {
                if i2[i].load(Ordering::Relaxed) == e.id {
                    pressed(k);
                }
            }
        }));
        let mut current: [Option<HotKey>; 3] = [None; 3];
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            if m.message == WM_APP && m.hwnd.is_invalid() {
                while let Ok(s) = rx.try_recv() {
                    let i = s.key as usize;
                    let _ = s.reply.send(change(&manager, &mut current, i, &s.text));
                    ids[i].store(current[i].map(|h| h.id()).unwrap_or(0), Ordering::Relaxed);
                }
                continue;
            }
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
}

fn change(manager: &GlobalHotKeyManager, current: &mut [Option<HotKey>; 3], i: usize, text: &str) -> Result<(), String> {
    let new = if text.is_empty() { None } else { Some(parse(text).ok_or_else(|| format!("Rewind can't use \"{text}\" as a hotkey"))?) };
    if new.map(|h| h.id()) == current[i].map(|h| h.id()) {
        return Ok(());
    }
    if let Some(h) = new {
        if let Some(k) = (0..3).find(|k| *k != i && current[*k].map(|o| o.id()) == Some(h.id())) {
            return Err(format!("{text} is already Rewind's key for {}", ["saving a clip", "screenshots", "marking a moment"][k]));
        }
        manager.register(h).map_err(|_| format!("{text} is already used by another app"))?;
    }
    if let Some(old) = current[i] {
        let _ = manager.unregister(old);
    }
    current[i] = new;
    Ok(())
}
