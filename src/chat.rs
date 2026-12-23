//! Private messages: a live connection to Medal's chat, the one Medal's own app uses.
//!
//! The connection only exists while somebody is signed in to Medal and either Rewind's window
//! is open or "stay connected in the background" is on. It waits without doing anything until
//! something arrives. For each conversation only the newest message is kept in memory; the rest
//! is read when a conversation is opened, and nothing of it is ever written to disk.

use std::collections::HashMap;
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use tao::event_loop::EventLoopProxy;

use crate::social::{link, ms};
use crate::socket::Socket;
use crate::{config, inbox, social, upload, util, App, UserEvent};

/// The chat's address. A test copy (REWIND_PROFILE) can use a stand-in server.
fn address() -> String {
    match (std::env::var("REWIND_PROFILE"), std::env::var("REWIND_TEST_CHAT")) {
        (Ok(_), Ok(t)) if t.starts_with("ws://127.0.0.1:") => t,
        _ => "wss://chat-api.medal.tv".into(),
    }
}

/// How long to wait for an answer before asking again.
fn patience() -> Duration {
    Duration::from_secs(if address().starts_with("ws://") { 3 } else { 15 })
}

/// The channel of the connection the chat lives in. The server also accepts the default one,
/// but nobody ever says a word there.
const ROOM: &str = "/chat/echo";

/// Something for the server, the way it wants it.
fn packed(call: &str) -> String {
    format!("42{ROOM},{}", json!(["call", call]))
}

/// What the server said, out of the packet it came in.
fn unpacked(t: &str) -> Option<String> {
    let v: Value = serde_json::from_str(t.strip_prefix("42")?.split_once('[').map(|(_, r)| format!("[{r}"))?.as_str()).ok()?;
    (v[0] == "call").then(|| v[1].as_str().map(String::from))?
}

/// How one connection ended.
#[derive(PartialEq)]
enum End {
    Lost,
    /// Medal didn't accept the sign-in.
    Refused,
}

#[derive(Clone, Default, Debug)]
struct Member {
    id: String,
    user: String,
    name: String,
    picture: String,
    active: bool,
    muted: bool,
    /// How far they have read, by channel.
    read: HashMap<String, f64>,
}

#[derive(Clone, Default, Debug)]
struct Room {
    id: String,
    /// "private", "request", "group" or "public".
    kind: String,
    name: String,
    members: Vec<Member>,
    channel: String,
    /// The newest message.
    last: Option<Value>,
    created: f64,
    /// How many people Medal says are in it. It may send only some of them at first.
    people: u64,
    /// Medal named it since the connection began. What it doesn't name any more is gone.
    named: bool,
    /// Its newest message came since the connection began.
    heard: bool,
}

#[derive(Default)]
struct Inner {
    /// "off", "connecting", "on", "offline" or "refused".
    status: &'static str,
    me: String,
    /// The first data is complete, so what comes now is new.
    ready: bool,
    rooms: HashMap<String, Room>,
    pokes: u64,
    /// The conversation on the screen right now.
    open: String,
}

#[derive(Default)]
pub struct Chat {
    inner: Mutex<Inner>,
    wake: Condvar,
    socket: Mutex<Option<Arc<Socket>>>,
    calls: Mutex<HashMap<String, Sender<Value>>>,
    noted: Mutex<String>,
}

fn key(v: &Value) -> String {
    v.as_str().map(String::from).or(v.as_i64().map(|n| n.to_string())).filter(|k| k.len() <= 120 && !k.chars().any(|c| c.is_control())).unwrap_or_default()
}

fn many(v: &Value) -> Vec<Value> {
    match v {
        Value::Array(l) => l.clone(),
        Value::Null => Vec::new(),
        v => vec![v.clone()],
    }
}

/// One message in Rewind's own form.
fn message(m: &Value) -> Option<Value> {
    let id = key(&m["id"]);
    if id.is_empty() {
        return None;
    }
    let user = key(&m["user"]);
    let with: Vec<Value> = many(&m["embeds"])
        .iter()
        .filter_map(|e| {
            let d = &e["data"];
            match e["type"].as_str()? {
                "medal" => {
                    let id = key(&d["contentId"]);
                    let c = social::small_clip(&d["children"][0]);
                    let id = c.as_ref().map(|c| key(&c["id"])).unwrap_or(id);
                    (!id.is_empty()).then(|| json!({ "type": "clip", "id": id, "clip": c, "title": d["title"].as_str().unwrap_or("Clip") }))
                }
                "image" => Some(link(&d["data"])).filter(|u| !u.is_empty()).map(|u| json!({ "type": "image", "url": u })),
                // An answer to an earlier message, which comes along in short.
                "message" => {
                    let text: String = d["text"].as_str().unwrap_or("").chars().take(300).collect();
                    let clip = many(&d["embeds"]).iter().any(|e| e["type"] == "medal");
                    Some(json!({ "type": "quote", "from": key(&d["userId"]), "name": d["userName"].as_str().unwrap_or(""), "text": text, "clip": clip }))
                }
                "oembed" => Some(link(&d["url"])).filter(|u| !u.is_empty()).map(|u| json!({ "type": "link", "url": u, "title": d["title"].as_str().unwrap_or(""), "picture": link(&d["thumbnail_url"]) })),
                _ => None,
            }
        })
        .collect();
    let reacts: serde_json::Map<String, Value> = m["reacts"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| {
            let l: Vec<String> = v.as_array()?.iter().map(key).filter(|k| !k.is_empty()).collect();
            (!l.is_empty() && k.chars().count() <= 12).then(|| (k.clone(), json!(l)))
        })
        .collect();
    Some(json!({
        "id": id,
        "temp": key(&m["temp"]),
        "chat": key(&m["community_id"]),
        "channel": key(&m["channel_id"]),
        "from": user.strip_prefix("user:").unwrap_or(&user),
        "text": m["text"].as_str().unwrap_or(""),
        "system": m["type"] == "system",
        "at": ms(&m["created_at"]),
        "edited": !m["edited_at"].is_null(),
        "with": with,
        "reacts": reacts,
    }))
}

fn at(m: &Value) -> f64 {
    m["at"].as_f64().unwrap_or(0.0)
}

impl Room {
    fn update(&mut self, v: &Value) {
        self.named = true;
        if let Some(t) = v["type"].as_str() {
            self.kind = t.into();
        }
        if let Some(n) = v["name"].as_str() {
            self.name = n.into();
        }
        if let Some(t) = ms(&v["created_at"]) {
            self.created = t;
        }
        if let Some(n) = v["count"]["members"].as_f64() {
            self.people = n as u64;
        }
    }

