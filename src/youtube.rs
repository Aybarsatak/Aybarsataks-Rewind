//! YouTube uploads through Google's official API (YouTube Data API v3).
//!
//! Sign-in is Google's normal flow for desktop apps: the browser opens Google's own
//! page, and Google sends a one-time code back to this PC (127.0.0.1). Rewind never
//! sees the password and only asks for permission to upload. Google requires every app
//! to have its own "client ID"; the user makes one for free and enters it in Settings.
//! The client ID and the sign-in are kept in Windows Credential Manager.

use anyhow::{anyhow, bail, Context, Result};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::render::Cancel;
use crate::upload::{agent, read_json, send_resumable, Uploaded};
use crate::{crypto, util};

const SCOPE: &str = "https://www.googleapis.com/auth/youtube.upload";

/// Google's addresses. A test copy (REWIND_PROFILE) can point them at a stand-in server.
fn host(real: &str) -> String {
    match (std::env::var("REWIND_PROFILE"), std::env::var("REWIND_TEST_GOOGLE")) {
        (Ok(_), Ok(t)) if t.starts_with("http://127.0.0.1:") => t,
        _ => real.into(),
    }
}

fn client() -> Option<(String, String)> {
    util::cred_read(&util::cred_target("YouTubeClient"))
}

pub fn has_client() -> bool {
    client().is_some()
}

/// Whether a YouTube account is connected.
pub fn account() -> Option<String> {
    util::cred_read(&util::cred_target("YouTube")).map(|(u, _)| u)
}

pub fn set_client(id: &str, secret: &str) -> Result<()> {
    let (id, secret) = (id.trim(), secret.trim());
    if !id.ends_with(".apps.googleusercontent.com") || id.len() > 200 {
        bail!("a Google client ID ends with \".apps.googleusercontent.com\"");
    }
    if secret.is_empty() {
        bail!("enter the client secret too (Google shows it next to the client ID)");
    }
    if !util::cred_write(&util::cred_target("YouTubeClient"), id, secret) {
        bail!("Windows Credential Manager refused to store it");
    }
    Ok(())
}

pub fn forget_client() {
    util::cred_delete(&util::cred_target("YouTubeClient"));
}

/// Forget the sign-in here and cancel it at Google.
pub fn sign_out() {
    if let Some((_, token)) = util::cred_read(&util::cred_target("YouTube")) {
        let _ = agent().post(format!("{}/revoke", host("https://oauth2.googleapis.com"))).send_form([("token", token.as_str())]);
    }
    util::cred_delete(&util::cred_target("YouTube"));
}

/// Only the newest sign-in attempt counts; starting another (or cancelling) ends it.
static ATTEMPT: AtomicU64 = AtomicU64::new(0);

pub fn cancel_sign_in() {
    ATTEMPT.fetch_add(1, Ordering::SeqCst);
}

/// Open Google's sign-in page in the browser and wait (up to 5 minutes) for the answer.
pub fn sign_in(open: &dyn Fn(&str)) -> Result<()> {
    let (id, secret) = client().ok_or_else(|| anyhow!("enter your Google client ID first"))?;
    let me = ATTEMPT.fetch_add(1, Ordering::SeqCst) + 1;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").context("couldn't open a local port for Google's answer")?;
    listener.set_nonblocking(true)?;
    let redirect = format!("http://127.0.0.1:{}", listener.local_addr()?.port());
    let verifier = URL_SAFE_NO_PAD.encode(crypto::random(48));
    let challenge = URL_SAFE_NO_PAD.encode(crypto::sha256(verifier.as_bytes()));
    let state = URL_SAFE_NO_PAD.encode(crypto::random(24));
    let q: String = [
        ("client_id", id.as_str()),
        ("redirect_uri", &redirect),
        ("response_type", "code"),
        ("scope", SCOPE),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
        ("state", &state),
        ("access_type", "offline"),
        ("prompt", "consent"),
    ]
    .iter()
    .map(|(k, v)| format!("{k}={}", util::pct_encode(v)))
    .collect::<Vec<_>>()
    .join("&");
    open(&format!("{}/o/oauth2/v2/auth?{q}", host("https://accounts.google.com")));

    let until = Instant::now() + Duration::from_secs(300);
    let code = loop {
        if ATTEMPT.load(Ordering::SeqCst) != me {
            bail!("sign-in cancelled");
        }
        if Instant::now() > until {
            bail!("no answer from Google within 5 minutes; try again");
        }
        let Ok((mut s, _)) = listener.accept() else {
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        let _ = s.set_nonblocking(false);
        let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
        let mut line = String::new();
        let _ = BufReader::new(&s).read_line(&mut line);
        let query = line.split(' ').nth(1).and_then(|p| p.split_once('?')).map(|x| x.1.to_string()).unwrap_or_default();
        let get = |k: &str| query.split('&').find_map(|kv| kv.strip_prefix(&format!("{k}="))).map(util::pct_decode);
        // Anything without our secret "state" isn't Google's answer to this request.
        let ours = get("state").as_deref() == Some(state.as_str());
        let answer = match (ours, get("code"), get("error")) {
            (true, Some(c), _) => Some(Ok(c)),
            (true, _, Some(e)) => Some(Err(if e == "access_denied" { anyhow!("you didn't allow access") } else { anyhow!("Google refused: {e}") })),
            _ => None,
        };
        let text = match &answer {
            Some(Ok(_)) => "Connected. You can close this tab and go back to Rewind.",
            Some(Err(_)) => "Not connected. You can close this tab and go back to Rewind.",
            None => "Nothing to see here.",
        };
        let page = format!("<!doctype html><meta charset=utf-8><title>Rewind</title><body style='font:18px Segoe UI,sans-serif;margin:15vh auto;max-width:520px;text-align:center'><p>{text}</p>");
        let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}", page.len());
        if let Some(a) = answer {
            break a?;
        }
    };
    let v = token_request(&[
        ("client_id", &id),
        ("client_secret", &secret),
        ("code", &code),
        ("code_verifier", &verifier),
        ("grant_type", "authorization_code"),
        ("redirect_uri", &redirect),
    ])?;
    if !v["scope"].as_str().unwrap_or(SCOPE).contains("youtube.upload") {
        bail!("the permission to upload videos wasn't ticked on Google's page; try again");
    }
    let refresh = v["refresh_token"].as_str().ok_or_else(|| anyhow!("Google didn't return a lasting sign-in; try again"))?;
    if !util::cred_write(&util::cred_target("YouTube"), "Connected", refresh) {
        bail!("Windows Credential Manager refused to store the sign-in");
    }
    Ok(())
}

