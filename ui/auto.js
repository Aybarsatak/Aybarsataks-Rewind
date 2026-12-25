// Clips Rewind saves by itself: the page about the games, their settings, and going through new ones.
'use strict';
const auto = () => S?.config.auto || {games: {}}, autoOn = () => !!auto().on;
const saveAuto = p => save({auto: {...auto(), ...p}}, true);
const saveGame = (id, p) => saveAuto({games: {...auto().games, [id]: {...auto().games[id], ...p}}});

// ---------- what happened in a clip ----------
const kindWeight = k => Math.max(0, ...(k || '').split(' ').map(x => S?.kinds?.[x]?.weight || 0));
const kindsOf = c => new Set(c.marks.flatMap(m => m.kind ? m.kind.split(' ') : []));
/** The most important thing in a clip. */
const best = c => c.marks.filter(m => m.kind).sort((a, b) => kindWeight(b.kind) - kindWeight(a.kind))[0];
const fresh = () => clips.filter(c => c.auto && c.fresh);
/** On a clip's picture: that Rewind saved it, and why. */
const autoMark = c => c.auto ? `<span class="mk hi ${c.fresh ? 'new' : ''}" title="${c.fresh ? 'New. ' : ''}Rewind saved this by itself">${icon('bolt')}${esc(best(c)?.text || 'Highlight')}</span>` : '';
/** The highlights' part of the bar above the clips. */
function autoBar() {
  if (filter.kind !== 'auto') return ''; const n = fresh().length;
  return `<button class="plain sm" data-a="type"><span class="cut">${esc(filter.type ? S.kinds[filter.type].name : 'Every moment')}</span>${icon('down')}</button>${n ? `<button class="sm" data-a="review">${icon('play')}Look through ${n} new</button>` : ''}`;
}
function typeMenu(at) {
  const n = {}; for (const c of clips) if (c.auto) for (const k of kindsOf(c)) n[k] = (n[k] || 0) + 1;
  const l = Object.keys(n).filter(k => S.kinds[k]).sort((a, b) => S.kinds[b].weight - S.kinds[a].weight), pick = type => () => onlyGame({kind: 'auto', ...(type ? {type} : {})});
  menu(at, [{text: 'Every moment', on: !filter.type, run: pick()}, l.length && '-', ...l.map(k => ({text: `${S.kinds[k].name} (${n[k]})`, on: filter.type === k, run: pick(k)}))]);
}
const noHighlights = () => autoOn() ? `<div class="empty"><h2>No highlights yet</h2>Rewind saves them by itself while you play a game it supports. They stay on this PC until you share them.<br><button data-v0="support">${icon('game')}Supported games</button></div>`
  : `<div class="empty"><h2>Clips that save themselves</h2>Rewind can notice what happens in your games, like a triple kill or a win, and save a clip of it without you pressing anything.<br><button class="primary" data-v0="support">${icon('bolt')}Choose your games</button></div>`;

// ---------- going through new ones ----------
let review = null; // {list, i}
function startReview(names) { review = {list: names, i: 0}; openViewer(names[0]); }
/** The bar above the video while going through them. */
const reviewBar = () => review ? `<div class="strip rev"><b>${review.i + 1} of ${review.list.length}</b><span class="muted cut grow">${esc(best(clip(vw.name) || {marks: []})?.text || '')}</span><button class="sm" data-r="back" ${review.i ? '' : 'disabled'} title="Back (Left)">${icon('back')}Back</button>
    <button class="sm bad" data-r="del" title="To the Recycle Bin (Delete)">${icon('trash')}Delete</button><button class="sm" data-r="skip" title="Decide later (Right)">Later${icon('right')}</button><button class="sm primary" data-r="keep" title="Keep it (Enter)">${icon('check')}Keep</button></div>` : '';
