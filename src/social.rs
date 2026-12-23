//! People on Medal: friends, their clips, comments, notifications and privacy.
//!
//! All of this lives on Medal, so it's the same on every PC and in Medal's own app, and Medal
//! decides who may see or change what. Rewind asks for it only when a page needs it, and hands
//! the page a small, known form of each answer. What Medal has no place for (clips you hid,
//! requests you declined, tags you confirmed, notifications you cleared) is kept in
//! social.json on this PC, separately for every account.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::upload::{api_error, b64, medal_api, plain_id, Medal};
use crate::{util, App};

const PEOPLE: &str = "user_follow_status,user_icon,user_state,user_active_game_state,user_blocked,user_stats";
const CLIPS: &str = "content_poster,content_category,content_user_tags,content_media_expires_at,content_state,user_follow_status,user_icon,user_state";
const PAGE: usize = 12;

// ---------- what only Rewind remembers ----------

#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(default)]
struct Mine {
    /// Clips that shouldn't show up in the feed any more.
    hidden: Vec<String>,
    /// People whose request was declined, and suggestions that were removed.
    declined: Vec<String>,
    /// Clips where the tag was confirmed.
    kept: Vec<String>,
    /// Notifications up to this time were cleared, and these single ones too.
    cleared: f64,
    gone: Vec<String>,
    /// The newest notification Rewind has already told about.
    told: f64,
    /// When the newest known clip of a friend was shared.
    clips_told: f64,
    /// Notifications Rewind made itself (new clips of friends).
    own: Vec<Value>,
}

#[derive(Default)]
pub struct Social {
    file: PathBuf,
    all: Mutex<HashMap<String, Mine>>,
    /// Whose clips belong into the feed: (read when, "friends" or "following", ids).
    circle: Mutex<Option<(Instant, String, Vec<String>)>>,
}

fn keep(list: &mut Vec<String>, id: &str, on: bool, max: usize) {
    list.retain(|x| x != id);
    if on {
        list.push(id.into());
        let over = list.len().saturating_sub(max);
        list.drain(..over);
    }
}

impl Social {
    pub fn new(data: &std::path::Path) -> Self {
        let file = data.join("social.json");
        let all = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Self { file, all: Mutex::new(all), circle: Mutex::new(None) }
    }

    fn mine(&self, user: &str) -> Mine {
        self.all.lock().unwrap().get(user).cloned().unwrap_or_default()
    }

    fn change<T>(&self, user: &str, f: impl FnOnce(&mut Mine) -> T) -> T {
        let mut all = self.all.lock().unwrap();
        let m = all.entry(user.into()).or_default();
        let before = m.clone();
        let r = f(m);
        if *m != before {
            util::write_atomic(&self.file, serde_json::to_string(&*all).unwrap_or_default().as_bytes());
        }
        r
    }

    /// After following or unfollowing somebody, or signing in as somebody else.
    pub fn forget_circle(&self) {
        *self.circle.lock().unwrap() = None;
    }
}

/// Somebody signed in to Medal or out of it.
pub fn changed_account(app: &App) {
    app.social.forget_circle();
    app.chat.restart(app);
    app.inbox.poke();
}

// ---------- Medal's answers in Rewind's own form ----------

pub fn id_of(v: &Value) -> Option<String> {
    v.as_str().map(String::from).or(v.as_i64().map(|n| n.to_string())).filter(|id| plain_id(id))
}

/// A time in milliseconds: from a number (seconds or milliseconds) or an ISO date.
pub fn ms(v: &Value) -> Option<f64> {
    if let Some(n) = v.as_f64() {
        return Some(if n < 1e11 { n * 1000.0 } else { n });
    }
    let s = v.as_str()?;
    if let Ok(n) = s.parse::<f64>() {
        return Some(if n < 1e11 { n * 1000.0 } else { n });
    }
    let num = |a: usize, b: usize| s.get(a..b).and_then(|x| x.parse::<i64>().ok());
    let (y, mo, d) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let (h, mi, se) = (num(11, 13).unwrap_or(0), num(14, 16).unwrap_or(0), num(17, 19).unwrap_or(0));
    // Days since 1970 (Howard Hinnant's formula).
    let (y2, m2) = if mo <= 2 { (y - 1, mo + 9) } else { (y, mo - 3) };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + (153 * m2 + 2) / 5 + d - 1;
    let days = era * 146097 + doe - 719468;
    let rest = s.get(19..).unwrap_or("");
    let digits: String = rest.strip_prefix('.').unwrap_or("").chars().take_while(|c| c.is_ascii_digit()).collect();
    let part = if digits.is_empty() { 0.0 } else { format!("0.{digits}").parse::<f64>().unwrap_or(0.0) };
    let zone = rest.rfind(['+', '-']).and_then(|i| {
        let z = &rest[i + 1..];
        let (a, b) = (z.get(0..2)?.parse::<i64>().ok()?, z.get(z.len().saturating_sub(2)..)?.parse::<i64>().ok()?);
        Some((a * 60 + b) * if rest.as_bytes()[i] == b'-' { -1 } else { 1 })
    });
    Some(((days * 86400 + h * 3600 + mi * 60 + se - zone.unwrap_or(0) * 60) as f64 + part) * 1000.0)
}

/// An address the page may load pictures and videos from.
pub fn link(v: &Value) -> &str {
    v.as_str().filter(|p| p.starts_with("https://") || (p.starts_with("http://127.0.0.1:") && medal_api().starts_with("http://127.0.0.1:"))).unwrap_or("")
}

fn text<'a>(v: &'a Value, keys: &[&str]) -> &'a str {
    keys.iter().find_map(|k| v[*k].as_str()).unwrap_or("").trim()
}

fn count(v: &Value, keys: &[&str]) -> u64 {
    keys.iter().find_map(|k| v[*k].as_u64().or(v[*k].as_f64().map(|f| f.max(0.0) as u64))).unwrap_or(0)
}

/// Yes, no, or not known. Medal uses true/false in some places and 1/0 in others.
fn flag(v: &Value) -> Option<bool> {
    v.as_bool().or(v.as_i64().map(|n| n != 0))
}

/// Somebody's name and picture, for next to a clip or a comment.
fn face(u: &Value) -> Option<Value> {
    let id = id_of(&u["userId"])?;
    let name = Some(text(u, &["userName", "displayName", "username"])).filter(|n| !n.is_empty()).unwrap_or("Someone");
    Some(json!({ "id": id, "name": name, "picture": link(&u["thumbnail"]) }))
}

/// Everything Rewind shows about somebody.
fn person(u: &Value) -> Option<Value> {
    let mut p = face(u)?;
    let game = u["activeGameState"]["contexts"].as_array().into_iter().flatten().find_map(|c| c["name"].as_str()).filter(|g| !g.is_empty() && u["publicSessions"] != false);
    let state = u["state"]["state"].as_str().unwrap_or("offline");
    let online = game.is_some() || !matches!(state, "" | "offline" | "invisible");
    let (follows, followed) = (flag(&u["isFollowing"]), flag(&u["isFollowedBy"]));
    let extra = json!({
        "shown": text(u, &["displayName"]),
        "bio": text(u, &["slogan", "bio"]),
        "cover": link(&u["coverPhoto"]),
        "online": online,
        "busy": state == "do-not-disturb",
        "game": game,
        "seen": if online { None } else { ms(&u["state"]["timestamp"]) },
        "follows": follows,
        "followed": followed,
        "friend": follows == Some(true) && followed == Some(true),
        "blocked": flag(&u["isBlocked"]).unwrap_or(false),
        "followers": count(u, &["followers", "followerCount"]),
        "following": count(u, &["following", "followingCount"]),
        "clips": count(u, &["submissions", "contentCount"]),
        "likes": count(u, &["upvotes"]),
        "joined": ms(&u["createdAt"]),
    });
    p.as_object_mut()?.extend(extra.as_object()?.clone());
    Some(p)
}

/// A list of people, however it's wrapped. None: this isn't one.
fn people(v: &Value) -> Option<Vec<Value>> {
    let list = v["users"].as_array().or(v["items"].as_array()).or(v.as_array())?;
    let of = |u: &Value| person(if u["user"].is_object() { &u["user"] } else { u });
    let out: Vec<Value> = list.iter().filter_map(of).collect();
    (list.is_empty() || !out.is_empty()).then_some(out)
}

/// Friends: people who follow each other; whoever is playing or online first.
fn friends(v: &Value) -> Option<Vec<Value>> {
    let all = people(v)?;
    if !all.is_empty() && all.iter().all(|p| p["follows"].is_null()) {
        return None;
    }
    let mut out: Vec<Value> = all.into_iter().filter(|p| p["friend"] == true).collect();
    by_presence(&mut out);
    Some(out)
}

