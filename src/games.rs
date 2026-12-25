//! Which game is being played. Known programs count, what Steam, Epic, GOG and Xbox
//! installed, what Windows itself takes for a game, and otherwise only programs that fill
//! the screen. Launchers, browsers and players never count. A clip gets the game that was
//! in front for most of it, so looking at another window for a moment changes nothing.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::System::Registry::*;

use crate::library::Library;
use crate::{apps, config, util, App};

/// Offered in the page even when nobody has played them here yet.
pub const POPULAR: [&str; 9] = ["Counter-Strike 2", "Valorant", "Fortnite", "Minecraft", "Grand Theft Auto V", "League of Legends", "Rocket League", "Apex Legends", "Call of Duty"];

/// Programs whose own description isn't the game's name, or that don't run full-screen.
const KNOWN: &[(&str, &str)] = &[
    ("cs2.exe", "Counter-Strike 2"),
    ("csgo.exe", "Counter-Strike: Global Offensive"),
    ("valorant-win64-shipping.exe", "Valorant"),
    ("fortniteclient-win64-shipping.exe", "Fortnite"),
    ("minecraft.windows.exe", "Minecraft"),
    ("gta5.exe", "Grand Theft Auto V"),
    ("gta5_enhanced.exe", "Grand Theft Auto V"),
    ("league of legends.exe", "League of Legends"),
    ("rocketleague.exe", "Rocket League"),
    ("r5apex.exe", "Apex Legends"),
    ("r5apex_dx12.exe", "Apex Legends"),
    ("cod.exe", "Call of Duty"),
    ("modernwarfare.exe", "Call of Duty: Modern Warfare"),
    ("blackopscoldwar.exe", "Call of Duty: Black Ops Cold War"),
    ("robloxplayerbeta.exe", "Roblox"),
    ("overwatch.exe", "Overwatch 2"),
    ("dota2.exe", "Dota 2"),
    ("rainbowsix.exe", "Tom Clancy's Rainbow Six Siege"),
    ("rainbowsix_vulkan.exe", "Tom Clancy's Rainbow Six Siege"),
    ("rainbowsix_dx11.exe", "Tom Clancy's Rainbow Six Siege"),
    ("tslgame.exe", "PUBG: BATTLEGROUNDS"),
    ("escapefromtarkov.exe", "Escape from Tarkov"),
    ("rustclient.exe", "Rust"),
    ("rdr2.exe", "Red Dead Redemption 2"),
    ("eldenring.exe", "Elden Ring"),
    ("bg3.exe", "Baldur's Gate 3"),
    ("bg3_dx11.exe", "Baldur's Gate 3"),
    ("cyberpunk2077.exe", "Cyberpunk 2077"),
    ("deadbydaylight-win64-shipping.exe", "Dead by Daylight"),
    ("destiny2.exe", "Destiny 2"),
    ("genshinimpact.exe", "Genshin Impact"),
    ("starrail.exe", "Honkai: Star Rail"),
    ("zenlesszonezero.exe", "Zenless Zone Zero"),
    ("warframe.x64.exe", "Warframe"),
    ("wow.exe", "World of Warcraft"),
    ("wowclassic.exe", "World of Warcraft Classic"),
    ("hearthstone.exe", "Hearthstone"),
    ("diablo iv.exe", "Diablo IV"),
    ("tf_win64.exe", "Team Fortress 2"),
    ("gmod.exe", "Garry's Mod"),
    ("marvel-win64-shipping.exe", "Marvel Rivals"),
    ("discovery.exe", "THE FINALS"),
    ("project8.exe", "Deadlock"),
    ("helldivers2.exe", "HELLDIVERS 2"),
    ("sotgame.exe", "Sea of Thieves"),
    ("deltaforceclient-win64-shipping.exe", "Delta Force"),
    ("bf6.exe", "Battlefield 6"),
    ("bf2042.exe", "Battlefield 2042"),
    ("terraria.exe", "Terraria"),
    ("stardew valley.exe", "Stardew Valley"),
    ("lethal company.exe", "Lethal Company"),
    ("among us.exe", "Among Us"),
    ("geometrydash.exe", "Geometry Dash"),
    ("osu!.exe", "osu!"),
    ("vrchat.exe", "VRChat"),
    ("brawlhalla.exe", "Brawlhalla"),
    ("smite2.exe", "SMITE 2"),
    ("paladins.exe", "Paladins"),
    ("worldoftanks.exe", "World of Tanks"),
    ("aces.exe", "War Thunder"),
    ("hollow_knight.exe", "Hollow Knight"),
    ("eurotrucks2.exe", "Euro Truck Simulator 2"),
    ("fc24.exe", "EA SPORTS FC 24"),
    ("fc25.exe", "EA SPORTS FC 25"),
    ("fc26.exe", "EA SPORTS FC 26"),
];