async function reviewDo(what) {
  if (!review || review.busy) return; const r = review, n = r.list[r.i]; r.busy = true;
  try {
    if (what === 'keep') await call('seen', {names: [n], keep: true});
    if (what === 'del') { stopVideo(); await call('delete', {names: [n]}); r.list.splice(r.i, 1); } else r.i += what === 'back' ? -1 : 1;
    r.busy = false; clips = clips.filter(c => what !== 'del' || c.name !== n);
    if (r.i >= r.list.length) { review = null; show('library'); say("That's all of them"); return refresh(); }
    openViewer(r.list[r.i]); refresh();
  } catch (e) { r.busy = false; fail(e); if (what === 'del') openViewer(n); }
}
vEl.addEventListener('click', e => { const b = e.target.closest('[data-r]'); if (b) reviewDo(b.dataset.r); });
addEventListener('keydown', e => {
  if (!review || view !== 'viewer' || e.ctrlKey || e.altKey || $('.shade') || $('#edframe') || e.target.matches?.('input,textarea,select')) return;
  const k = {Enter: 'keep', Delete: 'del', ArrowRight: 'skip', ArrowLeft: review.i ? 'back' : ''}[e.key]; if (k) { e.preventDefault(); e.stopPropagation(); reviewDo(k); }
}, true);

// ---------- the page about the games ----------
let info = null, infoTimer;
const LEVELS = {full: ['Fully supported', 'Confirmed to work, and Rewind recognizes everything there is to clip'], partial: ['Partially supported', 'Confirmed to work, but the game doesn\'t tell everything'],
  experimental: ['Experimental', 'Should work, but that isn\'t confirmed yet'], manual: ['Manual clipping only', 'Nothing can be recognized here. Your hotkey works as always']};
