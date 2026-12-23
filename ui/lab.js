// The extra clip settings: what the switches are, and everything they switch on in the page.
'use strict';
const labOn = k => !!S?.config.lab?.[k];

// ---------- the switches ----------
/** [name, title, what it does, what it needs]; a function instead of a name draws the row by itself. */
const LAB = [
  ['Your clips', [
    ['moments', 'Find the loud moments', 'A strip under each clip shows how loud it gets and marks the loudest spots, which is usually where something happened. Click it to jump there.'],
    ['reel', 'Highlight reels', 'Select some clips, and Rewind puts the best few seconds of each into a new project. You can change everything before you export it.'],
    ['discord', 'Copy for Discord', 'Makes a copy small enough for Discord and puts it on the clipboard, so you can paste it into a chat. It\'s in the menu next to the upload button.'],
    [c => labOn('discord') && row('Size limit on Discord', '20 MB for everyone, 50 MB with Nitro Basic', seg('discord_mb', [[20, '20 MB'], [50, '50 MB']], c.discord_mb), 'sub2')],
    ['gif', 'Make GIFs', 'Turns up to 15 seconds of a clip into a GIF and puts it on the clipboard. It\'s in the same menu.'],
    ['look_back', 'Look back', 'Shows above your clips what you recorded on this day a year or some months ago, and what last week was like.'],
    ['name_by_game', 'Name clips after their game', 'New clips are called “Rocket League 2026-12-23 18-04” instead of “untitled”.']]],
  ['While you play', [
    [c => row('Mark a moment', 'A key that remembers the moment without saving a clip. The next clip that contains it shows where it is.', `<button class="key ${listening === 'mark_hotkey' ? 'listen' : ''}" data-key="mark_hotkey">${listening === 'mark_hotkey' ? 'Press a key' : c.mark_hotkey ? esc(prettyKey(c.mark_hotkey)) : 'None'}</button>${c.mark_hotkey ? '<button data-clearkey="mark_hotkey">Remove</button>' : ''}`)],
    ['auto_cs2', 'Clip multi-kills in Counter-Strike 2', 'Saves a clip by itself after several kills in one round. The game reports them through Valve\'s official interface: Rewind puts one small file (gamestate_integration_rewind.cfg) into the game\'s settings folder, and takes it out again when you switch this off. These clips stay on your PC until you share them.'],
    [c => labOn('auto_cs2') && row('Kills it takes', '<span id="autoSt">Looking for the game</span>', seg('auto_kills', [[2, '2'], [3, '3'], [4, '4'], [5, 'Ace']], c.auto_kills), 'sub2')],
    ['hide_window', 'Keep Rewind\'s window out of clips', 'It looks the same on your monitor, but clips, screenshots and people you share your screen with don\'t see it.'],
    ['streamer', 'Hide names in pop-ups', 'Pop-ups say that there is news, but not who it is from or what they wrote. For when others can see your screen.', 'social']]],
  ['Friends', [
    ['friend_playing', 'Tell me when a friend starts playing', 'A pop-up with the name of the game. Rewind looks about every three minutes, and not while a game is in front of you.', 'social'],
    ['suggest_tags', 'Suggest who to tag', 'Friends who are playing the same game right now, or are in other clips of it, come first when you tag somebody.', 'social'],
    ['hover_play', 'Play clips under the mouse', 'A clip in your feed plays without sound while the mouse rests on it.', 'social']]]];
function labRows(c) {
  const one = ([k, t, n, need]) => typeof k === 'function' ? k(c) || '' : need === 'social' && !c.social ? '' : row(t, n, `<label class="switch"><input type="checkbox" data-lab="${k}" ${c.lab?.[k] ? 'checked' : ''} aria-label="${esc(t)}"><span></span></label>`);
  return '<p class="small muted" style="margin:11px 0 4px">Switch on what you like. What\'s off does nothing in the background.</p>'
    + LAB.map(([t, l]) => [t, l.map(one).join('')]).filter(x => x[1]).map(([t, h]) => `<h3 class="sh">${t}</h3>${h}`).join('');
}
/** How it's going with Counter-Strike, for the settings page. */
async function autoSeen() {
  if (!$('#autoSt')) return; const a = await call('autoInfo').catch(() => null), e = $('#autoSt'); if (!e || !a) return;
  e.textContent = !a.found ? 'Counter-Strike 2 wasn\'t found on this PC' : a.trouble ? `It doesn't work right now: ${a.trouble}` : a.heard !== null ? `Works. The game last reported ${a.heard < 60 ? 'just now' : ago(Date.now() - a.heard * 1000)}` : 'Ready. If the game is running, start it again once';
}