/// Programs that only start games.
const LAUNCHERS: &[&str] = &[
    "steam.exe", "steamwebhelper.exe", "gameoverlayui.exe", "epicgameslauncher.exe", "epicwebhelper.exe", "galaxyclient.exe", "battle.net.exe", "agent.exe", "riotclientservices.exe", "riotclientux.exe", "riotclientuxrender.exe", "riot client.exe",
    "leagueclient.exe", "leagueclientux.exe", "leagueclientuxrender.exe", "eadesktop.exe", "origin.exe", "ubisoftconnect.exe", "upc.exe", "uplay.exe", "rockstarlauncher.exe", "launcher.exe", "launcherpatcher.exe", "playgtav.exe", "socialclubhelper.exe",
    "minecraftlauncher.exe", "minecraft.exe", "lunar client.exe", "badlion client.exe", "prismlauncher.exe", "curseforge.exe", "robloxplayerlauncher.exe", "hoyoplay.exe", "faceit.exe", "itch.exe", "playnite.desktopapp.exe",
    "playnite.fullscreenapp.exe", "start_protected_game.exe", "fivem.exe", "overwolf.exe",
];

/// Never a game, not even when it fills the screen or comes from Steam.
const NEVER: &[&str] = &[
    // Windows
    "explorer.exe", "searchhost.exe", "searchapp.exe", "shellexperiencehost.exe", "startmenuexperiencehost.exe", "applicationframehost.exe", "lockapp.exe", "logonui.exe", "textinputhost.exe", "taskmgr.exe", "mmc.exe",
    "systemsettings.exe", "gamebar.exe", "xboxpcapp.exe", "xboxapp.exe", "snippingtool.exe", "photos.exe", "microsoft.photos.exe", "video.ui.exe", "microsoft.media.player.exe", "wmplayer.exe", "powershell.exe", "cmd.exe", "windowsterminal.exe",
    "wallpaper32.exe", "wallpaper64.exe", "scrnsave.scr", "mstsc.exe", "vmconnect.exe", "teamviewer.exe", "anydesk.exe", "parsecd.exe", "moonlight.exe",
    // browsers
    "chrome.exe", "msedge.exe", "firefox.exe", "brave.exe", "opera.exe", "vivaldi.exe", "arc.exe", "zen.exe", "librewolf.exe", "waterfox.exe", "iexplore.exe", "chromium.exe", "thorium.exe", "floorp.exe", "duckduckgo.exe", "tor.exe",
    // around games
    "robloxstudiobeta.exe", "easyanticheat_eos.exe", "crashreportclient.exe", "unitycrashhandler64.exe", "overwolfbrowser.exe", "medal.exe", "medalencoder.exe",
    // chat, music, video, recording, work
    "discord.exe", "discordptb.exe", "discordcanary.exe", "vesktop.exe", "teamspeak.exe", "ts3client_win64.exe", "slack.exe", "teams.exe", "ms-teams.exe", "zoom.exe", "telegram.exe", "whatsapp.exe", "signal.exe", "skype.exe", "spotify.exe", "vlc.exe",
    "mpv.exe", "mpc-hc64.exe", "mpc-hc.exe", "mpc-be64.exe", "potplayermini64.exe", "plex.exe", "stremio.exe", "stremio-shell-ng.exe", "netflix.exe", "kodi.exe", "obs64.exe", "obs32.exe", "streamlabs obs.exe", "streamlabs desktop.exe", "nvidia app.exe",
    "nvidia share.exe", "nvcontainer.exe", "radeonsoftware.exe", "soundpad.exe", "losslessscaling.exe", "voicemod.exe", "vrmonitor.exe", "vrserver.exe", "vrcompositor.exe", "vrdashboard.exe", "steamtours.exe", "blender.exe", "aseprite.exe",
    "code.exe", "devenv.exe", "rider64.exe", "idea64.exe", "photoshop.exe", "afterfx.exe", "adobe premiere pro.exe", "resolve.exe", "vegas.exe", "winword.exe", "excel.exe", "powerpnt.exe", "acrobat.exe", "notepad.exe", "claude.exe", "rewind.exe",
];