    /// Medal has people in here that it hasn't sent.
    fn lacks_people(&self) -> bool {
        let here = self.members.len() as u64;
        match self.kind.as_str() {
            "public" | "" => false,
            "private" | "request" if self.people == 0 => here < 2, // it didn't say how many
            _ => here < self.people.min(50),
        }
    }

    fn member(&mut self, v: &Value) {
        let id = key(&v["id"]);
        if id.is_empty() {
            return;
        }
        let i = self.members.iter().position(|m| m.id == id).unwrap_or_else(|| {
            self.members.push(Member { id: id.clone(), active: true, ..Default::default() });
            self.members.len() - 1
        });
        let m = &mut self.members[i];
        let user = key(&v["user_id"]);
        if !user.is_empty() {
            m.user = user;
        }
        if let Some(n) = v["username"].as_str() {
            m.name = n.into();
        }
        let p = Some(link(&v["image"]["data"])).filter(|p| !p.is_empty()).unwrap_or(link(&v["image"]));
        if !p.is_empty() {
            m.picture = p.into();
        }
        if let Some(s) = v["status"].as_str() {
            m.active = s == "active";
        }
        if let Some(n) = v["notifications"].as_array() {
            m.muted = n.first().is_some_and(|n| n == "muted");
        }
        for (c, t) in v["read"].as_object().into_iter().flatten() {
            if let Some(t) = ms(t) {
                m.read.insert(c.clone(), t);
            }
        }
    }

    fn channel(&mut self, v: &Value) {
        let id = key(&v["id"]);
        // Chats between people have one for text; some have one for clips next to it.
        if !id.is_empty() && (self.channel.is_empty() || (v["type"] == "text" && !self.last.as_ref().is_some_and(|m| m["channel"] == *self.channel))) {
            self.channel = id;
        }
    }

    /// A message arrived or changed. True: it's a new one.
    fn message(&mut self, m: &Value) -> bool {
        if self.channel.is_empty() {
            self.channel = key(&m["channel"]);
        }
        if m["channel"] != *self.channel {
            return false;
        }
        match &self.last {
            Some(l) if l["id"] == m["id"] || (l["temp"] != "" && l["temp"] == m["temp"]) => {
                self.last = Some(m.clone());
                false
            }
            Some(l) if at(l) > at(m) => false,
            _ => {
                self.last = Some(m.clone());
                true
            }
        }
    }

    /// The newest message, as Medal tells it right after connecting. The one that was the
    /// newest before may have been deleted in the meantime.
    fn newest(&mut self, m: &Value) -> bool {
        if !std::mem::replace(&mut self.heard, true) {
            self.last = None;
        }
        self.message(m)
    }

    fn mine(&self, me: &str) -> Option<&Member> {
        self.members.iter().find(|m| m.user == me)
    }

    fn unread(&self, me: &str) -> bool {
        let read = self.mine(me).filter(|m| !m.muted).map(|m| m.read.get(&self.channel).copied().unwrap_or(0.0));
        match (&self.last, read) {
            (Some(l), Some(read)) => self.members.len() > 1 && l["from"] != *me && at(l) > read,
            _ => false,
        }
    }

    fn view(&self, me: &str) -> Value {
        let mine = self.mine(me);
        let others: Vec<&Member> = self.members.iter().filter(|m| m.user != me).collect();
        let personal = matches!(self.kind.as_str(), "private" | "request");
        let names = || others.iter().map(|m| m.name.as_str()).collect::<Vec<_>>().join(", ");
        json!({
            "id": self.id,
            "group": !personal || others.len() > 1,
            "name": if personal || self.name.trim().is_empty() { names() } else { self.name.clone() },
            "picture": others.first().filter(|_| personal).map(|m| m.picture.as_str()).unwrap_or(""),
            "with": others.iter().take(50).map(|m| json!({ "id": m.user, "name": m.name, "picture": m.picture, "read": m.read.get(&self.channel) })).collect::<Vec<_>>(),
            "last": self.last,
            "at": self.last.as_ref().map(at).filter(|t| *t > 0.0).unwrap_or(self.created),
            "unread": self.unread(me),
            // How far I have read.
            "seen": mine.and_then(|m| m.read.get(&self.channel)),
            "muted": mine.is_some_and(|m| m.muted),
            // Somebody you don't know well wrote to you: accept or decline first.
            "pending": self.kind == "request" && mine.is_some_and(|m| !m.active),
        })
    }

    /// Worth showing in the list of conversations. (Without a kind: Medal hasn't said yet
    /// what this is.)
    fn shown(&self) -> bool {
        !matches!(self.kind.as_str(), "public" | "") && (self.members.len() > 1 || self.kind == "group")
    }
}

fn signed_in() -> bool {
    upload::medal_account().is_some()
}

/// Whether anything of this should be going on at all.
pub fn wanted(app: &App) -> bool {
    let (on, background) = {
        let c = app.cfg.lock().unwrap();
        (c.social, c.social_background)
    };
    on && (background || app.window_open()) && signed_in()
}

pub fn run(app: Arc<App>, proxy: EventLoopProxy<UserEvent>) {
    std::thread::spawn(move || {
        let (mut fails, mut refusals) = (0u32, 0u32);
        loop {
            let seen = app.chat.inner.lock().unwrap().pokes;
            if !wanted(&app) {
                if !signed_in() {
                    app.chat.inner.lock().unwrap().rooms.clear();
                }
                app.chat.status(&proxy, "off");
                app.chat.wait(seen, None);
                fails = 0;
                continue;
            }
            app.chat.status(&proxy, "connecting");
            let began = Instant::now();
            let end = app.chat.talk(&app, &proxy);
            *app.chat.socket.lock().unwrap() = None;
            app.chat.calls.lock().unwrap().clear(); // whoever waits for an answer hears about it
            app.chat.inner.lock().unwrap().ready = false;
            if !wanted(&app) {
                continue;
            }
            fails = if began.elapsed() > Duration::from_secs(60) { 1 } else { fails + 1 };
            // Medal sometimes refuses a good sign-in for a moment; its own app tries again, too.
            refusals = if end == End::Refused { refusals + 1 } else { 0 };
            let refused = refusals >= 3;
            let tries = if refusals > 0 { refusals } else { fails };
            let pause = if refused { 600.0 } else { 2.5f64.powi(tries.min(6) as i32).min(120.0) * (0.8 + 0.4 * (util::qpc_hns() % 1000) as f64 / 1000.0) };
            app.chat.status(&proxy, if refused { "refused" } else if refusals > 0 { "connecting" } else { "offline" });
            app.chat.wait(seen, Some(Duration::from_secs_f64(pause)));
        }
    });
}