fn by_presence(l: &mut [Value]) {
    l.sort_by_key(|p| (if p["game"].is_string() { 0 } else if p["online"] == true { 1 } else { 2 }, p["name"].as_str().unwrap_or("").to_lowercase()));
}

fn game(c: &Value) -> Value {
    match id_of(&c["categoryId"]) {
        Some(id) => json!({ "id": id, "name": text(c, &["categoryName", "alternativeName", "name"]), "icon": link(&c["icon"]), "picture": link(&c["categoryThumbnail"]), "game": flag(&c["isGame"]).unwrap_or(true) }),
        None => Value::Null,
    }
}

/// The biggest version of something with at most this many lines ("contentUrl", 1080).
fn sized<'a>(c: &'a Value, what: &str, max: u32) -> &'a str {
    [1440, 1080, 720, 480, 360, 240, 144].iter().filter(|n| **n <= max).map(|n| link(&c[format!("{what}{n}p").as_str()])).find(|l| !l.is_empty()).unwrap_or("")
}

fn clip(c: &Value) -> Option<Value> {
    let id = id_of(&c["contentId"])?;
    let video = Some(sized(c, "contentUrl", 1080)).filter(|v| !v.is_empty()).unwrap_or(link(&c["contentUrl"]));
    let thumb = Some(sized(c, "thumbnail", 480)).filter(|v| !v.is_empty()).unwrap_or(link(&c["contentThumbnail"]));
    let by = face(&c["poster"]).or(id_of(&c["userId"]).map(|id| json!({ "id": id, "name": "Someone", "picture": "" })));
    let privacy = match c["privacy"].as_i64() {
        Some(0) => "public",
        Some(1) => "unlisted",
        Some(2) => "private",
        _ => "",
    };
    let share = Some(link(&c["contentShareUrl"])).filter(|u| !u.is_empty()).map(String::from).unwrap_or(format!("https://medal.tv/clips/{id}"));
    Some(json!({
        "id": id,
        "title": Some(text(c, &["contentTitle"])).filter(|t| !t.is_empty()).unwrap_or("Untitled"),
        "text": text(c, &["contentDescription"]),
        "game": if c["category"].is_object() { game(&c["category"]) } else { Value::Null },
        "by": by,
        "at": ms(&c["publishedAt"]).or(ms(&c["created"])),
        "made": ms(&c["created"]),
        "likes": count(c, &["likes", "likeCount"]),
        "comments": count(c, &["comments", "commentCount"]),
        "views": count(c, &["views"]),
        "liked": flag(&c["userLiked"]).or(flag(&c["liked"])).unwrap_or(false),
        "privacy": privacy,
        "commenting": text(c, &["commentPermissions"]),
        "tags": c["userTags"].as_array().into_iter().flatten().filter_map(|u| face(if u["user"].is_object() { &u["user"] } else { u })).collect::<Vec<_>>(),
        "thumb": thumb,
        "poster": Some(sized(c, "thumbnail", 1080)).filter(|v| !v.is_empty()).unwrap_or(thumb),
        "video": video,
        "small": Some(sized(c, "contentUrl", 480)).filter(|v| !v.is_empty()).unwrap_or(video),
        "length": c["videoLengthSeconds"].as_f64().unwrap_or(0.0),
        "w": count(c, &["sourceWidth"]),
        "h": count(c, &["sourceHeight"]),
        "url": share,
    }))
}

fn clips(v: &Value) -> Option<Vec<Value>> {
    let list = v["items"].as_array().or(v["content"].as_array()).or(v.as_array())?;
    let of = |c: &Value| clip(if c["content"].is_object() { &c["content"] } else { c });
    let out: Vec<Value> = list.iter().filter_map(of).collect();
    (list.is_empty() || !out.is_empty()).then_some(out)
}

fn comment(c: &Value) -> Option<Value> {
    let id = id_of(&c["commentId"]).or(id_of(&c["id"]))?;
    let raw = Some(text(c, &["rawComment"])).filter(|t| !t.is_empty()).unwrap_or(text(c, &["comment", "text"]));
    let gifs: Vec<&str> = c["attachments"].as_array().into_iter().flatten().map(|a| link(&a["source"])).filter(|s| !s.is_empty()).collect();
    let gone = flag(&c["deleted"]).or(flag(&c["isDeleted"])).unwrap_or(raw.is_empty() && gifs.is_empty());
    let names: Vec<Value> = c["mentionedUsers"].as_array().into_iter().flatten().filter_map(face).collect();
    let user = ["poster", "user", "author"].iter().find_map(|k| face(&c[*k])).or(id_of(&c["userId"]).map(|id| json!({ "id": id, "name": "Someone", "picture": "" })));
    let replies = count(c, &["childCount", "replyCount"]);
    let at = ["timestamp", "createdAt", "created"].iter().find_map(|k| ms(&c[*k]));
    if gone && replies == 0 {
        return None;
    }
    Some(json!({
        "id": id,
        "clip": id_of(&c["contentId"]),
        "parent": id_of(&c["parentCommentId"]),
        "user": if gone { Value::Null } else { json!(user) },
        "text": if gone { "" } else { raw },
        "names": names,
        "gone": gone,
        "at": at,
        "edited": ms(&c["updatedAt"]).zip(at).is_some_and(|(u, t)| u - t > 2000.0),
        "likes": count(c, &["likes", "likeCount"]),
        "liked": flag(&c["liked"]).unwrap_or(false),
        "replies": replies,
        "pinned": !c["pinnedAt"].is_null(),
        "gifs": gifs,
    }))
}

fn comments(v: &Value) -> Option<Vec<Value>> {
    let list = v["items"].as_array().or(v["comments"].as_array()).or(v.as_array())?;
    if list.iter().any(|c| c["commentId"].is_null() && c["id"].is_null()) {
        return None;
    }
    Some(list.iter().filter_map(comment).collect())
}

