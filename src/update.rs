//! Updates from Rewind's official GitHub releases.
//!
//! A download is only ever installed when all of these hold:
//! - it comes from the official repository's own release (over HTTPS)
//! - its size and SHA-256 match what GitHub lists for the file
//! - it carries a valid signature for exactly this version, made with the developer's
//!   private key (which is not on GitHub). Someone who took over the GitHub account
//!   still couldn't push a fake update, or pass off an old version as a new one.
//! - if this copy is signed by a publisher that Windows knows, the update is as well,
//!   and by the same one (see docs/SIGNING.md)

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tao::event_loop::EventLoopProxy;

use crate::render::Cancel;
use crate::{crypto, sign, upload, util, App, UserEvent};

pub const REPO: &str = "Aybarsatak/Aybarsataks-Rewind";
const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// The public half of the release signing key (X then Y). See packaging/sign-release.ps1.
pub const PUBLIC_KEY: [u8; 64] = [
    0xa4, 0x50, 0xab, 0x20, 0xe6, 0x33, 0x80, 0x77, 0x27, 0xa2, 0x67, 0x94, 0x17, 0x48, 0x00, 0xfc, 0xff, 0x91, 0x5c, 0xe9, 0xbe, 0x8a, 0x67, 0xae, 0xec, 0x76,
    0x3b, 0x95, 0xb5, 0xc1, 0x6e, 0xa1, 0xd9, 0x02, 0xbb, 0x13, 0x33, 0x82, 0x58, 0x54, 0xe3, 0xaf, 0xa7, 0xcf, 0x0a, 0x53, 0x75, 0x93, 0x89, 0x54, 0xc3, 0x33,
    0x11, 0xde, 0x76, 0x43, 0xab, 0x3a, 0x0f, 0x03, 0x74, 0x29, 0x44, 0x32,
];

/// Other publishers whose signature is fine too. When the name in the certificate is going to
/// change, a version that still has the old one has to bring the new one in here first.
const ALSO_BY: &[&str] = &[];

#[derive(Clone, Debug, PartialEq)]
struct Asset {
    url: String,
    size: u64,
    /// SHA-256 as hex, from GitHub's "digest" field.
    sha256: String,
}

#[derive(Clone, Debug)]
pub struct Release {
    version: String,
    notes: String,
    date: String,
    setup: Asset,
    signature: Asset,
}

#[derive(Default)]
pub struct State {
    found: Option<Release>,
    /// "", "checking", "downloading", "ready", "installing" or "error".
    stage: &'static str,
    progress: f64,
    error: String,
    checked: u64,
    file: Option<PathBuf>,
    cancel: Option<Arc<Cancel>>,
}

#[derive(Default)]
pub struct Updater {
    state: Mutex<State>,
}

impl Updater {
    pub fn view(&self) -> Value {
        let s = self.state.lock().unwrap();
        json!({
            "current": CURRENT, "signer": sign::known(), "stage": s.stage, "progress": s.progress, "error": s.error, "checked": s.checked,
            "found": s.found.as_ref().map(|r| json!({ "version": r.version, "notes": r.notes, "date": r.date, "size": r.setup.size })),
            "page": format!("https://github.com/{REPO}/releases"),
        })
    }

    fn set(&self, proxy: &EventLoopProxy<UserEvent>, f: impl FnOnce(&mut State)) {
        f(&mut self.state.lock().unwrap());
        let _ = proxy.send_event(UserEvent::Js(format!("window.__event('update',{})", self.view())));
    }

    pub fn cancel(&self) {
        if let Some(c) = &self.state.lock().unwrap().cancel {
            c.cancel();
        }
    }
}

/// A test copy (REWIND_PROFILE) can use a stand-in server. The signature is checked
/// the same way there.
fn test_host() -> Option<String> {
    match (std::env::var("REWIND_PROFILE"), std::env::var("REWIND_TEST_UPDATE")) {
        (Ok(_), Ok(t)) if t.starts_with("http://127.0.0.1:") => Some(t),
        _ => None,
    }
}

fn parse_version(v: &str) -> Option<[u32; 3]> {
    let mut it = v.trim().trim_start_matches(['v', 'V']).split('.');
    let mut n = || it.next()?.parse::<u32>().ok();
    let r = [n()?, n()?, n()?];
    it.next().is_none().then_some(r)
}

fn newer(a: &str, b: &str) -> bool {
    matches!((parse_version(a), parse_version(b)), (Some(a), Some(b)) if a > b)
}

