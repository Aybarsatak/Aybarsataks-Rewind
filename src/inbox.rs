//! Telling about news: friend requests, comments, likes, tags and messages.
//!
//! Medal is asked now and then (once a minute while the window is open, every three minutes in
//! the tray), and only while somebody is signed in and wants it. Messages come by themselves
//! over the live connection. Nothing is told twice.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tao::event_loop::EventLoopProxy;

use crate::config::Config;
use crate::{chat, social, util, App, UserEvent};

#[derive(Default)]
struct Inner {
    pokes: u64,
    unread: usize,
    /// Told quietly, because a game was in front: (messages, other news).
    missed: (usize, usize),
    /// Pop-ups share one place on the screen, so they take turns.
    waiting: VecDeque<Pop>,
    /// Where the one on the screen leads, and how long it's there.
    shown: Option<(String, Instant)>,
}

#[derive(Clone, Debug, PartialEq)]
struct Pop {
    title: String,
    text: String,
    goto: String,
    /// So many messages in one.
    n: usize,
}

const SHOWN_FOR: f32 = 6.0;

#[derive(Default)]
pub struct Inbox {
    inner: Mutex<Inner>,
    wake: Condvar,
    more: Condvar,
}

/// Put a pop-up in line. Several from one conversation become one.
fn line_up(q: &mut VecDeque<Pop>, p: Pop) {
    match q.iter_mut().find(|x| x.goto == p.goto && p.goto.starts_with("chat/")) {
        Some(x) => *x = Pop { n: x.n + 1, ..p },
        None => q.push_back(p),
    }
}

impl Inbox {
    /// Look again soon.
    pub fn poke(&self) {
        self.inner.lock().unwrap().pokes += 1;
        self.wake.notify_all();
    }

    pub fn unread(&self) -> usize {
        self.inner.lock().unwrap().unread
    }
}

/// Is a pop-up wanted for this kind of news?
fn wanted(cfg: &Config, kind: &str) -> bool {
    match kind {
        "request" | "accepted" => cfg.alert_requests,
        "comment" => cfg.alert_comments,
        "reply" | "mention" => cfg.alert_replies,
        "like" | "commentlike" => cfg.alert_likes,
        "tag" => cfg.alert_tags,
        "friendclip" => cfg.alert_friend_clips,
        _ => false,
    }
}

fn shorten(s: &str, max: usize) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() <= max {
        s
    } else {
        s.chars().take(max - 1).collect::<String>() + "…"
    }
}

/// Show a pop-up that opens `goto` when it's clicked, unless a game shouldn't be disturbed.
fn tell(app: &App, proxy: &EventLoopProxy<UserEvent>, title: &str, text: &str, goto: String, is_message: bool) {
    let quiet = app.cfg.lock().unwrap().quiet_in_game;
    if quiet && util::game_in_front() {
        let mut i = app.inbox.inner.lock().unwrap();
        if is_message {
            i.missed.0 += 1;
        } else {
            i.missed.1 += 1;
        }
        return;
    }
    show(app, proxy, Pop { title: shorten(title, 60), text: shorten(text, 110), goto, n: 1 });
}

fn show(app: &App, proxy: &EventLoopProxy<UserEvent>, p: Pop) {
    let mut i = app.inbox.inner.lock().unwrap();
    let now = Instant::now();
    match &mut i.shown {
        // Another message from the conversation that's on the screen: right away.
        Some((goto, until)) if *goto == p.goto && now < *until => {
            *until = now + Duration::from_secs_f32(SHOWN_FOR);
            drop(i);
            let _ = proxy.send_event(UserEvent::Popup { title: p.title, text: p.text, secs: SHOWN_FOR, goto: p.goto });
        }
        _ => {
            line_up(&mut i.waiting, p);
            app.inbox.more.notify_all();
        }
    }
}

/// Shows the waiting pop-ups one after the other.
fn pop_ups(app: Arc<App>, proxy: EventLoopProxy<UserEvent>) {
    std::thread::spawn(move || loop {
        let mut i = app.inbox.more.wait_while(app.inbox.inner.lock().unwrap(), |i| i.waiting.is_empty()).unwrap();
        let Some(p) = i.waiting.pop_front() else { continue };
        i.shown = Some((p.goto.clone(), Instant::now() + Duration::from_secs_f32(SHOWN_FOR)));
        drop(i);
        let text = if p.n > 1 { format!("{} new messages: {}", p.n, p.text) } else { p.text };
        let _ = proxy.send_event(UserEvent::Popup { title: p.title, text, secs: SHOWN_FOR, goto: p.goto });
        loop {
            let left = app.inbox.inner.lock().unwrap().shown.as_ref().map(|(_, t)| t.saturating_duration_since(Instant::now())).unwrap_or_default();
            if left.is_zero() {
                break;
            }
            std::thread::sleep(left);
        }
        app.inbox.inner.lock().unwrap().shown = None;
    });
}