impl Chat {
    fn wait(&self, seen: u64, most: Option<Duration>) {
        let i = self.inner.lock().unwrap();
        match most {
            Some(d) => drop(self.wake.wait_timeout_while(i, d, |i| i.pokes == seen)),
            None => drop(self.wake.wait_while(i, |i| i.pokes == seen)),
        }
    }

    /// Something changed that decides whether to be connected: the window opened or closed,
    /// somebody signed in or out, a setting.
    pub fn poke(&self, app: &App) {
        if !wanted(app) {
            if let Some(s) = self.socket.lock().unwrap().take() {
                s.close();
            }
        }
        self.inner.lock().unwrap().pokes += 1;
        self.wake.notify_all();
    }

    /// Signed in as somebody else: start over.
    pub fn restart(&self, app: &App) {
        if let Some(s) = self.socket.lock().unwrap().take() {
            s.close();
        }
        self.inner.lock().unwrap().rooms.clear();
        self.poke(app);
    }

    /// Into the log, for when something doesn't work: never names or messages, and not the
    /// same thing again and again.
    fn note(&self, what: &str) {
        let mut last = self.noted.lock().unwrap();
        if *last != what {
            util::log(&format!("messages: {what}"));
            *last = what.into();
        }
    }

    fn say(&self, proxy: &EventLoopProxy<UserEvent>, v: Value) {
        let _ = proxy.send_event(UserEvent::Js(format!("window.__event('chat',{v})")));
    }

    fn status(&self, proxy: &EventLoopProxy<UserEvent>, s: &'static str) {
        let mut i = self.inner.lock().unwrap();
        if i.status != s {
            i.status = s;
            drop(i);
            self.say(proxy, json!({ "type": "status", "status": s }));
        }
    }

    /// Every conversation, for the page.
    pub fn state(&self) -> Value {
        let i = self.inner.lock().unwrap();
        json!({
            "status": if i.status.is_empty() { "off" } else { i.status },
            "ready": i.ready,
            "me": i.me,
            "chats": i.rooms.values().filter(|r| r.shown()).map(|r| r.view(&i.me)).collect::<Vec<_>>(),
        })
    }

    /// One connection, from start to end.
    fn talk(&self, app: &Arc<App>, proxy: &EventLoopProxy<UserEvent>) -> End {
        let Some((user, secret)) = util::cred_read(&util::cred_target("Medal")) else { return End::Lost };
        let url = format!(
            "{}{ROOM}/?%3Fv=2.0.0&user={}&key={}&fuid={}&platform=desktop&features=fake-members&EIO=4&transport=websocket",
            address(),
            util::pct_encode(&user),
            util::pct_encode(&secret),
            config::random_uuid()
        );
        let line = match Socket::connect(&url) {
            Ok(l) => Arc::new(l),
            Err(e) => {
                self.note(&format!("couldn't connect: {e:#}"));
                return End::Lost;
            }
        };
        let began = Instant::now();
        {
            let mut i = self.inner.lock().unwrap();
            if i.me != user {
                i.rooms.clear();
            }
            i.rooms.values_mut().for_each(|r| (r.named, r.heard) = (false, false));
            i.me = user;
            i.ready = false;
        }
        *self.socket.lock().unwrap() = Some(line.clone());
        if !wanted(app) {
            return End::Lost;
        }
        while let Some(t) = line.receive() {
            match (t.as_bytes().first(), t.as_bytes().get(1)) {
                (Some(b'0'), _) => {
                    let _ = line.send(&format!("40{ROOM},"));
                }
                (Some(b'2'), _) => {
                    let _ = line.send("3"); // still here
                    let (on, ready) = {
                        let i = self.inner.lock().unwrap();
                        (i.status == "on", i.ready)
                    };
                    if began.elapsed() < patience() {
                    } else if !on {
                        self.note("connected, but Medal never answered the sign-in");
                        break;
                    } else if !ready {
                        self.begin(app, proxy); // then with what there is
                    }
                }
                (Some(b'4'), Some(b'2')) => {
                    if unpacked(&t).is_some_and(|said| self.hear(app, proxy, &said)) {
                        self.note("Medal didn't accept the sign-in");
                        line.close();
                        return End::Refused;
                    }
                }
                (Some(b'4'), Some(b'4')) => {
                    let why = t.split_once('{').and_then(|(_, r)| serde_json::from_str::<Value>(&format!("{{{r}")).ok()).and_then(|v| v["message"].as_str().map(|m| m.chars().take(120).collect::<String>()));
                    self.note(&format!("Medal didn't let Rewind in: {}", why.unwrap_or_default()));
                    break;
                }
                (Some(b'4'), Some(b'1')) | (Some(b'1'), _) => break,
                _ => {}
            }
        }
        line.close();
        End::Lost
    }

    /// One thing the server said. True: it doesn't accept the sign-in.
    fn hear(&self, app: &Arc<App>, proxy: &EventLoopProxy<UserEvent>, said: &str) -> bool {
        if let Some(rest) = said.strip_prefix("RPC(") {
            // The answer to a question of ours.
            if let Some((id, answer)) = rest.split_once(')') {
                if let Some(tx) = self.calls.lock().unwrap().remove(id) {
                    let _ = tx.send(serde_json::from_str(answer).unwrap_or(Value::Null));
                }
            }
            return false;
        }
        let mut p = said.splitn(4, ':');
        let mut num = || p.next().and_then(|n| n.parse::<u32>().ok());
        let (Some(a), Some(b), Some(c)) = (num(), num(), num()) else { return false };
        let text = p.next().unwrap_or("");
        let data: Value = serde_json::from_str(text).unwrap_or_else(|_| {
            if !text.is_empty() {
                self.note(&format!("couldn't read {a}:{b}:{c} ({} characters)", text.len()));
            }
            Value::Null
        });
        match (a, b, c) {
            (0, 0, 0) => return true,
            (0, 0, 2 | 3) => self.status(proxy, "on"),
            (1, 0, 9) => self.begin(app, proxy),
            (1, ..) => self.take_in(app, proxy, b, c, &data),
            _ => {}
        }
        false
    }