/// Read GitHub's description of the latest release. None if it isn't newer.
fn read_release(v: &Value, host: Option<&str>) -> Result<Option<Release>> {
    let version = v["tag_name"].as_str().context("GitHub sent an answer Rewind doesn't understand")?.trim_start_matches('v').to_string();
    if v["draft"] == true || v["prerelease"] == true || !newer(&version, CURRENT) {
        return Ok(None);
    }
    let allowed = match host {
        Some(h) => format!("{h}/"),
        None => format!("https://github.com/{REPO}/releases/download/"),
    };
    let asset = |ending: &str| -> Result<Asset> {
        let a = v["assets"].as_array().into_iter().flatten().find(|a| a["name"].as_str().is_some_and(|n| n.ends_with(ending))).with_context(|| format!("version {version} has no {ending} file to install"))?;
        let url = a["browser_download_url"].as_str().unwrap_or("").to_string();
        if !url.starts_with(&allowed) || url.contains("..") {
            bail!("the update points somewhere other than the official releases, so it was refused");
        }
        let sha256 = a["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).unwrap_or("").to_lowercase();
        Ok(Asset { url, size: a["size"].as_u64().unwrap_or(0), sha256 })
    };
    let setup_name = format!("Setup-{version}.exe");
    Ok(Some(Release {
        notes: v["body"].as_str().unwrap_or("").chars().take(6000).collect(),
        date: v["published_at"].as_str().unwrap_or("").chars().take(10).collect(),
        setup: asset(&setup_name)?,
        signature: asset(&format!("{setup_name}.sig"))?,
        version,
    }))
}

/// The exact text a release's signature is made over.
fn signed_text(version: &str, sha256: &str) -> String {
    format!("rewind-update\n{version}\n{sha256}\n")
}

fn check_file(path: &Path, r: &Release, signature: &[u8]) -> Result<()> {
    let mut f = std::fs::File::open(path)?;
    if r.setup.size > 0 && f.metadata()?.len() != r.setup.size {
        bail!("the download is incomplete");
    }
    let sum = crypto::hex(&crypto::sha256_reader(&mut f)?);
    if !r.setup.sha256.is_empty() && sum != r.setup.sha256 {
        bail!("the download is damaged (its checksum is wrong)");
    }
    let sig = base64::engine::general_purpose::STANDARD.decode(String::from_utf8_lossy(signature).trim()).map_err(|_| anyhow!("the update's signature can't be read"))?;
    crypto::verify_p256(&public_key(), &crypto::sha256(signed_text(&r.version, &sum).as_bytes()), &sig).map_err(|_| anyhow!("the update isn't signed by Rewind's developer, so it was refused"))?;
    match sign::mine() {
        Some(me) => same_publisher(me, sign::publisher(path)),
        None => Ok(()),
    }
}

/// A signed copy only takes updates from its own publisher.
fn same_publisher(me: &str, update: Result<String>) -> Result<()> {
    match update {
        Ok(p) if p == me || ALSO_BY.contains(&p.as_str()) => Ok(()),
        Ok(p) => bail!("your copy is signed by {me}, but the update is signed by {p}, so it was refused"),
        Err(e) => bail!("your copy is signed by {me}, but the update isn't: {e:#}. It was refused"),
    }
}

/// Test builds can be given another key, so that nothing has to be signed with the real one.
fn public_key() -> [u8; 64] {
    #[cfg(feature = "live-ui")]
    if let Some(k) = std::env::var("REWIND_TEST_KEY").ok().and_then(|k| base64::engine::general_purpose::STANDARD.decode(k).ok()).and_then(|k| k.try_into().ok()) {
        return k;
    }
    PUBLIC_KEY
}

/// Ask GitHub for a newer version. `quiet`: a background check, which keeps failures
/// (no internet, for example) to itself.
pub fn check(app: &App, proxy: &EventLoopProxy<UserEvent>, quiet: bool) -> Result<bool> {
    let u = &app.update;
    if matches!(u.state.lock().unwrap().stage, "downloading" | "ready" | "installing") {
        return Ok(true);
    }
    if !quiet {
        u.set(proxy, |s| (s.stage, s.error) = ("checking", String::new()));
    }
    sign::mine(); // for the settings page
    let host = test_host();
    let url = match &host {
        Some(h) => format!("{h}/latest"),
        None => format!("https://api.github.com/repos/{REPO}/releases/latest"),
    };
    let r = (|| -> Result<Option<Release>> {
        let r = upload::agent().get(url).header("accept", "application/vnd.github+json").header("x-github-api-version", "2022-11-28").call().context("couldn't reach GitHub; check your internet connection")?;
        let (st, v) = upload::read_json(r);
        match st {
            200 => read_release(&v, host.as_deref()),
            404 => Ok(None),
            403 | 429 => bail!("GitHub is limiting requests from this network; try again in an hour"),
            _ => bail!("GitHub answered with an error ({st})"),
        }
    })();
    match r {
        Ok(found) => {
            let any = found.is_some();
            u.set(proxy, |s| (s.stage, s.found, s.checked) = ("", found, util::now_ms()));
            Ok(any)
        }
        Err(e) => {
            u.set(proxy, |s| (s.stage, s.error) = if quiet { ("", String::new()) } else { ("error", format!("{e:#}")) });
            Err(e)
        }
    }
}

fn updates_dir() -> PathBuf {
    util::data_dir().join("update")
}

/// Download and check the new version. Ends in stage "ready" or "error".
pub fn download(app: &App, proxy: &EventLoopProxy<UserEvent>) -> Result<()> {
    let u = &app.update;
    let cancel = Arc::new(Cancel::default());
    let r = {
        let mut s = u.state.lock().unwrap();
        if matches!(s.stage, "downloading" | "ready" | "installing") {
            return Ok(());
        }
        let r = s.found.clone().context("there's no update to download")?;
        (s.stage, s.progress, s.cancel) = ("downloading", 0.0, Some(cancel.clone()));
        s.error.clear();
        r
    };
    u.set(proxy, |_| {});
    let dir = updates_dir();
    let part = dir.join("setup.part");
    let res = (|| -> Result<PathBuf> {
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let mut sig = Vec::new();
        fetch(&r.signature, 10_000, &cancel, &mut sig, &|_| {})?;
        let mut f = std::fs::File::create(&part)?;
        fetch(&r.setup, 600_000_000, &cancel, &mut f, &|p| u.set(proxy, |s| s.progress = p))?;
        f.sync_all()?;
        drop(f);
        check_file(&part, &r, &sig)?;
        std::fs::write(dir.join("setup.sig"), &sig)?;
        let done = dir.join(format!("Rewind-Setup-{}.exe", r.version));
        std::fs::rename(&part, &done)?;
        Ok(done)
    })();
    match res {
        Ok(f) => {
            u.set(proxy, |s| (s.stage, s.progress, s.file, s.cancel) = ("ready", 1.0, Some(f), None));
            Ok(())
        }
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir); // nothing unchecked stays on the disk
            let stopped = cancel.is_set();
            u.set(proxy, |s| (s.stage, s.error, s.cancel) = if stopped { ("", String::new(), None) } else { ("error", format!("{e:#}"), None) });
            if stopped {
                return Ok(());
            }
            util::log(&format!("update: {e:#}"));
            Err(e)
        }
    }
}