fn token_request(form: &[(&str, &str)]) -> Result<Value> {
    let r = agent().post(format!("{}/token", host("https://oauth2.googleapis.com"))).send_form(form.iter().copied()).context("couldn't reach Google")?;
    let (st, v) = read_json(r);
    if st >= 400 {
        return Err(match v["error"].as_str().unwrap_or("") {
            "invalid_grant" => anyhow!("your YouTube sign-in has expired or was removed: connect it again in Settings → Sharing and accounts"),
            "invalid_client" | "unauthorized_client" => anyhow!("Google doesn't accept this client ID and secret; check them in Settings → Sharing and accounts"),
            e => anyhow!("Google sign-in failed ({st}) {e}"),
        });
    }
    Ok(v)
}

fn access_token() -> Result<String> {
    let (_, refresh) = util::cred_read(&util::cred_target("YouTube")).ok_or_else(|| anyhow!("connect your YouTube account first (Settings → Sharing and accounts)"))?;
    let (id, secret) = client().ok_or_else(|| anyhow!("enter your Google client ID first (Settings → Sharing and accounts)"))?;
    let v = token_request(&[("client_id", &id), ("client_secret", &secret), ("refresh_token", &refresh), ("grant_type", "refresh_token")])?;
    v["access_token"].as_str().map(String::from).ok_or_else(|| anyhow!("Google sent an answer Rewind doesn't understand"))
}

fn explain(st: u16, v: &Value) -> anyhow::Error {
    let reason = v["error"]["errors"][0]["reason"].as_str().unwrap_or("");
    let msg = v["error"]["message"].as_str().unwrap_or("");
    match reason {
        "quotaExceeded" | "dailyLimitExceeded" | "rateLimitExceeded" => anyhow!("today's YouTube upload limit for your client ID is used up; try again tomorrow"),
        "uploadLimitExceeded" => anyhow!("YouTube says this account has uploaded too many videos lately; try again tomorrow"),
        "youtubeSignupRequired" => anyhow!("this Google account has no YouTube channel yet: create one on youtube.com first"),
        "accessNotConfigured" => anyhow!("\"YouTube Data API v3\" isn't switched on for your Google project"),
        _ if st == 401 => anyhow!("your YouTube sign-in has expired: connect it again in Settings → Sharing and accounts"),
        _ => anyhow!("YouTube refused the video ({st}) {msg}"),
    }
}

pub fn upload(file: &Path, title: &str, description: &str, privacy: &str, cancel: &Cancel, progress: &dyn Fn(u64, u64)) -> Result<Uploaded> {
    let auth = format!("Bearer {}", access_token()?);
    cancel.check()?;
    // YouTube's rules: at most 100 characters, no < or >.
    let clean = |s: &str, n: usize| s.chars().filter(|c| !matches!(c, '<' | '>')).take(n).collect::<String>();
    let title = Some(clean(title, 100)).filter(|t| !t.trim().is_empty()).unwrap_or("untitled".into());
    let body = json!({
        "snippet": { "title": title, "description": clean(description, 4900), "categoryId": "20" },
        "status": { "privacyStatus": if ["public", "private"].contains(&privacy) { privacy } else { "unlisted" }, "selfDeclaredMadeForKids": false },
    });
    let r = agent()
        .post(format!("{}/upload/youtube/v3/videos?uploadType=resumable&part=snippet,status", host("https://www.googleapis.com")))
        .header("authorization", &auth)
        .header("content-type", "application/json; charset=UTF-8")
        .header("x-upload-content-type", "video/mp4")
        .header("x-upload-content-length", std::fs::metadata(file)?.len().to_string())
        .send(body.to_string().as_bytes())
        .context("couldn't reach YouTube")?;
    let session = r.headers().get("location").and_then(|v| v.to_str().ok()).map(String::from);
    let st = r.status().as_u16();
    let Some(session) = session.filter(|_| st < 400) else {
        return Err(explain(st, &read_json(r).1));
    };
    let r = send_resumable(&session, Some(&auth), file, cancel, progress)?;
    let (st, v) = read_json(r);
    if st >= 400 {
        return Err(explain(st, &v));
    }
    let id = v["id"].as_str().ok_or_else(|| anyhow!("YouTube didn't return a link"))?;
    Ok(Uploaded { url: format!("https://youtu.be/{id}"), id: id.into(), note: String::new() })
}