/// Older versions filed clips under these when a video was playing in full screen.
const NEVER_NAMES: &[&str] = &["googlechrome", "bravebrowser", "microsoftedge", "firefox", "operainternetbrowser", "operagxinternetbrowser", "vivaldi", "discord", "vlcmediaplayer", "spotify", "steam", "steamclientwebhelper", "epicgameslauncher", "windowsexplorer"];

/// Only letters and digits, in lower case: how names are compared.
pub fn plain(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| c.to_lowercase()).collect()
}

/// A game's usual spelling: "VALORANT", "Valorant™" and "valorant" are the same game.
pub fn tidy(name: &str) -> String {
    let n: String = name.replace("(TM)", "").replace("(R)", "").chars().filter(|c| !"®™©".contains(*c) && !c.is_control()).collect();
    let mut n = n.split_whitespace().collect::<Vec<_>>().join(" ");
    for end in [" (64-bit)", " (32-bit)", " (DirectX 12)", " (DirectX 11)", " (Vulkan)", " (DX12)", " (DX11)"] {
        n = n.strip_suffix(end).unwrap_or(&n).to_string();
    }
    let p = plain(&n);
    let known = match p.as_str() {
        "leagueoflegendsclient" => Some("League of Legends"),
        "grandtheftautovlegacy" | "grandtheftautovenhanced" | "gtav" | "gta5" | "fivem" => Some("Grand Theft Auto V"),
        "cs2" => Some("Counter-Strike 2"),
        "minecraftforwindows" | "minecraftbedrockedition" | "minecraftjavaedition" => Some("Minecraft"),
        "callofdutyhq" => Some("Call of Duty"),
        "rainbowsixsiege" | "tomclancysrainbowsixsiegex" => Some("Tom Clancy's Rainbow Six Siege"),
        _ => POPULAR.iter().copied().chain(KNOWN.iter().map(|(_, n)| *n)).find(|k| plain(k) == p),
    };
    known.map(String::from).unwrap_or_else(|| n.chars().take(60).collect::<String>().trim().to_string())
}

/// Was this name given to a clip by mistake?
pub fn wrong(name: &str) -> bool {
    NEVER_NAMES.contains(&plain(name).as_str())
}

/// A program Rewind knows by its file.
pub fn known(exe: &str) -> Option<&'static str> {
    if exe.ends_with("gtaprocess.exe") {
        return Some("Grand Theft Auto V");
    }
    if exe.starts_with("cod") && exe.ends_with("-cod.exe") {
        return Some("Call of Duty");
    }
    KNOWN.iter().find(|(e, _)| *e == exe).map(|(_, n)| *n)
}

pub fn never(exe: &str) -> bool {
    NEVER.contains(&exe) || launcher(exe)
}

/// Does this program only start others?
pub fn launcher(exe: &str) -> bool {
    LAUNCHERS.contains(&exe) || exe == "explorer.exe"
}

/// Java runs many things; its window says whether it's Minecraft.
fn minecraft(exe: &str, title: &str) -> bool {
    let t = title.to_lowercase();
    matches!(exe, "javaw.exe" | "java.exe") && ["minecraft", "lunar client", "badlion", "labymod", "feather client"].iter().any(|m| t.contains(m))
}

// ---------- what's installed ----------

/// `"key"  "value"` in one of Steam's files.
fn steam_value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let at = text.find(&format!("\"{key}\""))? + key.len() + 2;
    text[at..].split('"').nth(1)
}

