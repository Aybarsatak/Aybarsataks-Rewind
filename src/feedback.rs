//! The Feedback form. A message goes by email through FormSubmit (formsubmit.co), a
//! relay that needs no account and no secret inside the app. Without an address to send
//! to, the page offers a GitHub issue instead.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

use crate::config::Config;
use crate::{display, upload, util, App};

/// Where feedback goes unless Settings says otherwise. Left empty until the full
/// address is known; a FormSubmit alias (a random word they give you) works here too
/// and keeps the real address out of the public code.
pub const DEFAULT_TO: &str = "";

pub const ISSUES: &str = "https://github.com/Aybarsatak/Aybarsataks-Rewind/issues/new";

pub fn recipient(cfg: &Config) -> Option<String> {
    let to = Some(cfg.feedback_email.trim()).filter(|t| !t.is_empty()).unwrap_or(DEFAULT_TO);
    valid(to).then(|| to.to_string())
}

/// A complete email address ("name@site.tld") or a FormSubmit alias (32 letters/digits).
pub fn valid(to: &str) -> bool {
    if to.len() == 32 && to.chars().all(|c| c.is_ascii_alphanumeric()) {
        return true;
    }
    let Some((name, site)) = to.split_once('@') else { return false };
    let ok = |s: &str| !s.is_empty() && !s.starts_with('.') && !s.ends_with('.') && !s.contains("..") && s.chars().all(|c| c.is_ascii_alphanumeric() || ".-_+".contains(c));
    ok(name) && ok(site) && site.contains('.') && site.rsplit('.').next().is_some_and(|t| t.len() >= 2)
}

/// Facts that help find a bug. Nothing personal: no names, folders, sign-ins or clips.
pub fn diagnostics(app: &App) -> String {
    let cfg = app.cfg.lock().unwrap().clone();
    let mut o = format!("Rewind {} on {}\n", env!("CARGO_PKG_VERSION"), util::windows_version());
    o += &format!("Graphics: {}\n", util::gpu_name());
    for d in display::list() {
        o += &format!("{}: {}x{} {} Hz, HDR {}{}\n", d.label(), d.w, d.h, d.hz, if d.hdr { "on" } else if d.hdr_supported { "off" } else { "not supported" }, if d.rotated { ", rotated" } else { "" });
    }
    let len = if cfg.clip_seconds == 0 { format!("full session ({} h)", cfg.session_hours) } else { format!("{} s", cfg.clip_seconds) };
    o += &format!("Recording: {}p {} fps, {len}, encoder {}, HDR as {}, two monitors {}\n", cfg.resolution, cfg.fps, cfg.encoder, cfg.hdr, if cfg.dual { "on" } else { "off" });
    let st = app.rec.status();
    o += &format!("Now: recording {}, encoder {}, error \"{}\"\n", st["recording"], st["encoder"].as_str().unwrap_or("-"), util::scrub(st["error"].as_str().unwrap_or("")));
    let log = util::recent_log(25);
    if !log.is_empty() {
        o += &format!("Recent problems:\n{log}");
    }
    o
}

/// Send the form. `reply_to` is optional.
pub fn send(app: &App, kind: &str, message: &str, reply_to: &str, with_diagnostics: bool) -> Result<Value> {
    let message = message.trim();
    if message.len() < 3 {
        bail!("write a message first");
    }
    if message.len() > 8000 {
        bail!("that message is too long (8000 characters at most)");
    }
    if !reply_to.is_empty() && !(valid(reply_to) && reply_to.contains('@')) {
        bail!("\"{reply_to}\" isn't a complete email address");
    }
    let cfg = app.cfg.lock().unwrap().clone();
    let to = recipient(&cfg).context("no feedback address is set yet")?;
    let subject = if kind == "bug" { "Rewind bug report" } else { "Rewind feedback" };
    let mut body = json!({ "_subject": subject, "_template": "box", "_captcha": "false", "type": kind, "version": env!("CARGO_PKG_VERSION"), "message": message });
    if !reply_to.is_empty() {
        body["email"] = json!(reply_to);
    }
    if with_diagnostics {
        body["diagnostics"] = json!(diagnostics(app));
    }
    let base = match (std::env::var("REWIND_PROFILE"), std::env::var("REWIND_TEST_FEEDBACK")) {
        (Ok(_), Ok(t)) if t.starts_with("http://127.0.0.1:") => t,
        _ => "https://formsubmit.co".into(),
    };
    let r = upload::agent()
        .post(format!("{base}/ajax/{}", util::pct_encode(&to)))
        .header("content-type", "application/json")
        .header("accept", "application/json")
        .header("origin", "https://github.com")
        .header("referer", "https://github.com/Aybarsatak/Aybarsataks-Rewind")
        .send(body.to_string().as_bytes())
        .context("couldn't reach the feedback service; check your internet connection")?;
    let (st, v) = upload::read_json(r);
    let said = v["message"].as_str().unwrap_or("");
    if st < 400 && (v["success"] == "true" || v["success"] == true) {
        return Ok(json!({ "sent": true }));
    }
    if said.to_lowercase().contains("activat") {
        // The very first message: FormSubmit asks the address's owner to confirm it.
        bail!("the feedback address still has to be confirmed by its owner (FormSubmit has sent them an email). Please try again later");
    }
    bail!("the feedback service didn't take the message ({st}) {said}");
}

#[cfg(test)]
mod tests {
    use super::valid;

    #[test]
    fn only_complete_addresses() {
        assert!(valid("someone@example.com") && valid("a.b+c@mail.example.co.uk"));
        for bad in ["", "someone.", "someone@", "someone@example", "@example.com", "a b@example.com", "a@b..com", "a@example.com/x"] {
            assert!(!valid(bad), "{bad}");
        }
    }
}
