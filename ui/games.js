// Games: their pictures, the page with all of them, and filing clips under one.
'use strict';
let games = [], programs = {}; // from the library: [{name, icon, own}], and what the user said about programs
const POPULAR = ['Counter-Strike 2', 'Valorant', 'Fortnite', 'Minecraft', 'Grand Theft Auto V', 'League of Legends', 'Rocket League', 'Apex Legends', 'Call of Duty', 'Other'];
const plainName = n => n.toLowerCase().replace(/[^\p{L}\p{N}]/gu, '');
/** Medal's pictures for games whose own icon isn't here, by plain name ('' = it has none). */
const art = (() => { try { return JSON.parse(localStorage.gameArt || '{}'); } catch { return {}; } })();
/** A game's icon; its first letters while there is none. */
function gamePic(name, cls = '') {
  const own = games.find(g => g.name === name)?.icon, src = own ? '/' + own : signedIn() ? art[plainName(name)] : '', h = [...plainName(name)].reduce((a, c) => (a * 31 + c.codePointAt(0)) % 360, 7);
  return `<span class="gp ${cls}" style="--h:${h}" aria-hidden="true">${esc(name.split(/[\s\-:]+/).filter(Boolean).slice(0, 2).map(w => [...w][0]).join('').toUpperCase())}${src ? `<img src="${esc(src)}" alt="" loading="lazy">` : ''}</span>`;
}
const gameClips = g => clips.filter(c => c.game === g);
/** Every game with how many clips it has, the most used first. */
const gameList = () => games.map(g => { const l = gameClips(g.name); return {...g, n: l.length, at: Math.max(0, ...l.map(c => c.modified))}; }).sort((a, b) => b.n - a.n || a.name.localeCompare(b.name));
let artBusy = false;
/** Ask Medal for the pictures of games without one: once for each, one after the other. */
async function findArt(names) {
  if (artBusy || !signedIn()) return; artBusy = true;
  try {
    for (const n of names) {
      const k = plainName(n); if (k in art || games.find(g => g.name === n)?.icon) continue;
      const hit = (await medal('findGame', {q: n})).find(g => plainName(g.name) === k); art[k] = hit?.icon || hit?.picture || ''; localStorage.gameArt = JSON.stringify(art); if (view === 'games') gamesPaint();
    }
  } catch { /* Medal isn't there: letters do */ } artBusy = false;
}