    /// The first data is complete.
    fn begin(&self, app: &Arc<App>, proxy: &EventLoopProxy<UserEvent>) {
        let (few, count): (Vec<String>, usize) = {
            let mut i = self.inner.lock().unwrap();
            i.ready = true;
            // Left or deleted on another PC while there was no connection.
            i.rooms.retain(|_, r| r.named);
            let mut l: Vec<&Room> = i.rooms.values().filter(|r| (!r.shown() && r.lacks_people()) || (r.shown() && !r.heard)).collect();
            l.sort_by(|a, b| b.created.total_cmp(&a.created));
            (l.iter().map(|r| r.id.clone()).take(40).collect(), i.rooms.values().filter(|r| r.shown()).count())
        };
        self.note(&format!("connected, {count} conversations, {} to complete", few.len()));
        self.status(proxy, "on");
        self.say(proxy, json!({ "type": "all" }));
        if !few.is_empty() {
            // Conversations that came without the other person or their newest message.
            let (app, proxy) = (app.clone(), proxy.clone());
            std::thread::spawn(move || {
                for id in few {
                    let _ = app.chat.fill(&id);
                    if app.chat.inner.lock().unwrap().rooms.get(&id).is_some_and(|r| !r.heard) {
                        let _ = app.chat.read_messages(&id, None, 1);
                    }
                }
                app.chat.say(&proxy, json!({ "type": "all" }));
            });
        }
    }

    /// News about conversations, people in them and messages.
    fn take_in(&self, app: &Arc<App>, proxy: &EventLoopProxy<UserEvent>, b: u32, c: u32, data: &Value) {
        const PUSH: u32 = 1;
        const UPDATE: u32 = 4;
        const REMOVE: u32 = 5;
        let mut news: Vec<(Value, Value)> = Vec::new(); // new messages from others, with their conversation
        let mut tell: Vec<Value> = Vec::new();
        let mut early: Vec<Value> = Vec::new(); // messages of conversations that aren't known yet
        let blank = |id: &str| Room { id: id.into(), ..Default::default() };
        {
            let mut i = self.inner.lock().unwrap();
            let me = i.me.clone();
            let ready = i.ready;
            let list = many(data);
            match (b, c) {
                (0, PUSH | UPDATE) => {
                    for v in &list {
                        let id = key(&v["id"]);
                        if !id.is_empty() {
                            i.rooms.entry(id.clone()).or_insert_with(|| blank(&id)).update(v);
                            tell.push(json!(id));
                        }
                    }
                }
                (0, REMOVE) => {
                    for v in &list {
                        let id = key(&v["id"]);
                        i.rooms.remove(&id);
                        tell.push(json!({ "type": "left", "chat": id }));
                    }
                }
                (3, PUSH | UPDATE) => {
                    for v in &list {
                        let id = key(&v["community_id"]);
                        if !id.is_empty() {
                            i.rooms.entry(id.clone()).or_insert_with(|| blank(&id)).member(v);
                            tell.push(json!(id));
                        }
                    }
                }
                (3, REMOVE) => {
                    for v in &list {
                        let (id, m) = (key(&v["community_id"]), key(&v["id"]));
                        let gone = i.rooms.get_mut(&id).is_some_and(|r| {
                            let was_me = r.members.iter().any(|x| x.id == m && x.user == me);
                            r.members.retain(|x| x.id != m);
                            was_me
                        });
                        if gone {
                            i.rooms.remove(&id);
                            tell.push(json!({ "type": "left", "chat": id }));
                        } else {
                            tell.push(json!(id));
                        }
                    }
                }
                (3, 7) => {
                    let (id, m, ch) = (key(&data["communityID"]), key(&data["memberID"]), key(&data["channelID"]));
                    if let (Some(r), Some(t)) = (i.rooms.get_mut(&id), ms(&data["read"])) {
                        if let Some(m) = r.members.iter_mut().find(|x| x.id == m) {
                            m.read.insert(ch, t);
                            tell.push(json!(id));
                        }
                    }
                }
                (4, PUSH | UPDATE) => {
                    for v in &list {
                        let id = key(&v["community_id"]);
                        if !id.is_empty() {
                            i.rooms.entry(id.clone()).or_insert_with(|| blank(&id)).channel(v);
                        }
                    }
                }
                (4, 6) => {
                    let who = key(&data["member"]["id"]);
                    let id = key(&data["communityID"]);
                    if let Some(m) = i.rooms.get(&id).and_then(|r| r.members.iter().find(|m| m.id == who)).filter(|m| m.user != me) {
                        tell.push(json!({ "type": "typing", "chat": id, "user": m.user, "name": m.name, "on": data["way"] != false }));
                    }
                }
                (5, PUSH | UPDATE) => {
                    for v in &list {
                        let Some(m) = message(v) else { continue };
                        let id = key(&m["chat"]);
                        let Some(r) = i.rooms.get_mut(&id).filter(|r| !ready || r.kind == "public" || r.shown()) else {
                            if ready && !id.is_empty() {
                                early.push(v.clone());
                            }
                            continue;
                        };
                        let new = if ready { r.message(&m) } else { r.newest(&m) };
                        let unread = r.unread(&me);
                        let view = r.view(&me);
                        if ready {
                            tell.push(json!({ "type": "message", "message": m, "chat": view, "new": new }));
                            if new && unread {
                                news.push((m, view));
                            }
                        }
                    }
                }
                (5, REMOVE) => {
                    for v in &list {
                        let (id, m) = (key(&v["community_id"]), key(&v["id"]));
                        let last = i.rooms.get_mut(&id).is_some_and(|r| {
                            let l = r.last.as_ref().is_some_and(|l| l["id"] == *m);
                            if l {
                                r.last = None;
                            }
                            l
                        });
                        tell.push(json!({ "type": "gone", "chat": id, "id": m, "temp": key(&v["temp"]) }));
                        if last {
                            // What's the newest now?
                            let (app, proxy, id) = (app.clone(), proxy.clone(), id.clone());
                            std::thread::spawn(move || {
                                let _ = app.chat.read_messages(&id, None, 1);
                                app.chat.say(&proxy, json!({ "type": "all" }));
                            });
                        }
                    }
                }
                _ => {}
            }
            if !ready {
                return; // the page asks for everything once it's complete
            }
            // A conversation that changed: tell what it looks like now, once.
            let mut done: Vec<String> = Vec::new();
            tell = tell
                .into_iter()
                .filter_map(|t| match t {
                    Value::String(id) => {
                        if done.contains(&id) {
                            return None;
                        }
                        done.push(id.clone());
                        i.rooms.get(&id).filter(|r| r.shown()).map(|r| json!({ "type": "chat", "chat": r.view(&me) }))
                    }
                    t => Some(t),
                })
                .collect();
        }
        for t in tell {
            self.say(proxy, t);
        }
        for (m, chat) in news {
            inbox::message(app, proxy, &m, &chat);
        }
        for v in early {
            self.wait_for(app, proxy, v);
        }
    }