/// Medal's notifications come as small pieces of web page; Rewind only wants the words.
fn plain(html: &str) -> String {
    let (mut out, mut tag) = (String::new(), String::new());
    let mut inside = false;
    for c in html.chars() {
        match c {
            '<' => {
                inside = true;
                tag.clear();
            }
            '>' if inside => {
                inside = false;
                if tag.starts_with("br") || tag.starts_with("/p") || tag.starts_with("/div") {
                    out.push(' ');
                }
            }
            _ if inside => tag.push(c.to_ascii_lowercase()),
            _ => out.push(c),
        }
    }
    let out = out.replace("&nbsp;", " ").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&#x27;", "'").replace("&apos;", "'").replace("&amp;", "&");
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The part after `mark` in an address, up to the next separator.
fn after(url: &str, mark: &str) -> Option<String> {
    let rest = &url[url.find(mark)? + mark.len()..];
    let id: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')).collect();
    (!id.is_empty()).then_some(id)
}

/// One notification: what kind it is, what it says, and where it leads.
fn notice(n: &Value) -> Option<Value> {
    let id = id_of(&n["id"]).or(id_of(&n["notificationId"]))?;
    let said = plain(text(n, &["text", "message", "body", "title"]));
    let name = text(n, &["typeName", "type"]).to_lowercase();
    let low = said.to_lowercase();
    let url = text(n, &["url", "link"]);
    let who = n["users"].as_array().and_then(|u| u.first()).filter(|u| u.is_object()).or(Some(&n["actions"][0]["data"]["user"])).filter(|u| u.is_object());
    let who_full = Some(&n["actions"][0]["data"]["user"]).filter(|u| u.is_object()).or(who);
    let has = |s: &str| name.contains(s);
    let says = |s: &str| low.contains(s);
    let kind = if has("removed") || has("moderation") {
        "medal"
    } else if has("chat") || has("message") || has("-dm") || has("dm-") || url.contains("chats/") {
        "chat"
    } else if has("reply") || has("replied") || says("replied to") {
        "reply"
    } else if has("mention") || says("mentioned you") {
        "mention"
    } else if (has("comment") && has("like")) || says("liked your comment") || says("liked your reply") {
        "commentlike"
    } else if has("like") || says("liked your") {
        "like"
    } else if has("tag") || says("tagged you") {
        "tag"
    } else if has("comment") || says("commented") {
        "comment"
    } else if has("follow") || has("friend") || says("followed you") || says("following you") || says("follows you") {
        // Following somebody is Medal's friend request; following back accepts it.
        if who_full.is_some_and(|u| flag(&u["isFollowing"]) == Some(true)) {
            "accepted"
        } else {
            "request"
        }
    } else {
        "medal"
    };
    let clip = after(url, "/clips/").or(after(url, "/clip/")).or(after(url, "contentId=")).or(id_of(&n["contentId"]));
    let user = who.and_then(|u| id_of(&u["userId"]));
    let to = match kind {
        "chat" => json!({ "to": "chat", "id": after(url, "chats/") }),
        "request" | "accepted" if user.is_some() => json!({ "to": "person", "id": user }),
        _ if clip.is_some() => json!({ "to": "clip", "id": clip, "comment": after(url, "comment=").or(after(url, "commentId=")).or(after(url, "comments/")) }),
        _ if user.is_some() => json!({ "to": "person", "id": user }),
        _ if url.starts_with("https://medal.tv/") => json!({ "to": "web", "id": url }),
        _ => Value::Null,
    };
    let person = who_full.and_then(person);
    let picture = person.as_ref().and_then(|p| p["picture"].as_str()).filter(|p| !p.is_empty()).unwrap_or(link(&n["imageUrl"]));
    Some(json!({
        "id": id,
        "kind": kind,
        "text": match kind {
            // Medal's words are about following; in Rewind it's a request.
            "request" => person.as_ref().map(|p| format!("{} sent you a friend request", p["name"].as_str().unwrap_or("Someone"))).unwrap_or(said),
            "accepted" => person.as_ref().map(|p| format!("{} accepted your friend request", p["name"].as_str().unwrap_or("Someone"))).unwrap_or(said),
            _ => said,
        },
        "at": ms(&n["createdAt"]).or(ms(&n["created"])).unwrap_or(0.0),
        "unread": n["state"].as_str().map(|s| s == "unread").unwrap_or(false),
        "picture": picture,
        "user": person,
        "go": to,
    }))
}

fn notices(v: &Value) -> Option<Vec<Value>> {
    let list = v["notifications"].as_array().or(v["items"].as_array()).or(v.as_array())?;
    let out: Vec<Value> = list.iter().filter_map(notice).collect();
    (list.is_empty() || !out.is_empty()).then_some(out)
}

// ---------- asking Medal ----------

/// Where the next page is. Only the path is used, never the address it came with.
fn next(v: &Value) -> Option<String> {
    let n = v["meta"]["next"].as_str()?;
    let path = match n.find("://") {
        Some(i) => &n[i + 3 + n[i + 3..].find('/')?..],
        None => n,
    };
    Some(path.strip_prefix("/api").filter(|p| p.starts_with('/')).unwrap_or(path).to_string()).filter(|p| p.starts_with('/'))
}

/// A page address that came back from the page itself: it has to be one of these.
fn follow_up<'a>(args: &'a Value, starts: &str) -> Result<Option<&'a str>> {
    match args["next"].as_str() {
        None => Ok(None),
        Some(n) if n.starts_with(starts) && n.len() < 6000 && !n.contains("..") && n.bytes().all(|b| b.is_ascii_graphic()) => Ok(Some(n)),
        Some(_) => bail!("this list can't go on; refresh it"),
    }
}

struct Ask<'a> {
    app: &'a App,
    m: Medal,
}

impl Ask<'_> {
    fn me(&self) -> &str {
        &self.m.user_id
    }

    fn send(&self, what: &str, method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
        let (mut st, mut v) = self.m.call(method, path, body)?;
        if method == "GET" && (st == 429 || st >= 500) {
            std::thread::sleep(Duration::from_millis(900));
            (st, v) = self.m.call(method, path, body)?;
        }
        match st {
            0..=399 => Ok(v),
            401 => bail!("Medal signed this PC out. Sign in again in Settings → Sharing and accounts"),
            403 => bail!("{what}: Medal doesn't allow that{}", v["errorMessage"].as_str().map(|m| format!(" ({m})")).unwrap_or_default()),
            404 | 410 => bail!("{what}: it isn't on Medal any more"),
            _ => Err(api_error(what, st, &v)),
        }
    }

    fn get(&self, what: &str, path: &str) -> Result<Value> {
        self.send(what, "GET", path, None)
    }

    fn strange(what: &str) -> anyhow::Error {
        anyhow!("{what}: Medal's answer has a form Rewind doesn't know")
    }

    fn friends(&self) -> Result<Vec<Value>> {
        let mut all: Vec<Value> = Vec::new();
        for page in 0..5 {
            let more = if page == 0 { String::new() } else { format!("&offset={}", page * 100) };
            let v = self.get("reading your friends", &format!("/users/@me/friendlies?limit=100{more}&include={PEOPLE}"))?;
            let sent = v["users"].as_array().or(v["items"].as_array()).or(v.as_array()).map_or(0, |l| l.len());
            let new: Vec<Value> = friends(&v).ok_or_else(|| Self::strange("reading your friends"))?.into_iter().filter(|p| !all.iter().any(|a| a["id"] == p["id"])).collect();
            let none = new.is_empty();
            all.extend(new);
            if sent < 100 || none {
                break;
            }
        }
        by_presence(&mut all);
        Ok(all)
    }

    /// One page of followers, or of people somebody follows: (people, how many Medal sent).
    fn follow_list(&self, id: &str, which: &str, from: usize, limit: usize) -> Result<(Vec<Value>, usize)> {
        let v = self.get("reading the list", &format!("/users/{id}/{which}?limit={limit}&offset={from}&include={PEOPLE}"))?;
        let n = v["users"].as_array().or(v["items"].as_array()).or(v.as_array()).map_or(0, |l| l.len());
        Ok((people(&v).ok_or_else(|| Self::strange("reading the list"))?, n))
    }

    /// Whose clips belong into the feed.
    fn circle(&self, who: &str) -> Result<Vec<String>> {
        if let Some((t, w, ids)) = &*self.app.social.circle.lock().unwrap() {
            if w == who && t.elapsed() < Duration::from_secs(180) {
                return Ok(ids.clone());
            }
        }
        let mut ids: Vec<String> = Vec::new();
        if who == "following" {
            for page in 0..3 {
                let (l, n) = self.follow_list(self.me(), "following", page * 100, 100)?;
                ids.extend(l.iter().filter_map(|p| p["id"].as_str().map(String::from)));
                if n < 100 {
                    break;
                }
            }
        } else {
            ids.extend(self.friends()?.iter().filter_map(|p| p["id"].as_str().map(String::from)));
        }
        ids.dedup();
        ids.truncate(200);
        *self.app.social.circle.lock().unwrap() = Some((Instant::now(), who.into(), ids.clone()));
        Ok(ids)
    }

    /// A page of clips. `whose` picks them ("userIds=1,2&privacy=0").
    fn clip_page(&self, whose: &str, args: &Value) -> Result<(Vec<Value>, Option<String>)> {
        let path = match follow_up(args, "/content?")? {
            Some(n) => n.to_string(),
            None => {
                let sort = match args["sort"].as_str().unwrap_or("") {
                    "newest" => "created",
                    "likes" => "likes",
                    "views" => "views",
                    _ => "publishedAt",
                };
                let mut p = format!("/content?{whose}&newPagination=true&limit={PAGE}&sortBy={sort}&sortDirection=DESC&excludeContentTypes=29");
                if let Some(g) = args["game"].as_str().filter(|g| plain_id(g)) {
                    p += &format!("&categoryIds={g}");
                }
                if let Some(q) = args["q"].as_str().map(str::trim).filter(|q| !q.is_empty()) {
                    p += &format!("&q={}", util::pct_encode(q));
                }
                for k in ["from", "to"] {
                    if let Some(t) = args[k].as_f64() {
                        p += &format!("&{k}={}", t as i64);
                    }
                }
                p + "&include=" + CLIPS
            }
        };
        let v = self.get("reading the clips", &path)?;
        Ok((clips(&v).ok_or_else(|| Self::strange("reading the clips"))?, next(&v)))
    }

    fn clip(&self, id: &str) -> Result<Value> {
        let v = self.get("opening the clip", &format!("/content/{id}?include={CLIPS}"))?;
        clip(&v).ok_or_else(|| Self::strange("opening the clip"))
    }

    /// The first page of notifications, without those that were cleared here.
    fn notices(&self, from: usize) -> Result<(Vec<Value>, bool)> {
        let v = self.get("reading the notifications", &format!("/notifications?limit=30&offset={from}"))?;
        let n = v["notifications"].as_array().or(v["items"].as_array()).or(v.as_array()).map_or(0, |l| l.len());
        let mut l = notices(&v).ok_or_else(|| Self::strange("reading the notifications"))?;
        let mine = self.app.social.mine(self.me());
        if from == 0 {
            l.extend(mine.own.iter().cloned());
            l.sort_by(|a, b| b["at"].as_f64().unwrap_or(0.0).total_cmp(&a["at"].as_f64().unwrap_or(0.0)));
        }
        let more = n >= 30 && l.last().is_none_or(|x| x["at"].as_f64().unwrap_or(0.0) > mine.cleared);
        l.retain(|x| x["at"].as_f64().unwrap_or(0.0) > mine.cleared && !mine.gone.iter().any(|g| x["id"] == **g));
        Ok((l, more))
    }
}

