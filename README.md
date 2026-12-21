AYBARSATAK'S REWIND: lightweight instant-replay clipper for Windows
====================================================================

Records your screen in the background and saves the last few minutes when you press a key,
like Medal or ShadowPlay, but small: about 25 MB of RAM in the tray plus FFmpeg doing the
recording on your graphics card.

Install (easiest)
  1. Download Aybarsataks-Rewind-Setup-2.1.0.exe from the Releases page and run it.
     Windows may say "Windows protected your PC" because the app isn't signed:
     click "More info", then "Run anyway". No admin rights needed.
  2. It adds Rewind to the Start menu and the desktop, and starts it with Windows
     (both can be unticked during setup).
  3. Rewind records in the background (red-dot icon in the tray). Press F8 to save a clip.

No-install version
  Download the zip instead, unzip it anywhere and double-click Rewind.exe (keep ffmpeg.exe
  next to it). It also starts with Windows unless you turn that off in Settings.

Removing it
  Settings > Remove from this PC > "Delete everything...", then confirm. That removes the
  program, its shortcuts, settings, sign-ins and start-with-Windows. Your clips stay unless
  you tick "Also move all my clips to the Recycle Bin". Uninstalling from Windows' own
  Settings > Apps works too (it keeps your clips).

Needs
  - Windows 10 (version 2004 or newer) or Windows 11, 64-bit
  - Microsoft Edge WebView2 (already part of Windows 11 and up-to-date Windows 10)
  - Any graphics card: NVIDIA (NVENC), AMD (AMF) or Intel (Quick Sync) records on the GPU.
    Without one of those, Rewind records on the CPU, which works but is much heavier.

Using it
Save clip:  press F8 (changeable). You get the last 2 minutes by default, saved to Videos\Clips.
            A short sound plays when the clip is saved.
Tracks:     every clip has "PC audio" (everything), "Microphone", and one track per app that
            made sound (Discord, Brave, the game...), whichever monitor or output device it uses.
Library:    click the tray icon, or run Rewind.exe again. Clips are grouped by game (the
            fullscreen app when you saved) and by your own categories (+ in the sidebar,
            then drag clips onto one, or use the Category menu).
Edit:       click a clip. Split (S), cut, trim edges, mute or turn up each audio track, fade
            in/out, and add pictures, text and sounds on the timeline. Edits save
            automatically and never change the original file.
Share:      select clips and click Upload. Rewind renders your edits, uploads to Medal or
            Streamable (sign in once in Settings) and copies the link. "Just export a file"
            writes the edited clip to Videos\Clips\Exports instead.
Quit:       right-click the tray icon, then "Quit Rewind".

Settings (the gear button)
  Clip length    15 s to 5 min, or Full session (everything since Rewind started, up to 1-8 h)
  Frame rate     30 or 60 fps
  Quality        Best / High / Balanced / Small
  Monitor        which screen is recorded (sound comes from every app on every monitor)
  Video encoder  Auto (tries your card's encoder first), or NVIDIA / AMD / Intel / CPU
  Hotkey         click it, then press the key or combination
  Clip sound     on/off, volume, or your own sound file
  Upload         Medal or Streamable, automatic upload of new clips, copy link when done
  Start Rewind with Windows (on by default, starts hidden in the tray)
  Delete everything (two steps: the button, then "Yes, delete everything")

Notes
- Rewind reserves its hotkey while running, so games won't see that key.
- The replay buffer is kept on disk (constantly overwritten), not in RAM.
- Settings and the clip library are in %LOCALAPPDATA%\Rewind.
- Medal has no official upload API: Rewind uploads the way Medal's own app does, which can
  break when Medal changes things. Use it at your own risk. Sign-in keys and the Streamable
  password are kept in Windows Credential Manager ("Rewind/Medal", "Rewind/Streamable").
- By default Windows lowers other apps' sound by 80% while a call app (Discord in a voice
  channel, for example) uses the mic. Clips record what you hear, so they get quieter too.
  To turn that off: Sound settings > More sound settings > Communications > "Do nothing".

Building from source
  Rust (stable, MSVC) and an FFmpeg build with ddagrab, NVENC/AMF/QSV and libx264
  (e.g. the gyan.dev "full" build) next to the exe or on PATH:
      cargo build --release

License
  Aybarsatak's Rewind is released under the MIT License (see LICENSE).
  ffmpeg.exe in the release is the FFmpeg "full" build from www.gyan.dev, licensed under the
  GPL v3 (see FFmpeg-LICENSE.txt and FFmpeg-SOURCE.txt). Rewind runs it as a separate program.