/// A new message arrived.
pub fn message(app: &App, proxy: &EventLoopProxy<UserEvent>, m: &Value, chat: &Value) {
    let (on, streaming) = {
        let c = app.cfg.lock().unwrap();
        (c.alert_messages, c.lab("streamer"))
    };
    let id = chat["id"].as_str().unwrap_or("");
    // The page shows it already while that conversation is open and in front.
    if !on || (app.in_front() && app.chat.on_screen(id)) {
        return;
    }
    if streaming {
        return tell(app, proxy, "New message", "Click to read it", format!("chat/{id}"), true);
    }
    let name = chat["with"].as_array().into_iter().flatten().find(|w| w["id"] == m["from"]).and_then(|w| w["name"].as_str()).unwrap_or("Someone");
    let title = if chat["group"] == true { format!("{name} in {}", chat["name"].as_str().unwrap_or("a group")) } else { name.to_string() };
    let text = match (m["with"][0]["type"].as_str(), m["text"].as_str().unwrap_or("")) {
        (Some("clip"), _) => format!("Sent you a clip: {}", m["with"][0]["title"].as_str().unwrap_or("")),
        (Some("image"), "") => "Sent you a picture".into(),
        _ if chat["pending"] == true => "Wants to write to you".into(),
        (_, t) => t.to_string(),
    };
    tell(app, proxy, &title, &text, format!("chat/{id}"), true);
}

fn place(n: &Value) -> String {
    match (n["go"]["to"].as_str(), n["go"]["id"].as_str()) {
        (Some("clip"), Some(id)) => format!("clip/{id}"),
        (Some("person"), Some(id)) if n["kind"] != "request" => format!("person/{id}"),
        _ if n["kind"] == "request" => "requests".into(),
        _ => "notices".into(),
    }
}

fn say(app: &App, proxy: &EventLoopProxy<UserEvent>, unread: usize) {
    let changed = std::mem::replace(&mut app.inbox.inner.lock().unwrap().unread, unread) != unread;
    if changed {
        let _ = proxy.send_event(UserEvent::Js(format!("window.__event('inbox',{{\"unread\":{unread}}})")));
    }
}

fn tell_all(app: &App, proxy: &EventLoopProxy<UserEvent>, news: Vec<Value>) {
    let cfg = app.cfg.lock().unwrap().clone();
    let news: Vec<Value> = news.into_iter().filter(|n| wanted(&cfg, n["kind"].as_str().unwrap_or(""))).collect();
    if news.len() > 2 || (cfg.lab("streamer") && !news.is_empty()) {
        let title = if news.len() == 1 { "New notification".to_string() } else { format!("{} new notifications", news.len()) };
        let who = if cfg.lab("streamer") { "Click to see them".to_string() } else { news.iter().rev().take(2).filter_map(|n| n["text"].as_str()).collect::<Vec<_>>().join(" · ") };
        return tell(app, proxy, &title, &who, "notices".into(), false);
    }
    for n in news {
        let title = match n["kind"].as_str().unwrap_or("") {
            "request" => "Friend request",
            "accepted" => "You're friends now",
            "comment" => "New comment on your clip",
            "reply" => "New reply",
            "mention" => "Somebody mentioned you",
            "like" | "commentlike" => "New like",
            "tag" => "You're in a clip",
            "friendclip" => "New clip from a friend",
            _ => "Medal",
        };
        tell(app, proxy, title, n["text"].as_str().unwrap_or(""), place(&n), false);
    }
}