fn arg<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args[key].as_str().filter(|s| plain_id(s)).ok_or_else(|| anyhow!("that isn't on Medal"))
}

fn words<'a>(args: &'a Value, key: &str, max: usize) -> Result<&'a str> {
    let t = args[key].as_str().unwrap_or("").trim();
    if t.is_empty() {
        bail!("write something first");
    }
    if t.chars().count() > max {
        bail!("that's too long: at most {max} characters");
    }
    Ok(t)
}

fn from(args: &Value) -> usize {
    args["from"].as_u64().unwrap_or(0).min(100_000) as usize
}

fn list(items: Vec<Value>, next: Option<usize>) -> Value {
    json!({ "items": items, "next": next })
}

const REASONS: [&str; 10] = [
    "sexually_explicit_content",
    "bullying_and_harassment",
    "child_abuse_material",
    "violence_or_threats",
    "hate_speech",
    "terrorism_or_hateful_organizations",
    "graphic_violence",
    "privacy",
    "suicide_and_self_injury",
    "other",
];

/// Everything the page can ask for or change. `args.do` says what.
pub fn run(app: &App, args: &Value) -> Result<Value> {
    let client = app.cfg.lock().unwrap().client_id.clone();
    let a = Ask { app, m: Medal::quick(&client)? };
    let me = a.me().to_string();
    let on = args["on"].as_bool().unwrap_or(true);
    let done = Ok(json!(true));
    match args["do"].as_str().unwrap_or("") {
        // ----- people -----
        "friends" => Ok(json!(a.friends()?)),
        // Requests: somebody follows you and you don't follow back, or the other way round.
        "requests" => {
            let out = args["dir"] == "out";
            let (which, mine) = (if out { "following" } else { "followers" }, app.social.mine(&me));
            let (mut at, mut found) = (from(args), Vec::new());
            // Most of the list are friends already: go on until there's something to show.
            for _ in 0..4 {
                let (l, n) = a.follow_list(&me, which, at, 50)?;
                found.extend(l.into_iter().filter(|p| {
                    let open = if out { p["follows"] != false && p["followed"] == false } else { p["follows"] == false && p["followed"] != false };
                    open && p["blocked"] != true && (out || !mine.declined.iter().any(|d| p["id"] == **d))
                }));
                at += n;
                if n < 50 {
                    return Ok(list(found, None));
                }
                if found.len() >= 20 {
                    break;
                }
            }
            Ok(list(found, Some(at)))
        }
        "find" => {
            let (q, at) = (words(args, "q", 60)?, from(args));
            let v = a.get("searching", &format!("/search?q={}&collection=users&limit=20&offset={at}&include={PEOPLE}", util::pct_encode(q)))?;
            let mut l = people(&v).ok_or_else(|| Ask::strange("searching"))?;
            let n = l.len();
            if at == 0 {
                // The exact name first, even when the search doesn't put it there.
                if let Ok(v) = a.get("searching", &format!("/users?username={}&include={PEOPLE}", util::pct_encode(q))) {
                    for p in people(&v).unwrap_or_default().into_iter().rev().take(3) {
                        l.retain(|x| x["id"] != p["id"]);
                        l.insert(0, p);
                    }
                }
            }
            // The search doesn't always say who follows whom.
            let open: Vec<&str> = l.iter().filter(|p| p["follows"].is_null()).filter_map(|p| p["id"].as_str()).collect();
            if !open.is_empty() {
                if let Ok(v) = a.get("searching", &format!("/users?userIds={}&include={PEOPLE}", open.join(","))) {
                    for p in people(&v).unwrap_or_default() {
                        if let Some(x) = l.iter_mut().find(|x| x["id"] == p["id"]) {
                            *x = p;
                        }
                    }
                }
            }
            Ok(list(l, (n >= 20).then_some(at + 20)))
        }
        "suggested" => {
            let v = a.get("reading the suggestions", "/feeds/users/recommended?limit=20&offset=0")?;
            let mine = app.social.mine(&me);
            let mut out = Vec::new();
            for x in v["users"].as_array().or(v["items"].as_array()).into_iter().flatten() {
                let Some(mut p) = person(if x["user"].is_object() { &x["user"] } else { x }) else { continue };
                if p["follows"] == true || p["id"] == *me || mine.declined.iter().any(|d| p["id"] == **d) {
                    continue;
                }
                let r = &x["reasons"][0];
                let d = &r["details"];
                p["why"] = match r["type"].as_str().unwrap_or("") {
                    "graph" if d["count"].as_u64().is_some_and(|n| n > 0) => json!(format!("{} friends in common", d["count"])),
                    "played_together" => json!(d["categoryName"].as_str().map(|g| format!("You played {g} together")).unwrap_or("You played together".into())),
                    "social" => json!(d["provider"]["name"].as_str().map(|n| format!("You know each other on {n}"))),
                    _ => Value::Null,
                };
                out.push(p);
            }
            Ok(list(out, None))
        }
        "profile" => {
            let v = match args["name"].as_str().filter(|n| !n.is_empty()) {
                Some(n) => {
                    let v = a.get("opening the profile", &format!("/users?username={}&include={PEOPLE}", util::pct_encode(n)))?;
                    let l = people(&v).unwrap_or_default();
                    let id = l.first().and_then(|p| p["id"].as_str()).ok_or_else(|| anyhow!("nobody on Medal has that name"))?.to_string();
                    a.get("opening the profile", &format!("/users/{id}?include={PEOPLE}"))?
                }
                None => a.get("opening the profile", &format!("/users/{}?include={PEOPLE}", if args["id"] == "me" { &me } else { arg(args, "id")? }))?,
            };
            person(&v).ok_or_else(|| Ask::strange("opening the profile"))
        }
        "games" => {
            let v = a.get("reading the games", &format!("/users/{}/categoryStats?includeHidden=false&limit=12", arg(args, "id")?))?;
            let l = v["items"].as_array().or(v.as_array()).cloned().unwrap_or_default();
            Ok(l.iter()
                .filter_map(|x| {
                    let mut g = game(if x["category"].is_object() { &x["category"] } else { x });
                    g["clips"] = json!(count(x, &["contentCount", "clips", "count", "submissions"]));
                    (g["name"].as_str().is_some_and(|n| !n.is_empty()) && g["game"] == true).then_some(g)
                })
                .collect())
        }
        "people" => {
            let which = match args["which"].as_str().unwrap_or("") {
                "followers" => "followers",
                "mutual" => "following/mutual",
                _ => "following",
            };
            let at = from(args);
            let (l, n) = a.follow_list(arg(args, "id")?, which, at, 40)?;
            Ok(list(l, (n >= 40).then_some(at + n)))
        }
        "follow" => {
            let id = arg(args, "id")?;
            if id == me {
                bail!("that's you");
            }
            a.send(if on { "sending the request" } else { "removing" }, "POST", &format!("/users/{me}/following"), Some(&json!({ "action": if on { "follow" } else { "unfollow" }, "followingId": id })))?;
            if on {
                app.social.change(&me, |m| keep(&mut m.declined, id, false, 0));
            }
            app.social.forget_circle();
            done
        }
        "dismiss" => {
            let id = arg(args, "id")?;
            app.social.change(&me, |m| keep(&mut m.declined, id, on, 1000));
            if args["suggestion"] == true && on {
                let _ = a.send("removing", "POST", &format!("/users/{me}/dismiss"), Some(&json!({ "dismissedId": id, "suggestionType": "USER" })));
            }
            done
        }
        "block" => {
            let id = arg(args, "id")?;
            if on {
                a.send("blocking", "POST", "/blocks", Some(&json!({ "blockedUserId": id })))?;
                // Nobody stays a friend of somebody they block.
                let _ = a.send("removing", "POST", &format!("/users/{me}/following"), Some(&json!({ "action": "unfollow", "followingId": id })));
            } else {
                a.send("unblocking", "DELETE", &format!("/blocks/{id}"), None)?;
            }
            app.social.forget_circle();
            done
        }
        "blocked" => {
            let v = a.get("reading who you blocked", "/blocks")?;
            let l = v["blocks"].as_array().or(v["items"].as_array()).or(v.as_array()).ok_or_else(|| Ask::strange("reading who you blocked"))?;
            Ok(l.iter().filter_map(|b| person(if b["blockedUser"].is_object() { &b["blockedUser"] } else { b })).collect())
        }
        "report" => {
            let id = arg(args, "id")?;
            let why = args["reason"].as_str().filter(|r| REASONS.contains(r)).ok_or_else(|| anyhow!("pick a reason first"))?;
            let (path, key) = match args["what"].as_str().unwrap_or("") {
                "clip" => ("contentMedia", "reportedContentId"),
                "clipTitle" => ("contentTitle", "reportedContentId"),
                "comment" => ("comment", "reportedCommentId"),
                "name" => ("username", "reportedUserId"),
                "picture" => ("userThumbnail", "reportedUserId"),
                "bio" => ("userSlogan", "reportedUserId"),
                _ => bail!("Rewind can't report that"),
            };
            let said: String = args["text"].as_str().unwrap_or("").trim().chars().take(1000).collect();
            a.send("sending the report", "POST", &format!("/report/{path}"), Some(&json!({ "reason": why.replace('_', " "), "categories": [why], key: id, "message": said })))?;
            done
        }
        "editProfile" => {
            // Medal takes one thing at a time.
            if let Some(b) = args["bio"].as_str() {
                if b.chars().count() > 191 {
                    bail!("the text about you can have at most 191 characters");
                }
                a.send("saving your profile", "POST", &format!("/users/{me}"), Some(&json!({ "slogan": b.trim() })))?;
            }
            if let Some(n) = args["name"].as_str().map(str::trim).filter(|n| !n.is_empty()) {
                a.send("changing your name", "POST", &format!("/users/{me}"), Some(&json!({ "userName": n })))?;
            }
            done
        }

        // ----- clips -----
        "feed" => {
            let ids = a.circle(if args["who"] == "following" { "following" } else { "friends" })?;
            if ids.is_empty() {
                return Ok(json!({ "items": [], "next": null, "people": 0 }));
            }
            let (l, next) = a.clip_page(&format!("userIds={}&privacy=0", ids.join(",")), args)?;
            let hidden = app.social.mine(&me).hidden;
            let n = l.len();
            let l: Vec<Value> = l.into_iter().filter(|c| c["id"].as_str().is_none_or(|id| !hidden.iter().any(|h| h == id))).collect();
            Ok(json!({ "hidden": n - l.len(), "items": l, "next": next, "people": ids.len() }))
        }
        "clipsOf" => {
            let id = if args["id"] == "me" { &me } else { arg(args, "id")? };
            // Your own list also has what only you can see.
            let (l, next) = a.clip_page(&format!("userIds={id}{}", if id == me { "" } else { "&privacy=0" }), args)?;
            Ok(json!({ "items": l, "next": next }))
        }
        "tagged" => {
            let id = if args["id"] == "me" { &me } else { arg(args, "id")? };
            let (mut l, next) = a.clip_page(&format!("taggedUserIds={id}"), args)?;
            if id == me {
                let kept = app.social.mine(&me).kept;
                for c in &mut l {
                    let ok = c["id"].as_str().is_some_and(|id| kept.iter().any(|k| k == id)) || c["by"]["id"] == *me;
                    c["kept"] = json!(ok);
                }
            }
            Ok(json!({ "items": l, "next": next }))
        }
        "clip" => a.clip(arg(args, "id")?),
        "like" => {
            a.send("liking the clip", "POST", &format!("/content/{}/likes", arg(args, "id")?), Some(&json!({ "action": if on { "like" } else { "unlike" }, "userId": me })))?;
            done
        }
        "likers" => {
            let at = from(args);
            let v = a.get("reading the likes", &format!("/content/{}/likes?limit=40&offset={at}&include={PEOPLE}", arg(args, "id")?))?;
            let l = people(&v).ok_or_else(|| Ask::strange("reading the likes"))?;
            let n = l.len();
            Ok(list(l, (n >= 40).then_some(at + n)))
        }
        "setClip" => {
            let id = arg(args, "id")?;
            let mut b = json!({});
            match args["privacy"].as_str() {
                Some("public") => b["privacy"] = json!(0),
                Some("unlisted") => b["privacy"] = json!(1),
                Some("private") => b["privacy"] = json!(2),
                _ => {}
            }
            if let Some(c) = args["commenting"].as_str().filter(|c| ["open", "followers-only", "following-only", "closed"].contains(c)) {
                b["commentPermissions"] = json!(c);
            }
            if args["title"].is_string() {
                b["contentTitle"] = json!(words(args, "title", 200)?);
            }
            if let Some(t) = args["text"].as_str() {
                b["contentDescription"] = json!(t.trim().chars().take(2000).collect::<String>());
            }
            a.send("changing the clip", "POST", &format!("/content/{id}"), Some(&b))?;
            a.clip(id)
        }
        "deleteClip" => {
            a.send("deleting the clip from Medal", "DELETE", &format!("/content/{}", arg(args, "id")?), None)?;
            done
        }
        "hide" => {
            let id = arg(args, "id")?;
            app.social.change(&me, |m| keep(&mut m.hidden, id, on, 5000));
            done
        }
        "unhideAll" => Ok(json!(app.social.change(&me, |m| std::mem::take(&mut m.hidden).len()))),
        "hiddenCount" => Ok(json!(app.social.mine(&me).hidden.len())),
        "keep" => {
            let id = arg(args, "id")?;
            app.social.change(&me, |m| keep(&mut m.kept, id, on, 5000));
            done
        }
        "tag" => {
            let (clip, user) = (arg(args, "clip")?, if args["user"] == "me" { &me } else { arg(args, "user")? });
            set_tag(&a, clip, user, on)?;
            if user == me {
                app.social.change(&me, |m| keep(&mut m.kept, clip, false, 0));
            }
            done
        }

        // ----- comments -----
        "comments" => {
            let path = match follow_up(args, "/content/")? {
                Some(n) => n.to_string(),
                None => format!(
                    "/content/{}/comments?limit=15&sortDirection=desc&sortBy={}&includeChildComments=false&newPagination=true&includeDeletedParentComments=true&include=user_icon,user_follow_status",
                    arg(args, "clip")?,
                    if args["sort"] == "newest" { "created" } else { "likes" }
                ),
            };
            let v = a.get("reading the comments", &path)?;
            let l = comments(&v).ok_or_else(|| Ask::strange("reading the comments"))?;
            Ok(json!({ "items": l, "next": next(&v) }))
        }
        "replies" => {
            let at = from(args);
            let v = a.get("reading the replies", &format!("/comments/{}/children?limit=20&offset={at}&include=user_icon,user_follow_status", arg(args, "id")?))?;
            let l = comments(&v).ok_or_else(|| Ask::strange("reading the replies"))?;
            let n = v["items"].as_array().or(v.as_array()).map_or(0, |l| l.len());
            Ok(list(l, (n >= 20).then_some(at + n)))
        }
        "comment" => {
            let mut b = json!({ "comment": words(args, "text", 2000)?, "contentId": arg(args, "clip")?, "attachments": null });
            if args["parent"].is_string() {
                b["parentCommentId"] = json!(arg(args, "parent")?);
            }
            Ok(json!(comment(&a.send("sending the comment", "POST", "/comments", Some(&b))?)))
        }
        "editComment" => {
            a.send("changing the comment", "PATCH", &format!("/comments/{}", arg(args, "id")?), Some(&json!({ "comment": words(args, "text", 2000)? })))?;
            done
        }
        "deleteComment" => {
            a.send("deleting the comment", "DELETE", &format!("/content/{}/comments/{}?includeDeletedInResponse=true", arg(args, "clip")?, arg(args, "id")?), None)?;
            done
        }
        "likeComment" => {
            let path = format!("/comments/{}/likes", arg(args, "id")?);
            if on {
                a.send("liking the comment", "POST", &path, Some(&json!({})))?;
            } else {
                a.send("taking the like back", "DELETE", &path, None)?;
            }
            done
        }
        "pinComment" => {
            a.send("pinning the comment", "PATCH", &format!("/comments/{}/pin", arg(args, "id")?), Some(&json!({ "pinned": on })))?;
            done
        }

        // ----- notifications -----
        "notices" => {
            let at = from(args);
            let (l, more) = a.notices(at)?;
            Ok(list(l, more.then_some(at + 30)))
        }
        "readNotices" => {
            let ids: Vec<&str> = args["ids"].as_array().into_iter().flatten().filter_map(|i| i.as_str()).filter(|i| plain_id(i)).collect();
            let all = args["ids"] == "all";
            app.social.change(&me, |m| {
                for o in &mut m.own {
                    if all || ids.iter().any(|i| o["id"] == **i) {
                        o["unread"] = json!(false);
                    }
                }
            });
            let ids: Vec<&str> = ids.into_iter().filter(|i| !i.starts_with("own-")).collect();
            if all || !ids.is_empty() {
                a.send("marking as read", "PATCH", &format!("/notifications?notificationIds={}", if all { "all".into() } else { ids.join(",") }), Some(&json!({ "state": "read" })))?;
            }
            app.inbox.poke();
            done
        }
        "clearNotices" => {
            // Medal can't delete them, so they're marked as read there and left out here.
            a.send("clearing the notifications", "PATCH", "/notifications?notificationIds=all", Some(&json!({ "state": "read" })))?;
            let now = util::now_ms() as f64;
            app.social.change(&me, |m| {
                m.cleared = now;
                m.gone.clear();
                m.own.clear();
            });
            app.inbox.poke();
            done
        }
        "dropNotice" => {
            let id = arg(args, "id")?;
            app.social.change(&me, |m| {
                m.own.retain(|o| o["id"] != *id);
                keep(&mut m.gone, id, true, 500);
            });
            if !id.starts_with("own-") {
                let _ = a.send("marking as read", "PATCH", &format!("/notifications?notificationIds={id}"), Some(&json!({ "state": "read" })));
            }
            app.inbox.poke();
            done
        }

        // ----- privacy -----
        "privacy" => {
            let v = a.get("reading your privacy settings", &format!("/users/{me}/privacy/settings"))?;
            let u = a.get("reading your privacy settings", &format!("/users/{me}?include=user_discoverability")).unwrap_or(Value::Null);
            Ok(json!({
                "tags": v["contentUserTagsAllowedFrom"],
                "chatsOnlyFollowing": v["blockUnsolicitedChatInvite"],
                "activity": v["activityCardsVisibleTo"],
                "status": flag(&u["publicSessions"]),
            }))
        }
        "setPrivacy" => {
            let path = format!("/users/{me}/privacy/settings");
            if let Some(b) = args["status"].as_bool() {
                a.send("changing who sees your game", "POST", &format!("/users/{me}/settings"), Some(&json!({ "publicSessions": b })))?;
            }
            let mut v = a.get("reading your privacy settings", &path)?;
            if !v.is_object() {
                return Err(Ask::strange("reading your privacy settings"));
            }
            let mut change = false;
            if let Some(t) = args["tags"].as_str().filter(|t| ["EVERYONE", "FOLLOWING", "NOBODY"].contains(t)) {
                v["contentUserTagsAllowedFrom"] = json!(t);
                change = true;
            }
            if let Some(b) = args["chatsOnlyFollowing"].as_bool() {
                v["blockUnsolicitedChatInvite"] = json!(b);
                change = true;
            }
            if let Some(t) = args["activity"].as_str().filter(|t| ["EVERYONE", "NOBODY"].contains(t)) {
                v["activityCardsVisibleTo"] = json!(t);
                change = true;
            }
            if change {
                a.send("changing your privacy settings", "PUT", &path, Some(&v))?;
            }
            done
        }

        // ----- the rest -----
        "findGame" => {
            let v = a.get("searching games", &format!("/categories/search?q={}&context=MAIN_SEARCH&limit=8", util::pct_encode(words(args, "q", 60)?)))?;
            Ok(v["items"].as_array().or(v.as_array()).into_iter().flatten().map(game).filter(|g| g["name"].as_str().is_some_and(|n| !n.is_empty()) && g["game"] == true).collect())
        }
        "check" => Ok(check(&a)),
        other => bail!("unknown question {other}"),
    }
}

