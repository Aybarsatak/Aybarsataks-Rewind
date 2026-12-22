//! Uploading to Medal and Streamable.
//!
//! Medal has no public upload API: this follows what Medal's own desktop app does
//! with the user's own sign-in. Streamable's upload endpoint is undocumented but
//! long-standing. Logins are kept in Windows Credential Manager, never in files.

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine as _;
use serde_json::{json, Value};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Duration;

use crate::render::Cancel;
use crate::util;

/// Medal's address. A test copy (REWIND_PROFILE) can use a stand-in server.
fn medal_api() -> String {
    match (std::env::var("REWIND_PROFILE"), std::env::var("REWIND_TEST_MEDAL")) {
        (Ok(_), Ok(t)) if t.starts_with("http://127.0.0.1:") => t,
        _ => "https://api-v2.medal.tv".into(),
    }
}
/// Medal's catch-all, non-game category (used when the game isn't known to Medal).
const MEDAL_DEFAULT_CATEGORY: &str = "3_6Tqqmcd";
pub const USER_AGENT: &str = concat!("Rewind/", env!("CARGO_PKG_VERSION"));

pub fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(15)))
        .user_agent(USER_AGENT)
        .build()
        .into()
}

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// Hands the body to the network piece by piece: reports how much is on its way, and
/// breaks the connection off as soon as the job is cancelled.
struct Body<'a, R> {
    inner: R,
    sent: u64,
    last: u64,
    cancel: &'a Cancel,
    cb: &'a dyn Fn(u64),
}

impl<R: Read> Read for Body<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.cancel.is_set() {
            return Err(std::io::Error::other("cancelled"));
        }
        // Small steps, so progress is honest and cancelling is quick.
        let n = buf.len().min(64 << 10);
        let n = self.inner.read(&mut buf[..n])?;
        self.sent += n as u64;
        if self.sent - self.last >= 128 << 10 || n == 0 {
            self.last = self.sent;
            (self.cb)(self.sent);
        }
        Ok(n)
    }
}

/// Send a file to a resumable upload address (Google's protocol, used by both Medal's
/// storage and YouTube) in 8 MB steps. A dropped connection continues where it stopped.
/// `progress` gets (bytes sent, total).
pub fn send_resumable(session: &str, auth: Option<&str>, file: &Path, cancel: &Cancel, progress: &dyn Fn(u64, u64)) -> Result<ureq::http::Response<ureq::Body>> {
    const STEP: u64 = 8 << 20;
    // "308" means "go on" here, not a redirect.
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(120)))
        .user_agent(USER_AGENT)
        .build()
        .into();
    let total = std::fs::metadata(file)?.len();
    let mut f = std::fs::File::open(file)?;
    let put = |len: u64, range: String| {
        let r = agent.put(session).header("content-length", len.to_string()).header("content-range", range);
        match auth {
            Some(a) => r.header("authorization", a),
            None => r,
        }
    };
    let stored = |r: &ureq::http::Response<ureq::Body>| -> u64 {
        r.headers().get("range").and_then(|v| v.to_str().ok()).and_then(|v| v.rsplit('-').next()?.parse::<u64>().ok()).map(|n| n + 1).unwrap_or(0)
    };
    let abort = || {
        // Tell the storage to throw away what it has.
        let r = agent.delete(session);
        let _ = match auth {
            Some(a) => r.header("authorization", a),
            None => r,
        }
        .call();
    };
    let (mut at, mut tries) = (0u64, 0);
    loop {
        if cancel.is_set() {
            abort();
            bail!("cancelled");
        }
        f.seek(SeekFrom::Start(at))?;
        let len = STEP.min(total - at);
        let mut body = Body { inner: (&mut f).take(len), sent: 0, last: 0, cancel, cb: &|n| progress(at + n, total) };
        let sent = put(len, format!("bytes {at}-{}/{total}", (at + len).saturating_sub(1))).send(ureq::SendBody::from_reader(&mut body));
        let r = match sent {
            Ok(r) if r.status().as_u16() < 500 => r,
            other => {
                if cancel.is_set() {
                    continue;
                }
                tries += 1;
                if tries > 5 {
                    return match other {
                        Ok(r) => Err(anyhow!("the site has a problem right now ({})", r.status().as_u16())),
                        Err(_) => Err(anyhow!("the connection was lost during the upload")),
                    };
                }
                // Wait a little, then ask how much arrived.
                for _ in 0..tries * 15 {
                    std::thread::sleep(Duration::from_millis(100));
                    if cancel.is_set() {
                        break;
                    }
                }
                if let Ok(r) = put(0, format!("bytes */{total}")).send_empty() {
                    match r.status().as_u16() {
                        308 => at = stored(&r),
                        200 | 201 => return Ok(r),
                        _ => {}
                    }
                }
                continue;
            }
        };
        match r.status().as_u16() {
            308 => {
                let now = stored(&r);
                if now > at {
                    tries = 0;
                }
                at = now;
                progress(at, total);
            }
            200 | 201 => {
                progress(total, total);
                return Ok(r);
            }
            _ => return Ok(r), // the caller explains the refusal
        }
    }
}

