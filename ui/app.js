// The library: clips, the clip page, screenshots, projects, archive, uploads.
'use strict';
const $ = s => document.querySelector(s), $$ = s => [...document.querySelectorAll(s)];
const enc = encodeURIComponent, clamp = (v, a, b) => Math.min(Math.max(v, a), b);
const esc = s => String(s ?? '').replace(/[&<>"']/g, c => ({'&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;'}[c]));
const plural = (n, w) => `${n} ${w}${n === 1 ? '' : 's'}`;

// ---------- talking to Rewind ----------
const pending = new Map(), progressOf = new Map(); let nextId = 1;
/** Run a command in Rewind. `onProgress` gets 0-1 during long ones. */
function call(cmd, args = {}, onProgress) {
  return new Promise((res, rej) => {
    const id = nextId++;
    pending.set(id, {res, rej});
    if (onProgress) { args = {...args, op: 'o' + id}; progressOf.set('o' + id, onProgress); }
    window.ipc.postMessage(JSON.stringify({id, cmd, args}));
  });
}
window.__reply = (id, ok, data) => {
  const p = pending.get(id); if (!p) return;
  pending.delete(id); progressOf.delete('o' + id);
  ok ? p.res(data) : p.rej(new Error(data));
};
window.__event = (type, d) => {
  switch (type) {
    case 'saving': say('Saving the clip', '', 0); break;
    case 'clipSaved': say(d); refresh(); break;
    case 'goto': goTo(d); break;
    case 'error': say(d, 'bad', 7000); break;
    case 'library': refresh(); break;
    case 'shot': say(d.length > 1 ? `${d.length} screenshots saved` : 'Screenshot saved'); if (view === 'shots') loadShots(); break;
    case 'jobs': setJobs(d); break;
    case 'progress': { const f = progressOf.get(d.op); if (f) f(d.p); break; }
    case 'settings': loadSettings(); pollStatus(); break;
    case 'update': setUpdate(d); break;
    case 'chat': chatEvent(d); break;
    case 'inbox': inboxEvent(d); break;
    case 'note': note(d); break;
    case 'marked': say('Moment marked. Your next clip shows where it is'); break;
  }
};
// A picture that can't be loaded disappears, so what's under it (a letter, a color) shows.
document.addEventListener('error', e => { if (e.target.tagName === 'IMG') e.target.remove(); }, true);
const fail = e => say(e.message || String(e), 'bad', 7000);

let msgTimer;
function say(text, kind = '', ms = 3200) {
  const m = $('#msg'); m.textContent = text; m.className = 'show ' + kind;
  clearTimeout(msgTimer); if (ms) msgTimer = setTimeout(() => m.className = '', ms);
}

let noteTimer;
/** News that arrives while Rewind is in front: a pop-up inside the window. */
function note(d) {
  const n = $('#note'), shut = () => n.classList.remove('show'); n.innerHTML = `<b class="cut">${esc(d.title)}</b><span>${esc(d.text)}</span>`; n.classList.add('show');
  n.onclick = () => { shut(); goTo(d.goto); }; clearTimeout(noteTimer); noteTimer = setTimeout(shut, 6000);
}

// ---------- text ----------
const clock = s => { s = Math.round(s || 0); const h = Math.floor(s / 3600), m = Math.floor(s / 60) % 60; return (h ? h + ':' + String(m).padStart(2, '0') : m) + ':' + String(s % 60).padStart(2, '0'); };
const size = b => b >= 1e9 ? (b / 1e9).toFixed(b >= 1e10 ? 0 : 1) + ' GB' : b >= 1e6 ? (b / 1e6).toFixed(0) + ' MB' : Math.max(1, Math.round(b / 1e3)) + ' KB';
const when = ms => new Date(ms).toLocaleString([], {month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit'});
const bare = n => n.replace(/\.mp4$/i, '');
const SITES = {medal: 'Medal', streamable: 'Streamable', youtube: 'YouTube', export: 'a file', library: 'your library', none: 'a file', discord: 'Discord', gif: 'a GIF'};
const dayName = ms => {
  const d = new Date(ms), t = new Date(), days = Math.round((new Date(t.getFullYear(), t.getMonth(), t.getDate()) - new Date(d.getFullYear(), d.getMonth(), d.getDate())) / 864e5);
  return days <= 0 ? 'Today' : days === 1 ? 'Yesterday' : days < 7 ? d.toLocaleDateString([], {weekday: 'long'}) : d.toLocaleDateString([], {month: 'long', day: 'numeric', year: d.getFullYear() === t.getFullYear() ? undefined : 'numeric'});
};
const full = ms => ms ? new Date(ms).toLocaleString([], {dateStyle: 'medium', timeStyle: 'short'}) : '';
/** How long ago something was, in few words. */
const ago = ms => {
  if (!ms) return ''; const s = (Date.now() - ms) / 1000, d = new Date(ms);
  return s < 60 ? 'just now' : s < 3600 ? `${Math.floor(s / 60)} min ago` : s < 86400 ? `${Math.floor(s / 3600)} h ago` : s < 604800 ? `${plural(Math.floor(s / 86400), 'day')} ago`
    : d.toLocaleDateString([], {month: 'short', day: 'numeric', year: d.getFullYear() === new Date().getFullYear() ? undefined : 'numeric'});
};
const since = ms => ms ? `<time title="${esc(full(ms))}">${ago(ms)}</time>` : '';
const short = n => { const t = (v, u) => (v < 10 ? v.toFixed(1).replace('.0', '') : Math.floor(v)) + u; return n >= 1e6 ? t(n / 1e6, 'M') : n >= 1e3 ? t(n / 1e3, 'K') : String(n || 0); };
const lines = c => { const s = Math.min(c.width, c.height); return s ? s + 'p' : ''; };

// ---------- menus and dialogs ----------
let menuEl = null;
function closeMenu() { if (menuEl) { menuEl.remove(); menuEl = null; } }
/** items: {text, icon, on, bad, run} | {label} | '-' ; `at` is a button or a mouse event. */
function menu(at, items) {
  closeMenu();
  const m = menuEl = document.createElement('div'); m.className = 'menu'; m.setAttribute('role', 'menu');
  m.innerHTML = items.filter(Boolean).map((it, i) => it === '-' ? '<hr>' : it.label ? `<div class="lb">${esc(it.label)}</div>`
    : `<button role="menuitem" class="${it.bad ? 'bad' : ''}" data-i="${i}">${it.on !== undefined ? icon(it.on ? 'check' : '', 'ck') : it.icon ? icon(it.icon) : ''}<span class="cut">${esc(it.text)}</span></button>`).join('');
  document.body.append(m);
  const list = items.filter(Boolean), r = at.getBoundingClientRect ? at.getBoundingClientRect() : {left: at.clientX, right: at.clientX + m.offsetWidth, bottom: at.clientY, top: at.clientY};
  m.style.top = (r.bottom + 4 + m.offsetHeight > innerHeight - 8 ? Math.max(8, r.top - m.offsetHeight - 4) : r.bottom + 4) + 'px';
  m.style.left = clamp(r.right - m.offsetWidth, 8, innerWidth - m.offsetWidth - 8) + 'px';
  m.onclick = e => { const b = e.target.closest('button'); if (b) { closeMenu(); list[+b.dataset.i].run(); } };
  m.onkeydown = e => {
    const bs = [...m.querySelectorAll('button')], i = bs.indexOf(document.activeElement);
    if (e.key === 'ArrowDown') { bs[(i + 1) % bs.length].focus(); e.preventDefault(); }
    if (e.key === 'ArrowUp') { bs[(i - 1 + bs.length) % bs.length].focus(); e.preventDefault(); }
    if (e.key === 'Escape') { closeMenu(); at.focus && at.focus(); e.stopPropagation(); }
  };
  if (!at.clientX) m.querySelector('button')?.focus({focusVisible: false});
}
document.addEventListener('pointerdown', e => { if (menuEl && !menuEl.contains(e.target)) closeMenu(); }, true);

/** A dialog. `html` holds fields named with data-f; resolves to their values, or null. */
function dialog({title, html = '', ok = 'OK', bad = false, wide = false, cancel = 'Cancel', check, ready}) {
  return new Promise(done => {
    const back = document.activeElement, s = document.createElement('div'); s.className = 'shade';
    s.innerHTML = `<form class="dlg ${wide ? 'wide' : ''}" role="dialog" aria-modal="true"><h2>${esc(title)}</h2>${html}
      <p class="small hidden" data-err style="color:var(--bad);margin:0"></p><footer>${cancel ? `<button type="button" data-no>${esc(cancel)}</button>` : ''}<button class="${bad ? 'bad solid' : 'primary'}" data-ok>${esc(ok)}</button></footer></form>`;
    document.body.append(s);
    const f = s.firstElementChild, end = v => { s.remove(); back && back.focus && back.focus(); done(v); };
    const values = () => Object.fromEntries([...f.querySelectorAll('[data-f]')].map(e => [e.dataset.f, e.type === 'checkbox' ? e.checked : e.value]));
    f.onsubmit = async e => {
      e.preventDefault();
      const v = values(), b = f.querySelector('[data-ok]');
      if (check) {
        b.disabled = true;
        try { const r = await check(v, f); if (r === false) { b.disabled = false; return; } }
        catch (x) { const er = f.querySelector('[data-err]'); er.textContent = x.message; er.classList.remove('hidden'); b.disabled = false; return; }
      }
      end(v);
    };
    f.onclick = e => { if (e.target.closest('[data-no]')) end(null); };
    s.onpointerdown = e => { if (e.target === s) end(null); };
    s.onkeydown = e => { if (e.key === 'Escape') { e.stopPropagation(); end(null); } };
    if (ready) ready(f, end);
    const first = f.querySelector('input[type=text]:not([data-word]),input[type=password],textarea'); (first || f.querySelector('[data-ok]')).focus({preventScroll: !first});
    if (first?.type === 'text') first.select();
  });
}
const ask = (title, text, ok, bad = false) => dialog({title, html: `<p>${esc(text)}</p>`, ok, bad}).then(v => !!v);
const askText = (title, label, value, ok = 'Save') => dialog({title, ok, html: `<label class="f">${esc(label)}<input type="text" data-f="v" value="${esc(value)}" maxlength="120" spellcheck="false"></label>`}).then(v => v && v.v.trim() || null);

// ---------- views ----------
let view = 'library', viewArg = null, S = null, status = {};
/** Pages that only exist while they're open, all in the same place: {open(arg, scrolled), close()}. */
const PAGES = {}, pg = $('#page');
const trail = []; // where Back leads
function show(v, arg = null, y = 0) {
  const p = PAGES[v], id = p ? 'page' : v, same = p && view === v;
  if (PAGES[view]) { PAGES[view].close?.(); pg.innerHTML = ''; }
  if (v !== 'viewer') closeViewer();
  view = v; viewArg = arg;
  for (const s of $$('.view')) { s.classList.toggle('hidden', s.id !== id); s.classList.toggle('in', s.id === id && !same); }
  if (p) { pg.dataset.p = v; p.open(arg, y); }
  renderNav();
  if (v === 'library') renderClips();
  if (v === 'shots') loadShots();
  if (v === 'projects') renderProjects();
  if (v === 'archive') renderArchive();
  if (v === 'settings') renderSettings();
  placeFriends();
}
/** Open a page so that Back returns to this one, at the same place. */
function go(v, arg = null) {
  trail.push({v: view, arg: viewArg, y: pg.querySelector('.scroll')?.scrollTop || 0, clip: vw && {...vw}}); if (trail.length > 40) trail.shift();
  show(v, arg);
}
function back() {
  const t = trail.pop(); if (!t) return show('library');
  if (t.v !== 'viewer') return show(t.v, t.arg, t.y);
  if (!clip(t.clip?.name)) return back(); openViewer(t.clip.name); vw.tab = t.clip.tab; renderPane();
}
const backButton = () => trail.length ? `<button class="plain sq" data-back title="Back (Alt + Left)" aria-label="Back">${icon('back')}</button>` : '';
pg.addEventListener('click', e => { if (e.target.closest('[data-back]')) back(); });
addEventListener('mouseup', e => { if (e.button === 3 && !$('.shade') && !$('#edframe')) { e.preventDefault(); if (trail.length) back(); else if (view === 'viewer') show('library'); } });
/** Where a click on a pop-up leads: "updates", "chat/<id>", "clip/<id>", "person/<id>"... */
function goTo(p) {
  if (!p || $('#edframe')) return; const [what, id] = [p.split('/')[0], p.slice(p.indexOf('/') + 1)];
  if (what === 'updates') { show('settings'); return goSection('updates'); }
  if (what === 'highlights') { trail.length = 0; filter = {kind: 'auto'}; picked.clear(); show('library'); return refresh(); }
  if (what === 'mine') return refresh().then(() => { trail.length = 0; clip(id) ? openViewer(id) : show('library'); });
  if (!socialOn()) return; trail.length = 0;
  if (what === 'chat') show('chats', {chat: id}); if (what === 'chats') show('chats'); if (what === 'clip') { show('notices'); go('watch', {id}); }
  if (what === 'person') { show('friends'); go('person', id); } if (what === 'requests') show('friends', {tab: 'requests'}); if (what === 'notices') show('notices');
}

// ---------- recorder status ----------
const ALONE = 'Some players can ask Windows for a sound device of their own (“exclusive mode”). Then other programs can\'t play on it, and nobody can record what does. You can switch that off in the player\'s settings.';
async function pollStatus() {
  if (document.hidden) return;
  try { status = await call('status'); } catch { return; }
  const s = status, full = s.clipSeconds || 0, r = $('#rec');
  r.className = 'rec ' + (s.recording ? 'live' : s.error ? 'err' : '');
  $('#recSt').textContent = s.recording ? 'Recording' : s.error ? 'Recorder is restarting' : 'Starting';
  $('#recBar').style.width = (full ? clamp(s.buffered / full * 100, 0, 100) : s.recording ? 100 : 0) + '%';
  const cams = s.cams || [], cam = cams.map(c => `${Math.min(c.w, c.h)}p`).join(' + ');
  $('#recTx').innerHTML = s.recording ? `<kbd>${esc(prettyKey(s.hotkey))}</kbd> saves the last ${full && s.buffered >= full - .5 ? clock(full) : clock(s.buffered)}<br>${esc(cam)}, ${s.fps} fps` : esc(s.error);
  if (s.recording && cams.some(c => c.hidden)) $('#recTx').innerHTML += '<br><span title="Windows blacks out videos from services like Netflix in every recording. Everything else is recorded as always.">A protected video on this screen stays black</span>';
  if (s.recording && s.alone?.length) $('#recTx').innerHTML += `<br><span title="${esc(ALONE)}">No sound from ${esc(s.alone.join(', '))}: it has a sound device to itself</span>`;
  r.title = !s.recording && s.detail ? s.detail : s.apps?.length ? 'Sound recorded from: ' + s.apps.join(', ') : '';
  for (const e of $$('.hk')) e.textContent = prettyKey(s.hotkey);
}
const prettyKey = k => (k || '').split('+').map(t => t.replace(/^Key([A-Z])$/, '$1').replace(/^Digit(\d)$/, '$1')).join(' + ');
setInterval(pollStatus, 2000);
document.addEventListener('visibilitychange', () => { if (!document.hidden) { pollStatus(); refresh(); } });

// ================= library =================
let clips = [], archived = [], projects = [], categories = [], usedInEdits = [], filter = {kind: 'all'}, query = '', lastPick = null;
const picked = new Set();
async function refresh() {
  let r; try { r = await call('list'); } catch (e) { return fail(e); }
  ({clips, archived, projects, categories, usedInEdits, games, programs} = r);
  for (const n of [...picked]) if (!clips.some(c => c.name === n)) picked.delete(n);
  if (filter.kind === 'cat' && !categories.includes(filter.value) || filter.kind === 'game' && !clips.some(c => c.game === filter.value) || filter.kind === 'friend' && !clips.some(c => passes(c, filter))) filter = {kind: 'all'};
  renderNav();
  if (view === 'library') renderClips();
  if (view === 'projects') renderProjects();
  if (view === 'archive') renderArchive();
  if (view === 'viewer') viewerChanged();
  if (view === 'games') gamesPaint();
}
const FILTERS = {all: ['All clips', 'clips', () => true], auto: ['Highlights', 'bolt', c => c.auto], fav: ['Favorites', 'star', c => c.favorite], up: ['Shared', 'upload', c => c.uploads.length], notup: ['Not shared yet', 'eye', c => !c.uploads.length]};
const passes = (c, f) => f.kind === 'game' ? c.game === f.value : f.kind === 'nogame' ? !c.game : f.kind === 'cat' ? c.categories.includes(f.value) : f.kind === 'friend' ? c.tagged.some(t => t.id === f.value) : f.type ? c.auto && kindsOf(c).has(f.type) : FILTERS[f.kind][2](c);
function visible() {
  const q = query.trim().toLowerCase(), l = Theme.layout;
  const out = clips.filter(c => passes(c, filter) && (!q || (bare(c.name) + ' ' + (c.game || '') + ' ' + c.categories.join(' ') + ' ' + c.tagged.map(t => t.name).join(' ') + ' ' + c.marks.map(m => m.text).join(' ')).toLowerCase().includes(q)));
  const by = {old: (a, b) => a.modified - b.modified, name: (a, b) => a.name.localeCompare(b.name, undefined, {numeric: true}), long: (a, b) => b.duration - a.duration, big: (a, b) => b.size - a.size}[l.sort];
  return by ? out.sort(by) : out;
}
function nv(f, label, ic, n, extra = '', pic = '', hot = false) {
  const on = view === 'library' && filter.kind === f.kind && filter.value === f.value;
  return `<button class="nv ${on ? 'on' : ''} ${ic ? '' : pic ? 'sub haspic' : 'sub'}" data-f='${esc(JSON.stringify(f))}' ${extra}>${ic ? icon(ic) : pic}<span class="cut">${esc(label)}</span>${f.kind === 'cat' ? `<span class="more" data-more title="Rename or delete">${icon('dots')}</span>` : ''}<span class="n ${f.kind === 'cat' ? 'swap' : ''} ${hot && n ? 'hot' : ''}">${n || ''}</span></button>`;
}
/** The number next to something in the menu; `hot` ones wait for somebody. */
const badge = (n, hot) => `<span class="n ${hot && n ? 'hot' : ''}">${n ? n > 99 ? '99+' : n : ''}</span>`;
function renderNav() {
  const here = k => k === 'requests' ? view === 'friends' && fr.tab === 'requests' : k === 'friends' ? view === 'friends' && fr.tab !== 'requests' : k === 'me' ? view === 'person' && viewArg === 'me' : view === k;
  const item = (k, label, ic, n = '') => `<button class="nv ${here(k) ? 'on' : ''} ${ic ? '' : 'sub'}" data-v="${k}">${ic ? icon(ic) : ''}<span class="cut">${label}</span>${n}</button>`;
  const shut = Theme.layout.folded, group = (k, label, body, extra = '') => `<h3><button class="fold" data-fold="${k}" aria-expanded="${!shut.includes(k)}">${icon(shut.includes(k) ? 'right' : 'down')}${label}</button>${extra}</h3>${shut.includes(k) ? '' : body}`;
  const played = gameList().filter(g => g.n);
  if (view === 'support' || (view === 'library' && filter.kind === 'auto')) localStorage.setItem('knowsAuto', 1);
  const mine = Object.entries(FILTERS).map(([k, [l, i, t]]) => k === 'auto' ? nv({kind: k}, l, i, fresh().length || (autoOn() || localStorage.getItem('knowsAuto') ? 0 : 'New'), '', '', true) : nv({kind: k}, l, i, clips.filter(t).length)).join('');
  $('#navs').innerHTML = (socialOn() ? item('home', 'Home', 'home') + item('chats', 'Messages', 'comment', badge(unreadChats(), true)) + item('notices', 'Notifications', 'bell', badge(news.unread, true))
      + item('friends', 'Friends', 'friends', badge(friends?.filter(f => f.online).length)) + item('requests', 'Requests', '', badge(news.requests, true)) + item('featured', "Clips I'm in", 'tag') + item('me', 'My profile', 'user') + group('mine', 'My clips', mine) : mine)
    + group('games', 'Games', played.slice(0, 8).map(g => nv({kind: 'game', value: g.name}, g.name, '', g.n, 'data-drop', gamePic(g.name, 'tiny'))).join('') + item('games', played.length > 8 ? `All ${played.length} games` : played.length ? 'All games' : 'Add games', '') + item('support', 'Supported games', ''))
    + group('cats', 'Categories', categories.map(c => nv({kind: 'cat', value: c}, c, '', clips.filter(x => x.categories.includes(c)).length, 'data-drop')).join('') || '<p class="small muted" style="margin:0 8px">Make one, then drag clips onto it.</p>', `<button class="plain sm sq" id="addCat" title="New category" aria-label="New category">${icon('plus')}</button>`)
    + group('more', 'More', item('shots', 'Screenshots', 'camera') + item('projects', 'Projects', 'layers', badge(projects.length)) + item('archive', 'Archive', 'archive', badge(archived.length))
      + item('settings', 'Settings', 'gear', upd.found ? '<span class="dotb" title="Update available"></span>' : '') + `<button class="nv" id="fbNav">${icon('comment')}<span>Feedback</span></button>`);
}
$('#navs').onclick = async e => {
  const b = e.target.closest('button'); if (!b) return;
  if (b.id === 'addCat') return newCategory();
  if (b.id === 'fbNav') return feedback();
  if (b.dataset.fold) { const k = b.dataset.fold, l = Theme.layout.folded; setLayout({folded: l.includes(k) ? l.filter(x => x !== k) : [...l, k]}); return renderNav(); }
  if (b.dataset.v) { trail.length = 0; const v = b.dataset.v; return v === 'requests' ? show('friends', {tab: 'requests'}) : v === 'friends' ? show('friends', {tab: 'friends'}) : v === 'me' ? show('person', 'me') : show(v); }
  const f = JSON.parse(b.dataset.f);
  if (e.target.closest('[data-more]')) return menu(e.target.closest('[data-more]'), [
    {text: 'Rename', icon: 'edit', run: async () => { const v = await askText('Rename category', 'Name', f.value); if (v && v !== f.value) try { await call('renameCategory', {old: f.value, new: v}); if (filter.value === f.value) filter.value = v; refresh(); } catch (x) { fail(x); } }},
    {text: 'Delete (clips stay)', icon: 'trash', bad: true, run: async () => { await call('deleteCategory', {category: f.value}); refresh(); }}]);
  trail.length = 0; filter = f; picked.clear(); show('library'); $('#clips').scrollTop = 0;
};
async function newCategory(names = []) {
  const v = await askText('New category', 'Name', '', 'Create'); if (!v) return;
  try { await call('addCategory', {category: v}); if (names.length) await call('setCategory', {names, category: v, on: true}); await refresh(); } catch (e) { fail(e); }
}
for (const [ev, on] of [['dragover', true], ['dragleave', false]]) $('#navs').addEventListener(ev, e => { const n = e.target.closest('[data-drop]'); if (n) { e.preventDefault(); n.classList.toggle('drop', on); } });
$('#navs').addEventListener('drop', async e => {
  const n = e.target.closest('[data-drop]'); if (!n) return;
  e.preventDefault(); n.classList.remove('drop');
  const names = JSON.parse(e.dataTransfer.getData('text/x-rewind') || '[]'), f = JSON.parse(n.dataset.f), category = f.value;
  if (names.length && f.kind === 'game') return setGame(names, f.value);
  if (names.length) { await call('setCategory', {names, category, on: true}); say(`Added ${plural(names.length, 'clip')} to ${category}`); refresh(); }
});

$('#shotBtn').innerHTML = icon('camera') + '<span class="lbl">Screenshot</span>';
$('#saveNow').innerHTML = icon('restore') + '<span>Save clip</span>';
$('.find svg').outerHTML = icon('search');
$('#shotBtn').onclick = () => call('screenshot').catch(fail);
$('#saveNow').onclick = () => call('saveNow').catch(fail);
$('#search').oninput = e => { query = e.target.value; renderClips(); };

function setLayout(p) { Theme.ui.layout = {...Theme.layout, ...p}; saveUi(); }
function saveUi() { const chrome = Theme.apply(); Theme.ui.chrome = chrome; call('setUi', {ui: Theme.ui}).catch(fail); frames('themeChanged'); }
const SORTS = {new: 'Newest first', old: 'Oldest first', name: 'Name', long: 'Longest first', big: 'Largest first'}, GROUPS = {day: 'By day', game: 'By game', none: "Don't group"};
function renderBar() {
  const b = $('#bar1'), n = picked.size, l = Theme.layout; b.classList.toggle('sel', n > 0);
  if (n) {
    const all = n === visible().length;
    b.innerHTML = `<button class="plain sq sm" data-a="none" title="Clear selection" aria-label="Clear selection">${icon('x')}</button><b>${n} selected</b><button class="plain sm" data-a="all">${all ? 'Clear' : 'Select all'}</button><span class="grow"></span>
      <button class="sm" title="Favorite" data-a="fav">${icon('star')}<span class="lbl">Favorite</span></button><button class="sm" title="Game" data-a="game">${icon('game')}<span class="lbl">Game</span></button><button class="sm" title="Category" data-a="cat">${icon('tag')}<span class="lbl">Category</span></button><button class="sm" title="Friends" data-a="tag">${icon('friends')}<span class="lbl">Friends</span></button><button class="sm" title="Edit together" data-a="proj">${icon('layers')}<span class="lbl">Edit together</span></button>
      <button class="sm bad" title="Delete" data-a="del">${icon('trash')}<span class="lbl">Delete</span></button><span class="join"><button class="sm primary" data-a="up">${icon('upload')}${uploadLabel(n)}</button><button class="sm primary" data-a="upm" aria-label="More ways to share">${icon('down')}</button></span>`;
  } else {
    b.innerHTML = `<button class="plain sm" data-a="sort">${SORTS[l.sort]}${icon('down')}</button><button class="plain sm" data-a="group">${GROUPS[l.group]}${icon('down')}</button>${games.some(g => clips.some(c => c.game === g.name)) ? `<button class="plain sm" data-a="onegame"><span class="cut">${esc(filter.kind === 'game' ? filter.value : filter.kind === 'nogame' ? 'Without a game' : 'All games')}</span>${icon('down')}</button>` : ''}${autoBar()}<span class="grow"></span>
      ${(filter.kind === 'auto' || filter.kind === 'fav' && labOn('reel')) && visible().length > 1 ? `<button class="plain sm" data-a="reel">${icon('star')}Highlight reel</button>` : ''}<button class="plain sm" data-a="import">${icon('plus')}Import videos</button><button class="plain sm" data-a="folder">${icon('folder')}Open folder</button>
      <button class="sm sq plain ${l.view === 'grid' ? 'on' : ''}" data-a="grid" title="Grid" aria-label="Grid">${icon('grid')}</button><button class="sm sq plain ${l.view === 'list' ? 'on' : ''}" data-a="list" title="List" aria-label="List">${icon('list')}</button>`;
  }
}
const uploadLabel = n => { const t = S?.config.upload_target || 'medal'; return (t === 'none' ? 'Export' : 'Upload to ' + SITES[t]) + (n > 1 ? ` (${n})` : ''); };
$('#bar1').onclick = async e => {
  const b = e.target.closest('button'); if (!b) return; const names = [...picked];
  switch (b.dataset.a) {
    case 'none': picked.clear(); return renderClips();
    case 'all': { const v = visible(); if (picked.size === v.length) picked.clear(); else v.forEach(c => picked.add(c.name)); return renderClips(); }
    case 'fav': { const on = !names.every(n => clip(n).favorite); await call('favorite', {names, on}); return refresh(); }
    case 'cat': return categoryMenu(b, names);
    case 'game': return pickGame(names);
    case 'onegame': return menu(b, [{text: 'All games', on: !['game', 'nogame'].includes(filter.kind), run: () => onlyGame({kind: 'all'})}, '-', ...gameList().filter(g => g.n).slice(0, 18).map(g => ({text: g.name, on: filter.value === g.name && filter.kind === 'game', run: () => onlyGame({kind: 'game', value: g.name})})), '-', {text: 'Without a game', on: filter.kind === 'nogame', run: () => onlyGame({kind: 'nogame'})}]);
    case 'tag': return tagDialog(names);
    case 'proj': return labOn('reel') ? menu(b, [{text: 'Edit together', icon: 'layers', run: () => editTogether(names)}, {text: 'Make a highlight reel', icon: 'star', run: () => makeReel(names)}]) : editTogether(names);
    case 'type': return typeMenu(b);
    case 'review': return startReview(fresh().map(c => c.name).reverse());
    case 'reel': return makeReel(visible().map(c => c.name).reverse());
    case 'del': return deleteClips(names);
    case 'up': picked.clear(); renderClips(); return share(names);
    case 'upm': return shareMenu(b, names);
    case 'sort': return menu(b, Object.entries(SORTS).map(([k, t]) => ({text: t, on: Theme.layout.sort === k, run: () => { setLayout({sort: k}); renderClips(); }})));
    case 'group': return menu(b, Object.entries(GROUPS).map(([k, t]) => ({text: t, on: Theme.layout.group === k, run: () => { setLayout({group: k}); renderClips(); }})));
    case 'import': return importVideos();
    case 'folder': return call('openFolder', {which: 'clips'});
    case 'grid': case 'list': setLayout({view: b.dataset.a}); return renderClips();
  }
};
const onlyGame = f => { filter = f; renderNav(); renderClips(); $('#clips').scrollTop = 0; };
const clip = n => clips.find(c => c.name === n);
async function importVideos() {
  try {
    const l = await call('importVideos', {}, p => say(`Importing, ${Math.round(p * 100)}%`, '', 0));
    $('#msg').className = ''; if (l.length) { say(`${plural(l.length, 'video')} added`); filter = {kind: 'all'}; refresh(); }
  } catch (e) { fail(e); refresh(); }
}
async function deleteClips(names) {
  const one = names.length === 1, used = names.filter(n => usedInEdits.includes(n)).length;
  const why = (one ? 'It goes to the Recycle Bin, so you can still get it back from there.' : 'They go to the Recycle Bin, so you can still get them back from there.')
    + (used ? ` ${one ? 'It is' : used === names.length ? 'They are' : `${used} of them ${used === 1 ? 'is' : 'are'}`} also used in another edit or project, which will be missing ${used === 1 ? 'that part' : 'those parts'}.` : '');
  if (!await ask(`Delete ${one ? 'this clip' : plural(names.length, 'clip')}?`, why, 'Delete', true)) return false;
  if (view === 'viewer') stopVideo();
  try { await call('delete', {names}); names.forEach(n => picked.delete(n)); await refresh(); say('Moved to the Recycle Bin'); return true; } catch (e) { fail(e); return false; }
}
function categoryMenu(at, names) {
  menu(at, [...categories.map(cat => { const on = names.every(n => clip(n)?.categories.includes(cat)); return {text: cat, on, run: async () => { await call('setCategory', {names, category: cat, on: !on}); refresh(); }}; }), categories.length && '-', {text: 'New category', icon: 'plus', run: () => newCategory(names)}]);
}
function card(c) {
  const j = jobs.find(j => j.clip === c.name && !j.over), up = [...new Set(c.uploads.map(u => u.target))];
  return `<div class="card ${picked.has(c.name) ? 'sel' : ''}" data-n="${esc(c.name)}" role="button" tabindex="0" draggable="true" aria-label="${esc(bare(c.name))}">
    <div class="th"><img src="/thumb/${enc(c.name)}?v=${c.modified}" alt="" loading="lazy">
      <span class="len">${clock(c.duration)}</span><div class="marks">${autoMark(c)}${c.edited ? '<span class="mk">Edited</span>' : ''}${up.map(t => `<span class="mk">${SITES[t]}</span>`).join('')}</div>
      <button class="pick" tabindex="-1" aria-label="Select">${icon('check')}</button><button class="fav ${c.favorite ? 'on' : ''}" tabindex="-1" aria-label="Favorite" title="Favorite">${icon('star')}</button>
      ${j ? `<div class="busy" data-job="${j.id}"><span>${esc(stage(j))}</span><div class="bar"><i style="width:${j.progress * 100}%"></i></div></div>` : ''}</div>
    <div class="inf"><b class="cut">${esc(bare(c.name))}</b><small class="cut">${[c.game, when(c.modified), lines(c), size(c.size)].filter(Boolean).map(esc).join(', ')}</small>
      ${c.categories.length + c.tagged.length ? `<div class="chips">${c.categories.map(x => `<span class="chip">${esc(x)}</span>`).join('')}${c.tagged.map(t => `<span class="chip who">${icon('friends')}${esc(t.name)}</span>`).join('')}</div>` : ''}</div></div>`;
}
/** Clips saved by one key press on two monitors stay together. */
function cards(list) {
  const seen = new Set(); let h = '';
  for (const c of list) {
    if (seen.has(c.name)) continue;
    const mates = c.session ? list.filter(x => x.session === c.session).sort((a, b) => a.monitor - b.monitor) : [];
    if (mates.length > 1) { mates.forEach(m => seen.add(m.name)); h += `<div class="pair"><header>${icon('monitor')}Recorded together on ${mates.length} monitors</header>${mates.map(card).join('')}</div>`; }
    else h += card(c);
  }
  return h;
}
/** How many columns fit, and how many a list needs (clips from two monitors take two). */
function columns(box) { const cs = getComputedStyle(box), gap = parseFloat(cs.rowGap) || 20, w = box.clientWidth - parseFloat(cs.paddingLeft) - parseFloat(cs.paddingRight); return Math.max(1, Math.floor((w + gap) / (Theme.layout.card + gap))); }
/** Groups side by side where they fit, so a day with two clips doesn't leave the rest of the row empty. */
function pack(groups, fit) {
  if (Theme.layout.view === 'list') return groups.map(([k, v]) => (k ? `<h2 class="gh">${esc(k)}<span>${plural(v.length, 'clip')}</span></h2>` : '') + `<div class="cards">${cards(v)}</div>`).join('');
  const n = Math.min(fit, groups.reduce((a, g) => a + g[1].length, 0));
  return `<div class="pack" style="--cols:${n}">${groups.map(([k, v]) => `<section class="grp" style="--n:${Math.min(n, v.length)}">${k ? `<h2 class="gh cut">${esc(k)}<span>${plural(v.length, 'clip')}</span></h2>` : ''}${cards(v)}</section>`).join('')}</div>`;
}
let fitNow = 0;
new ResizeObserver(() => { if (view === 'library' && columns($('#clips')) !== fitNow) renderClips(); }).observe($('#clips'));
function renderClips() {
  const list = visible(), l = Theme.layout, box = $('#clips');
  $('#vTitle').textContent = filter.label || filter.value || (filter.kind === 'nogame' ? 'Without a game' : FILTERS[filter.kind][0]); fitNow = columns(box);
  $('#vCount').textContent = list.length ? `${list.length}, ${size(list.reduce((a, c) => a + c.size, 0))}` : '';
  renderBar();
  box.classList.toggle('picking', picked.size > 0); box.classList.toggle('rows', l.view === 'list');
  if (!list.length) {
    box.innerHTML = filter.kind === 'auto' && !filter.type && !query ? noHighlights() : clips.length ? `<div class="empty"><h2>Nothing here</h2>${query ? 'No clip matches your search.' : 'No clips in this group yet.'}</div>`
      : `<div class="empty"><img src="/icon.png" alt=""><h2>No clips yet</h2>Rewind is recording in the background. When something good happens, press <kbd class="hk">${esc(prettyKey(status.hotkey || 'F8'))}</kbd> and the last moments are saved here. Nothing is uploaded until you say so.</div>`;
    return;
  }
  const key = l.group === 'game' ? c => c.game || 'Desktop and other' : l.group === 'day' && ['new', 'old'].includes(l.sort) ? c => dayName(c.modified) : null;
  if (!key) { box.innerHTML = lookBack() + pack([['', list]], fitNow); return; }
  const g = new Map(); for (const c of list) { const k = key(c); g.has(k) ? g.get(k).push(c) : g.set(k, [c]); }
  box.innerHTML = lookBack() + pack([...g], fitNow);
}
$('#clips').onclick = async e => {
  const c = e.target.closest('.card'); if (!c) return; const n = c.dataset.n;
  if (e.target.closest('.fav')) { await call('favorite', {names: [n], on: !clip(n).favorite}); return refresh(); }
  if (e.shiftKey && lastPick) { const v = visible().map(x => x.name), [a, b] = [v.indexOf(lastPick), v.indexOf(n)].sort((x, y) => x - y); v.slice(a, b + 1).forEach(x => picked.add(x)); return renderClips(); }
  if (e.target.closest('.pick') || e.ctrlKey || picked.size) { picked.has(n) ? picked.delete(n) : picked.add(n); lastPick = n; return renderClips(); }
  openViewer(n);
};
$('#clips').onkeydown = e => { const c = e.target.closest('.card'); if (c && e.target === c) { if (e.key === 'Enter') openViewer(c.dataset.n); if (e.key === ' ') { e.preventDefault(); picked.has(c.dataset.n) ? picked.delete(c.dataset.n) : picked.add(c.dataset.n); renderClips(); } } };
$('#clips').oncontextmenu = e => {
  const c = e.target.closest('.card'); if (!c) return; e.preventDefault();
  const names = picked.has(c.dataset.n) ? [...picked] : [c.dataset.n], one = names.length === 1 && clip(names[0]);
  menu(e, [one && {text: 'Open', icon: 'play', run: () => openViewer(one.name)}, one && {text: 'Edit', icon: 'edit', run: () => openEditor({clip: one.name})}, !one && {text: 'Edit together', icon: 'layers', run: () => editTogether(names)}, !one && labOn('reel') && {text: 'Make a highlight reel', icon: 'star', run: () => makeReel(names)},
    {text: uploadLabel(names.length), icon: 'upload', run: () => share(names)}, {text: 'Game', icon: 'game', run: () => pickGame(names)}, {text: 'Category', icon: 'tag', run: () => setTimeout(() => categoryMenu({clientX: e.clientX, clientY: e.clientY}, names))}, {text: 'Tag friends', icon: 'friends', run: () => tagDialog(names)}, socialOn() && {text: 'Send to friends', icon: 'send', run: () => sendToFriends(names)}, one && {text: 'Rename', icon: 'edit', run: () => renameClip(one.name)},
    one && {text: 'Show in folder', icon: 'folder', run: () => call('showInFolder', {name: one.name}).catch(fail)}, '-', {text: 'Delete', icon: 'trash', bad: true, run: () => deleteClips(names)}]);
};
$('#clips').addEventListener('dragstart', e => { const c = e.target.closest('.card'); if (c) e.dataTransfer.setData('text/x-rewind', JSON.stringify(picked.has(c.dataset.n) ? [...picked] : [c.dataset.n])); });
async function renameClip(n) {
  const v = await askText('Rename clip', 'Name', bare(n)); if (!v || v === bare(n)) return n;
  try { const r = await call('rename', {name: n, title: v}); await refresh(); return r; } catch (e) { fail(e); return n; }
}

// ================= clip page =================
let vw = null; // {name, tab, video, comments}
const vEl = $('#viewer');
function stopVideo() { const v = vEl.querySelector('video'); if (v) { v.pause(); v.removeAttribute('src'); v.load(); } }
function closeViewer() { review = null; if (vw) { endComments(); closeSound(); stopVideo(); vEl.innerHTML = ''; vw = null; } }
async function openViewer(name, at = 0) {
  const c = clip(name); if (!c) return;
  if (c.fresh) { c.fresh = false; call('seen', {names: [name]}).then(renderNav).catch(() => {}); }
  const tab = vw?.tab || 'info'; if (vw) { endComments(); stopVideo(); }
  vw = {name, tab};
  if (view !== 'viewer') show('viewer');
  const mates = c.session ? clips.filter(x => x.session === c.session).sort((a, b) => a.monitor - b.monitor) : [];
  vEl.innerHTML = `<div class="top"><button class="plain sq" data-a="back" title="Back" aria-label="Back">${icon('back')}</button><input class="titlein" type="text" value="${esc(bare(name))}" aria-label="Clip name" spellcheck="false" maxlength="120">
      ${mates.length > 1 ? `<div class="seg">${mates.map(m => `<button data-mate="${esc(m.name)}" class="${m.name === name ? 'on' : ''}">Monitor ${m.monitor}</button>`).join('')}</div>` : ''}<span class="grow"></span>
      <button class="sq plain ${c.favorite ? 'on' : ''}" data-a="fav" title="Favorite" aria-label="Favorite">${icon('star')}</button><button data-a="cat">${icon('tag')}<span class="lbl">Category</span></button><button class="bad sq" data-a="del" title="Delete" aria-label="Delete">${icon('trash')}</button>
      <button data-a="edit">${icon('edit')}Edit</button><span class="join"><button class="primary" data-a="up">${icon('upload')}${uploadLabel(1)}</button><button class="primary" data-a="upm" aria-label="More ways to share">${icon('down')}</button></span></div>${reviewBar()}
    <div class="body"><div class="screen"><video controls autoplay playsinline controlslist="nodownload noremoteplayback" disablepictureinpicture></video><div class="busy hidden"><span>Getting this video ready to play</span><div class="bar"><i></i></div></div></div>
      <div class="side"><section class="snd"></section><div class="tabs"><button data-t="info">Details</button><button data-t="com">Comments</button></div><div class="pane"></div></div></div>`;
  renderPane();
  const v = vEl.querySelector('video'); closeSound();
  let src = 'clip/' + enc(name);
  if (c.convert) {
    const b = vEl.querySelector('.screen .busy'); b.classList.remove('hidden');
    try { const p = await call('prepare', {name}, p => { const i = b.querySelector('i'); if (i) i.style.width = p * 100 + '%'; }); src = p.video.split('/').map(enc).join('/'); } catch (e) { return fail(e); }
    if (vw?.name !== name) return; b.classList.add('hidden');
  }
  v.src = '/' + src; if (at) v.currentTime = at; openSound(c, v); showMoments(c, v);
}
function viewerChanged() {
  if (!vw) return; const c = clip(vw.name); if (!c) return show('library');
  vEl.querySelector('[data-a=fav]').classList.toggle('on', c.favorite); renderPane();
}
function renderPane() {
  const c = clip(vw.name), p = vEl.querySelector('.pane'); if (!c || !p) return;
  for (const b of vEl.querySelectorAll('.tabs button')) b.classList.toggle('on', b.dataset.t === vw.tab);
  if (vw.tab === 'com') return renderComments(p, c);
  endComments();
  p.innerHTML = `<h3>Game</h3><div class="tagged"><button class="gameb" data-a="game">${c.game ? gamePic(c.game) : icon('game')}<span class="cut">${esc(c.game || 'No game')}</span>${icon('edit')}</button>${c.auto ? '' : `<button class="sm plain" data-a="likethis" title="Choose words on the screen that save a clip from now on">${icon('bolt')}Clip this by itself</button>`}</div>
    ${momentChips()}${c.hidden ? '<p class="small muted" style="margin:14px 0 0">A protected video, like from Netflix, was on the monitor while this was recorded. Windows blacks such videos out in every recording, so that part is black.</p>' : ''}${c.unheard?.length ? `<p class="small muted" style="margin:14px 0 0">You won't hear ${esc(c.unheard.join(' and '))} in this clip. ${esc(ALONE)}</p>` : ''}<h3>Friends in it</h3><div class="tagged">${c.tagged.map(t => `<span class="chip">${esc(t.name)}<button data-untag="${esc(t.id)}" title="Remove" aria-label="Remove ${esc(t.name)}">${icon('x')}</button></span>`).join('')}<button class="sm" data-a="tag">${icon('friends')}Tag friends</button></div>
    <h3>This clip</h3><dl class="facts">${[['Saved by', c.auto ? 'Rewind, by itself' : ''], ['Recorded', new Date(c.modified).toLocaleString([], {dateStyle: 'medium', timeStyle: 'short'})], ['Length', clock(c.duration)], ['Picture', c.width ? `${c.width} × ${c.height}` : ''], ['Frame rate', c.fps ? c.fps + ' fps' : ''], ['Sound tracks', c.tracks], ['Size', size(c.size)], ['Categories', c.categories.join(', ')]].filter(x => x[1]).map(([a, b]) => `<dt>${a}</dt><dd>${esc(b)}</dd>`).join('')}</dl>
    <p style="margin:12px 0 0"><button class="sm" data-a="folder">${icon('folder')}Show in folder</button></p>
    <h3>Shared</h3>${c.uploads.map(u => `<div class="up"><div class="grow"><b>${SITES[u.target]}</b><div class="small muted cut">${esc(u.url)}</div></div><button class="sm sq plain" data-copy="${esc(u.url)}" title="Copy link" aria-label="Copy link">${icon('copy')}</button><button class="sm sq plain" data-open="${esc(u.url)}" title="Open" aria-label="Open">${icon('external')}</button></div>`).reverse().join('') || '<p class="muted small" style="margin:0">Only on this PC so far.</p>'}`;
}
async function renderComments(p, c) {
  if (!c.uploads.some(u => u.target === 'medal')) { p.innerHTML = `<p class="muted" style="margin:0 0 12px;line-height:1.6">Likes and comments people leave on Medal show up here once the clip is uploaded there.</p><button data-a="medal">${icon('upload')}Upload to Medal</button>`; return; }
  const id = await call('medalId', {name: c.name}).catch(() => null), here = () => vw?.name === c.name && vw.tab === 'com'; if (!here()) return;
  if (vw.cm?.id === id) return; endComments(); p.classList.add('talk'); vw.cm = openComments(p, id);
}
function endComments() { vw?.cm?.close(); if (vw) vw.cm = null; vEl.querySelector('.pane')?.classList.remove('talk'); }
vEl.onclick = async e => {
  const b = e.target.closest('button'); if (!b || !vw || e.target.closest('.talk')) return; const n = vw.name;
  if (b.dataset.mate) return b.dataset.mate !== n && openViewer(b.dataset.mate, vEl.querySelector('video').currentTime);
  if (b.dataset.t) { vw.tab = b.dataset.t; return renderPane(); }
  if (b.dataset.jump) return jumpTo(+b.dataset.jump);
  if (b.dataset.untag) { b.disabled = true; return tag([n], clip(n).tagged.find(t => t.id === b.dataset.untag), false); }
  if (b.dataset.copy) { call('copyText', {text: b.dataset.copy}); return say('Link copied'); }
  if (b.dataset.open) return call('openUrl', {url: b.dataset.open}).catch(fail);
  switch (b.dataset.a) {
    case 'back': return show('library');
    case 'fav': await call('favorite', {names: [n], on: !clip(n).favorite}); return refresh();
    case 'cat': return categoryMenu(b, [n]);
    case 'del': return deleteClips([n]);
    case 'tag': return tagDialog([n]);
    case 'game': return pickGame([n]);
    case 'likethis': return likeThis(n);
    case 'edit': await saveSound(); return openEditor({clip: n});
    case 'up': return share([n]);
    case 'medal': return share([n], 'medal');
    case 'upm': return shareMenu(b, [n]);
    case 'folder': return call('showInFolder', {name: n}).catch(fail);
  }
};
vEl.addEventListener('change', async e => {
  if (!e.target.classList.contains('titlein')) return;
  const v = e.target.value.trim(), old = vw.name; if (!v || v === bare(old)) { e.target.value = bare(old); return; }
  const at = vEl.querySelector('video').currentTime; stopVideo();
  try { const n = await call('rename', {name: old, title: v}); vw.name = n; await refresh(); openViewer(n, at); } catch (x) { fail(x); openViewer(old, at); }
});
vEl.addEventListener('keydown', e => { if (e.target.classList?.contains('titlein')) { if (e.key === 'Enter') e.target.blur(); e.stopPropagation(); } });

// ================= editor window =================
let edSrc = null;
/** what: {clip} or {project}. The editor is its own page in a frame that only exists while it's open. */
function openEditor(what) {
  if ($('#edframe')) return; closeViewer(); edSrc = what;
  if (jobs.length && jobs.every(j => j.over)) foldJobs(true); // it would lie on the editor's settings
  const f = document.createElement('iframe'); f.id = 'edframe'; f.title = 'Editor';
  f.src = '/editor.html?' + new URLSearchParams(what); document.body.append(f); f.onload = () => f.contentWindow.focus();
  $('#app').inert = true;
}
async function closeEditor() {
  const f = $('#edframe'); if (!f) return; f.src = 'about:blank'; await new Promise(r => setTimeout(r, 30)); f.remove();
  $('#app').inert = false; call('openClip', {name: ''}); await refresh();
  if (edSrc?.project) show('projects'); else { show('library'); } edSrc = null;
}
const frames = (fn, ...a) => { const w = $('#edframe')?.contentWindow; if (w && w[fn]) w[fn](...a); };
async function editTogether(names) {
  const items = names.map(clip).filter(Boolean).sort((a, b) => a.modified - b.modified).map(c => ({kind: 'clip', name: c.name, in: 0, out: c.duration}));
  picked.clear();
  try { openEditor({project: await call('newProject', {title: 'untitled project', edit: {v: 3, aspect: 'auto', items, overlays: [], sounds: [], volumes: {}, fadeIn: 0, fadeOut: 0}})}); } catch (e) { fail(e); }
}

// ================= sharing =================
async function share(names, target, extra = {}) {
  await saveSound();
  const t = target || S?.config.upload_target || 'medal';
  if (t === 'youtube' && extra.title === undefined) return youtubeDialog(names);
  try { await call('share', {names, target: t, ...extra}); } catch (e) { fail(e); }
}
async function youtubeDialog(names, project) {
  if (!S?.youtube) { say('Connect your YouTube account first', 'bad'); if (!$('#edframe')) { show('settings'); goSection('sharing'); } return; }
  const one = names.length === 1 || project, v = await dialog({title: one ? 'Upload to YouTube' : `Upload ${names.length} clips to YouTube`, ok: 'Upload', html:
    (one ? `<label class="f">Title<input type="text" data-f="title" maxlength="100" value="${esc(project ? project.name : bare(names[0]).replace(/ \(\d+\)$/, ''))}"></label>` : '<p>Each video gets its clip\'s name as the title.</p>') + `<label class="f">Description<textarea data-f="description" maxlength="4900"></textarea></label>
    <label class="f">Who can watch<select data-f="privacy">${[['private', 'Only me (private)'], ['unlisted', 'People with the link (unlisted)'], ['public', 'Everyone (public)']].map(([k, t]) => `<option value="${k}" ${S.config.youtube_privacy === k ? 'selected' : ''}>${t}</option>`).join('')}</select></label>`});
  if (v) call('share', {names, project: project?.id, target: 'youtube', title: v.title || '', description: v.description, privacy: v.privacy}).catch(fail);
}
function shareMenu(at, names) {
  const go = t => () => { picked.clear(); if (view === 'library') renderClips(); share(names, t); };
  menu(at, [{text: 'Upload to Medal', icon: 'upload', run: go('medal')}, {text: 'Upload to Streamable', icon: 'upload', run: go('streamable')}, {text: 'Upload to YouTube', icon: 'upload', run: go('youtube')}, socialOn() && {text: 'Send to friends', icon: 'send', run: () => sendToFriends(names)}, '-', ...labShares(names),
    {text: 'Export a file', icon: 'download', run: go('export')}, {text: 'Open the Exports folder', icon: 'folder', run: () => call('openFolder', {which: 'exports'})}]);
}
let jobs = [], jobSpeed = new Map(); const tidy = new Set();
const stage = j => {
  const w = SITES[j.target] || j.target, p = Math.floor(j.progress * 100);
  return {waiting: 'Waiting', rendering: `${{export: 'Exporting', library: 'Exporting', discord: 'Making it small enough', gif: 'Making the GIF'}[j.target] || 'Preparing the video'}, ${p}%`, uploading: `Uploading to ${w}, ${p}%`, finishing: `${w} is finishing up`, cancelling: 'Cancelling', cancelled: 'Cancelled', done: j.note || `Uploaded to ${w}`, error: j.error}[j.stage] || j.stage;
};
function speed(j) {
  if (j.stage !== 'uploading') { jobSpeed.delete(j.id); return ''; }
  const now = performance.now(), s = jobSpeed.get(j.id) || {t: now, b: j.sent, v: 0};
  if (now - s.t > 900) { const v = Math.max(0, j.sent - s.b) / (now - s.t) * 1000; s.v = s.v ? s.v * .6 + v * .4 : v; s.t = now; s.b = j.sent; }
  jobSpeed.set(j.id, s);
  if (s.v < 1000) return `, ${size(j.sent)} of ${size(j.total)}`;
  const left = (j.total - j.sent) / s.v; return `, ${(s.v / 1e6).toFixed(1)} MB/s, ${left > 90 ? Math.round(left / 60) + ' min' : Math.max(1, Math.round(left)) + ' s'} left`;
}
function setJobs(l) {
  const was = jobs; jobs = l; const box = $('#jobs'); box.classList.toggle('hidden', !l.length);
  for (const j of l) { const o = was.find(x => x.id === j.id); if (o && !o.over && j.stage === 'error') say(`${j.title}: ${j.error}`, 'bad', 7000); if (o && !o.over && j.stage === 'done' && j.url) say(j.note === 'Link copied' ? 'Uploaded, link copied' : 'Uploaded'); }
  const run = l.filter(j => !j.over).length, same = was.length === l.length && was.every((j, i) => j.id === l[i].id && j.stage === l[i].stage) && box.children.length;
  if (same) { // only numbers changed: leave the buttons alone
    for (const j of l) { const e = box.querySelector(`[data-j="${j.id}"]`); e.querySelector('.s').textContent = stage(j) + speed(j); const i = e.querySelector('.bar:not(.wait) i'); if (i) i.style.width = j.progress * 100 + '%'; }
  } else {
    box.innerHTML = `<header><span class="grow">${run ? plural(run, 'task') + ' running' : 'Finished'}</span>${l.some(j => j.over) ? '<button class="plain sm" data-clear>Clear finished</button>' : ''}<button class="plain sm sq" data-shut aria-label="Collapse">${icon(box.classList.contains('shut') ? 'plus' : 'minus')}</button></header>` + [...l].reverse().map(j => `<div class="jb ${j.stage}" data-j="${j.id}">
      <div class="t"><b class="cut">${esc(j.title)}</b>${j.over ? `<button class="plain sm sq" data-x aria-label="Dismiss">${icon('x')}</button>` : `<button class="sm" data-cancel ${j.stage === 'cancelling' ? 'disabled' : ''}>Cancel</button>`}</div><p class="s">${esc(stage(j) + speed(j))}</p>
      ${j.over ? '' : `<div class="bar ${['waiting', 'finishing', 'cancelling'].includes(j.stage) ? 'wait' : ''}"><i style="width:${['waiting', 'finishing', 'cancelling'].includes(j.stage) ? '' : j.progress * 100 + '%'}"></i></div>`}
      ${j.url ? `<div class="a"><button class="sm" data-copy="${esc(j.url)}">${icon('copy')}Copy link</button><button class="sm" data-open="${esc(j.url)}">${icon('external')}Open</button></div>` : ''}${['error', 'cancelled'].includes(j.stage) ? '<div class="a"><button class="sm" data-retry>Try again</button></div>' : ''}</div>`).join('');
  }
  if (view === 'library') {
    const live = l.filter(j => !j.over && j.clip), shown = $$('#clips [data-job]');
    if (live.length !== shown.length || live.some(j => !$(`#clips [data-job="${j.id}"]`) && visible().some(c => c.name === j.clip))) renderClips();
    else for (const j of live) { const e = $(`#clips [data-job="${j.id}"]`); if (e) { e.firstElementChild.textContent = stage(j); e.querySelector('i').style.width = j.progress * 100 + '%'; } }
  }
  // A finished job without a link to copy tidies itself away.
  for (const j of l) if (j.stage === 'done' && !j.url && !tidy.has(j.id)) { tidy.add(j.id); setTimeout(() => call('dismissJob', {id: j.id}), 9000); }
}
const foldJobs = on => { $('#jobs').classList.toggle('shut', on); const b = $('#jobs [data-shut]'); if (b) b.innerHTML = icon(on ? 'plus' : 'minus'); };
$('#jobs').onclick = e => {
  const b = e.target.closest('button'); if (!b) return; const id = +b.closest('[data-j]')?.dataset.j;
  if ('cancel' in b.dataset) { b.disabled = true; call('cancelJob', {id}).catch(fail); }
  if ('x' in b.dataset) call('dismissJob', {id}); if ('clear' in b.dataset) call('dismissJob');
  if ('retry' in b.dataset) call('retryJob', {id}); if ('shut' in b.dataset) foldJobs(!$('#jobs').classList.contains('shut'));
  if (b.dataset.copy) { call('copyText', {text: b.dataset.copy}); say('Link copied'); } if (b.dataset.open) call('openUrl', {url: b.dataset.open}).catch(fail);
};

// ================= screenshots =================
let shots = []; const shPicked = new Set();
$('#shFolder').innerHTML = icon('folder') + 'Open folder'; $('#shTake').innerHTML = icon('camera') + 'Take screenshot';
$('#shFolder').onclick = () => call('openFolder', {which: 'shots'}); $('#shTake').onclick = () => call('screenshot').catch(fail);
async function loadShots() { try { shots = await call('shots'); } catch (e) { return fail(e); } for (const n of [...shPicked]) if (!shots.some(s => s.name === n)) shPicked.delete(n); renderShots(); }
function renderShots() {
  $('#shCount').textContent = shots.length || ''; const n = shPicked.size, b = $('#shBar'); b.classList.toggle('hidden', !n); b.classList.toggle('sel', !!n);
  b.innerHTML = n ? `<button class="plain sq sm" data-a="none" aria-label="Clear selection">${icon('x')}</button><b>${n} selected</b><span class="grow"></span><button class="sm bad" data-a="del">${icon('trash')}Delete</button>` : '';
  $('#shGrid').innerHTML = shots.length ? `<div class="shots ${n ? 'picking' : ''}">${shots.map(s => `<div class="card ${shPicked.has(s.name) ? 'sel' : ''}" data-n="${esc(s.name)}" role="button" tabindex="0" aria-label="${esc(s.name)}"><div class="th"><img src="/shot/${enc(s.name)}?v=${s.modified}" alt="" loading="lazy" decoding="async"><button class="pick" tabindex="-1" aria-label="Select">${icon('check')}</button></div><div class="inf"><b class="cut">${esc(s.name.replace(/\.png$/i, ''))}</b><small>${when(s.modified)}, ${size(s.size)}</small></div></div>`).join('')}</div>`
    : `<div class="empty"><h2>No screenshots yet</h2>Take one with the button above. You can also pick a hotkey for it in Settings; there isn't one until you do.</div>`;
}
$('#shBar').onclick = async e => { const a = e.target.closest('button')?.dataset.a; if (a === 'none') { shPicked.clear(); renderShots(); }
  if (a === 'del' && await ask(`Delete ${plural(shPicked.size, 'screenshot')}?`, 'They go to the Recycle Bin.', 'Delete', true)) try { await call('deleteShots', {names: [...shPicked]}); shPicked.clear(); loadShots(); } catch (x) { fail(x); } };
$('#shGrid').onclick = e => { const c = e.target.closest('.card'); if (!c) return; const n = c.dataset.n;
  if (e.target.closest('.pick') || e.ctrlKey || shPicked.size) { shPicked.has(n) ? shPicked.delete(n) : shPicked.add(n); return renderShots(); }
  dialog({title: n.replace(/\.png$/i, ''), wide: true, cancel: 'Close', ok: 'Show in folder', html: `<img src="/shot/${enc(n)}" alt="" style="width:100%;max-height:60vh;object-fit:contain;background:var(--sunk);display:block">`}).then(v => v && call('showShot', {name: n}).catch(fail)); };
$('#shGrid').onkeydown = e => { if (e.key === 'Enter' && e.target.classList.contains('card')) e.target.click(); };

// ================= projects =================
$('#prNew').innerHTML = icon('plus') + 'New project';
$('#prNew').onclick = () => editTogether([]);
function renderProjects() {
  $('#prCount').textContent = projects.length || '';
  $('#prGrid').innerHTML = projects.length ? `<div class="rows"><div class="cards">${projects.map(p => `<div class="card" data-p="${esc(p.id)}" role="button" tabindex="0" style="grid-template-columns:minmax(0,1fr) auto auto;padding-left:12px"><div class="inf"><b class="cut">${esc(p.name)}</b><small>${plural(p.items, 'item')} on the timeline, ${clock(p.duration)}</small></div><small class="muted">${when(p.modified)}</small><button class="plain sq sm" data-m aria-label="More">${icon('dots')}</button></div>`).join('')}</div></div>`
    : `<div class="empty"><h2>No projects yet</h2>A project puts several clips, videos, pictures, GIFs and sounds on one timeline. Start one here, or select clips in your library and choose Edit together.</div>`;
}
$('#prGrid').onclick = e => {
  const c = e.target.closest('.card'); if (!c) return; const p = projects.find(x => x.id === c.dataset.p), m = e.target.closest('[data-m]');
  if (!m) return openEditor({project: p.id});
  menu(m, [{text: 'Open', icon: 'edit', run: () => openEditor({project: p.id})}, {text: 'Rename', icon: 'text', run: async () => { const v = await askText('Rename project', 'Name', p.name); if (v) { await call('saveProject', {project: p.id, title: v}).catch(fail); refresh(); } }}, '-',
    {text: 'Delete', icon: 'trash', bad: true, run: async () => { if (await ask('Delete this project?', 'The clips in it stay in your library.', 'Delete', true)) { await call('deleteProject', {project: p.id}); refresh(); } }}]);
};
$('#prGrid').onkeydown = e => { if (e.key === 'Enter' && e.target.classList.contains('card')) e.target.click(); };

// ================= archive =================
$('#arSet').innerHTML = icon('gear') + 'Archive settings'; $('#arSet').onclick = () => { show('settings'); goSection('storage'); };
function renderArchive() {
  const before = archived.reduce((a, c) => a + c.archived.before, 0), after = archived.reduce((a, c) => a + c.archived.after, 0);
  $('#arCount').textContent = archived.length ? `${archived.length}, ${size(after)} (${size(Math.max(0, before - after))} saved)` : '';
  $('#arList').innerHTML = archived.length ? `<div class="rows"><div class="cards">${archived.map(c => `<div class="card" data-n="${esc(c.name)}" style="grid-template-columns:104px minmax(0,1fr) auto;cursor:default"><div class="th"><img src="/thumb/${enc(c.name)}?v=${c.modified}" alt="" loading="lazy"><span class="len">${clock(c.duration)}</span></div>
      <div class="inf"><b class="cut">${esc(bare(c.name))}</b><small class="cut">Recorded ${when(c.modified)}, archived ${when(c.archived.at)}, ${size(c.archived.before)} to ${size(c.archived.after)}</small></div>
      <span style="display:flex;gap:6px"><button class="sm" data-a="restore">${icon('restore')}Restore</button><button class="sm sq plain" data-a="find" title="Show the ZIP file" aria-label="Show the ZIP file">${icon('folder')}</button><button class="sm sq plain bad" data-a="del" title="Delete" aria-label="Delete">${icon('trash')}</button></span></div>`).join('')}</div></div>`
    : `<div class="empty"><h2>Nothing archived</h2>Rewind can pack clips you haven't used for months into ZIP files. It's ${S?.config.archive ? `on: clips unused for ${S.config.archive_months} months go here` : 'off until you switch it on in Settings'}.</div>`;
}
$('#arList').onclick = async e => {
  const b = e.target.closest('button'); if (!b) return; const name = b.closest('.card').dataset.n;
  if (b.dataset.a === 'find') return call('locateArchive', {name}).catch(fail);
  if (b.dataset.a === 'del') { if (await ask('Delete this archived clip?', 'Its ZIP file goes to the Recycle Bin.', 'Delete', true)) try { await call('deleteArchived', {name}); refresh(); } catch (x) { fail(x); } return; }
  b.disabled = true; b.textContent = 'Restoring';
  try { const n = await call('restore', {name}); say(`Restored as ${bare(n)}`); refresh(); } catch (x) { fail(x); renderArchive(); }
};

// ================= updates =================
let upd = {};
function setUpdate(u) {
  upd = u; renderNav(); const b = $('#banner'), f = u.found, on = f && u.stage !== 'error' && upd.hide !== f.version && localStorage.skip !== f.version;
  b.classList.toggle('hidden', !on);
  if (on) b.innerHTML = {downloading: `<span class="grow">Downloading Rewind ${esc(f.version)}, ${Math.round(u.progress * 100)}%</span><div class="bar"><i style="width:${u.progress * 100}%"></i></div><button class="sm" data-u="cancel">Cancel</button>`,
    ready: `<span class="grow">Rewind ${esc(f.version)} is downloaded and checked. Rewind closes for a moment to install it.</span><button class="sm primary" data-u="install">Install and restart</button>`, installing: '<span class="grow">Installing. Rewind opens again by itself.</span>'}[u.stage]
    || `<span class="grow">Rewind ${esc(f.version)} is available (${size(f.size)}).</span><button class="sm" data-u="notes">What's new</button><button class="sm primary" data-u="get">Download</button><button class="sm sq plain" data-u="skip" title="Hide until the next version" aria-label="Hide">${icon('x')}</button>`;
  if (view === 'settings') renderUpdates();
}
async function updateAction(a) {
  try {
    if (a === 'check') { if (!await call('updateCheck')) say("You're up to date"); }
    if (a === 'get') { localStorage.removeItem('skip'); await call('updateDownload'); } if (a === 'cancel') await call('updateCancel'); if (a === 'install') await call('updateInstall');
    if (a === 'skip') { localStorage.skip = upd.found.version; setUpdate(upd); }
    if (a === 'notes') dialog({title: `Rewind ${upd.found.version}`, wide: true, ok: 'Download', cancel: 'Close', html: `<pre style="max-height:50vh;font-family:var(--body);font-size:.84rem">${esc(upd.found.notes)}</pre>`}).then(v => v && updateAction('get'));
  } catch (e) { fail(e); }
}
$('#banner').onclick = e => { const b = e.target.closest('[data-u]'); if (b) updateAction(b.dataset.u); };

// ================= feedback =================
async function feedback() {
  let diag = ''; try { diag = await call('diagnostics'); } catch {}
  const mail = S?.feedbackTo, via = f => f.querySelector('[data-f=via]').value;
  const v = await dialog({title: 'Send feedback', wide: true, ok: 'Send', html: `<label class="f">What is it<select data-f="kind"><option value="idea">An idea or a comment</option><option value="bug">A problem</option></select></label>
      <label class="f">Send it<select data-f="via">${mail ? '<option value="mail">By email to the developer (private)</option>' : ''}<option value="issue">As a GitHub issue (public)</option></select></label>
      <label class="f">Message<textarea data-f="message" maxlength="8000" style="min-height:130px"></textarea></label>
      <label class="f" data-mail>Your email, if you'd like an answer<input type="email" data-f="replyTo"></label><label class="c"><input type="checkbox" data-f="diagnostics">Add technical details (helps with problems)</label><pre class="hidden" data-diag>${esc(diag)}</pre><p class="small" data-how style="margin:0"></p>`,
    ready: f => {
      const $f = n => f.querySelector(`[data-f=${n}]`), c = $f('diagnostics'), k = $f('kind');
      const up = () => {
        const m = via(f) === 'mail';
        f.querySelector('[data-diag]').classList.toggle('hidden', !c.checked); f.querySelector('[data-mail]').classList.toggle('hidden', !m); $f('replyTo').disabled = !m;
        f.querySelector('[data-ok]').textContent = m ? 'Send' : 'Continue on GitHub';
        f.querySelector('[data-how]').textContent = m ? 'Delivered by email through FormSubmit, an outside service.' : 'Opens Rewind\'s GitHub page in your browser with your text filled in. You need a GitHub account, and everyone can read issues there.';
      };
      c.onchange = $f('via').onchange = up; k.onchange = () => { if (k.value === 'bug') c.checked = true; up(); }; up();
    },
    check: async v => { if (v.message.trim().length < 3) throw new Error('Write a message first.'); await call(v.via === 'mail' ? 'feedback' : 'feedbackIssue', v); }
  });
  if (v) say(v.via === 'mail' ? 'Thank you, your message was sent' : 'Finish it in your browser');
}

// ---------- keys ----------
addEventListener('keydown', e => {
  if (e.target.matches?.('input,textarea,select') || $('.shade') || $('#edframe')) return;
  if (e.key === 'Escape') { if (picked.size) { picked.clear(); renderClips(); } else if (view === 'viewer') show('library'); else if (trail.length && !document.fullscreenElement) back(); }
  if (e.altKey && e.key === 'ArrowLeft') { e.preventDefault(); if (trail.length) back(); else if (view === 'viewer') show('library'); }
  if (view === 'library' && e.ctrlKey && e.key === 'a') { e.preventDefault(); visible().forEach(c => picked.add(c.name)); renderClips(); }
  if (view === 'library' && e.ctrlKey && e.key === 'f') { e.preventDefault(); $('#search').focus(); }
  if (view === 'library' && e.key === 'Delete' && picked.size) deleteClips([...picked]);
});
document.addEventListener('contextmenu', e => { if (!e.target.matches?.('input,textarea')) e.preventDefault(); });