fn set_tag(a: &Ask, clip: &str, user: &str, on: bool) -> Result<()> {
    let path = format!("/content/{clip}/userTags/{user}");
    if on {
        a.send("tagging on Medal", "PUT", &path, Some(&json!({})))?;
        return Ok(());
    }
    let (st, v) = a.m.call("DELETE", &path, None)?;
    match st {
        0..=399 | 404 => Ok(()), // 404: it wasn't tagged
        _ => Err(api_error("removing the tag on Medal", st, &v)),
    }
}

/// Tag a friend in one of your clips that's on Medal, or take the tag off.
pub fn tag(app: &App, clip: &str, user: &str, on: bool) -> Result<()> {
    if !plain_id(clip) || !plain_id(user) {
        bail!("this upload has no Medal clip id");
    }
    let client = app.cfg.lock().unwrap().client_id.clone();
    set_tag(&Ask { app, m: Medal::quick(&client)? }, clip, user, on)
}

/// What Medal knows about a clip, as Medal wrote it: goes along with a clip in a message.
pub fn raw_clip(app: &App, id: &str) -> Result<Value> {
    if !plain_id(id) {
        bail!("that isn't on Medal");
    }
    let client = app.cfg.lock().unwrap().client_id.clone();
    let a = Ask { app, m: Medal::quick(&client)? };
    a.get("reading the clip", &format!("/content/{id}?include={CLIPS}"))
}