fn fetch(a: &Asset, limit: u64, cancel: &Cancel, to: &mut dyn Write, progress: &dyn Fn(f64)) -> Result<()> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .https_only(test_host().is_none())
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .user_agent(upload::USER_AGENT)
        .build()
        .into();
    let mut r = agent.get(&a.url).call().context("couldn't download the update; check your internet connection")?;
    if r.status().as_u16() != 200 {
        bail!("the download failed ({})", r.status().as_u16());
    }
    let mut body = r.body_mut().with_config().limit(limit).reader();
    let mut buf = vec![0u8; 128 << 10];
    let (mut n, mut told) = (0u64, 0u64);
    loop {
        cancel.check()?;
        let k = body.read(&mut buf).context("the connection was lost during the download")?;
        if k == 0 {
            return Ok(());
        }
        to.write_all(&buf[..k])?;
        n += k as u64;
        if a.size > 0 && n > a.size {
            bail!("the download is bigger than it should be");
        }
        if n - told > 1 << 20 {
            told = n;
            progress(n as f64 / a.size.max(1) as f64);
        }
    }
}

/// Check the downloaded installer once more and start it. Rewind has to quit right
/// after this; the installer opens it again when it's done.
pub fn install(app: &App, proxy: &EventLoopProxy<UserEvent>) -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    if app.jobs.busy() {
        bail!("an upload or export is still running; wait for it or cancel it first");
    }
    let (r, file) = {
        let s = app.update.state.lock().unwrap();
        match (&s.found, &s.file) {
            (Some(r), Some(f)) if s.stage == "ready" => (r.clone(), f.clone()),
            _ => bail!("the update isn't downloaded yet"),
        }
    };
    // Hold the file so nothing can swap it between this check and starting it.
    let _hold = std::fs::OpenOptions::new().read(true).share_mode(1).open(&file)?;
    if let Err(e) = std::fs::read(updates_dir().join("setup.sig")).map_err(Into::into).and_then(|sig| check_file(&file, &r, &sig)) {
        app.update.set(proxy, |s| (s.stage, s.error, s.file) = ("error", format!("{e:#}"), None));
        return Err(e);
    }
    let here = std::env::current_exe()?.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut c = std::process::Command::new(&file);
    c.args(["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/UPDATE=1"]);
    if !here.join("unins000.exe").exists() {
        // The ZIP version: only replace its files, no shortcuts and no entry under Apps.
        c.arg(format!("/DIR={}", here.display())).args(["/PORTABLE=1", "/MERGETASKS=!desktopicon,!startup"]);
    }
    c.spawn().context("couldn't start the installer")?;
    app.update.set(proxy, |s| s.stage = "installing");
    Ok(())
}