// ---------- moments of a clip ----------
/** The strip under a clip: how loud it is, and what's marked. */
async function showMoments(c, v) {
  const on = labOn('moments'); if (!on && !c.marks.length) return;
  const m = on ? await call('moments', {name: c.name}).catch(() => null) : null; if (vw?.name !== c.name || !vEl.contains(v)) return;
  const len = c.duration || v.duration || 1;
  vw.moments = [...c.marks.map(x => ({at: x.at, text: x.text || 'Marked'})), ...(m?.peaks || []).filter(p => !c.marks.some(x => Math.abs(x.at - p) < 2.5)).map(at => ({at, text: 'Loud', loud: true}))].sort((a, b) => a.at - b.at);
  const s = m?.shape || []; if (!s.length && !vw.moments.length) return;
  const b = document.createElement('div'); b.className = 'mom'; b.title = 'Click to jump';
  b.innerHTML = (s.length > 1 ? `<svg viewBox="0 0 ${s.length - 1} 100" preserveAspectRatio="none" aria-hidden="true"><path d="M0 100${s.map((y, i) => `L${i} ${100 - y}`).join('')}L${s.length - 1} 100Z"/></svg>` : '')
    + vw.moments.map(x => `<i class="${x.loud ? 'loud' : ''}" style="left:${x.at / len * 100}%" title="${clock(x.at)} ${esc(x.text)}"></i>`).join('') + '<b></b>';
  const at = () => b.lastElementChild.style.left = clamp(v.currentTime / len, 0, 1) * 100 + '%', to = e => { const r = b.getBoundingClientRect(); v.currentTime = clamp((e.clientX - r.left) / r.width, 0, 1) * len; at(); };
  b.onpointerdown = e => { b.setPointerCapture(e.pointerId); to(e); }; b.onpointermove = e => { if (b.hasPointerCapture(e.pointerId)) to(e); };
  v.addEventListener('timeupdate', at); v.closest('.screen').append(b); at(); if (vw.tab === 'info') renderPane();
}
const momentChips = () => vw?.moments?.length ? `<h3>Moments</h3><div class="tagged">${vw.moments.map(m => `<button class="sm" data-jump="${m.at}"><b class="mono">${clock(m.at)}</b>${esc(m.text)}</button>`).join('')}</div>` : '';
/** A moment is best watched from a little before it. */
function jumpTo(at) { const v = vEl.querySelector('video'); v.currentTime = Math.max(0, at - 3); v.play().catch(() => {}); }

// ---------- copies for chats ----------
const labShares = names => [labOn('discord') && {text: 'Copy for Discord', icon: 'copy', run: () => { picked.clear(); if (view === 'library') renderClips(); share(names, 'discord'); }}, labOn('gif') && names.length === 1 && {text: 'Make a GIF', icon: 'image', run: () => gifDialog(names[0])}];
async function gifDialog(name) {
  const c = clip(name), here = vEl.querySelector('video'); if (!c) return; const now = view === 'viewer' && vw?.name === name ? here.currentTime : 0; here?.pause();
  let src = 'clip/' + enc(name), v; if (c.convert) try { src = (await call('prepare', {name})).video.split('/').map(enc).join('/'); } catch (e) { return fail(e); }
  const last = Math.max(0, c.duration - 1), from = clamp(now || (c.marks.at(-1)?.at ?? c.duration - 5) - 2, 0, last);
  const r = await dialog({title: 'Make a GIF', ok: 'Make the GIF', html: `<video class="gifv" muted playsinline></video><label class="f"><span>Starts at <span class="mono" data-at></span></span><input type="range" data-f="from" min="0" max="${last.toFixed(1)}" step=".1" value="${from.toFixed(1)}"></label>
      <div class="two"><label class="f">Length<select data-f="secs">${[2, 3, 5, 8, 10, 15].map(s => `<option value="${s}" ${s === 5 ? 'selected' : ''}>${s} seconds</option>`).join('')}</select></label><label class="f">Size<select data-f="lines"><option value="240">Small</option><option value="360" selected>Medium</option><option value="480">Large</option></select></label></div>
      <p class="small" style="margin:0">GIFs have no sound. This one is kept under 10 MB, so long ones get a smaller picture.</p>`,
    ready: f => {
      v = f.querySelector('video'); const s = f.querySelector('[data-f=from]'), n = f.querySelector('[data-f=secs]'), go = () => { v.currentTime = +s.value; v.play().catch(() => {}); };
      const draw = () => { s.style.setProperty('--p', last ? s.value / last * 100 + '%' : '0%'); f.querySelector('[data-at]').textContent = `${clock(Math.floor(s.value))}.${Math.round(s.value * 10) % 10}`; };
      s.oninput = () => { draw(); go(); }; n.onchange = go; v.ontimeupdate = () => { if (v.currentTime > +s.value + +n.value || v.currentTime < s.value - .4) go(); }; v.onended = go; v.src = '/' + src; draw(); go();
    }});
  if (v) { v.ontimeupdate = v.onended = null; v.pause(); v.removeAttribute('src'); v.load(); }
  if (r) share([name], 'gif', {piece: {from: +r.from, secs: +r.secs, lines: +r.lines}});
}