/// A clip as it comes along with a message.
pub fn small_clip(c: &Value) -> Option<Value> {
    clip(c)
}

/// Set a new profile picture (a square) or the wide picture behind the profile.
pub fn picture(app: &App, which: &str, file: &std::path::Path) -> Result<()> {
    let (path, filter) = match which {
        "avatar" => ("/uploads/avatar", "crop='min(iw,ih)':'min(iw,ih)',scale=640:640:flags=lanczos"),
        "cover" => ("/uploads/coverPhoto", "scale='max(960,min(1920,iw))':-2:flags=lanczos,scale=-2:'max(200,ih)',crop=iw:'min(ih,iw/2)'"),
        _ => bail!("unknown picture"),
    };
    let out = std::env::temp_dir().join(format!("rewind-picture-{}.jpg", util::qpc_hns()));
    let r = util::ffmpeg().args(["-v", "error", "-y", "-i"]).arg(file).args(["-frames:v", "1", "-vf", filter, "-q:v", "3"]).arg(&out).output().context("couldn't read that picture")?;
    let data = std::fs::read(&out);
    let _ = std::fs::remove_file(&out);
    if !r.status.success() {
        bail!("Rewind can't read that picture");
    }
    let data = data.context("Rewind can't read that picture")?;
    let crc = b64(&crc32c::crc32c(&data).to_be_bytes());
    let client = app.cfg.lock().unwrap().client_id.clone();
    let a = Ask { app, m: Medal::quick(&client)? };
    let v = a.send("changing the picture", "POST", path, Some(&json!({ "contentType": "image/jpeg", "contentLength": data.len(), "crc32c": crc, "resumable": false })))?;
    a.m.put_file(v["signedUrl"].as_str().unwrap_or(""), &data, "image/jpeg", &crc)
}

// ---------- telling about news ----------

pub struct News {
    /// How many notifications nobody has looked at yet.
    pub unread: usize,
    /// The ones Rewind hasn't told about before, oldest first.
    pub fresh: Vec<Value>,
}

/// Look for new notifications. The first look ever tells about nothing, so nobody gets a
/// pile of old news.
pub fn news(app: &App) -> Result<News> {
    let client = app.cfg.lock().unwrap().client_id.clone();
    let a = Ask { app, m: Medal::quick(&client)? };
    let (l, _) = a.notices(0)?;
    let at = |n: &Value| n["at"].as_f64().unwrap_or(0.0);
    let newest = l.iter().map(at).fold(0.0, f64::max);
    let told = app.social.change(a.me(), |m| {
        let before = m.told;
        m.told = if before == 0.0 { newest.max(1.0) } else { newest.max(before) };
        before
    });
    // Messages have their own way of saying they're new.
    let unread = l.iter().filter(|n| n["unread"] == true && n["kind"] != "chat").count();
    let mut fresh: Vec<Value> = if told == 0.0 { Vec::new() } else { l.into_iter().filter(|n| at(n) > told && n["unread"] == true && n["kind"] != "chat").collect() };
    fresh.reverse();
    Ok(News { unread, fresh })
}