/// `…\steamapps\common\<folder>\…`: the list next to `common` knows the game's real name.
fn steam(path: &Path) -> Option<String> {
    let parts: Vec<_> = path.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    let i = parts.windows(2).position(|w| w[0].eq_ignore_ascii_case("steamapps") && w[1].eq_ignore_ascii_case("common"))?;
    let folder = parts.get(i + 2).filter(|_| parts.len() > i + 3)?;
    let apps: PathBuf = path.components().take(i + 1).collect();
    for f in std::fs::read_dir(apps).into_iter().flatten().flatten() {
        let n = f.file_name().to_string_lossy().to_lowercase();
        if !n.starts_with("appmanifest_") || !n.ends_with(".acf") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(f.path()) else { continue };
        if steam_value(&text, "installdir").is_some_and(|d| d.eq_ignore_ascii_case(folder)) {
            return steam_value(&text, "name").map(String::from);
        }
    }
    Some(folder.clone())
}

fn inside(path: &Path, folder: &str) -> bool {
    let norm = |s: &str| s.replace('/', "\\").trim_end_matches('\\').to_lowercase();
    let f = norm(folder);
    f.len() > 3 && norm(&path.to_string_lossy()).starts_with(&(f + "\\"))
}

/// Everything Epic's launcher has installed: where, and what it's called.
fn epic_list(lists: &Path) -> Vec<(String, String)> {
    let files = std::fs::read_dir(lists).into_iter().flatten().flatten().filter(|f| f.path().extension().is_some_and(|e| e == "item"));
    let one = |f: std::fs::DirEntry| {
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(f.path()).ok()?).ok()?;
        Some((v["InstallLocation"].as_str()?.to_string(), v["DisplayName"].as_str()?.to_string()))
    };
    files.filter_map(one).collect()
}

fn epic_lists() -> PathBuf {
    std::env::var_os("ProgramData").map(|d| PathBuf::from(d).join("Epic\\EpicGamesLauncher\\Data\\Manifests")).unwrap_or_default()
}

fn epic(path: &Path, lists: &Path) -> Option<String> {
    epic_list(lists).into_iter().find(|(d, _)| inside(path, d)).map(|x| x.1)
}

/// Where Epic's launcher has installed a game.
pub fn epic_folders(game: &str) -> Vec<PathBuf> {
    epic_list(&epic_lists()).into_iter().filter(|(_, n)| tidy(n) == game).map(|(d, _)| PathBuf::from(d)).collect()
}

pub fn reg_text(root: HKEY, key: &str, value: &str) -> Option<String> {
    let (k, v) = (util::wide(key), util::wide(value));
    let mut buf = [0u16; 1024];
    let mut len = std::mem::size_of_val(&buf) as u32;
    let r = unsafe { RegGetValueW(root, PCWSTR(k.as_ptr()), PCWSTR(v.as_ptr()), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as _), Some(&mut len)) };
    r.is_ok().then(|| String::from_utf16_lossy(&buf[..(len as usize / 2).saturating_sub(1)]))
}

fn reg_keys(root: HKEY, key: &str) -> Vec<String> {
    let k = util::wide(key);
    let mut h = HKEY::default();
    let mut out = Vec::new();
    unsafe {
        if RegOpenKeyExW(root, PCWSTR(k.as_ptr()), None, KEY_READ, &mut h).is_err() {
            return out;
        }
        for i in 0.. {
            let mut name = [0u16; 256];
            let mut n = name.len() as u32;
            if RegEnumKeyExW(h, i, Some(PWSTR(name.as_mut_ptr())), &mut n, None, None, None, None).is_err() {
                break;
            }
            out.push(format!("{key}\\{}", String::from_utf16_lossy(&name[..n as usize])));
        }
        let _ = RegCloseKey(h);
    }
    out
}

fn gog(path: &Path) -> Option<String> {
    let k = reg_keys(HKEY_LOCAL_MACHINE, "SOFTWARE\\WOW6432Node\\GOG.com\\Games").into_iter().find(|k| reg_text(HKEY_LOCAL_MACHINE, k, "path").is_some_and(|p| inside(path, &p)))?;
    reg_text(HKEY_LOCAL_MACHINE, &k, "gameName")
}

/// `C:\XboxGames\<name>\Content\…`
fn xbox(path: &Path) -> Option<String> {
    let mut c = path.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).skip_while(|c| !c.eq_ignore_ascii_case("XboxGames")).skip(1);
    c.next().filter(|n| !n.eq_ignore_ascii_case("GameSave") && c.next().is_some())
}