/// What a finished upload looks like.
pub struct Uploaded {
    pub url: String,
    pub id: String,
    /// Something the user should know about it.
    pub note: String,
}

pub fn read_json(mut r: ureq::http::Response<ureq::Body>) -> (u16, Value) {
    let status = r.status().as_u16();
    let text = r.body_mut().with_config().limit(4 << 20).read_to_string().unwrap_or_default();
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

fn api_error(what: &str, status: u16, body: &Value) -> anyhow::Error {
    let msg = body["errorMessage"].as_str().or(body["message"].as_str()).or(body["error"].as_str()).unwrap_or("");
    match status {
        401 | 403 => anyhow!("{what}: not signed in or not allowed ({status}). Sign in again in Settings. {msg}"),
        413 => anyhow!("{what}: the file is too big for this site"),
        429 => anyhow!("{what}: too many requests, try again in a few minutes"),
        _ => anyhow!("{what} failed ({status}) {msg}"),
    }
}

// ======================= Medal =======================

pub enum SignIn {
    Done { user: String },
    NeedsCode { challenge: String, factors: Vec<String> },
}

struct Medal {
    agent: ureq::Agent,
    user_id: String,
    key: String,
    client_id: String,
}

pub fn medal_account() -> Option<String> {
    util::cred_read(&util::cred_target("Medal")).map(|(u, _)| u)
}

pub fn medal_sign_out() {
    util::cred_delete(&util::cred_target("Medal"));
}

fn medal_post(agent: &ureq::Agent, path: &str, client_id: &str, auth: Option<(&str, &str)>, body: &Value) -> Result<(u16, Value)> {
    let mut req = agent
        .post(format!("{}{path}", medal_api()))
        .header("accept", "application/json")
        .header("content-type", "application/json")
        .header("X-Medal-Client-ID", client_id);
    if let Some((u, k)) = auth {
        req = req.header("x-authentication", format!("{u},{k}"));
    }
    let r = req.send(body.to_string().as_bytes()).context("couldn't reach Medal")?;
    Ok(read_json(r))
}

fn medal_finish_sign_in(v: &Value) -> Result<SignIn> {
    if v["mfaRequired"].as_bool() == Some(true) {
        let challenge = v["challengeToken"].as_str().unwrap_or("").to_string();
        let factors = v["allowedFactors"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
        return Ok(SignIn::NeedsCode { challenge, factors });
    }
    let user = v["userId"].as_str().map(String::from).or(v["userId"].as_i64().map(|n| n.to_string()));
    let key = v["key"].as_str().or(v["auth"]["key"].as_str());
    match (user, key) {
        (Some(u), Some(k)) => {
            if !util::cred_write(&util::cred_target("Medal"), &u, k) {
                bail!("signed in, but Windows Credential Manager refused to store the login");
            }
            let name = v["userName"].as_str().or(v["user"]["userName"].as_str()).unwrap_or(&u).to_string();
            Ok(SignIn::Done { user: name })
        }
        _ => bail!("Medal sent an answer Rewind doesn't understand"),
    }
}

/// Sign in with the email (or username) and password of a Medal account.
/// The password is sent to Medal only and never stored.
pub fn medal_sign_in(login: &str, password: &str, client_id: &str) -> Result<SignIn> {
    let body = if login.contains('@') { json!({ "email": login, "password": password }) } else { json!({ "userName": login, "password": password }) };
    let (st, v) = medal_post(&agent(), "/authentication", client_id, None, &body)?;
    if st >= 400 {
        let msg = v["errorMessage"].as_str().unwrap_or("wrong login or password");
        bail!("Medal sign-in failed: {msg}");
    }
    medal_finish_sign_in(&v)
}

/// Second step when the account has two-factor sign-in on.
pub fn medal_verify_code(challenge: &str, code: &str, recovery: bool, client_id: &str) -> Result<SignIn> {
    let a = agent();
    let path = if recovery { "/authentication/mfa/verify/recovery" } else { "/authentication/mfa/verify/totp" };
    let (st, v) = medal_post(&a, path, client_id, None, &json!({ "challengeToken": challenge, "code": code.trim() }))?;
    if st >= 400 {
        bail!("that code didn't work: {}", v["errorMessage"].as_str().unwrap_or("try again"));
    }
    let (st, v) = medal_post(&a, "/authentication/complete", client_id, None, &json!({ "challengeToken": challenge }))?;
    if st >= 400 {
        bail!("Medal sign-in failed: {}", v["errorMessage"].as_str().unwrap_or("try again"));
    }
    medal_finish_sign_in(&v)
}

impl Medal {
    fn load(client_id: &str) -> Result<Self> {
        let (user_id, key) = util::cred_read(&util::cred_target("Medal")).ok_or_else(|| anyhow!("sign in to Medal first (Settings → Sharing and accounts)"))?;
        Ok(Self { agent: agent(), user_id, key, client_id: client_id.into() })
    }

    fn post(&self, path: &str, body: &Value) -> Result<(u16, Value)> {
        medal_post(&self.agent, path, &self.client_id, Some((&self.user_id, &self.key)), body)
    }

    fn get(&self, path: &str) -> Result<(u16, Value)> {
        let r = self
            .agent
            .get(format!("{}{path}", medal_api()))
            .header("accept", "application/json")
            .header("X-Medal-Client-ID", &self.client_id)
            .header("x-authentication", format!("{},{}", self.user_id, self.key))
            .call()
            .context("couldn't reach Medal")?;
        Ok(read_json(r))
    }

    /// Find Medal's category for a game name; only an exact name match counts.
    fn find_game(&self, game: &str) -> Option<(String, Option<String>)> {
        let norm = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
        let want = norm(game);
        if want.is_empty() {
            return None;
        }
        let q: String = game.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
        let (st, v) = self.get(&format!("/categories/search?q={q}&context=MAIN_SEARCH&limit=10")).ok()?;
        if st >= 400 {
            return None;
        }
        let items = v["items"].as_array().or(v.as_array())?;
        items.iter().find_map(|it| {
            let id = it["categoryId"].as_str()?;
            let name = it["categoryName"].as_str().or(it["name"].as_str()).unwrap_or("");
            let alt = it["alternativeName"].as_str().unwrap_or("");
            if norm(name) == want || (!alt.is_empty() && norm(alt) == want) {
                let slug = it["slug"].as_str().or(it["categorySlug"].as_str()).map(String::from);
                Some((id.to_string(), slug))
            } else {
                None
            }
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn upload(&self, file: &Path, title: &str, description: &str, game: Option<&str>, duration: f64, public: bool, tagged: &[String], cancel: &Cancel, progress: &dyn Fn(u64, u64)) -> Result<Uploaded> {
        let size = std::fs::metadata(file)?.len();
        let (category, slug, risk) = match game.and_then(|g| self.find_game(g)) {
            Some((id, slug)) => (id, slug, 0),
            None => (MEDAL_DEFAULT_CATEGORY.to_string(), None, 1),
        };

        cancel.check()?;

        // 1. Create the clip on Medal.
        let mut body = json!({
            "categoryId": category,
            "videoLengthSeconds": duration,
            "localContentUrl": file.to_string_lossy(),
            "contentTitle": title,
            "contentDescription": description,
            // A recorded clip. (21 would be "uploaded file", which Medal shows as an external one.)
            "contentType": 15,
            "clientId": self.client_id,
            "tags": [],
            "userSaved": 0,
            "risk": risk,
            "metadata": {},
            "layers": [],
            "privacy": 3,
        });
        if !tagged.is_empty() {
            body["userTags"] = json!(tagged);
        }
        let (mut st, mut content) = self.post("/users/@me/content", &body)?;
        let mut note = String::new();
        if st == 400 && !tagged.is_empty() {
            // Someone in it can't be tagged (any more): the clip still goes up.
            body.as_object_mut().unwrap().remove("userTags");
            (st, content) = self.post("/users/@me/content", &body)?;
            note = "Uploaded, but Medal didn't accept the tagged friends".into();
        }
        if st >= 400 {
            return Err(api_error("creating the clip on Medal", st, &content));
        }
        let content_id = content["contentId"].as_str().map(String::from).or(content["contentId"].as_i64().map(|n| n.to_string())).ok_or_else(|| anyhow!("Medal didn't return a clip id"))?;
        let delete = || {
            let _ = self.agent.delete(format!("{}/content/{content_id}", medal_api())).header("X-Medal-Client-ID", &self.client_id).header("x-authentication", format!("{},{}", self.user_id, self.key)).call();
        };
        let result = (|| -> Result<()> {
            // 2. Ask where to put the file.
            let (st, res) = self.post(&format!("/uploads/content?contentId={content_id}"), &json!({ "resumable": true, "contentLength": size, "contentType": "video/mp4" }))?;
            if st >= 400 {
                return Err(api_error("starting the Medal upload", st, &res));
            }
            let signed = res["signedUrl"].as_str().ok_or_else(|| anyhow!("Medal didn't return an upload address"))?;
            let task = res["taskId"].as_str().map(String::from).or(res["taskId"].as_i64().map(|n| n.to_string()));

            // 3. Open a resumable upload session on Google Cloud Storage.
            let r = self
                .agent
                .post(signed)
                .header("x-goog-resumable", "start")
                .header("content-type", "video/mp4")
                .header("content-length", "0")
                .send_empty()
                .context("couldn't reach Medal's storage")?;
            let session = r.headers().get("location").and_then(|v| v.to_str().ok()).map(String::from);
            let st = r.status().as_u16();
            let session = session.ok_or_else(|| anyhow!("Medal's storage refused the upload ({st})"))?;

            // 4. Send the file.
            let crc = crc32c_file(file)?;
            let r = send_resumable(&session, None, file, cancel, progress)?;
            let st = r.status().as_u16();
            if st != 200 && st != 201 {
                bail!("Medal's storage rejected the file ({st})");
            }
            let remote = r.headers().get("x-goog-hash").and_then(|v| v.to_str().ok()).and_then(|h| h.split(',').find_map(|p| p.trim().strip_prefix("crc32c=").map(String::from)));
            let local = b64(&crc.to_be_bytes());
            if let Some(remote) = remote {
                if remote != local {
                    bail!("the uploaded file was damaged on the way (checksum mismatch), try again");
                }
            }
            cancel.check()?;
            // 5. Confirm the checksum so Medal starts processing.
            if let Some(task) = task {
                let (st, v) = self.post(&format!("/tasks/{task}/checksum"), &json!({ "crc32c": local }))?;
                if st >= 400 {
                    return Err(api_error("finishing the Medal upload", st, &v));
                }
            }
            // 6. Make it watchable by link (unlisted) or by everyone.
            let (st, v) = self.post(&format!("/content/{content_id}"), &json!({ "privacy": if public { 0 } else { 1 } }))?;
            if st >= 400 {
                return Err(api_error("publishing the clip", st, &v));
            }
            cancel.check()
        })();
        if let Err(e) = result {
            delete(); // nothing half-finished stays on Medal
            return Err(e);
        }
        let url = match slug {
            Some(s) => format!("https://medal.tv/games/{s}/clips/{content_id}"),
            None => format!("https://medal.tv/clips/{content_id}"),
        };
        Ok(Uploaded { url, id: content_id, note })
    }

    /// Tag a friend in a clip that's on Medal already, or take the tag off.
    fn tag(&self, content_id: &str, user: &str, on: bool) -> Result<()> {
        let url = format!("{}/content/{content_id}/userTags/{user}", medal_api());
        let auth = format!("{},{}", self.user_id, self.key);
        let r = if on {
            self.agent.put(url).header("content-type", "application/json").header("X-Medal-Client-ID", &self.client_id).header("x-authentication", auth).send(b"{}")
        } else {
            self.agent.delete(url).header("X-Medal-Client-ID", &self.client_id).header("x-authentication", auth).call()
        };
        let (st, v) = read_json(r.context("couldn't reach Medal")?);
        match st {
            0..=399 => Ok(()),
            404 if !on => Ok(()), // it wasn't tagged
            _ => Err(api_error(if on { "tagging on Medal" } else { "removing the tag on Medal" }, st, &v)),
        }
    }

    fn comments(&self, content_id: &str, after: Option<&str>) -> Result<Value> {
        let next = after.map(|a| format!("&next={}", util::pct_encode(a))).unwrap_or_default();
        let (st, v) = self.get(&format!(
            "/content/{content_id}/comments?limit=50&sortDirection=desc&sortBy=created&includeChildComments=true&newPagination=true&includeDeletedParentComments=false{next}"
        ))?;
        match st {
            404 | 410 => bail!("this clip isn't on Medal any more"),
            s if s >= 400 => return Err(api_error("reading the comments", st, &v)),
            _ => {}
        }
        parse_comments(&v).ok_or_else(|| anyhow!("Medal's answer has a form Rewind doesn't know, so its comments can't be shown here"))
    }
}

/// Medal's comment list in Rewind's own simple form. None if it isn't one.
fn parse_comments(v: &Value) -> Option<Value> {
    let list = v["items"].as_array().or(v["comments"].as_array()).or(v["data"].as_array()).or(v.as_array())?;
    fn one(c: &Value) -> Option<Value> {
        if c["deleted"] == true || c["isDeleted"] == true {
            return None;
        }
        let text = ["comment", "text", "content", "body", "message"].iter().find_map(|k| c[*k].as_str())?;
        let who = ["poster", "user", "author", "commenter"].iter().map(|k| &c[*k]).find(|u| u.is_object()).unwrap_or(c);
        let name = ["displayName", "userName", "username", "name"].iter().find_map(|k| who[*k].as_str()).filter(|n| !n.is_empty()).unwrap_or("Someone");
        // Milliseconds, seconds, or an ISO date.
        let at = ["created", "createdAt", "timestamp", "time"].iter().map(|k| &c[*k]).find(|t| !t.is_null()).map(|t| match t.as_f64() {
            Some(n) if n < 1e11 => json!(n * 1000.0),
            Some(n) => json!(n),
            None => t.clone(),
        });
        let replies: Vec<Value> = ["children", "childComments", "replies"].iter().find_map(|k| c[*k].as_array().or(c[*k]["items"].as_array())).into_iter().flatten().filter_map(one).collect();
        let likes = ["likes", "likeCount", "likesCount"].iter().find_map(|k| c[*k].as_u64()).unwrap_or(0);
        Some(json!({ "user": name, "text": text, "at": at, "likes": likes, "replies": replies }))
    }
    let out: Vec<Value> = list.iter().filter_map(one).collect();
    if out.is_empty() && list.iter().any(|c| c["deleted"] != true && c["isDeleted"] != true) {
        return None; // there are comments, but in an unknown shape
    }
    let next = v["meta"]["next"].as_str().map(String::from).or(v["meta"]["next"].as_u64().map(|n| n.to_string()));
    Some(json!({ "comments": out, "next": next }))
}

/// Medal's answer about friends in Rewind's own simple form: people who follow each
/// other, whoever is playing or online first. None if it isn't such a list.
fn parse_friends(v: &Value) -> Option<Value> {
    let list = v["items"].as_array().or(v.as_array())?;
    if !list.is_empty() && list.iter().all(|u| u["isFollowing"].is_null()) {
        return None;
    }
    let mut out: Vec<(u8, String, Value)> = Vec::new();
    for u in list.iter().filter(|u| u["isFollowing"] == true && u["isFollowedBy"] == true) {
        let id = u["userId"].as_str().map(String::from).or(u["userId"].as_i64().map(|n| n.to_string())).unwrap_or_default();
        if !plain_id(&id) {
            continue;
        }
        let name = ["userName", "displayName"].iter().find_map(|k| u[*k].as_str()).filter(|n| !n.is_empty()).unwrap_or("Someone").to_string();
        let game = u["activeGameState"]["contexts"].as_array().into_iter().flatten().find_map(|c| c["name"].as_str()).filter(|g| !g.is_empty() && u["publicSessions"] != false);
        let online = game.is_some() || !matches!(u["state"]["state"].as_str().unwrap_or("offline"), "" | "offline" | "invisible");
        let picture = u["thumbnail"].as_str().filter(|p| p.starts_with("https://")).unwrap_or("");
        let rank = if game.is_some() { 0 } else if online { 1 } else { 2 };
        out.push((rank, name.to_lowercase(), json!({ "id": id, "name": name, "picture": picture, "online": online, "game": game })));
    }
    out.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    Some(out.into_iter().map(|f| f.2).collect())
}

fn plain_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// The user's friends on Medal, with who's online.
pub fn medal_friends(client_id: &str) -> Result<Value> {
    let (st, v) = Medal::load(client_id)?.get("/users/@me/friendlies?limit=100&include=user_state,user_active_game_state,user_follow_status,user_icon")?;
    if st >= 400 {
        return Err(api_error("reading your Medal friends", st, &v));
    }
    parse_friends(&v).ok_or_else(|| anyhow!("Medal's answer has a form Rewind doesn't know, so your friends can't be shown here"))
}

/// Tag a friend in a clip that's on Medal, or take the tag off.
pub fn medal_tag(content_id: &str, user: &str, on: bool, client_id: &str) -> Result<()> {
    if !plain_id(content_id) || !plain_id(user) {
        bail!("this upload has no Medal clip id");
    }
    Medal::load(client_id)?.tag(content_id, user, on)
}

/// The comments of a clip uploaded to Medal, newest first.
pub fn medal_comments(content_id: &str, after: Option<&str>, client_id: &str) -> Result<Value> {
    if !plain_id(content_id) {
        bail!("this upload has no Medal clip id");
    }
    Medal::load(client_id)?.comments(content_id, after)
}

#[allow(clippy::too_many_arguments)]
pub fn medal_upload(
    file: &Path,
    title: &str,
    description: &str,
    game: Option<&str>,
    duration: f64,
    public: bool,
    tagged: &[String],
    client_id: &str,
    cancel: &Cancel,
    progress: &dyn Fn(u64, u64),
) -> Result<Uploaded> {
    Medal::load(client_id)?.upload(file, title, description, game, duration, public, tagged, cancel, progress)
}

fn crc32c_file(path: &Path) -> Result<u32> {
    let mut f = std::fs::File::open(path)?;
    let mut buf = vec![0u8; 1 << 20];
    let mut crc = 0u32;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        crc = crc32c::crc32c_append(crc, &buf[..n]);
    }
    Ok(crc)
}

// ======================= Streamable =======================

/// Free Streamable accounts take files up to 250 MB and 10 minutes.
pub const STREAMABLE_MAX_MB: f64 = 250.0;
pub const STREAMABLE_MAX_SECS: f64 = 600.0;

pub fn streamable_account() -> Option<String> {
    util::cred_read(&util::cred_target("Streamable")).map(|(u, _)| u)
}

pub fn streamable_sign_out() {
    util::cred_delete(&util::cred_target("Streamable"));
}

fn basic(user: &str, pass: &str) -> String {
    format!("Basic {}", b64(format!("{user}:{pass}").as_bytes()))
}

/// Check the login and keep it in Credential Manager (Streamable only accepts
/// the password itself, so it has to be stored).
pub fn streamable_sign_in(email: &str, password: &str) -> Result<()> {
    let r = agent().get("https://api.streamable.com/me").header("authorization", basic(email, password)).call().context("couldn't reach Streamable")?;
    let st = r.status().as_u16();
    if st == 401 || st == 403 {
        bail!("Streamable didn't accept that email and password");
    }
    if !util::cred_write(&util::cred_target("Streamable"), email, password) {
        bail!("Windows Credential Manager refused to store the login");
    }
    Ok(())
}

pub fn streamable_upload(file: &Path, title: &str, cancel: &Cancel, progress: &dyn Fn(u64, u64)) -> Result<Uploaded> {
    let (user, pass) = util::cred_read(&util::cred_target("Streamable")).ok_or_else(|| anyhow!("sign in to Streamable first (Settings → Sharing and accounts)"))?;
    let size = std::fs::metadata(file)?.len();
    let boundary = format!("----RewindBoundary{:x}", util::qpc_hns());
    let clean_title: String = title.chars().filter(|c| !c.is_control() && *c != '"').collect();
    let head = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\n{clean_title}\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"clip.mp4\"\r\nContent-Type: video/mp4\r\n\r\n"
    );
    let tail = format!("\r\n--{boundary}--\r\n");
    let total = head.len() as u64 + size + tail.len() as u64;
    let f = std::fs::File::open(file)?;
    let chained = std::io::Cursor::new(head.into_bytes()).chain(f).chain(std::io::Cursor::new(tail.into_bytes()));
    let mut body = Body { inner: chained, sent: 0, last: 0, cancel, cb: &|n| progress(n, total) };
    let r = agent()
        .post("https://api.streamable.com/upload")
        .header("authorization", basic(&user, &pass))
        .header("content-type", format!("multipart/form-data; boundary={boundary}"))
        .header("content-length", total.to_string())
        .send(ureq::SendBody::from_reader(&mut body))
        .map_err(|_| if cancel.is_set() { anyhow!("cancelled") } else { anyhow!("the connection was lost during the upload") })?;
    let (st, v) = read_json(r);
    if st >= 400 {
        return Err(api_error("Streamable upload", st, &v));
    }
    let code = v["shortcode"].as_str().ok_or_else(|| anyhow!("Streamable didn't return a link"))?;
    Ok(Uploaded { url: format!("https://streamable.com/{code}"), id: code.into(), note: String::new() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::sync::{Arc, Mutex};

    /// A tiny stand-in for Google's upload storage. `drop_at`: break the connection once
    /// when this many bytes have arrived.
    fn storage(drop_at: Option<usize>, slow: bool) -> (String, Arc<Mutex<Vec<u8>>>, Arc<Mutex<Vec<String>>>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/session", l.local_addr().unwrap());
        let (got, log) = (Arc::new(Mutex::new(Vec::new())), Arc::new(Mutex::new(Vec::new())));
        let (g, lg) = (got.clone(), log.clone());
        std::thread::spawn(move || {
            let mut drop_at = drop_at;
            for s in l.incoming().flatten() {
                let mut r = BufReader::new(s);
                'conn: loop {
                    let (mut first, mut len, mut range) = (String::new(), 0usize, String::new());
                    if r.read_line(&mut first).unwrap_or(0) == 0 {
                        break;
                    }
                    loop {
                        let mut h = String::new();
                        if r.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" {
                            break;
                        }
                        let h = h.to_lowercase();
                        len = h.strip_prefix("content-length:").and_then(|v| v.trim().parse().ok()).unwrap_or(len);
                        range = h.strip_prefix("content-range:").map(|v| v.trim().to_string()).unwrap_or(range);
                    }
                    lg.lock().unwrap().push(format!("{} {range}", first.split(' ').next().unwrap()));
                    let mut left = len;
                    let mut buf = vec![0u8; 65536];
                    while left > 0 {
                        let k = left.min(buf.len());
                        let Ok(n) = r.read(&mut buf[..k]) else { break 'conn };
                        if n == 0 {
                            break 'conn;
                        }
                        g.lock().unwrap().extend_from_slice(&buf[..n]);
                        left -= n;
                        if slow {
                            std::thread::sleep(Duration::from_millis(20));
                        }
                        if drop_at.is_some_and(|d| g.lock().unwrap().len() >= d) {
                            drop_at = None;
                            break 'conn;
                        }
                    }
                    let have = g.lock().unwrap().len();
                    let total: usize = range.rsplit('/').next().and_then(|t| t.parse().ok()).unwrap_or(usize::MAX);
                    let head = if first.starts_with("DELETE") {
                        "HTTP/1.1 499 Cancelled\r\n".to_string()
                    } else if have >= total {
                        "HTTP/1.1 200 OK\r\n".into()
                    } else {
                        format!("HTTP/1.1 308 Resume\r\n{}", if have > 0 { format!("Range: bytes=0-{}\r\n", have - 1) } else { String::new() })
                    };
                    let _ = r.get_mut().write_all(format!("{head}Content-Length: 0\r\n\r\n").as_bytes());
                }
            }
        });
        (url, got, log)
    }

    fn file(size: usize) -> (std::path::PathBuf, Vec<u8>) {
        let p = std::env::temp_dir().join(format!("rewind-up-{}-{size}", util::qpc_hns()));
        let data: Vec<u8> = (0..size).map(|i| (i * 31 % 251) as u8).collect();
        std::fs::write(&p, &data).unwrap();
        (p, data)
    }

    #[test]
    fn upload_survives_a_dropped_connection() {
        let (url, got, _) = storage(Some(11_000_000), false);
        let (p, data) = file(20_000_000);
        let r = send_resumable(&url, None, &p, &Cancel::default(), &|_, _| {}).unwrap();
        assert_eq!(r.status().as_u16(), 200);
        assert!(*got.lock().unwrap() == data, "every byte arrived once, in order");
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn cancel_stops_the_upload_at_once() {
        let (url, got, log) = storage(None, true);
        let (p, _) = file(30_000_000);
        let c = Arc::new(Cancel::default());
        let c2 = c.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            c2.cancel();
            std::time::Instant::now()
        });
        let e = send_resumable(&url, None, &p, &c, &|_, _| {}).err().unwrap();
        let took = t.join().unwrap().elapsed();
        assert_eq!(e.to_string(), "cancelled");
        assert!(took < Duration::from_secs(2), "took {took:?}");
        std::thread::sleep(Duration::from_millis(1500));
        let after = got.lock().unwrap().len();
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(after, got.lock().unwrap().len(), "nothing is sent afterwards");
        assert!(after < 30_000_000);
        assert!(log.lock().unwrap().last().unwrap().starts_with("DELETE"), "the storage was told to discard it");
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn comments_in_known_and_unknown_shapes() {
        let v = json!({ "items": [{ "comment": "nice", "poster": { "userName": "bob" }, "created": 1700000000000u64, "likes": 3, "childComments": [{ "comment": "ty", "poster": { "userName": "me" } }] }], "meta": { "next": "abc" } });
        let c = parse_comments(&v).unwrap();
        assert_eq!((&c["comments"][0]["user"], &c["comments"][0]["replies"][0]["text"], &c["next"]), (&json!("bob"), &json!("ty"), &json!("abc")));
        assert_eq!(parse_comments(&json!({ "items": [] })).unwrap()["comments"], json!([]));
        assert!(parse_comments(&json!({ "items": [{ "weird": 1 }] })).is_none());
        assert!(parse_comments(&json!({ "error": "x" })).is_none());
    }

    #[test]
    fn friends() {
        let v = json!({ "items": [
            { "userId": "1", "userName": "Zoe", "isFollowing": true, "isFollowedBy": true, "state": { "state": "offline" }, "thumbnail": "http://x/y.png" },
            { "userId": 2, "userName": "Ben", "isFollowing": true, "isFollowedBy": true, "state": { "state": "online" }, "thumbnail": "https://cdn.medal.tv/a.png" },
            { "userId": "3", "userName": "Ana", "isFollowing": true, "isFollowedBy": true, "activeGameState": { "contexts": [{ "name": "Roblox" }] } },
            { "userId": "4", "userName": "Hid", "isFollowing": true, "isFollowedBy": true, "publicSessions": false, "state": { "state": "online" }, "activeGameState": { "contexts": [{ "name": "Secret" }] } },
            { "userId": "5", "userName": "Suggested", "isFollowing": false, "isFollowedBy": true },
            { "userId": "../6", "userName": "Bad", "isFollowing": true, "isFollowedBy": true } ] });
        let f = parse_friends(&v).unwrap();
        let brief: Vec<String> = f.as_array().unwrap().iter().map(|f| format!("{} {} {} {} {}", f["id"].as_str().unwrap(), f["name"].as_str().unwrap(), f["online"], f["game"], f["picture"].as_str().unwrap())).collect();
        assert_eq!(brief, ["3 Ana true \"Roblox\" ", "2 Ben true null https://cdn.medal.tv/a.png", "4 Hid true null ", "1 Zoe false null "]);
        assert_eq!(parse_friends(&json!({ "items": [] })), Some(json!([])));
        assert!(parse_friends(&json!({ "error": 1 })).is_none() && parse_friends(&json!({ "items": [{ "userId": "1" }] })).is_none());
    }
}