/// Clips friends shared since the last look. They become notifications of Rewind's own.
pub fn friend_clips(app: &App) -> Result<Vec<Value>> {
    let client = app.cfg.lock().unwrap().client_id.clone();
    let a = Ask { app, m: Medal::quick(&client)? };
    let ids = a.circle("friends")?;
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let (l, _) = a.clip_page(&format!("userIds={}&privacy=0", ids.join(",")), &json!({}))?;
    let at = |c: &Value| c["at"].as_f64().unwrap_or(0.0);
    let newest = l.iter().map(at).fold(1.0, f64::max);
    Ok(app.social.change(a.me(), |m| {
        let before = m.clips_told;
        m.clips_told = newest.max(before);
        if before == 0.0 {
            return Vec::new();
        }
        let new: Vec<Value> = l
            .iter()
            .filter(|c| at(c) > before && !m.hidden.iter().any(|h| c["id"] == **h))
            .map(|c| {
                json!({
                    "id": format!("own-{}", c["id"].as_str().unwrap_or("")),
                    "kind": "friendclip",
                    "text": format!("{} shared \"{}\"", c["by"]["name"].as_str().unwrap_or("A friend"), c["title"].as_str().unwrap_or("a clip")),
                    "at": at(c),
                    "unread": true,
                    "picture": c["by"]["picture"],
                    "user": c["by"],
                    "go": { "to": "clip", "id": c["id"] },
                })
            })
            .collect();
        m.own.extend(new.iter().cloned());
        let over = m.own.len().saturating_sub(40);
        m.own.drain(..over);
        new
    }))
}

/// The friends right now, for "started playing". Name, game and picture only.
pub fn playing(app: &App) -> Result<Vec<(String, String, String)>> {
    let client = app.cfg.lock().unwrap().client_id.clone();
    let a = Ask { app, m: Medal::quick(&client)? };
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    Ok(a.friends()?.iter().map(|p| (s(&p["id"]), s(&p["name"]), s(&p["game"]))).collect())
}