// ---------- highlight reels ----------
async function makeReel(names) {
  const look = p => say(`Looking for the best moments, ${Math.round(p * 100)}%`, '', 0); look(0);
  try { const project = await call('reel', {names}, look); $('#msg').className = ''; picked.clear(); openEditor({project}); } catch (e) { fail(e); }
}

// ---------- looking back ----------
const hidden = () => { try { return JSON.parse(localStorage.lookHid) || {}; } catch { return {}; } };
const monday = (d, weeks = 0) => new Date(d.getFullYear(), d.getMonth(), d.getDate() - (d.getDay() + 6) % 7 - weeks * 7);
/** Cards above the clips: this day some time ago, and in the first half of a week the one before. */
function lookBack() {
  if (!labOn('look_back') || filter.kind !== 'all' || query.trim() || picked.size) return '';
  const now = new Date(), hid = hidden(), out = [], day = now.toDateString();
  if (hid.day !== day) {
    const past = [10, 9, 8, 7, 6, 5, 4, 3, 2, 1].map(y => [y * 12, y === 1 ? 'A year ago today' : `${y} years ago today`]).concat([[6, 'Half a year ago today'], [3, 'Three months ago today'], [1, 'A month ago today']]);
    for (const [m, t] of past) {
      const d = new Date(now.getFullYear(), now.getMonth() - m, now.getDate()); if (d.getDate() !== now.getDate()) continue; // there was no 31st
      const l = clips.filter(c => new Date(c.modified).toDateString() === d.toDateString()); if (!l.length) continue;
      out.push(`<div class="lookb"><span class="pics">${l.slice(0, 3).map(c => `<button data-look="${esc(c.name)}" title="${esc(bare(c.name))}" aria-label="Watch ${esc(bare(c.name))}"><img src="/thumb/${enc(c.name)}?v=${c.modified}" alt=""></button>`).join('')}</span><span class="grow"><b>${t}</b><small>${l.length > 1 ? `${l.length} clips` : esc([bare(l[0].name), l[0].game].filter(Boolean).join(', '))}</small></span><button class="sm sq plain" data-lookx="day" title="Hide" aria-label="Hide">${icon('x')}</button></div>`); break;
    }
  }
  const a = monday(now, 1), b = monday(now);
  if ([1, 2, 3].includes(now.getDay()) && hid.week !== b.toDateString()) {
    const l = clips.filter(c => c.modified >= a && c.modified < b);
    if (l.length > 2) {
      const n = new Map(); for (const c of l) if (c.game) n.set(c.game, (n.get(c.game) || 0) + 1); const most = [...n].sort((x, y) => y[1] - x[1])[0], up = l.filter(c => c.uploads.length).length;
      out.push(`<div class="lookb"><span class="grow"><b>Your last week</b><small>${[plural(l.length, 'clip'), clock(l.reduce((s, c) => s + c.duration, 0)) + ' of video', most && `${most[1] === l.length ? 'all' : most[1]} from ${esc(most[0])}`, up && `${up} shared`].filter(Boolean).join(', ')}</small></span>${labOn('reel') ? `<button class="sm" data-lookreel>${icon('layers')}Make a highlight reel</button>` : ''}<button class="sm sq plain" data-lookx="week" title="Hide" aria-label="Hide">${icon('x')}</button></div>`);
    }
  }
  return out.length ? `<div class="looks">${out.join('')}</div>` : '';
}
$('#clips').addEventListener('click', e => {
  const b = e.target.closest('.looks button'); if (!b) return; e.stopImmediatePropagation(); const now = new Date();
  if (b.dataset.look) return openViewer(b.dataset.look);
  if (b.dataset.lookx) { localStorage.lookHid = JSON.stringify({...hidden(), [b.dataset.lookx]: b.dataset.lookx === 'day' ? now.toDateString() : monday(now).toDateString()}); return renderClips(); }
  const from = monday(now, 1), to = monday(now); makeReel(clips.filter(c => c.modified >= from && c.modified < to).sort((x, y) => x.modified - y.modified).map(c => c.name));
}, true);

// ---------- who's probably in it ----------
/** Friends who are likely in these clips, and why. */
function likely(names) {
  const out = new Map(); if (!labOn('suggest_tags')) return out;
  const l = names.map(clip).filter(c => c?.game), is = g => l.some(c => plainName(c.game) === plainName(g)), fresh = l.some(c => Date.now() - c.modified < 3 * 36e5);
  for (const f of friends || []) {
    const n = clips.filter(c => c.game && is(c.game) && !names.includes(c.name) && c.tagged.some(t => t.id === f.id)).length;
    if (fresh && f.game && is(f.game)) out.set(f.id, {n: 1000 + n, why: `Playing ${f.game} right now`}); else if (n) out.set(f.id, {n, why: `In ${plural(n, 'other clip')} of ${l[0].game}`});
  }
  return out;
}