    /// A message of a conversation that isn't known yet, like the first one somebody ever
    /// writes. The rest usually follows within a moment; if it doesn't, ask who's in it.
    fn wait_for(&self, app: &Arc<App>, proxy: &EventLoopProxy<UserEvent>, v: Value) {
        let (app, proxy) = (app.clone(), proxy.clone());
        std::thread::spawn(move || {
            let id = key(&v["community_id"]);
            let known = || app.chat.inner.lock().unwrap().rooms.get(&id).is_some_and(|r| r.kind == "public" || r.shown());
            for _ in 0..10 {
                std::thread::sleep(Duration::from_millis(200));
                if known() {
                    break;
                }
            }
            if !known() {
                let Ok(l) = app.chat.people(&id) else { return };
                let mut i = app.chat.inner.lock().unwrap();
                let me = i.me.clone();
                let r = i.rooms.entry(id.clone()).or_insert_with(|| Room { id: id.clone(), created: util::now_ms() as f64, ..Default::default() });
                l.iter().for_each(|m| r.member(m));
                r.named = true;
                if r.kind.is_empty() {
                    r.kind = if r.members.len() > 2 { "group" } else if r.mine(&me).is_some_and(|m| !m.active) { "request" } else { "private" }.into();
                }
                if !r.shown() {
                    return;
                }
            }
            app.chat.take_in(&app, &proxy, 5, 1, &v);
        });
    }

    /// Is this the conversation somebody is looking at?
    pub fn on_screen(&self, chat: &str) -> bool {
        self.inner.lock().unwrap().open == chat
    }

    /// The page shows this conversation now ("" = none).
    pub fn look_at(&self, chat: &str) {
        self.inner.lock().unwrap().open = chat.into();
    }

    // ---------- questions to the server ----------

