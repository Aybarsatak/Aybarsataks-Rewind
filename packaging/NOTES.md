**Rewind can now save highlights by itself.** Open **Supported games** in the menu and switch it on: from then on, a triple kill, a goal or a win becomes a clip without you pressing anything. It's off until you do. Your hotkey works as always.

- **Three kills are one clip.** Moments that belong together go into one clip; in Counter-Strike 2 that's all your kills of a round. No two automatic clips show the same, and nothing is saved twice when you press the hotkey yourself.
- **You choose what counts:** which games, which moments, how many seconds before and after, a pause between clips, and whether a pop-up tells you.
- **Highlights** in the menu has all of them, by game or by what happened. Look through the new ones one after the other: keep, later or delete. Make a highlight reel from the best.
- **Your own words.** Rewind can save a clip when a word appears on the screen, for games that write something of their own, like the ones on Roblox. In a clip, "Clip this by itself" picks the words for you.
- **They don't fill your disk.** Automatic clips may take 10 GB (you can change it). Then the oldest go to the Recycle Bin, but never one you kept, shared, edited or marked as a favorite.
- Nothing is uploaded or shared unless you do it.

**Which games**
| | |
|---|---|
| Work, confirmed with real matches | osu!, Fortnite (the clips come after the match) |
| Use what the game officially tells; tried with simulated matches only | Counter-Strike 2, Dota 2, Rocket League, League of Legends (off by default) |
| Read the game's own log, confirmed with a real one | Minecraft (Java, in English) |
| Read words on the screen, experimental | Valorant, Apex Legends, Call of Duty / Warzone, Overwatch 2, Rainbow Six Siege, Marvel Rivals, PUBG, GTA V, Deadlock, Roblox and every other game |
| Hotkey only | Teamfight Tactics |

Rewind only listens in ways that games allow. It never reads a game's memory and puts nothing into it. **Supported games** shows for each one what it recognizes and what it can't.

**Recording**
- When a protected video (Netflix, for example) or a game in exclusive full screen interrupts the recording, Rewind goes on within a second or so of Windows letting it, and puts the clip together without losing quality. Before, seconds could be missing and the clip was compressed again.
- Protected videos stay black in clips. Windows does that in every recorder, and Rewind says so on such a clip now.
- **Spotify's Exclusive Mode:** while a program has your speakers to itself, saving a clip made Rewind keep a processor core busy until that program let go. Fixed. Windows lets nobody record such a program's sound, so Rewind now says so, in the menu and on the clip. To hear Spotify in clips, turn it off in Spotify under Settings, Playback.
- An app that was started by another one, like a game by Steam, could be twice as loud in clips. Fixed.
- If recording fails, Rewind says why and what helps.

**Also new**
- The editor shows small bolts where something happened. Click one to jump there.
- GitHub builds and tests every version from now on, and you can check that a file was really made from this code: `gh attestation verify <file> -R Aybarsatak/Aybarsataks-Rewind`

**Install:** Rewind 3 and 4 offer this update by themselves. Otherwise download the setup below and run it over your old version; your clips, edits and settings stay. Windows may show "Windows protected your PC", because Rewind has no certificate yet: click **More info**, then **Run anyway**. The zip is the version without an installer.