/// Look for a new version shortly after starting and then every half hour, if that's
/// switched on, and say so on the screen: once a day until it's installed.
pub fn schedule(app: Arc<App>, proxy: EventLoopProxy<UserEvent>) {
    let _ = std::fs::remove_dir_all(updates_dir()); // the installer of the last update
    let every = Duration::from_secs(if test_host().is_some() { 3 } else { 30 * 60 });
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(20).min(every));
        let mut told: Option<(String, Instant)> = None;
        loop {
            if app.cfg.lock().unwrap().auto_update && check(&app, &proxy, true).unwrap_or(false) {
                let v = app.update.state.lock().unwrap().found.as_ref().map(|r| r.version.clone()).unwrap_or_default();
                let known = told.as_ref().is_some_and(|(t, at)| *t == v && at.elapsed() < Duration::from_secs(24 * 3600));
                // Not in the middle of a game: that can wait until it's over.
                if !known && !crate::util::game_in_front() {
                    let _ = proxy.send_event(UserEvent::UpdateFound(v.clone()));
                    told = Some((v, Instant::now()));
                }
            }
            std::thread::sleep(every);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, url: &str) -> Value {
        let n = format!("Aybarsataks-Rewind-Setup-{}.exe", tag.trim_start_matches('v'));
        json!({ "tag_name": tag, "body": "x", "assets": [
            { "name": n, "browser_download_url": format!("{url}/{tag}/{n}"), "size": 5, "digest": "sha256:AB" },
            { "name": format!("{n}.sig"), "browser_download_url": format!("{url}/{tag}/{n}.sig"), "size": 88 } ] })
    }

    #[test]
    fn versions() {
        assert!(newer("v3.0.10", "3.0.9") && newer("4.0.0", "3.9.9") && !newer("3.0.0", "3.0.0") && !newer("2.9.9", "3.0.0"));
        assert!(!newer("3.0", "2.0.0") && !newer("latest", "3.0.0") && !newer("3.0.0.1", "3.0.0"));
    }

    #[test]
    fn only_official_newer_releases() {
        let good = format!("https://github.com/{REPO}/releases/download");
        assert_eq!(read_release(&release("v99.0.0", &good), None).unwrap().unwrap().setup.sha256, "ab");
        assert!(read_release(&release("v1.0.0", &good), None).unwrap().is_none());
        for bad in ["https://github.com/someone/else/releases/download", "http://github.com/Aybarsatak/Aybarsataks-Rewind/releases/download", "https://evil.example"] {
            assert!(read_release(&release("v99.0.0", bad), None).is_err(), "{bad}");
        }
    }

    #[test]
    fn only_the_same_publisher() {
        assert!(same_publisher("Somebody", Ok("Somebody".into())).is_ok());
        assert!(same_publisher("Somebody", Ok("Somebody Else".into())).unwrap_err().to_string().contains("refused"));
        assert!(same_publisher("Somebody", Err(anyhow!("it has no signature"))).unwrap_err().to_string().contains("no signature"));
    }

    #[test]
    fn unsigned_or_changed_files_are_refused() {
        let p = std::env::temp_dir().join(format!("rewind-upd-{}", util::qpc_hns()));
        std::fs::write(&p, b"hello").unwrap();
        let r = |size, sha: &str| Release { version: "9.0.0".into(), notes: String::new(), date: String::new(), setup: Asset { url: String::new(), size, sha256: sha.into() }, signature: Asset { url: String::new(), size: 0, sha256: String::new() } };
        let e = |r: Release, s: &[u8]| check_file(&p, &r, s).unwrap_err().to_string();
        assert!(e(r(4, ""), b"").contains("incomplete"));
        assert!(e(r(5, "00"), b"").contains("damaged"));
        let fake = base64::engine::general_purpose::STANDARD.encode([9u8; 64]);
        assert!(e(r(5, ""), fake.as_bytes()).contains("isn't signed"));
        assert!(e(r(5, ""), b"not base64!").contains("can't be read"));
        let _ = std::fs::remove_file(p);
    }
}