/// Windows keeps a list of the programs it takes for games.
fn windows_says(path: &str) -> bool {
    let k = "System\\GameConfigStore\\Children";
    reg_keys(HKEY_CURRENT_USER, k).iter().any(|c| reg_text(HKEY_CURRENT_USER, c, "MatchedExeFullPath").is_some_and(|p| p.eq_ignore_ascii_case(path)))
}

// ---------- telling them apart ----------

#[derive(Clone, Debug, PartialEq)]
enum Kind {
    Never,
    Game(String),
    /// Nothing is known about it: only a game while it fills the screen.
    Maybe(String),
}

fn kind(path: &str, exe: &str) -> Kind {
    if never(exe) {
        return Kind::Never;
    }
    if let Some(n) = known(exe) {
        return Kind::Game(n.into());
    }
    let p = Path::new(path);
    if let Some(n) = steam(p).or_else(|| epic(p, &epic_lists())).or_else(|| gog(p)).or_else(|| xbox(p)) {
        return Kind::Game(tidy(&n));
    }
    // "BootstrapPackagedGame" and the like say nothing; the file's name says more.
    let n = apps::friendly_name(path);
    let vague = ["bootstrappackagedgame", "ue4game", "unrealgame", "unityplayer", "game", "client", "launcher", "electron", "application"].contains(&plain(&n).as_str());
    let n = tidy(if vague { p.file_stem().and_then(|s| s.to_str()).unwrap_or(&n).trim_end_matches("-Win64-Shipping") } else { &n });
    match windows_says(path) {
        true => Kind::Game(n),
        false => Kind::Maybe(n),
    }
}

struct Seen {
    from: f64,
    to: f64,
    game: Arc<str>,
    path: Arc<str>,
}

impl Seen {
    /// As what it counts now: the user may have said since then what this program is.
    fn found(&self, said: impl Fn(&str) -> Option<String>) -> Found {
        let mut f = Found { game: self.game.to_string(), path: self.path.to_string() };
        if let Some(g) = said(&f.exe()) {
            f.game = g;
        }
        f
    }
}

#[derive(Default)]
pub struct Games {
    /// What was in front and when, oldest first (in the recorder's time).
    seen: Mutex<VecDeque<Seen>>,
    /// What each program turned out to be, so it's only looked into once.
    kinds: Mutex<HashMap<String, Kind>>,
}

/// A clip's game and the program it was.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub game: String,
    pub path: String,
}

impl Found {
    pub fn exe(&self) -> String {
        Path::new(&self.path).file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default()
    }
}

impl Games {
    fn now(&self, lib: &Library) -> Option<Found> {
        self.playing(lib).map(|p| p.0)
    }

    /// The game in front right now, and its window.
    pub fn playing(&self, lib: &Library) -> Option<(Found, apps::Front)> {
        let f = apps::front()?;
        let g = self.which(&f, lib).filter(|g| !g.is_empty())?;
        Some((Found { game: g, path: f.path.clone() }, f))
    }

    fn which(&self, f: &apps::Front, lib: &Library) -> Option<String> {
        if let Some(g) = lib.program(&f.exe) {
            return Some(g); // the user said what it is; "" = not a game
        }
        if minecraft(&f.exe, &f.title) {
            return Some("Minecraft".into());
        }
        let k = self.kinds.lock().unwrap().get(&f.path).cloned();
        let k = k.unwrap_or_else(|| {
            let k = kind(&f.path, &f.exe);
            self.kinds.lock().unwrap().insert(f.path.clone(), k.clone());
            k
        });
        match k {
            Kind::Game(g) => Some(g),
            Kind::Maybe(g) if f.full && !matches!(f.exe.as_str(), "javaw.exe" | "java.exe") => Some(g),
            _ => None,
        }
    }

    /// Was this game in front around that time? Then it's what the recording shows.
    pub fn shown(&self, lib: &Library, g: &Found, at: f64) -> bool {
        // The user may have given it another name since.
        let same = |game: &str, path: &str| game == g.game || !path.is_empty() && path == g.path;
        (util::qpc_secs() - at < 2.0 && self.now(lib).is_some_and(|f| same(&f.game, &f.path)))
            || self.seen.lock().unwrap().iter().any(|o| same(&o.game, &o.path) && at > o.from - 5.0 && at < o.to + 5.0)
    }

