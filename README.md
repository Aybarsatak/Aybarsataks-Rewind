REWIND: lightweight instant-replay clipper
==========================================

Start:      double-click Rewind.exe. It records in the background (red-dot icon in the tray).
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
  Clip length   15 s to 5 min, or Full session (everything since Rewind started, up to 1-8 h)
  Frame rate    30 or 60 fps
  Quality       Best / High / Balanced / Small
  Monitor       which screen is recorded (sound comes from every app on every monitor)
  Hotkey        click it, then press the key or combination
  Clip sound    on/off, volume, or your own sound file
  Upload        Medal or Streamable, automatic upload of new clips, copy link when done
  Start Rewind with Windows

Notes
- ffmpeg.exe must stay next to Rewind.exe (it does the GPU capture and encoding).
- Rewind reserves its hotkey while running, so games won't see that key.
- The replay buffer is kept on disk (constantly overwritten), not in RAM.
- Medal has no official upload API: Rewind uploads the way Medal's own app does, which can
  break when Medal changes things. Sign-in keys and the Streamable password are kept in
  Windows Credential Manager (entries "Rewind/Medal" and "Rewind/Streamable").
- By default Windows lowers other apps' sound by 80% while a call app (Discord in a voice
  channel, for example) uses the mic. Clips record what you hear, so they get quieter too.
  To turn that off: Sound settings > More sound settings > Communications > "Do nothing".