pub fn run(app: Arc<App>, proxy: EventLoopProxy<UserEvent>) {
    pop_ups(app.clone(), proxy.clone());
    std::thread::spawn(move || {
        util::low_priority_thread();
        let long_ago = Instant::now().checked_sub(Duration::from_secs(3600)).unwrap_or_else(Instant::now);
        let (mut clips_at, mut play_at) = (long_ago, long_ago);
        let mut playing: Option<Vec<(String, String, String)>> = None;
        let mut fails = 0u32;
        loop {
            let seen = app.inbox.inner.lock().unwrap().pokes;
            if !chat::wanted(&app) {
                say(&app, &proxy, 0);
                playing = None;
                let i = app.inbox.inner.lock().unwrap();
                drop(app.inbox.wake.wait_while(i, |i| i.pokes == seen));
                continue;
            }
            match social::news(&app) {
                Ok(n) => {
                    fails = 0;
                    say(&app, &proxy, n.unread);
                    tell_all(&app, &proxy, n.fresh);
                }
                Err(_) => fails += 1,
            }
            let cfg = app.cfg.lock().unwrap().clone();
            if fails == 0 && cfg.alert_friend_clips && clips_at.elapsed() > Duration::from_secs(600) {
                clips_at = Instant::now();
                if let Ok(new) = social::friend_clips(&app) {
                    if !new.is_empty() {
                        say(&app, &proxy, app.inbox.unread() + new.len());
                        tell_all(&app, &proxy, new);
                    }
                }
            }
            if !cfg.lab("friend_playing") || util::game_in_front() {
                playing = None; // whoever started in the meantime isn't news afterwards
            } else if fails == 0 && play_at.elapsed() > Duration::from_secs(170) {
                play_at = Instant::now();
                if let Ok(now) = social::playing(&app) {
                    if let Some(before) = &playing {
                        let started: Vec<_> = now.iter().filter(|(id, _, g)| !g.is_empty() && !before.iter().any(|(i, _, b)| i == id && b == g)).collect();
                        if let Some((id, name, game)) = started.first() {
                            let more = if started.len() > 1 { format!(", and {} more friends are playing", started.len() - 1) } else { String::new() };
                            tell(&app, &proxy, &format!("{name} started playing"), &format!("{game}{more}"), format!("person/{id}"), false);
                        }
                    }
                    playing = Some(now);
                }
            }
            // Until the next look. After a game, say what came in meanwhile.
            let every = if app.window_open() { 60 } else { 180 };
            let until = Instant::now() + Duration::from_secs(every * (1 + fails.min(4) as u64));
            loop {
                let left = until.saturating_duration_since(Instant::now());
                let i = app.inbox.inner.lock().unwrap();
                if left.is_zero() || i.pokes != seen {
                    break;
                }
                let step = if i.missed == (0, 0) { left } else { left.min(Duration::from_secs(10)) };
                drop(app.inbox.wake.wait_timeout_while(i, step, |i| i.pokes == seen));
                let missed = app.inbox.inner.lock().unwrap().missed;
                if missed != (0, 0) && !util::game_in_front() {
                    app.inbox.inner.lock().unwrap().missed = (0, 0);
                    let plural = |n: usize, one: &str, many: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {many}") };
                    let text = match missed {
                        (m, 0) => plural(m, "new message", "new messages"),
                        (0, n) => plural(n, "new notification", "new notifications"),
                        (m, n) => format!("{} and {}", plural(m, "new message", "new messages"), plural(n, "notification", "notifications")),
                    };
                    let goto = if missed.1 == 0 { "chats" } else { "notices" };
                    show(&app, &proxy, Pop { title: "While you were playing".into(), text, goto: goto.into(), n: 1 });
                }
            }
        }
    });
}

/// What the page needs to know about news right after it opened.
pub fn state(app: &App) -> Value {
    json!({ "unread": app.inbox.unread() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_a_popup_leads() {
        let n = |kind: &str, to: &str, id: &str| place(&json!({ "kind": kind, "go": { "to": to, "id": id } }));
        assert_eq!([n("comment", "clip", "a"), n("accepted", "person", "7"), n("request", "person", "7"), n("medal", "web", "https://medal.tv/x")], ["clip/a", "person/7", "requests", "notices"]);
        assert_eq!(shorten("a  b\nc", 10), "a b c");
        assert_eq!(shorten("abcdefghij", 5), "abcd…");
    }

    #[test]
    fn many_messages_become_one_popup() {
        let mut q = VecDeque::new();
        let p = |goto: &str, text: &str| Pop { title: "Kai".into(), text: text.into(), goto: goto.into(), n: 1 };
        for t in ["a", "b", "c"] {
            line_up(&mut q, p("chat/1", t));
        }
        line_up(&mut q, p("clip/9", "x"));
        line_up(&mut q, p("clip/9", "y"));
        assert_eq!(q.iter().map(|p| (p.text.as_str(), p.n)).collect::<Vec<_>>(), [("c", 3), ("x", 1), ("y", 1)]);
    }

    #[test]
    fn only_wanted_kinds() {
        let mut c = Config::default();
        assert!(wanted(&c, "comment") && wanted(&c, "request") && !wanted(&c, "friendclip") && !wanted(&c, "chat"));
        c.alert_comments = false;
        assert!(!wanted(&c, "comment") && wanted(&c, "reply"));
    }
}