/// Which of the things Rewind asks Medal for work with this account. Says only whether an
/// answer came and which fields it had, never what was in them, so it can be passed on.
fn check(a: &Ask) -> Value {
    let me = a.me().to_string();
    let fields = |v: &Value| -> String {
        let first = |v: &Value| v.as_array().and_then(|l| l.first()).unwrap_or(v).clone();
        let top = first(v);
        let names = |v: &Value| -> Vec<String> { v.as_object().into_iter().flatten().map(|(k, _)| k.clone()).filter(|k| k.len() < 40 && k.chars().all(|c| c.is_ascii_alphabetic() || c == '_')).collect() };
        let mut out = names(&top);
        for k in ["items", "users", "notifications", "blocks", "content"] {
            if let Some(l) = top[k].as_array() {
                out.push(format!("{k}[{}]: {}", l.len().min(99), names(&l.first().cloned().unwrap_or_default()).join(" ")));
            }
        }
        out.join(", ")
    };
    let some = |v: Option<Vec<Value>>| v.is_some();
    type Read = fn(&Value) -> bool;
    let known: [(&str, String, Read); 12] = [
        ("Your profile", format!("/users/{me}?include={PEOPLE}"), |v| person(v).is_some()),
        ("Friends", format!("/users/@me/friendlies?limit=5&include={PEOPLE}"), |v| friends(v).is_some()),
        ("Requests", format!("/users/{me}/followers?limit=5&offset=0&include={PEOPLE}"), |v| people(v).is_some()),
        ("Search", format!("/search?q=a&collection=users&limit=3&offset=0&include={PEOPLE}"), |v| people(v).is_some()),
        ("Suggestions", "/feeds/users/recommended?limit=3&offset=0".into(), |v| v["users"].is_array() || v["items"].is_array()),
        ("Your clips", format!("/content?userIds={me}&newPagination=true&limit=3&sortBy=publishedAt&sortDirection=DESC&include={CLIPS}"), |v| clips(v).is_some()),
        ("Clips you're in", format!("/content?taggedUserIds={me}&newPagination=true&limit=3&sortBy=publishedAt&sortDirection=DESC&include={CLIPS}"), |v| clips(v).is_some()),
        ("Notifications", "/notifications?limit=5&offset=0".into(), |v| notices(v).is_some()),
        ("Privacy settings", format!("/users/{me}/privacy/settings"), |v| v.is_object()),
        ("Blocked people", "/blocks".into(), |v| v["blocks"].is_array() || v["items"].is_array() || v.is_array()),
        ("Your games", format!("/users/{me}/categoryStats?includeHidden=false&limit=3"), |v| v["items"].is_array() || v.is_array()),
        ("Game search", "/categories/search?q=minecraft&context=MAIN_SEARCH&limit=3".into(), |v| v["items"].is_array() || v.is_array()),
    ];
    let mut out: Vec<Value> = known
        .iter()
        .map(|(name, path, read)| match a.m.call("GET", path, None) {
            Ok((st, v)) => json!({ "name": name, "ok": st < 400 && read(&v), "status": st, "fields": fields(&v) }),
            Err(_) => json!({ "name": name, "ok": false, "status": 0, "fields": "" }),
        })
        .collect();
    let ids = a.friends().ok().map(|f| f.iter().filter_map(|p| p["id"].as_str().map(String::from)).take(20).collect::<Vec<_>>()).unwrap_or_default();
    if !ids.is_empty() {
        let (l, st) = match a.m.call("GET", &format!("/content?userIds={}&privacy=0&newPagination=true&limit=3&sortBy=publishedAt&sortDirection=DESC&include={CLIPS}", ids.join(",")), None) {
            Ok((st, v)) => (json!({ "name": "Friends' clips", "ok": st < 400 && some(clips(&v)), "status": st, "fields": fields(&v) }), v),
            Err(_) => (json!({ "name": "Friends' clips", "ok": false, "status": 0, "fields": "" }), Value::Null),
        };
        out.push(l);
        if let Some(id) = clips(&st).and_then(|l| l.first().and_then(|c| c["id"].as_str().map(String::from))) {
            if let Ok((st, v)) = a.m.call("GET", &format!("/content/{id}/comments?limit=3&sortDirection=desc&sortBy=likes&includeChildComments=false&newPagination=true&include=user_icon"), None) {
                out.push(json!({ "name": "Comments", "ok": st < 400 && some(comments(&v)), "status": st, "fields": fields(&v) }));
            }
        }
    }
    out.extend(a.app.chat.check(&a.app));
    json!(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        assert_eq!(ms(&json!(1700000000000u64)), Some(1.7e12));
        assert_eq!(ms(&json!(1700000000)), Some(1.7e12));
        assert_eq!(ms(&json!("2023-11-14T22:13:20.000Z")), Some(1.7e12));
        assert_eq!(ms(&json!("2023-11-14T23:13:20.5+01:00")), Some(1.7e12 + 500.0));
        assert_eq!(ms(&json!("2024-02-29")), Some(1709164800000.0));
        assert_eq!(ms(&json!("2023-11-14T22:13:20-02:30")), Some(1.7e12 + 9000e3));
        assert_eq!((ms(&json!("soon")), ms(&json!(null)), ms(&json!("20"))), (None, None, Some(20000.0)));
    }

    #[test]
    fn friends_and_people() {
        let v = json!({ "items": [
            { "userId": "1", "userName": "Zoe", "isFollowing": true, "isFollowedBy": true, "state": { "state": "offline", "timestamp": 1700000000000u64 }, "thumbnail": "http://x/y.png" },
            { "userId": 2, "userName": "Ben", "isFollowing": true, "isFollowedBy": true, "state": { "state": "online" }, "thumbnail": "https://cdn.medal.tv/a.png" },
            { "userId": "3", "userName": "Ana", "isFollowing": true, "isFollowedBy": true, "activeGameState": { "contexts": [{ "name": "Roblox" }] } },
            { "userId": "4", "userName": "Hid", "isFollowing": true, "isFollowedBy": true, "publicSessions": false, "state": { "state": "online" }, "activeGameState": { "contexts": [{ "name": "Secret" }] } },
            { "userId": "5", "userName": "Suggested", "isFollowing": false, "isFollowedBy": true },
            { "userId": "../6", "userName": "Bad", "isFollowing": true, "isFollowedBy": true } ] });
        let f = friends(&v).unwrap();
        let brief: Vec<String> = f.iter().map(|f| format!("{} {} {} {} {}", f["id"].as_str().unwrap(), f["name"].as_str().unwrap(), f["online"], f["game"], f["picture"].as_str().unwrap())).collect();
        assert_eq!(brief, ["3 Ana true \"Roblox\" ", "2 Ben true null https://cdn.medal.tv/a.png", "4 Hid true null ", "1 Zoe false null "]);
        assert_eq!(f[3]["seen"], json!(1.7e12));
        assert_eq!(friends(&json!({ "items": [] })), Some(vec![]));
        assert!(friends(&json!({ "error": 1 })).is_none() && friends(&json!({ "items": [{ "userId": "1" }] })).is_none());
        // Wrapped in "user", and with 1/0 instead of true/false.
        let p = people(&json!({ "users": [{ "user": { "userId": "9", "userName": "Q", "isFollowing": 1, "isFollowedBy": 0 }, "reasons": [] }] })).unwrap();
        assert_eq!((&p[0]["follows"], &p[0]["followed"], &p[0]["friend"]), (&json!(true), &json!(false), &json!(false)));
    }

    #[test]
    fn clips_in_medals_form() {
        let v = json!({ "items": [{ "contentId": "abC-1", "contentTitle": " Ace ", "poster": { "userId": "7", "userName": "Kai", "thumbnail": "https://cdn.medal.tv/k.png" },
            "category": { "categoryId": "2D0bdZf2ao", "categoryName": "Valorant", "isGame": true, "icon": "https://cdn.medal.tv/v.png" },
            "publishedAt": 1782138130214u64, "created": 1782138000000u64, "likes": 5, "comments": 2, "views": 90, "userLiked": 1, "privacy": 0, "commentPermissions": "open",
            "userTags": [{ "userId": "8", "userName": "Lea" }], "thumbnail360p": "https://cdn.medal.tv/t.jpg", "thumbnail1080p": "https://cdn.medal.tv/T.jpg",
            "contentUrl1080p": "https://cdn.medal.tv/v1080.mp4", "contentUrl480p": "https://cdn.medal.tv/v480.mp4", "contentUrl144p": "javascript:alert(1)", "videoLengthSeconds": 31.5 },
            { "type": "CONTENT", "content": { "contentId": "x2", "contentTitle": "" } }, { "weird": 1 }],
            "meta": { "next": "https://medal.tv/api/content?userIds=1,2&offset=12&limit=12" } });
        let l = clips(&v).unwrap();
        assert_eq!(l.len(), 2);
        let c = &l[0];
        assert_eq!((c["title"].as_str(), c["liked"].as_bool(), c["privacy"].as_str(), c["game"]["name"].as_str()), (Some("Ace"), Some(true), Some("public"), Some("Valorant")));
        assert_eq!((c["video"].as_str(), c["small"].as_str()), (Some("https://cdn.medal.tv/v1080.mp4"), Some("https://cdn.medal.tv/v480.mp4")));
        assert_eq!((c["thumb"].as_str(), c["poster"].as_str()), (Some("https://cdn.medal.tv/t.jpg"), Some("https://cdn.medal.tv/T.jpg")));
        assert_eq!((c["tags"][0]["name"].as_str(), c["url"].as_str()), (Some("Lea"), Some("https://medal.tv/clips/abC-1")));
        assert_eq!((l[1]["title"].as_str(), l[1]["game"].is_null()), (Some("Untitled"), true));
        assert_eq!(next(&v).as_deref(), Some("/content?userIds=1,2&offset=12&limit=12"));
        assert_eq!(next(&json!({ "meta": { "next": "https://api-v2.medal.tv/comments/5/children?offset=5" } })).as_deref(), Some("/comments/5/children?offset=5"));
        assert_eq!((next(&json!({ "meta": {} })), next(&json!({ "meta": { "next": "https://evil.example" } }))), (None, None));
        assert!(clips(&json!({ "error": 1 })).is_none() && clips(&json!([{ "a": 1 }])).is_none());
    }

    #[test]
    fn the_page_cannot_send_medals_login_elsewhere() {
        for bad in ["https://evil.example/content?x", "//evil.example/content?", "/users/1", "/content?x=/../y", "/content?a b", "@evil.example/content?"] {
            assert!(follow_up(&json!({ "next": bad }), "/content?").is_err(), "{bad}");
        }
        assert_eq!(follow_up(&json!({ "next": "/content?offset=12" }), "/content?").unwrap(), Some("/content?offset=12"));
        assert!(arg(&json!({ "id": "1/../../users" }), "id").is_err() && arg(&json!({ "id": "a?b" }), "id").is_err() && arg(&json!({}), "id").is_err());
    }

    #[test]
    fn comments_in_medals_form() {
        let v = json!({ "items": [
            { "commentId": "11", "contentId": "c", "comment": "nice @Lea", "rawComment": "nice <@8>", "mentionedUsers": [{ "userId": "8", "userName": "Lea" }], "poster": { "userId": "7", "userName": "Kai" }, "timestamp": 1700000000000u64, "updatedAt": 1700000009000u64, "likes": 3, "liked": true, "childCount": 2, "pinnedAt": null },
            { "commentId": "12", "comment": null, "childCount": 1 },
            { "commentId": "13", "comment": null, "childCount": 0 },
            { "commentId": "14", "comment": "", "attachments": [{ "type": "GIF", "source": "https://media.tenor.com/x.gif" }], "userId": 5, "childCount": 0, "pinnedAt": "2026-01-01T00:00:00Z" } ], "meta": {} });
        let l = comments(&v).unwrap();
        assert_eq!(l.iter().map(|c| c["id"].as_str().unwrap()).collect::<Vec<_>>(), ["11", "12", "14"]);
        assert_eq!((l[0]["text"].as_str(), l[0]["names"][0]["name"].as_str(), l[0]["edited"].as_bool(), l[0]["replies"].as_u64()), (Some("nice <@8>"), Some("Lea"), Some(true), Some(2)));
        assert_eq!((l[1]["gone"].as_bool(), l[1]["user"].is_null()), (Some(true), true));
        assert_eq!((l[2]["pinned"].as_bool(), l[2]["gifs"][0].as_str()), (Some(true), Some("https://media.tenor.com/x.gif")));
        assert!(comments(&json!({ "items": [{ "weird": 1 }] })).is_none() && comments(&json!({ "error": "x" })).is_none());
    }

    #[test]
    fn notifications() {
        let n = |v: Value| notice(&v).map(|n| format!("{}|{}|{}|{}", n["kind"].as_str().unwrap(), n["text"].as_str().unwrap(), n["go"]["to"].as_str().unwrap_or("-"), n["go"]["id"].as_str().unwrap_or("-"))).unwrap_or_default();
        assert_eq!(n(json!({ "id": "1", "typeName": "content-commented", "text": "<b>Kai</b> commented:<br>&quot;so good&quot; &amp; more", "url": "https://medal.tv/games/valorant/clips/abC1?comment=77", "users": [{ "userId": "7", "userName": "Kai" }] })), "comment|Kai commented: \"so good\" & more|clip|abC1");
        assert_eq!(n(json!({ "id": 2, "typeName": "user-followed", "text": "<b>Kai</b> started following you", "actions": [{ "data": { "user": { "userId": "7", "userName": "Kai", "isFollowing": false, "isFollowedBy": true } } }] })), "request|Kai sent you a friend request|person|7");
        assert_eq!(n(json!({ "id": 3, "typeName": "user-followed", "text": "x", "actions": [{ "data": { "user": { "userId": "7", "userName": "Kai", "isFollowing": true, "isFollowedBy": true } } }] })), "accepted|Kai accepted your friend request|person|7");
        assert_eq!(n(json!({ "id": 4, "text": "<b>Kai</b> liked your comment", "url": "/clips/zz" })), "commentlike|Kai liked your comment|clip|zz");
        assert_eq!(n(json!({ "id": 5, "text": "Kai tagged you in a clip", "url": "https://medal.tv/clips/zz" })), "tag|Kai tagged you in a clip|clip|zz");
        assert_eq!(n(json!({ "id": 6, "text": "Kai: hi", "url": "https://medal.tv/chats/55?message=9" })), "chat|Kai: hi|chat|55");
        assert_eq!(n(json!({ "id": 7, "text": "Something else", "url": "javascript:alert(1)" })), "medal|Something else|-|-");
        assert!(notices(&json!({ "notifications": [] })).unwrap().is_empty() && notices(&json!({ "x": 1 })).is_none());
        assert_eq!(plain("a<script>b</script>  c&nbsp;d"), "ab c d");
    }

    #[test]
    fn own_lists_stay_small() {
        let mut l: Vec<String> = Vec::new();
        for i in 0..10 {
            keep(&mut l, &i.to_string(), true, 4);
        }
        keep(&mut l, "7", true, 4);
        keep(&mut l, "9", false, 4);
        assert_eq!(l, ["6", "8", "7"]);
    }
}