    fn note(&self, f: Option<Found>, from: f64, to: f64) {
        let mut s = self.seen.lock().unwrap();
        while s.front().is_some_and(|o| to - o.to > 9.0 * 3600.0) {
            s.pop_front();
        }
        let Some(f) = f else { return };
        match s.back_mut() {
            Some(l) if *l.game == *f.game && from - l.to < 0.5 => l.to = to,
            _ => s.push_back(Seen { from, to, game: f.game.into(), path: f.path.into() }),
        }
    }

    /// The game that was in front for most of the time between two moments. `said` knows what
    /// the user told about a program ("" = not a game); that counts for the past as well.
    fn during(&self, from: f64, to: f64, said: impl Fn(&str) -> Option<String>) -> Option<Found> {
        let mut sums: Vec<(f64, f64, Found)> = Vec::new(); // how long, until when
        for o in self.seen.lock().unwrap().iter() {
            let t = o.to.min(to) - o.from.max(from);
            if t <= 0.0 {
                continue;
            }
            let f = o.found(&said);
            if f.game.is_empty() {
                continue;
            }
            match sums.iter_mut().find(|(.., x)| x.game == f.game) {
                Some(x) => *x = (x.0 + t, o.to, f),
                None => sums.push((t, o.to, f)),
            }
        }
        // As long as each other: the later one.
        sums.into_iter().max_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1))).map(|x| x.2)
    }

    /// The game a clip that ends now belongs to.
    pub fn of_clip(&self, cfg: &config::Config, lib: &Library, pressed: f64) -> Option<Found> {
        if !cfg.detect_games {
            return None;
        }
        self.note(self.now(lib), pressed - 0.05, pressed);
        self.during(if cfg.clip_seconds == 0 { f64::MIN } else { pressed - cfg.clip_seconds as f64 }, pressed, |exe| lib.program(exe))
    }

    /// The last game seen, the program it was, and how many seconds ago.
    pub fn last(&self, lib: &Library) -> Option<(Found, f64)> {
        let s = self.seen.lock().unwrap();
        s.iter().rev().map(|o| (o.found(|exe| lib.program(exe)), util::qpc_secs() - o.to)).find(|(f, _)| !f.game.is_empty())
    }
}

/// Look every few seconds what's in front. Costs next to nothing.
pub fn watch(app: Arc<App>, proxy: tao::event_loop::EventLoopProxy<crate::UserEvent>) {
    std::thread::spawn(move || {
        let mut last = util::qpc_secs();
        loop {
            std::thread::sleep(Duration::from_secs(4));
            let now = util::qpc_secs();
            let (detect, auto) = {
                let c = app.cfg.lock().unwrap();
                (c.detect_games, c.auto.on)
            };
            if detect || auto {
                let p = app.games.playing(&app.lib);
                if let (true, Some((g, f))) = (auto, &p) {
                    crate::auto::playing(&app, &proxy, g, f);
                }
                app.games.note(p.map(|p| p.0), last.max(now - 8.0), now);
            }
            last = now;
        }
    });
}

/// Which game does a video from somewhere else belong to? Other recorders name their
/// folders and files after it; Rewind writes it into the file.
pub fn guess(file: &Path, note: &str, candidates: &[String]) -> Option<String> {
    if let Some(g) = note.strip_prefix("Game: ").map(tidy).filter(|g| !g.is_empty()) {
        return Some(g);
    }
    let all: Vec<(String, &str)> = candidates.iter().map(|c| c.as_str()).chain(POPULAR).chain(KNOWN.iter().map(|(_, n)| *n)).map(|n| (plain(n), n)).filter(|(p, _)| p.chars().count() > 2).collect();
    for dir in file.ancestors().skip(1).take(2).filter_map(|d| d.file_name()) {
        let d = plain(&dir.to_string_lossy());
        if let Some((_, n)) = all.iter().find(|(p, _)| *p == d) {
            return Some(tidy(n));
        }
    }
    let stem = plain(&file.file_stem()?.to_string_lossy());
    let stem = stem.strip_prefix("medaltv").unwrap_or(&stem);
    all.iter().filter(|(p, _)| p.chars().count() > 5 && stem.starts_with(p.as_str())).max_by_key(|(p, _)| p.len()).map(|(_, n)| tidy(n))
}

// ---------- icons ----------