const eventsOn = g => g.events.filter(e => auto().games[g.id]?.events?.[e.id] ?? e.on);
/** What's going on with a game right now, in one line. */
function gameState(g) {
  const last = g.seen?.last ? `Last heard from it ${ago(g.seen.last)}` : '';
  if (g.trouble.length) return ['bad', g.trouble[0][0].toUpperCase() + g.trouble[0].slice(1)];
  if (g.level === 'manual') return ['', g.open ? 'Running now' : ''];
  if (!g.wanted) return ['', g.open ? 'Running now, but switched off here' : last];
  if (g.running.length) return ['live', g.heard !== null ? 'Running now, and Rewind hears from it' : 'Running now'];
  return ['', g.open ? 'Running now. Bring it to the front once' : g.here === false ? 'Not found on this PC' : last || 'Waiting for it to start'];
}
PAGES.support = {
  open(arg, y) {
    pg.innerHTML = `<div class="top">${backButton()}<h1>Supported games</h1><span class="count"></span><button class="sq plain" data-sp="set" title="Settings for automatic clips" aria-label="Settings for automatic clips">${icon('gear')}</button><label class="onoff">Automatic clips<span class="switch"><input type="checkbox" data-sp="on" ${autoOn() ? 'checked' : ''} aria-label="Automatic clips"><span></span></span></label></div><div class="scroll gms"></div>`;
    supportPaint(); loadInfo().then(() => { pg.querySelector('.scroll').scrollTop = y; }); clearInterval(infoTimer); infoTimer = setInterval(() => document.hidden || loadInfo(), 3000);
    findArt(['Valorant', 'League of Legends', 'Overwatch 2', 'Marvel Rivals', 'Dota 2', 'Deadlock']);
  },
  close() { clearInterval(infoTimer); }
};
async function loadInfo() { try { info = await call('autoInfo'); } catch (e) { return fail(e); } if (view === 'support') supportPaint(); }
let painted = '';
function supportPaint() {
  const box = pg.querySelector('.gms'), i = info; if (!box) return; if (!i) { box.innerHTML = '<div class="bar wait" style="width:160px;margin-top:20vh"><i></i></div>'; painted = ''; return; }
  const own = i.games.filter(g => g.wanted).length;
  const one = g => {
    const [cls, st] = gameState(g), on = new Set(eventsOn(g).map(e => e.id)), words = auto().games[g.id]?.words || [];
    return `<div class="gs ${g.wanted ? '' : 'idle'}" data-g="${g.id}" role="button" tabindex="0"><header>${g.id === 'any' ? `<span class="gp big">${icon('game')}</span>` : gamePic(g.name, 'big')}<div class="grow"><b class="cut">${esc(g.title)}</b><small class="cut ${cls}" title="${esc(st)}">${esc(st)}</small></div>
      ${g.level === 'manual' ? '' : `<label class="switch"><input type="checkbox" data-sp="game" ${g.wanted ? 'checked' : ''} aria-label="Automatic clips of ${esc(g.title)}"><span></span></label>`}</header>
      <div class="chips">${g.events.map(e => `<span class="chip ${g.wanted && on.has(e.id) ? 'on' : ''}">${esc(e.name)}</span>`).join('')}${words.map(w => `<span class="chip ${g.wanted ? 'on' : ''}">“${esc(w)}”</span>`).join('')}${g.level === 'manual' ? `<span class="small muted">${esc(g.limits[0])}</span>` : ''}</div></div>`;
  };
  const now = i.games.filter(g => g.open), h = `<div class="box supb">${autoOn() ? `<b>${own ? `Rewind clips ${plural(own, 'game')} by itself` : 'No game is switched on'}</b><p>${now.length ? `Running now: ${esc(now.map(g => g.title).join(', '))}.` : 'None of them is running right now.'} ${i.clips ? `Highlights take ${size(i.bytes)}${auto().max_gb ? ` of the ${auto().max_gb} GB they may use` : ''}.` : ''} Your hotkey works as always.</p>`
      : `<b>Automatic clips are off</b><p>Switched on, Rewind saves a clip when something happens in one of these games, like a triple kill or a win. The clips stay on this PC until you share them.</p><button class="primary sm" data-sp="start">${icon('bolt')}Switch on</button>`}</div>`
    + Object.entries(LEVELS).map(([k, [t, n]]) => { const l = i.games.filter(g => g.level === k); return l.length ? `<h2 class="gh">${t}<span>${n}</span></h2><div class="gss">${l.map(one).join('')}</div>` : ''; }).join('')
    + `<div class="box"><b>How Rewind learns what happens</b><p>Only in ways that games allow: what they officially tell other programs, files they write for you, and Rewind's own recording. It never reads a game's memory, puts nothing into it and changes none of its files, except for settings files that are made for this. That's why some games can't tell much. Rewind doesn't use what could get your account into trouble.</p></div>`;
  if (h === painted && box.children.length) return; painted = h; const y = box.scrollTop, f = document.activeElement?.closest?.('.gs')?.dataset.g, inner = document.activeElement?.dataset?.sp; box.innerHTML = h; box.scrollTop = y;
  if (f) { const e = box.querySelector(`[data-g="${f}"]`); (inner ? e?.querySelector(`[data-sp=${inner}]`) : e)?.focus({focusVisible: false}); }
}
async function autoSwitch(on) { await saveAuto({on}); if (view === 'support') { const s = pg.querySelector('[data-sp=on]'); if (s) s.checked = autoOn(); loadInfo(); } renderNav(); }
async function gameSwitch(id, on) { await saveGame(id, {on}); if (on && !autoOn()) { await autoSwitch(true); say('Automatic clips are on now'); } loadInfo(); }
pg.addEventListener('change', e => { const t = e.target.dataset?.sp; if (view !== 'support') return; if (t === 'on') autoSwitch(e.target.checked); if (t === 'game') gameSwitch(e.target.closest('.gs').dataset.g, e.target.checked); });
pg.addEventListener('click', e => {
  if (view !== 'support') return; const b = e.target.closest('[data-sp]')?.dataset.sp;
  if (b === 'set') { show('settings'); return goSection('auto'); } if (b === 'start') return autoSwitch(true);
  if (e.target.closest('.switch,.onoff')) return; const g = e.target.closest('.gs'); if (g) supportDialog(g.dataset.g);
});
pg.addEventListener('keydown', e => { if (view === 'support' && e.key === 'Enter' && e.target.classList.contains('gs')) supportDialog(e.target.dataset.g); });
// The empty library leads here.
document.addEventListener('click', e => { if (e.target.closest('[data-v0=support]')) { trail.length = 0; go('support'); } });