// ---------- the page ----------
PAGES.games = {
  open(arg, y) {
    pg.innerHTML = `<div class="top">${backButton()}<h1>Games</h1><span class="count" id="gmCount"></span><button data-gm="set" title="How games are recognized" aria-label="How games are recognized" class="sq plain">${icon('gear')}</button><button class="primary" data-gm="add">${icon('plus')}Add a game</button></div><div class="scroll gms"></div>`;
    gamesPaint(); pg.querySelector('.scroll').scrollTop = y; findArt([...games.map(g => g.name), ...POPULAR.filter(n => n !== 'Other')]);
  }
};
function gamesPaint() {
  const box = pg.querySelector('.gms'); if (!box) return; const l = gameList(), none = clips.filter(c => !c.game).length, y = box.scrollTop, rest = POPULAR.filter(p => !games.some(g => g.name === p));
  const tile = (name, sub, cls = '', more = true) => `<div class="gt ${cls}" data-game="${esc(name)}" role="button" tabindex="0">${gamePic(name, 'big')}<div class="grow"><b class="cut">${esc(name)}</b><small class="cut">${sub}</small></div>${more ? `<button class="plain sq sm" data-gm="more" aria-label="More about ${esc(name)}">${icon('dots')}</button>` : ''}</div>`;
  pg.querySelector('#gmCount').textContent = l.length || '';
  box.innerHTML = (l.length ? `<div class="gts">${l.map(g => tile(g.name, g.n ? `${plural(g.n, 'clip')}, last ${dayName(g.at).replace(/^(Today|Yesterday)$/, d => d.toLowerCase())}` : 'No clips yet')).join('')}${none ? `<div class="gt" data-nogame role="button" tabindex="0"><span class="gp big">${icon('monitor')}</span><div class="grow"><b>Without a game</b><small>${plural(none, 'clip')}</small></div></div>` : ''}</div>`
      : `<div class="empty" style="margin-bottom:28px"><h2>No games yet</h2>Rewind sees which game you play and files new clips under it. You can also add games and sort clips into them yourself.</div>`)
    + (rest.length ? `<h2 class="gh" style="margin-top:28px">Popular games</h2><div class="gts">${rest.map(n => tile(n, n === 'Other' ? 'For everything else' : 'Click to add it', 'idle', false)).join('')}</div>` : '');
  box.scrollTop = y;
}
const showGame = g => { filter = {kind: 'game', value: g}; picked.clear(); go('library'); $('#clips').scrollTop = 0; };
pg.addEventListener('click', async e => {
  if (view !== 'games') return; const b = e.target.closest('[data-gm]'), t = e.target.closest('.gt'), g = t?.dataset.game;
  if (b?.dataset.gm === 'add') return newGame(); if (b?.dataset.gm === 'set') { show('settings'); return goSection('recording'); }
  if (b?.dataset.gm === 'more') return gameTileMenu(b, g);
  if (!t) return; if ('nogame' in t.dataset) { filter = {kind: 'nogame'}; picked.clear(); return go('library'); }
  if (t.classList.contains('idle')) { await call('addGame', {game: g}).catch(fail); return refresh(); } showGame(g);
});
pg.addEventListener('keydown', e => { if (view === 'games' && e.key === 'Enter' && e.target.classList.contains('gt')) e.target.click(); });
pg.addEventListener('contextmenu', e => { const t = view === 'games' && e.target.closest('.gt:not(.idle)[data-game]'); if (t) gameTileMenu(e, t.dataset.game); });
function gameTileMenu(at, g) {
  const n = gameClips(g).length;
  menu(at, [n && {text: 'Show its clips', icon: 'clips', run: () => showGame(g)}, signedIn() && {text: "Friends' clips of it", icon: 'friends', run: () => friendsGame(g)}, {text: 'Rename', icon: 'edit', run: () => renameGame(g)}, {text: 'Choose a picture', icon: 'image', run: async () => { try { if (await call('gameIcon', {game: g})) refresh(); } catch (e) { fail(e); } }}, '-',
    {text: n ? 'Remove (clips stay)' : 'Remove', icon: 'trash', bad: true, run: () => removeGame(g)}]);
}
async function newGame() { const v = await askText('Add a game', 'Name', '', 'Add'); if (v) try { await call('addGame', {game: v}); await refresh(); return true; } catch (e) { fail(e); } }
async function renameGame(g) {
  const v = await askText('Rename game', 'Name', g); if (!v || v === g) return;
  try { await call('renameGame', {old: g, new: v}); if (filter.kind === 'game' && filter.value === g) filter = {kind: 'game', value: v}; await refresh(); } catch (e) { fail(e); }
}
async function removeGame(g) {
  const l = gameClips(g), exe = [...new Set(l.map(c => c.exe).filter(Boolean))];
  const v = l.length ? await dialog({title: `Remove ${g}?`, ok: 'Remove', bad: true, html: `<p>${plural(l.length, 'clip')} ${l.length === 1 ? 'stays' : 'stay'} in your library, without a game.</p>${exe.length ? `<label class="c"><input type="checkbox" data-f="never">It isn't a game: don't recognize ${esc(exe.join(' and '))} as one again</label>` : ''}`}) : {};
  if (v) try { await call('removeGame', {game: g, never: !!v.never}); refresh(); } catch (e) { fail(e); }
}
/** The feed, only with this game. */
async function friendsGame(g) { try { const hit = (await medal('findGame', {q: g})).find(x => plainName(x.name) === plainName(g)); hit ? go('home', {game: hit}) : say(`Medal doesn't know ${g}`, 'bad'); } catch (e) { fail(e); } }

