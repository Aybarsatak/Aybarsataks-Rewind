# Aybarsatak's Rewind

A small instant-replay clipper for Windows. It records your screen in the background and saves the
last few minutes when you press a key, like Medal or ShadowPlay, but light: about 10 MB of RAM for
Rewind itself in the tray, plus about 60 MB for FFmpeg, which records on your graphics card. If you
want, it also saves highlights by itself, like a triple kill or a win. Sign in to your Medal account,
and your friends, their clips and your messages are in the same window.

**[Download the latest version](https://github.com/Aybarsatak/Aybarsataks-Rewind/releases/latest)**

![The clip library](assets/screenshots/library.png)

![Highlights that saved themselves](assets/screenshots/highlights.png)

![The games Rewind can clip by itself](assets/screenshots/supported-games.png)

![The latest clips of your friends](assets/screenshots/home.png)

![Messages, with clips that play right there](assets/screenshots/messages.png)

![A clip with its sound sliders and tagged friends](assets/screenshots/clip.png)

![The editor](assets/screenshots/editor.png)

## Install

1. Download `Aybarsataks-Rewind-Setup-4.1.0.exe` from the Releases page and run it. Windows may say
   "Windows protected your PC" because the app has no paid certificate: click **More info**, then
   **Run anyway**. No admin rights needed.
2. It adds Rewind to the Start menu and the desktop and starts it with Windows (you can untick the
   desktop shortcut and starting with Windows).
3. Press **F8** to save a clip. Click the tray icon to open the window.

No installer? Get the zip, unzip it anywhere and open `Rewind.exe` (keep `ffmpeg.exe` next to it).

Rewind tells you with a pop-up when a new version is out. Installing stays your choice: open
Settings → Updates and click the button. Only files signed with the developer's key are installed. You
can turn the check off.

## What it does

**Recording**
- 15 seconds to 5 minutes, or the whole session. 30 or 60 fps. 480p, 720p, 1080p or 1440p (never
  bigger than your screen, so nothing is blown up).
- One monitor, or two at once: one key press saves "Clip 1 - Monitor 1" and "Clip 1 - Monitor 2",
  in step with each other.
- Separate sound tracks: everything, your microphone, and one for each app.
- The clip sound plays the moment you press the key, and a small pop-up says what was saved:
  "Rewind clipped your last 5 minutes". It never ends up in your clips, and you can turn it off.
- When something interrupts the recording, like a game that switches to exclusive full screen or a
  protected video, Rewind goes on by itself, and one clip still covers both sides of the gap.

**Highlights that save themselves** (off until you switch them on)
- A clip when something happens in your game. [Which games, and what they tell](#which-games-save-highlights)
- Moments close to each other go into one clip, and nothing is saved twice. Your hotkey works as always.
- For every game: which moments count, how many seconds before and after, your own words. For all of
  them: a pause between clips, pop-ups, and how much space they may take (10 GB unless you change it).
- Look through the new ones one after the other and keep or delete them, filter them by what
  happened, jump to each moment, or make a highlight reel. They stay on your PC until you share them.

**Library**
- New clips are filed under the game you were playing: many are known by name, and so is whatever
  Steam, Epic, GOG or Xbox installed. Launchers, browsers and video players never count. You can
  correct it, add your own games, or switch it off.
- Clips by game, day or your own categories, favorites, search, grid or list. Import videos from
  other recorders, too.
- Open a clip to change how loud each sound is (microphone, game, Discord...) while you watch it. No
  editor needed, and uploads use what you set.
- Screenshots with a button (or a hotkey, if you choose one), in their own folder.
- Old clips can be packed into ZIP files after 3, 6 or 9 months without use, and restored with one
  click. Off unless you turn it on.

**Editor**
- A full page with a timeline: several clips, videos, GIFs, pictures, text and sounds.
- Cut, trim, reorder, change speed, fade, set the volume of every track, undo and redo.
- Your original clips are never changed.

**Sharing**
- Medal, Streamable or YouTube, with real progress and a Cancel that stops the upload at once.
- The link is copied for you when it's done.
- Send clips straight to friends, and tag who's in them.

**Friends**, with your own Medal account
- Home: your friends' clips, newest or most liked first, for every game or just one. Play, like and
  comment on them, answer comments, and hide clips you don't want to see.
- Friends: find people, send, accept, decline and cancel requests, see who's online and what they
  play. Remove, block and report.
- Messages: chats and groups in real time, with clips that play right there.
- Notifications for requests, messages, comments, answers, likes and tags. You choose which ones pop
  up, and none of them do while you're in a full-screen game.
- Clips I'm in: every clip somebody tagged you in. Take yourself out of any of them, and choose who
  can tag or message you.
- Profiles with clips, games and friends. Change your own name, picture and text.
- Everything lives on Medal, so your friends don't need Rewind. Pages load only while you look at
  them, and one switch turns all of it off.

**Extra clip settings** (in Settings, each with its own switch)
- Find the loud moments of a clip, and turn the best seconds of several clips into a highlight reel.
- Copy a clip for Discord at a size it accepts, or make a GIF.
- Mark a moment with a key, and find it again in the next clip.
- What you recorded a year ago today, names in pop-ups hidden for streamers, a note when a friend
  starts playing, suggestions for who to tag, and a few more.

**Look**
- Dark, light, midnight, or your own colors, saved as themes. Menu side, spacing, corners, clip
  size and text size are up to you.

## Which games save highlights

Rewind only uses what a game offers to other programs or writes into its own files, and otherwise the
picture it records anyway. It never reads a game's memory, puts nothing into it and doesn't get
between a game and its anti-cheat. **Supported games** in the menu shows the state of each game, what
it recognizes and what it can't.

| Game | What saves a clip | How Rewind knows |
|---|---|---|
| osu! | high rank, full combo, SS, any passed map | the replay the game saves |
| Fortnite | eliminations, several in a row, knockdowns, Victory Royale | the replay the game saves, so the clips come after the match |
| Minecraft (Java, English) | advancements, challenges, player kills, deaths | the game's log file |
| Counter-Strike 2 | kills, headshots, multi-kills, aces, bombs your team defused, rounds, MVP, wins | Valve's Game State Integration |
| Dota 2 | kills, multi-kills, rampage, Aegis, wins | Valve's Game State Integration |
| Rocket League | goals, assists, saves, epic saves, overtime goals, hat tricks, wins | Psyonix's Stats API |
| League of Legends (off by default) | kills, multi-kills, pentakill, first blood, stolen baron or dragon, wins | Riot's Live Client Data |
| Valorant, Apex Legends, Call of Duty / Warzone, Overwatch 2, Rainbow Six Siege, Marvel Rivals, PUBG, GTA V, Deadlock, Roblox and any other game (off by default) | what the game writes in big words: ace, clutch, squad wipe, victory... | reading words in the picture, about once a second. Experimental |
| Teamfight Tactics | nothing, only your hotkey | it tells nobody |

osu!, Fortnite and Minecraft were checked with real matches or files. The others were tested with
simulated ones, so they're marked as experimental until your game has really told Rewind something.

## Needs

- Windows 10 (version 2004 or newer) or Windows 11, 64-bit
- Microsoft Edge WebView2 (already part of Windows 11 and up-to-date Windows 10)
- Any graphics card. NVIDIA (NVENC), AMD (AMF) and Intel (Quick Sync) record on the GPU; without one
  of those, the processor does it, which works but is much heavier.

Tested on an NVIDIA RTX 3060. Comments and messages are confirmed with a real Medal account; the rest
of the friends part was tested against a stand-in for Medal. Settings → Friends and privacy → "What works
with your account" tries everything once and only reads. Not confirmed in real use yet: AMD and Intel
cards, and YouTube with a real Google account. Please
[open an issue](https://github.com/Aybarsatak/Aybarsataks-Rewind/issues) if something looks wrong.

## Good to know

- **Medal** has no official way for other apps to upload, comment, chat or show friends. Rewind does
  it the way Medal's own app does, with your own account. That can break when Medal changes something,
  and it's at your own risk.
- A friend request on Medal means that you follow somebody. You're friends once they follow you back.
- Medal has no clips that only friends can see. Choose "Only with the link" and send them the clip.
- Highlights: for Counter-Strike 2 and Dota 2, Rewind puts one small file into the game's settings
  folder, and for Rocket League it switches on the Stats API in the game's settings. Both are undone when
  you switch the game off in Rewind. Dota 2 also needs `-gamestateintegration` in its launch options.
- Reading words takes about 30 MB of RAM and well under 1 % of a processor, and only while such a game
  is running and switched on.
- **Protected videos** (Netflix and others) stay black in clips. Windows does that in every recorder, and
  Rewind doesn't work around it. Everything else on the screen is recorded, and so is the sound.
- **Spotify's "Exclusive Mode"** (some other players have it too) takes a sound device for one program
  alone. Then other programs can't play there, and nobody can record what does. Rewind tells you when
  that's the case. To hear it in clips, turn it off: in Spotify under Settings → Playback.
- **YouTube** needs a free Google "client ID" of your own, because Google gives each one a daily
  upload limit. Settings → Sharing and accounts explains the steps. Until Google has reviewed a
  client ID, YouTube may keep its uploads private.
- Sign-ins are kept in Windows Credential Manager, never in a file. Your Medal password isn't kept.
- The Feedback form sends an email through [FormSubmit](https://formsubmit.co), an outside service, or
  opens a GitHub issue, whichever you pick.
- Rewind reserves its hotkey while it runs, so games don't see that key.
- If you use HDR in Windows, turn it off while recording. Rewind records normal (SDR) colors, so clips of
  an HDR screen can look too bright.
- The pop-up can't show on top of games in exclusive full screen. Borderless full screen works.
- The replay buffer is on disk and constantly overwritten, not in RAM.
- The window takes about 90 MB of RAM while it's open, more while a video plays, and gives all of it back
  when you close it. Recording goes on without it.
- Settings and the clip library are in `%LOCALAPPDATA%\Rewind`, clips in `Videos\Clips`.
- By default Windows lowers other apps' sound while a call app uses the microphone, and clips record
  what you hear. To stop that: Sound settings → More sound settings → Communications → Do nothing.

## Remove it

Settings → General → **Delete everything**, then confirm. That removes the program, its shortcuts,
settings, sign-ins and start with Windows. Your clips stay unless you tick the box for them.
Uninstalling from Windows' own Settings → Apps works too, and keeps your clips.

## Build it yourself

Rust (stable, MSVC), and an FFmpeg build with ddagrab, zscale, NVENC/AMF/QSV, libx264 and libx265
(for example the gyan.dev "full" build) next to the exe or on PATH:

```
cargo build --release
cargo test --release
```

`packaging\build.ps1` makes the setup and the ZIP file as well (it needs [Inno Setup 6](https://jrsoftware.org/isinfo.php)
and fetches the right FFmpeg). GitHub does the same for every version tag, see
[`release.yml`](.github/workflows/release.yml). How the files get signed is in [docs/SIGNING.md](docs/SIGNING.md).

New games for highlights go into [`assets/games.json`](assets/games.json): what the game is called, what
can happen in it, and which words it writes on the screen for that.

## License

Aybarsatak's Rewind is released under the MIT License (see `LICENSE`). The `ffmpeg.exe` in the
release is the FFmpeg "full" build from www.gyan.dev, licensed under the GPL v3 (see
`FFmpeg-LICENSE.txt` and `FFmpeg-SOURCE.txt`). Rewind runs it as a separate program.