// ---------- one game ----------
const SECS = {before: [3, 5, 8, 10, 12, 15, 20, 30, 45, 60], after: [2, 3, 4, 6, 8, 10, 15, 20, 30, 60], cooldown: [0, 15, 30, 60, 120, 300, 600], combine: [0, 5, 10, 15, 20, 30, 45, 60]};
const secs = s => s === 0 ? 'None' : s < 60 ? `${s} seconds` : plural(s / 60, 'minute');
function supportDialog(id) {
  const g = info.games.find(x => x.id === id); if (!g) return; const mine = () => auto().games[id] || {};
  const draw = f => {
    const m = mine(), on = new Set(eventsOn(g).map(e => e.id)), [cls, st] = gameState(g), tick = (k, a, t) => `<label class="switch"><input type="checkbox" data-${k} ${a ? 'checked' : ''} aria-label="${esc(t)}"><span></span></label>`;
    const time = (k, t, n) => row(t, n, `<select data-own="${k}"><option value="">As everywhere (${secs(auto()[k])})</option>${SECS[k].map(s => `<option value="${s}" ${m[k] === s ? 'selected' : ''}>${secs(s)}</option>`).join('')}</select>`);
    f.querySelector('.gdl').innerHTML = `<div class="gdt">${id === 'any' ? `<span class="gp big">${icon('game')}</span>` : gamePic(g.name, 'big')}<div class="grow"><b>${LEVELS[g.level][0]}</b><small class="${cls}">${esc(st)}</small></div></div>
      <p>${esc(g.how)}${g.promised && g.level === 'experimental' ? ` Once that has worked on this PC, it counts as ${LEVELS[g.promised][0].toLowerCase()}.` : ''}</p>${g.setup ? `<p>${esc(g.setup)}</p>` : ''}
      ${g.level === 'manual' ? '' : `<h3>What saves a clip</h3>${g.events.map(e => row(esc(e.name), g.seen?.kinds?.[e.id] ? `Seen ${g.seen.kinds[e.id] === 1 ? 'once' : g.seen.kinds[e.id] + ' times'} on this PC` : '', tick(`ev="${e.id}"`, on.has(e.id), e.name))).join('')}
      <h3>Your own words</h3><p>Rewind also saves a clip when one of these appears on the screen. For games that write something of their own, like the ones on Roblox.</p>
      <div class="tagged">${(m.words || []).map(w => `<span class="chip">${esc(w)}<button type="button" data-unword="${esc(w)}" title="Remove" aria-label="Remove ${esc(w)}">${icon('x')}</button></span>`).join('')}<input type="text" data-word placeholder="Add words" aria-label="Add words" maxlength="40" spellcheck="false" style="width:160px;height:26px"><button type="button" class="sm" data-find>${icon('search')}Find them in a clip</button></div>
      <h3>How long</h3>${time('before', 'Before it happened', '')}${time('after', 'After it happened', '')}${time('cooldown', 'Pause between clips', '')}`}
      ${g.limits.length ? `<h3>What doesn't work</h3><ul>${g.limits.map(l => `<li>${esc(l)}</li>`).join('')}</ul>` : ''}${g.legal ? `<p class="small">${esc(g.legal)}</p>` : ''}`;
  };
  dialog({title: g.title, wide: true, ok: 'Done', cancel: null, html: '<div class="gdl"></div>', ready: (f, end) => {
    const set = async p => { const at = f.scrollTop; await saveGame(id, p); draw(f); f.scrollTop = at; loadInfo(); }; draw(f);
    const word = async v => { v = v.trim().replace(/\s+/g, ' '); const w = mine().words || []; if (v.length < 2 || w.some(x => x.toLowerCase() === v.toLowerCase())) return; await set({words: [...w, v]}); if (!g.wanted) { g.wanted = true; gameSwitch(id, true); } f.querySelector('[data-word]')?.focus(); };
    f.addEventListener('change', e => { const t = e.target, d = t.dataset; if (d.ev) set({events: {...mine().events, [d.ev]: t.checked}}); if (d.own) set({[d.own]: t.value === '' ? null : +t.value}); if ('word' in d) word(t.value); });
    f.addEventListener('keydown', e => { if (e.key === 'Enter' && 'word' in e.target.dataset) { e.preventDefault(); word(e.target.value); } });
    f.addEventListener('click', e => { const b = e.target.closest('button'); if (!b) return; if (b.dataset.unword) set({words: mine().words.filter(w => w !== b.dataset.unword)}); if ('find' in b.dataset) { end(null); wordDialog(id); } });
  }}).then(() => { if (view === 'support') loadInfo(); });
}
/** From a clip's page: let Rewind save what's on the screen right now by itself next time. */
async function likeThis(name) {
  const v = vEl.querySelector('video'), at = v.currentTime; v.pause(); await loadInfo(); if (!info) return;
  const g = info.games.find(x => x.name === clip(name).game) || info.games.find(x => x.id === 'any');
  if (g.level === 'manual') return say(g.limits[0], '', 7000);
  wordDialog(g.id, name, at);
}
/** Pick words from the picture of a clip. */
async function wordDialog(id, name = '', at = 0) {
  if (!info) await loadInfo(); const g = info?.games.find(x => x.id === id); if (!g) return; const known = new Set(info.games.filter(x => x.id !== 'any').map(x => x.name));
  const l = clips.filter(c => id === 'any' ? !known.has(c.game) : c.game === g.name).slice(0, 60); if (name && !l.some(c => c.name === name)) l.unshift(clip(name));
  if (!l.length) return say(`There's no clip of ${g.title} yet. Save one with ${prettyKey(status.hotkey || 'F8')} when the words are on the screen`, '', 7000);
  let v; await dialog({title: 'Which words should save a clip?', wide: true, ok: 'Done', cancel: null, html: `<p>Go to a moment where they are on the screen, then let Rewind read it.</p><label class="f">Clip<select data-clip>${l.map(c => `<option value="${esc(c.name)}" ${c.name === name ? 'selected' : ''}>${esc(bare(c.name))}, ${when(c.modified)}</option>`).join('')}</select></label>
      <video class="gifv" muted playsinline></video><label class="f"><span class="mono" data-at></span><input type="range" min="0" step=".1"></label><button type="button" data-read>${icon('search')}Read the words</button><div class="tagged" data-words style="margin-top:14px;min-height:26px"></div>`,
    ready: f => {
      v = f.querySelector('video'); const s = f.querySelector('input[type=range]'), out = f.querySelector('[data-words]'), sel = f.querySelector('[data-clip]'), read = f.querySelector('[data-read]');
      const load = async () => { const c = clip(sel.value); out.innerHTML = ''; s.max = Math.max(.1, c.duration - .1).toFixed(1); s.value = c.name === name ? at : best(c)?.at ?? c.duration * .5; draw(); let src = 'clip/' + enc(c.name); if (c.convert) try { src = (await call('prepare', {name: c.name})).video.split('/').map(enc).join('/'); } catch (e) { return fail(e); } if (sel.value === c.name) { v.src = '/' + src; v.currentTime = +s.value; } };
      const draw = () => { s.style.setProperty('--p', s.value / s.max * 100 + '%'); f.querySelector('[data-at]').textContent = clock(+s.value); };
      s.oninput = () => { draw(); v.currentTime = +s.value; }; sel.onchange = load; load();
      read.onclick = async () => {
        read.disabled = true; out.innerHTML = '<div class="bar wait" style="width:120px"><i></i></div>';
        try { const w = await call('clipWords', {name: sel.value, at: +s.value}); out.innerHTML = w.length ? w.map(x => `<button type="button" class="sm" data-w="${esc(x)}">${icon('plus')}${esc(x)}</button>`).join('') : '<span class="muted small">There are no words in this picture that are large enough.</span>'; } catch (e) { out.innerHTML = ''; fail(e); } read.disabled = false;
      };
      out.onclick = async e => { const b = e.target.closest('[data-w]'); if (!b) return; b.disabled = true; const w = auto().games[id]?.words || []; if (!w.includes(b.dataset.w)) await saveGame(id, {words: [...w, b.dataset.w]}); b.innerHTML = icon('check') + esc(b.dataset.w); if (!g.wanted) { g.wanted = true; gameSwitch(id, true); } else say(`“${b.dataset.w}” saves a clip from now on`); };
    }});
  if (v) { v.removeAttribute('src'); v.load(); } if (view === 'support') { await loadInfo(); supportDialog(id); }
}