// ---------- filing clips under a game ----------
/** Let the user pick the game of some clips. */
async function pickGame(names) {
  const l = names.map(clip).filter(Boolean), now = l.length && l.every(c => c.game === l[0].game) ? l[0].game || '' : null, exe = [...new Set(l.map(c => c.exe).filter(Boolean))];
  const known = [...gameList().map(g => [g.name, g.n ? plural(g.n, 'clip') : '']), ...POPULAR.filter(p => !games.some(g => g.name === p)).map(p => [p, ''])];
  const v = await dialog({title: names.length > 1 ? `Which game are these ${names.length} clips of?` : 'Which game is this?', ok: 'Close', cancel: null, html: `<input type="text" class="tagfind" placeholder="Search, or type a new name" aria-label="Game" maxlength="60" spellcheck="false"><div class="taglist"></div>${exe.length ? `<label class="c" style="margin:14px 0 0"><input type="checkbox" data-f="always">Do the same with new clips from ${esc(exe.join(' and '))}</label>` : ''}`,
    ready: (f, end) => {
      const q = f.querySelector('.tagfind'), box = f.querySelector('.taglist');
      const draw = () => {
        const t = q.value.trim(), p = plainName(t), hits = known.filter(([n]) => plainName(n).includes(p)), row = (n, pic, text, sub) => `<button type="button" class="fr here" data-g="${esc(n)}">${pic}<span class="grow"><b class="cut">${text}</b>${sub ? `<small>${sub}</small>` : ''}</span>${n === now ? icon('check', 'ck') : ''}</button>`;
        box.innerHTML = hits.map(([n, sub]) => row(n, gamePic(n), esc(n), sub)).join('') + (p && !known.some(([n]) => plainName(n) === p) ? row(t, `<span class="gp">${icon('plus')}</span>`, `Add “${esc(t)}”`, '') : '') + (!t ? row('', `<span class="gp">${icon('x')}</span>`, 'No game', 'The desktop, a video or something else') : '');
      };
      q.oninput = draw; q.onkeydown = e => { if (e.key === 'Enter') { e.preventDefault(); box.querySelector('button')?.click(); } };
      box.onclick = e => { const b = e.target.closest('button'); if (b) end({game: b.dataset.g, always: !!f.querySelector('[data-f=always]')?.checked}); }; draw();
    }});
  if (v && 'game' in v) setGame(names, v.game, v.always);
}
async function setGame(names, game, always = false) {
  try { await call('setGame', {names, game, always}); await refresh(); say(!game ? 'Filed under no game' : `Filed under ${clip(names[0])?.game || game}`); } catch (e) { fail(e); }
}

// ---------- settings ----------
function gameRows(c) {
  const l = Object.entries(programs);
  return row('Recognize games', 'New clips are filed under the game that was in front for most of their time. Launchers, browsers and chat programs never count. You can always change a clip\'s game yourself.', sw('detect_games', c.detect_games, 'Recognize games'))
    + (c.detect_games ? row('Last game seen', '<span id="gmSeen">Looking</span>', `<button data-v0="games">${icon('game')}All games</button>`, 'sub2') : '')
    + (l.length ? row('What you told Rewind', 'Programs you corrected by hand', `<div class="tagged" style="justify-content:flex-end;max-width:440px">${l.map(([exe, g]) => `<span class="chip">${esc(exe)}: ${g ? esc(g) : 'not a game'}<button data-forget="${esc(exe)}" title="Forget this" aria-label="Forget this">${icon('x')}</button></span>`).join('')}</div>`, 'sub2') : '');
}
async function gameSeen() {
  const e = $('#gmSeen'); if (!e) return; const s = await call('gameSeen').catch(() => null);
  if ($('#gmSeen')) $('#gmSeen').textContent = s ? `${s.game} (${s.exe}), ${s.ago < 60 ? 'just now' : ago(Date.now() - s.ago * 1000)}` : 'None since Rewind started';
}