    fn line(&self, most: Duration) -> Result<Arc<Socket>> {
        let until = Instant::now() + most;
        loop {
            let status = {
                let i = self.inner.lock().unwrap();
                if i.status == "on" {
                    if let Some(s) = self.socket.lock().unwrap().clone() {
                        return Ok(s);
                    }
                }
                i.status
            };
            if status == "off" {
                bail!("{}", if signed_in() { "messages are switched off in Settings → Friends and privacy" } else { "sign in to Medal first (Settings → Sharing and accounts)" });
            }
            if status == "refused" {
                bail!("Medal didn't accept your sign-in for messages. Sign in again in Settings → Sharing and accounts");
            }
            if Instant::now() > until {
                bail!("there's no connection to your messages right now");
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Ask the server something. `tries`: ask again when no answer comes; the question keeps
    /// its number, so the server knows it's the same one.
    fn ask(&self, what: &str, data: Value, tries: u32) -> Result<Value> {
        let id = config::random_uuid();
        let text = packed(&format!("RPC({id}){what}:{data}"));
        let line = self.line(Duration::from_secs(6))?;
        let (tx, rx) = channel();
        self.calls.lock().unwrap().insert(id.clone(), tx);
        let mut answer = None;
        for _ in 0..tries.max(1) {
            if line.send(&text).is_err() {
                break;
            }
            match rx.recv_timeout(patience()) {
                Ok(v) => {
                    answer = Some(v);
                    break;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break, // the connection is gone
            }
        }
        self.calls.lock().unwrap().remove(&id);
        let Some(v) = answer else {
            self.note(&format!("no answer to {what}"));
            bail!("no answer from Medal's messages; check your connection");
        };
        if v["success"] == false {
            let why = v["message"].as_str().filter(|m| !m.is_empty()).unwrap_or("Medal didn't allow that");
            // About something somebody wrote, the reason may repeat it. That's nobody's business.
            let reason: String = if matches!(what, "1:5:2" | "1:3:2") { why.chars().take(120).collect() } else { "see the window".into() };
            self.note(&format!("Medal said no to {what} ({reason})"));
            bail!("{why}");
        }
        Ok(v["data"].clone())
    }

    /// The people in a conversation, straight from Medal.
    fn people(&self, id: &str) -> Result<Vec<Value>> {
        Ok(many(&self.ask("1:3:2", json!({ "limit": 50, "communityID": id }), 2)?))
    }

    /// Get the people Medal hasn't sent yet, if there are any.
    fn fill(&self, id: &str) -> Result<()> {
        if self.room(id)?.0.lacks_people() {
            let l = self.people(id)?;
            if let Some(r) = self.inner.lock().unwrap().rooms.get_mut(id) {
                l.iter().for_each(|m| r.member(m));
                r.people = r.members.len() as u64; // that's everybody it wants to tell
            }
        }
        Ok(())
    }

    fn room(&self, id: &str) -> Result<(Room, String)> {
        let i = self.inner.lock().unwrap();
        let r = i.rooms.get(id).cloned().ok_or_else(|| anyhow!("this conversation doesn't exist any more"))?;
        Ok((r, i.me.clone()))
    }

    /// Messages of a conversation, oldest first. `before`: older than this one.
    fn read_messages(&self, id: &str, before: Option<&str>, limit: u32) -> Result<Vec<Value>> {
        let (r, _) = self.room(id)?;
        let v = self.ask("1:5:2", json!({ "limit": limit, "lastID": before, "channelID": r.channel, "communityID": r.id }), 3)?;
        let mut l: Vec<Value> = many(&v)
            .iter()
            .filter_map(message)
            .map(|mut m| {
                m["chat"] = json!(id);
                if m["channel"] == "" {
                    m["channel"] = json!(r.channel);
                }
                m
            })
            .collect();
        l.sort_by(|a, b| at(a).total_cmp(&at(b)));
        if before.is_none() {
            if let Some(now) = self.inner.lock().unwrap().rooms.get_mut(id) {
                // Unless something came in the meantime, this is what's newest. The one that
                // was may have been deleted.
                if now.last.as_ref().map(|m| &m["id"]) == r.last.as_ref().map(|m| &m["id"]) {
                    now.last = None;
                }
                if let Some(m) = l.last() {
                    now.message(m);
                }
            }
        }
        Ok(l)
    }

    fn view(&self, id: &str) -> Value {
        let i = self.inner.lock().unwrap();
        i.rooms.get(id).map(|r| r.view(&i.me)).unwrap_or(Value::Null)
    }

    /// Mark a conversation as read.
    fn mark_read(&self, id: &str) -> Result<()> {
        let (r, me) = self.room(id)?;
        let Some(m) = r.mine(&me).map(|m| m.id.clone()) else { return Ok(()) };
        let was = r.unread(&me);
        if let Some(r) = self.inner.lock().unwrap().rooms.get_mut(id) {
            let (channel, newest) = (r.channel.clone(), r.last.as_ref().map(at).unwrap_or(0.0));
            if let Some(m) = r.members.iter_mut().find(|x| x.id == m) {
                m.read.insert(channel, (util::now_ms() as f64).max(newest));
            }
        }
        if was {
            self.ask("1:3:7", json!({ "memberID": m, "channelID": r.channel, "communityID": r.id }), 2)?;
        }
        Ok(())
    }

    /// The conversation with somebody; a new one if there's none yet.
    fn with(&self, user: &str) -> Result<String> {
        self.line(Duration::from_secs(8))?;
        let find = || {
            let i = self.inner.lock().unwrap();
            i.rooms.values().find(|r| matches!(r.kind.as_str(), "private" | "request") && r.members.len() == 2 && r.members.iter().any(|m| m.user == user) && r.members.iter().any(|m| m.user == i.me)).map(|r| r.id.clone())
        };
        if let Some(id) = find() {
            return Ok(id);
        }
        let v = self.ask("1:1:3", json!({ "name": "", "type": "request", "partners": [user] }), 2)?;
        let id = key(&v["community"]["id"]);
        if id.is_empty() {
            bail!("Medal didn't open a conversation with them. They may only allow messages from people they follow");
        }
        let mut i = self.inner.lock().unwrap();
        let r = i.rooms.entry(id.clone()).or_insert_with(|| Room { id: id.clone(), created: util::now_ms() as f64, ..Default::default() });
        r.update(&v["community"]);
        for m in many(&v["member"]).iter().chain(&many(&v["members"])) {
            r.member(m);
        }
        for c in many(&v["channels"]) {
            r.channel(&c);
        }
        drop(i);
        // The other person arrives by themselves a moment later.
        for _ in 0..20 {
            if self.inner.lock().unwrap().rooms.get(&id).is_some_and(|r| r.members.iter().any(|m| m.user == user)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if !self.inner.lock().unwrap().rooms.get(&id).is_some_and(|r| r.members.iter().any(|m| m.user == user)) {
            if let Ok(l) = self.people(&id) {
                if let Some(r) = self.inner.lock().unwrap().rooms.get_mut(&id) {
                    l.iter().for_each(|m| r.member(m));
                }
            }
        }
        Ok(id)
    }

    /// Send a message, with a clip on Medal or without. `temp` is the page's own number for
    /// it: sent again with the same one, it's still only one message.
    fn send(&self, app: &App, chat: &str, text: &str, clip: Option<&str>, temp: Option<&str>) -> Result<Value> {
        let (r, me) = self.room(chat)?;
        r.mine(&me).ok_or_else(|| anyhow!("you aren't in this conversation any more"))?;
        let mut text: String = text.trim().chars().take(4000).collect();
        let mut with = json!([]);
        if let Some(id) = clip {
            let raw = social::raw_clip(app, id)?;
            let c = social::small_clip(&raw).ok_or_else(|| anyhow!("Rewind can't read that clip"))?;
            with = json!([{ "type": "medal", "data": { "contentId": c["id"], "children": [raw], "streamName": "Chat clip", "title": c["title"], "unseenCount": 0 } }]);
            // The link too, for whoever can't show the clip itself.
            let url = c["url"].as_str().unwrap_or("");
            text = if text.is_empty() { url.into() } else { format!("{text}\n{url}") };
        }
        if text.is_empty() {
            bail!("write something first");
        }
        let temp = temp.filter(|t| t.len() == 36).map(String::from).unwrap_or_else(config::random_uuid);
        let mut b = json!({ "text": text, "type": "text", "meta": { "platform": "desktop" }, "embeds": with, "temp": temp, "user": format!("user:{me}"), "channelID": r.channel, "communityID": r.id });
        let v = match self.ask("1:5:3", b.clone(), 4) {
            Err(e) if b["embeds"][0].is_object() && !e.to_string().contains("connection") => {
                b["embeds"] = json!([]); // then at least the link
                self.ask("1:5:3", b, 4).map_err(|_| e)?
            }
            r => r?,
        };
        let mut m = message(&v).ok_or_else(|| anyhow!("Medal's answer has a form Rewind doesn't know"))?;
        m["chat"] = json!(r.id);
        m["temp"] = json!(temp);
        if m["channel"] == "" {
            m["channel"] = json!(r.channel);
        }
        if let Some(r) = self.inner.lock().unwrap().rooms.get_mut(&r.id) {
            r.message(&m);
        }
        Ok(m)
    }

    /// Send a clip that's on Medal to somebody, or into a conversation ("chat/<id>").
    pub fn send_clip(&self, app: &App, to: &str, clip: &str) -> Result<()> {
        let chat = match to.strip_prefix("chat/") {
            Some(c) => c.to_string(),
            None => self.with(to)?,
        };
        self.send(app, &chat, "", Some(clip), None).map(|_| ())
    }

    /// For the account check: is there a connection, and can a conversation be read? Marks
    /// nothing as read.
    pub fn check(&self, app: &App) -> Vec<Value> {
        if matches!(self.inner.lock().unwrap().status, "offline" | "refused") {
            self.poke(app); // try it now, not in a minute
            std::thread::sleep(Duration::from_millis(300));
        }
        let on = self.line(Duration::from_secs(8)).is_ok();
        for _ in 0..50 {
            if !on || self.inner.lock().unwrap().ready {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let (status, ready, count, newest) = {
            let i = self.inner.lock().unwrap();
            let shown = || i.rooms.values().filter(|r| r.shown());
            (i.status, i.ready, shown().count(), shown().max_by(|a, b| a.last.as_ref().map_or(0.0, at).total_cmp(&b.last.as_ref().map_or(0.0, at))).map(|r| r.id.clone()))
        };
        let mut out = vec![json!({ "name": "Messages", "ok": on && ready, "status": status, "fields": format!("conversations[{}]", count.min(99)) })];
        if let Some(id) = newest.filter(|_| on) {
            let r = self.read_messages(&id, None, 3);
            out.push(json!({ "name": "Reading a conversation", "ok": r.as_ref().is_ok_and(|l| !l.is_empty()), "status": if r.is_ok() { "on" } else { "refused" }, "fields": r.map(|l| format!("messages[{}]", l.len())).unwrap_or_else(|e| e.to_string()) }));
        }
        out
    }

    /// What the messages page can do.
    pub fn run(&self, app: &App, args: &Value) -> Result<Value> {
        let s = |k: &str| args[k].as_str().unwrap_or("");
        let done = Ok(json!(true));
        let mine = || -> Result<(Room, String, String)> {
            let (r, me) = self.room(s("chat"))?;
            let m = r.mine(&me).map(|m| m.id.clone()).ok_or_else(|| anyhow!("you aren't in this conversation any more"))?;
            Ok((r, me, m))
        };
        match s("do") {
            "chats" => Ok(self.state()),
            "chatWith" => {
                if !upload::plain_id(s("user")) {
                    bail!("who?");
                }
                let id = self.with(s("user"))?;
                Ok(self.view(&id))
            }
            "lookAt" => {
                self.look_at(s("chat"));
                done
            }
            "messages" => {
                let before = args["before"].as_str().filter(|b| !b.is_empty());
                if before.is_none() {
                    let _ = self.fill(s("chat"));
                }
                let l = self.read_messages(s("chat"), before, 50)?;
                Ok(json!({ "items": l, "more": l.len() >= 50, "chat": self.view(s("chat")) }))
            }
            "send" => self.send(app, s("chat"), s("text"), args["clip"].as_str(), args["temp"].as_str()),
            // The connection is down: try again now instead of waiting for the next try.
            "connect" => {
                if matches!(self.inner.lock().unwrap().status, "offline" | "refused") {
                    self.poke(app);
                }
                done
            }
            "editMessage" => {
                let text = s("text").trim();
                if text.is_empty() {
                    bail!("write something first");
                }
                self.ask("1:5:4", json!({ "id": s("id"), "text": text }), 2)?;
                done
            }
            "deleteMessage" => {
                self.ask("1:5:5", json!({ "id": s("id") }), 2)?;
                done
            }
            "react" => {
                self.ask("1:5:8", json!({ "id": s("id"), "react": s("react"), "way": args["on"].as_bool().unwrap_or(true) }), 1)?;
                done
            }
            "readChat" => {
                self.mark_read(s("chat"))?;
                done
            }
            "typing" => {
                let (r, me, m) = mine()?;
                let name = r.mine(&me).map(|m| m.name.clone()).unwrap_or_default();
                let data = json!({ "way": args["on"].as_bool().unwrap_or(true), "member": { "id": m, "username": name }, "channelID": r.channel, "communityID": r.id });
                // Nobody waits for the answer to this one.
                if let Some(l) = self.socket.lock().unwrap().clone() {
                    let _ = l.send(&packed(&format!("RPC({})1:4:6:{data}", config::random_uuid())));
                }
                done
            }
            "acceptChat" => {
                let (r, _, m) = mine()?;
                self.ask("1:3:4", json!({ "status": "active", "memberID": m, "communityID": r.id }), 2)?;
                if let Some(x) = self.inner.lock().unwrap().rooms.get_mut(&r.id).and_then(|r| r.members.iter_mut().find(|x| x.id == m)) {
                    x.active = true;
                }
                Ok(self.view(&r.id))
            }
            "leaveChat" => {
                let (r, _, m) = mine()?;
                self.ask("1:3:5", json!({ "id": m, "confirm": true, "reason": "leaving" }), 2)?;
                self.inner.lock().unwrap().rooms.remove(&r.id);
                done
            }
            "muteChat" => {
                let (r, _, m) = mine()?;
                let on = args["on"].as_bool().unwrap_or(true);
                self.ask("1:3:4", json!({ "notifications": [if on { "muted" } else { "default" }], "memberID": m, "communityID": r.id }), 2)?;
                if let Some(x) = self.inner.lock().unwrap().rooms.get_mut(&r.id).and_then(|r| r.members.iter_mut().find(|x| x.id == m)) {
                    x.muted = on;
                }
                Ok(self.view(&r.id))
            }
            "reportMessage" => {
                let (r, me, _) = mine()?;
                let from = s("from");
                let who = r.members.iter().find(|m| m.user == from).map(|m| m.id.clone());
                self.ask(
                    "1:10:3",
                    json!({ "memberID": who, "item": format!("message.{}", s("id")), "from": me, "data": { "content": s("text"), "message": s("why") }, "userID": from, "channelID": r.channel, "communityID": r.id }),
                    2,
                )?;
                done
            }
            other => bail!("unknown question {other}"),
        }
    }
}

/// Questions the messages part answers (the rest is about people and clips).
pub fn knows(what: &str) -> bool {
    ["chats", "connect", "chatWith", "lookAt", "messages", "send", "editMessage", "deleteMessage", "react", "readChat", "typing", "acceptChat", "leaveChat", "muteChat", "reportMessage"].contains(&what)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn room() -> Room {
        let mut r = Room { id: "c1".into(), ..Default::default() };
        r.update(&json!({ "id": "c1", "type": "private", "name": "chat", "created_at": "2026-01-01T00:00:00Z" }));
        r.channel(&json!({ "id": "clips1", "type": "clips" }));
        r.channel(&json!({ "id": "t1", "type": "text" }));
        r.member(&json!({ "id": "m1", "user_id": "42", "username": "me", "status": "active", "read": { "t1": "2026-01-02T00:00:00Z" } }));
        r.member(&json!({ "id": "m2", "user_id": 7, "username": "Kai", "image": { "data": "https://cdn.medal.tv/k.png" } }));
        r
    }

    fn msg(id: &str, from: &str, at: &str) -> Value {
        message(&json!({ "id": id, "community_id": "c1", "channel_id": "t1", "user": format!("user:{from}"), "text": "hi", "type": "text", "created_at": at })).unwrap()
    }

    #[test]
    fn packets() {
        // Word for word what Medal's server answers to somebody it doesn't know.
        let t = r#"42/chat/echo,["call","0:0:0:{\"message\":\"Failed to authenticate user\",\"success\":false}"]"#;
        assert_eq!(unpacked(t).unwrap(), r#"0:0:0:{"message":"Failed to authenticate user","success":false}"#);
        assert_eq!(unpacked(r#"42/chat/echo,7["call","1:0:9:{}"]"#).unwrap(), "1:0:9:{}");
        assert_eq!(unpacked(r#"42/chat/echo,["other","1:0:9:{}"]"#), None);
        assert_eq!((unpacked("40/chat/echo,{\"sid\":\"x\"}"), unpacked("42"), unpacked("")), (None, None, None));
        let p = packed("RPC(1)1:5:3:{\"text\":\"a \\\"b\\\" [c]\"}");
        assert!(p.starts_with(r#"42/chat/echo,["call","RPC(1)1:5:3:"#), "{p}");
        assert_eq!(unpacked(&p).unwrap(), "RPC(1)1:5:3:{\"text\":\"a \\\"b\\\" [c]\"}");
    }

    #[test]
    fn deleted_while_away() {
        let mut r = room();
        let ch = r.channel.clone();
        let m = |id: &str, t: f64| json!({ "id": id, "temp": "", "channel": ch, "from": "7", "at": t });
        assert!(r.message(&m("new", 200.0)));
        assert!(!r.message(&m("old", 100.0)) && r.last.as_ref().unwrap()["id"] == "new");
        // Connected again: "new" is gone, and "old" is the newest.
        r.heard = false;
        assert!(r.newest(&m("old", 100.0)) && r.last.as_ref().unwrap()["id"] == "old");
        assert!(!r.newest(&m("older", 50.0)) && r.last.as_ref().unwrap()["id"] == "old");
    }

    #[test]
    fn people_that_come_later() {
        let mut r = Room { id: "c3".into(), ..Default::default() };
        r.update(&json!({ "id": "c3", "type": "private", "count": { "members": 2 } }));
        r.member(&json!({ "id": "m1", "user_id": "42", "username": "me", "status": "active" }));
        assert!(!r.shown() && r.lacks_people(), "the other person is missing");
        r.member(&json!({ "id": "m2", "user_id": 7, "username": "Kai" }));
        assert!(r.shown() && !r.lacks_people());
        let mut quiet = Room { id: "c4".into(), ..Default::default() };
        quiet.update(&json!({ "id": "c4", "type": "private" }));
        assert!(quiet.lacks_people(), "nobody said how many, and there's nobody");
        quiet.member(&json!({ "id": "m1", "user_id": "42", "username": "me" }));
        assert!(quiet.lacks_people(), "only me so far");
        quiet.people = quiet.members.len() as u64; // what `fill` notes after asking
        assert!(!quiet.lacks_people(), "asked, and the other one left");
        r.update(&json!({ "type": "group", "count": { "members": 700 } }));
        assert!(r.lacks_people());
        r.update(&json!({ "type": "public" }));
        assert!(!r.lacks_people());
    }

    #[test]
    fn conversations() {
        let mut r = room();
        assert_eq!(r.channel, "t1", "the text channel, not the one for clips");
        assert!(!r.unread("42"));
        assert!(r.message(&msg("1", "7", "2026-01-03T00:00:00Z")), "a new message");
        assert!(r.unread("42") && !r.unread("7"));
        let v = r.view("42");
        assert_eq!((v["name"].as_str(), v["unread"].as_bool(), v["group"].as_bool(), v["picture"].as_str()), (Some("Kai"), Some(true), Some(false), Some("https://cdn.medal.tv/k.png")));
        assert!(!r.message(&msg("1", "7", "2026-01-03T00:00:00Z")), "the same one again, e.g. edited");
        assert!(!r.message(&msg("0", "7", "2026-01-01T12:00:00Z")), "an old one that changed");
        assert_eq!(r.last.as_ref().unwrap()["id"], "1");
        r.member(&json!({ "id": "m1", "read": { "t1": 1767484800000u64 } }));
        assert!(!r.unread("42"), "read on another device");
        assert_eq!(r.mine("42").unwrap().name, "me", "a partial update keeps the rest");
        assert!(r.message(&msg("2", "7", "2026-01-05T00:00:00Z")) && r.unread("42"));
        r.member(&json!({ "id": "m1", "notifications": ["muted"] }));
        assert!(!r.unread("42") && r.view("42")["muted"] == true);
        assert!(r.message(&msg("3", "42", "2026-01-06T00:00:00Z")) && !r.unread("42"), "my own message is never unread");
    }

    #[test]
    fn unknown_until_medal_says_what_it_is() {
        let mut r = Room { id: "c2".into(), ..Default::default() };
        r.member(&json!({ "id": "m1", "user_id": "42", "username": "me", "status": "active" }));
        r.member(&json!({ "id": "m2", "user_id": 7, "username": "Kai" }));
        assert!(!r.shown(), "the people came before the conversation itself");
        r.update(&json!({ "id": "c2", "type": "private" }));
        assert!(r.shown());
        r.update(&json!({ "type": "public" }));
        assert!(!r.shown() && r.named);
    }

    #[test]
    fn requests() {
        let mut r = room();
        r.update(&json!({ "type": "request" }));
        assert_eq!(r.view("42")["pending"], false);
        r.member(&json!({ "id": "m1", "status": "pending" }));
        assert_eq!(r.view("42")["pending"], true);
    }

    #[test]
    fn messages_in_medals_form() {
        let m = message(&json!({
            "id": 5, "temp": "t", "community_id": "c", "channel_id": "h", "user": "user:7", "text": "look", "type": "text", "created_at": 1700000000000u64, "edited_at": null,
            "embeds": [{ "type": "medal", "data": { "contentId": "abc", "title": "Ace", "children": [{ "contentId": "abc", "contentTitle": "Ace" }] } }, { "type": "image", "data": { "data": "https://cdn.medal.tv/i.png" } },
                       { "type": "image", "data": { "data": "javascript:alert(1)" } }, { "type": "strange" },
                       { "type": "message", "data": { "messageId": "m0", "userId": "42", "userName": "me", "text": "earlier", "embeds": null } }],
            "reacts": { "👍": ["7", 42], "x": [] } }))
        .unwrap();
        assert_eq!((m["from"].as_str(), m["at"].as_f64(), m["edited"].as_bool()), (Some("7"), Some(1.7e12), Some(false)));
        assert_eq!(m["with"].as_array().unwrap().iter().map(|w| w["type"].as_str().unwrap()).collect::<Vec<_>>(), ["clip", "image", "quote"]);
        assert_eq!(m["with"][2], json!({ "type": "quote", "from": "42", "name": "me", "text": "earlier", "clip": false }));
        assert_eq!(m["reacts"], json!({ "👍": ["7", "42"] }));
        assert!(message(&json!({ "text": "no id" })).is_none());
    }
}