// ---------- settings ----------
function autoRows(c) {
  const a = c.auto, pick = (k, t) => `<select data-auto="${k}">${SECS[k].map(s => `<option value="${s}" ${a[k] === s ? 'selected' : ''}>${k === 'combine' && !s ? 'Only if they overlap' : secs(s)}</option>`).join('')}${SECS[k].includes(a[k]) ? '' : `<option selected value="${a[k]}">${secs(a[k])}</option>`}</select>`, one = (k, o) => seg('', o, a[k]).replace('data-seg=""', `data-autoseg="${k}"`), tick = (k, t) => `<label class="switch"><input type="checkbox" data-autosw="${k}" ${a[k] ? 'checked' : ''} aria-label="${esc(t)}"><span></span></label>`;
  return row('Save clips by itself', 'When something happens in a game Rewind supports, like a triple kill or a win, it saves a clip without you pressing anything. These clips stay on this PC until you share them.', tick('on', 'Save clips by itself')) + (!a.on ? row('Supported games', 'What works in which game', `<button data-v0="support">${icon('game')}Look at them</button>`)
    : row('Games and moments', '<span id="auSt">Looking</span>', `<button data-v0="support">${icon('game')}Choose</button>`)
    + row('Before it happened', 'How much a clip shows before the first moment', pick('before')) + row('After it happened', '', pick('after')) + row('Keep moments together', 'What happens within this time goes into one clip', pick('combine')) + row('Pause between clips', 'So long there\'s no other clip, unless something better happens', pick('cooldown'))
    + row('Tell me', '', one('notify', [['all', 'Pop-up and sound'], ['popup', 'Pop-up'], ['after', 'Once after the game'], ['none', 'Never']]))
    + row('Space for these clips', '<span id="auSize"></span> When it\'s more, the oldest go to the Recycle Bin. Clips you keep, star, edit, share or sort stay and don\'t count.', one('max_gb', [[5, '5 GB'], [10, '10 GB'], [25, '25 GB'], [50, '50 GB'], [0, 'No limit']]))
    + row('When I get loud', 'In every game: a clip when your microphone hears that you got a lot louder than usual. Rewind only measures how loud it is.', tick('loud', 'When I get loud')));
}
/** How it's going, for the settings page. */
async function autoSeen() {
  if (!$('#auSt')) return; const i = await call('autoInfo').catch(() => null); if (!i || !$('#auSt')) return; info = i;
  const on = i.games.filter(g => g.wanted), now = on.filter(g => g.running.length); $('#auSt').textContent = (on.length ? on.map(g => g.title).join(', ') : 'None is switched on') + (now.length ? `. Running now: ${now.map(g => g.title).join(', ')}` : '');
  $('#auSize').textContent = i.clips ? `They take ${size(i.bytes)} now.` : 'There are none yet.';
}
$('#settings').addEventListener('change', async e => { const d = e.target.dataset; if (d.auto) saveAuto({[d.auto]: +e.target.value}); if (d.autosw) { await saveAuto({[d.autosw]: e.target.checked}); renderNav(); } });
$('#settings').addEventListener('click', e => { const b = e.target.closest('[data-autoseg] button'); if (b) saveAuto({[b.parentElement.dataset.autoseg]: JSON.parse(b.dataset.v)}); });