/// Where a game's icon is kept.
pub fn icon_path(folder: &Path, game: &str) -> PathBuf {
    folder.join(format!("{}.png", plain(game)))
}

/// Keep the program's own icon as the game's, once.
pub fn keep_icon(folder: &Path, f: &Found) {
    let to = icon_path(folder, &f.game);
    if to.exists() || plain(&f.game).is_empty() {
        return;
    }
    let _ = std::fs::create_dir_all(folder);
    if let Some(px) = unsafe { icon(&f.path) } {
        let _ = crate::shot::save_png(&px, ICON as u32, ICON as u32, &to, true);
    }
}

const ICON: i32 = 64;

/// A program's icon, from top to bottom, four bytes (BGRA) for each point.
unsafe fn icon(path: &str) -> Option<Vec<u8>> {
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::UI::WindowsAndMessaging::*;
    let mut file = [0u16; 260];
    let w = util::wide(path);
    file.get_mut(..w.len())?.copy_from_slice(&w);
    let mut icons = [HICON::default(); 1];
    if PrivateExtractIconsW(&file, 0, ICON, ICON, Some(&mut icons), None, 0) == 0 || icons[0].is_invalid() {
        return None;
    }
    let mut info = ICONINFO::default();
    let got = GetIconInfo(icons[0], &mut info);
    let _ = DestroyIcon(icons[0]);
    got.ok()?;
    let read = |bmp: HBITMAP| {
        let mut px = vec![0u8; (ICON * ICON * 4) as usize];
        let mut head = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: ICON, biHeight: -ICON, biPlanes: 1, biBitCount: 32, ..Default::default() },
            ..Default::default()
        };
        let dc = GetDC(None);
        let n = GetDIBits(dc, bmp, 0, ICON as u32, Some(px.as_mut_ptr() as _), &mut head, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        (n == ICON).then_some(px)
    };
    let mut px = read(info.hbmColor);
    if let Some(p) = &mut px {
        // Old icons keep what's see-through in a second picture.
        if p.chunks(4).all(|c| c[3] == 0) {
            let mask = read(info.hbmMask).unwrap_or_default();
            for (c, m) in p.chunks_mut(4).zip(mask.chunks(4)) {
                c[3] = if m[0] == 0 { 255 } else { 0 };
            }
        }
    }
    let _ = DeleteObject(info.hbmColor.into());
    let _ = DeleteObject(info.hbmMask.into());
    px
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(g: &str) -> Option<Found> {
        Some(Found { game: g.into(), path: format!("C:\\{g}.exe") })
    }

    #[test]
    fn names_become_one() {
        for n in ["VALORANT", "Valorant™", "valorant", " Valorant "] {
            assert_eq!(tidy(n), "Valorant");
        }
        assert_eq!(tidy("League of Legends (TM) Client"), "League of Legends");
        assert_eq!(tidy("Grand Theft Auto V Enhanced"), "Grand Theft Auto V");
        assert_eq!(tidy("Rocket League®"), "Rocket League");
        assert_eq!(tidy("Some Indie Game (64-bit)"), "Some Indie Game");
        assert!(wrong("Brave Browser") && wrong("Google Chrome") && !wrong("Brawlhalla"));
    }

    #[test]
    fn launchers_and_browsers_never_count() {
        for e in ["chrome.exe", "steam.exe", "riotclientservices.exe", "leagueclientux.exe", "discord.exe", "obs64.exe"] {
            assert_eq!(kind(&format!("C:\\Program Files\\{e}"), e), Kind::Never, "{e}");
        }
        assert_eq!(kind("D:\\x\\cs2.exe", "cs2.exe"), Kind::Game("Counter-Strike 2".into()));
        assert_eq!(known("fivem_b2944_gtaprocess.exe"), Some("Grand Theft Auto V"));
        assert_eq!(known("cod24-cod.exe"), Some("Call of Duty"));
        assert!(matches!(kind("C:\\Nowhere\\MyTool.exe", "mytool.exe"), Kind::Maybe(_)));
        assert!(minecraft("javaw.exe", "Minecraft 1.21.4 - Multiplayer") && !minecraft("javaw.exe", "Some Java tool") && !minecraft("other.exe", "Minecraft wiki"));
        assert!(KNOWN.iter().all(|(e, _)| !never(e) && *e == e.to_lowercase()) && NEVER.iter().all(|e| *e == e.to_lowercase()));
    }

    #[test]
    fn the_game_with_most_time_wins() {
        let g = Games::default();
        g.note(found("Valorant"), 0.0, 60.0);
        g.note(None, 60.0, 64.0); // looked at something else
        g.note(found("Valorant"), 64.0, 90.0);
        g.note(found("Minecraft"), 90.0, 110.0);
        assert_eq!(g.during(0.0, 120.0, |_| None), found("Valorant"));
        assert_eq!(g.during(80.0, 110.0, |_| None), found("Minecraft"));
        assert_eq!(g.during(60.5, 63.5, |_| None), None);
        assert_eq!(g.during(f64::MIN, 1000.0, |_| None), found("Valorant"));
        g.note(found("Fortnite"), 110.0, 130.0);
        assert_eq!(g.during(90.0, 130.0, |_| None), found("Fortnite")); // equally long: the later one
        // What the user says about a program counts for what was seen before, too.
        let exe = |n: &str| found(n).unwrap().exe();
        let other = |e: &str| (e == exe("Valorant")).then(|| "Team Fortress 2".to_string());
        assert_eq!(g.during(0.0, 130.0, other).unwrap().game, "Team Fortress 2");
        let no_game = |e: &str| (e == exe("Valorant")).then(String::new);
        assert_eq!(g.during(0.0, 105.0, no_game), found("Minecraft"));
        assert_eq!(g.during(0.0, 60.0, no_game), None);
    }

    #[test]
    fn steam_and_epic_know_real_names() {
        let d = std::env::temp_dir().join(format!("rewind-games-{}", util::qpc_hns()));
        let apps = d.join("steamapps");
        std::fs::create_dir_all(apps.join("common\\Half Life Thing\\bin")).unwrap();
        std::fs::write(apps.join("appmanifest_1.acf"), "\"AppState\"\n{\n\t\"appid\"\t\t\"1\"\n\t\"name\"\t\t\"Half-Life: The Thing\"\n\t\"installdir\"\t\t\"Half Life Thing\"\n}").unwrap();
        assert_eq!(steam(&apps.join("common\\Half Life Thing\\bin\\hl.exe")).as_deref(), Some("Half-Life: The Thing"));
        assert_eq!(steam(&apps.join("common\\Unlisted\\x.exe")).as_deref(), Some("Unlisted"));
        assert_eq!(steam(Path::new("C:\\Games\\x.exe")), None);
        std::fs::write(d.join("a.item"), format!("{{\"InstallLocation\": {:?}, \"DisplayName\": \"Rocket League®\"}}", d.join("rl"))).unwrap();
        assert_eq!(epic(&d.join("rl\\Binaries\\Win64\\Some.exe"), &d).as_deref(), Some("Rocket League®"));
        assert_eq!(epic(&d.join("rlx\\Some.exe"), &d), None);
        assert_eq!(xbox(Path::new("C:\\XboxGames\\Forza Horizon 5\\Content\\ForzaHorizon5.exe")).as_deref(), Some("Forza Horizon 5"));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn imported_videos_keep_their_game() {
        let own = vec!["My Custom Game".to_string()];
        let g = |p: &str, note: &str| guess(Path::new(p), note, &own);
        assert_eq!(g("C:\\Videos\\NVIDIA\\Counter-strike 2\\Counter-strike 2 2025.12.23 - 14.05.DVR.mp4", "").as_deref(), Some("Counter-Strike 2"));
        assert_eq!(g("C:\\Medal\\Clips\\VALORANT\\MedalTVVALORANT2025.mp4", "").as_deref(), Some("Valorant"));
        assert_eq!(g("C:\\Captures\\Rocket League 2025-12-23 14-05-12.mp4", "").as_deref(), Some("Rocket League"));
        assert_eq!(g("C:\\x\\MedalTVMyCustomGame20251223.mp4", "").as_deref(), Some("My Custom Game"));
        assert_eq!(g("C:\\x\\holiday.mp4", ""), None);
        assert_eq!(g("C:\\x\\holiday.mp4", "Game: Fortnite").as_deref(), Some("Fortnite"));
        assert_eq!(g("C:\\x\\holiday.mp4", "a normal comment"), None);
    }
}
