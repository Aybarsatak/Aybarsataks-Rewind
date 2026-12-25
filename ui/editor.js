// The full-page editor. It lives in a frame that is created when it opens and removed when
// it closes, so its videos, sounds and memory are gone afterwards.
'use strict';
const app = parent.rewind, $ = s => document.querySelector(s), $$ = s => [...document.querySelectorAll(s)];
const enc = encodeURIComponent, clamp = (v, a, b) => Math.min(Math.max(v, a), b), uid = () => Math.random().toString(36).slice(2, 10);
const esc = s => String(s ?? '').replace(/[&<>"']/g, c => ({'&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;'}[c]));
const time = s => { s = Math.max(0, s || 0); const m = Math.floor(s / 60); return m + ':' + (s - m * 60).toFixed(2).padStart(5, '0'); };
const bare = n => (n || '').replace(/\.[a-z0-9]{2,4}$/i, '');
const Q = new URLSearchParams(location.search);
window.themeChanged = () => { Theme.ui = app.ui; Theme.apply(document); drawRuler(); };
Theme.ui = app.ui; Theme.apply(document);

let clipName = Q.get('clip') || '', projectId = Q.get('project') || '', P = null, sel = null, T = 0, FPS = 60;
const src = new Map(); // what's behind each item: name/asset -> {url, duration, width, height, still, tracks, files}

// ================= opening =================
const key = it => it.kind === 'asset' ? 'a:' + it.asset : 'c:' + it.name;
const isGif = a => /\.gif$/i.test(a), isPic = a => /\.(png|jpe?g|webp|bmp)$/i.test(a);
const assetUrl = a => '/asset/' + enc(isGif(a) ? a + '.webm' : a);
/** Get a clip or imported file ready to play. */
async function source(it) {
  const k = key(it); if (src.has(k)) return src.get(k);
  let s;
  if (it.kind === 'asset') {
    const m = P.media.find(m => m.asset === it.asset) || {};
    s = {url: assetUrl(it.asset), still: isPic(it.asset), duration: m.duration || 0, width: m.width, height: m.height, tracks: [], files: [], audio: m.audio};
  } else {
    const r = await app.call('prepare', {name: it.name}, p => wait(`Getting “${bare(it.name)}” ready, ${Math.round(p * 100)}%`));
    s = {...r, url: '/' + r.video.split('/').map(enc).join('/'), still: false};
    const apps = s.tracks.some(t => t.id.startsWith('app:')); s.mix = s.tracks.map((t, i) => ({...t, file: s.files[i]})).filter(t => !apps || t.id !== 'pc');
  }
  src.set(k, s); return s;
}
function wait(t) { $('#wait').classList.toggle('hidden', !t); if (t) $('#waitTx').textContent = t; }
const blank = () => ({v: 3, aspect: 'auto', items: [], overlays: [], sounds: [], volumes: {}, fadeIn: 0, fadeOut: 0, media: []});
function adopt(e) {
  const p = Object.assign(blank(), JSON.parse(JSON.stringify(e || {})));
  for (const x of [...p.items, ...p.overlays, ...p.sounds]) x.id = x.id || uid();
  for (const o of p.overlays) o.kind = o.text !== undefined ? 'text' : isGif(o.asset) ? 'gif' : isPic(o.asset) ? 'image' : 'video';
  const have = new Set(p.media.map(m => m.asset)), add = (x, kind) => { if (x.asset && !have.has(x.asset) && kind !== 'text') { have.add(x.asset); p.media.push({asset: x.asset, kind, name: x.name || x.asset, duration: x.full || 0, width: 0, height: 0, audio: kind === 'audio'}); } };
  p.overlays.forEach(o => add(o, o.kind)); p.sounds.forEach(s => add(s, 'audio'));
  return p;
}
let firstEdit = null;
async function open() {
  try {
    if (clipName) {
      app.call('openClip', {name: clipName});
      const r = await app.call('prepare', {name: clipName}, p => wait(`Getting the clip ready, ${Math.round(p * 100)}%`));
      firstEdit = {...blank(), items: [{kind: 'clip', name: clipName, in: 0, out: r.duration}]};
      P = adopt(r.edit && r.edit.items?.length ? r.edit : firstEdit); FPS = r.fps || 60; $('#title').value = bare(clipName);
    } else { const r = await app.call('project', {project: projectId}); P = adopt(r.edit); $('#title').value = r.name; }
    const gone = new Set();
    for (const it of P.items) try { await source(it); } catch { gone.add(it.id); }
    if (gone.size) { P.items = P.items.filter(i => !gone.has(i.id)); app.say(`${gone.size} missing clip${gone.size > 1 ? 's were' : ' was'} taken off the timeline`, 'bad', 6000); }
  } catch (e) { app.fail(e); return app.closeEditor(); }
  wait(''); $('#aspect').value = P.aspect; $('#saved').textContent = ''; renderAll(); seek(0); renderBin();
}

// ================= time =================
const len = it => Math.max(0, it.out - it.in) / (it.speed || 1);
const total = () => P.items.reduce((a, i) => a + len(i), 0);
const startOf = i => { let a = 0; for (let k = 0; k < i; k++) a += len(P.items[k]); return a; };
function at(t) { let a = 0; for (let i = 0; i < P.items.length; i++) { const l = len(P.items[i]); if (t < a + l - 1e-6 || i === P.items.length - 1) return {i, src: P.items[i].in + clamp(t - a, 0, l) * (P.items[i].speed || 1)}; a += l; } return {i: -1, src: 0}; }

// ================= sound graph =================
let ctx, mainGain;
function graph() { if (ctx) return; ctx = new AudioContext(); mainGain = ctx.createGain(); mainGain.connect(ctx.destination); }
function wire(el, to) { graph(); const g = ctx.createGain(); ctx.createMediaElementSource(el).connect(g).connect(to || mainGain); return g; }

// ================= player: two decks, so the next piece is ready before it's needed =================
const mediaEls = $$('.deck'), decks = [0, 1].map(n => ({v: mediaEls[n * 2], img: mediaEls[n * 2 + 1], id: '', url: '', key: '', tracks: []}));
let act = 0, cur = -1, playing = false, clock0 = 0, raf = 0;
const jump = (el, t) => { if (el.seeking) { el.want = t; return; } if (Math.abs(el.currentTime - t) > .003) el.currentTime = t; };
for (const d of decks) { d.v.onseeked = () => { if (d.v.want != null) { const w = d.v.want; d.v.want = null; jump(d.v, w); } }; d.v.onerror = () => { if (d.v.src && d.url) app.say('This video can\'t be played here', 'bad'); }; }
function load(d, i, t) {
  const it = P.items[i]; d.id = it ? it.id : ''; if (!it) return;
  const s = src.get(key(it)); if (!s) return;
  if (s.still) { if (d.img.getAttribute('src') !== s.url) d.img.src = s.url; d.still = true; d.v.pause(); }
  else {
    d.still = false;
    if (d.key !== key(it)) {
      d.key = key(it); d.url = s.url; d.v.want = null; d.v.src = s.url; if (!d.gain) d.gain = wire(d.v);
      const mix = s.mix || []; while (d.tracks.length < mix.length) { const el = new Audio(); el.preload = 'auto'; d.tracks.push({el, gain: wire(el)}); }
      d.tracks.forEach((k, n) => { k.id = mix[n]?.id || ''; if (mix[n]) k.el.src = '/cache/' + enc(mix[n].file); else if (k.el.src) { k.el.pause(); k.el.removeAttribute('src'); k.el.load(); } });
    }
    jump(d.v, t); for (const k of d.tracks) if (k.id) jump(k.el, t);
  }
  for (const e of [d.v, d.img]) e.classList.toggle('fill', it.fit === 'fill');
  rate(d, it); gains(d, it);
}
function rate(d, it) { const r = it.speed || 1; for (const e of [d.v, ...d.tracks.map(k => k.el)]) { e.defaultPlaybackRate = r; e.playbackRate = r; } }
function gains(d, it) {
  const v = it.muted ? 0 : it.volume ?? 1; if (d.gain) d.gain.gain.value = it.kind === 'asset' ? v : 0;
  for (const k of d.tracks) if (k.id) k.gain.gain.value = v * (P.volumes[k.id] ?? 1);
}
function showDeck() { decks.forEach((d, n) => { const on = n === act && cur >= 0; d.v.classList.toggle('on', on && !d.still); d.img.classList.toggle('on', on && !!d.still); }); }
function ready() { const d = decks[1 - act], n = P.items[cur + 1]; if (n && d.id !== n.id + '|' + n.in) { load(d, cur + 1, n.in); d.id = n.id + '|' + n.in; } }
function seek(t) {
  T = clamp(t, 0, total()); const l = at(T); if (l.i !== cur && l.i >= 0) { const o = decks[1 - act]; halt(decks[act]); if (o.key === key(P.items[l.i])) act = 1 - act; }
  cur = l.i; if (cur >= 0) { load(decks[act], cur, l.src); clock0 = performance.now() - (T - startOf(cur)) * 1000; if (playing) go(decks[act]); }
  showDeck(); if (playing) ready(); extras(true); paint();
}
const halt = d => { d.v.pause(); for (const k of d.tracks) k.el.pause(); };
function go(d) { if (d.still) return; const p = d.v.play(); p && p.catch(() => {}); for (const k of d.tracks) if (k.id) { jump(k.el, d.v.currentTime); k.el.play().catch(() => {}); } }
function play() {
  if (!P.items.length) return; graph(); ctx.resume(); if (T >= total() - .03) seek(0);
  playing = true; clock0 = performance.now() - (T - startOf(cur)) * 1000; go(decks[act]); ready(); extras(true); btn(); if (!raf) raf = requestAnimationFrame(tick);
}
function stop() { playing = false; decks.forEach(halt); extras(true); btn(); if (ctx) ctx.suspend(); }
function btn() { $('#play').innerHTML = icon(playing ? 'pause' : 'play'); $('#play').setAttribute('aria-label', playing ? 'Pause' : 'Play'); }
function tick() {
  raf = 0; if (!playing || !P.items.length) return;
  let it = P.items[cur], d = decks[act], s0 = startOf(cur), end;
  if (d.still) { T = s0 + (performance.now() - clock0) / 1000; end = T >= s0 + len(it); }
  else {
    const c = d.v.currentTime; if (!d.v.seeking) T = s0 + clamp((c - it.in) / (it.speed || 1), 0, len(it)); end = d.v.ended || !d.v.seeking && c >= it.out - .012;
    for (const k of d.tracks) if (k.id && !k.el.seeking && Math.abs(k.el.currentTime - c) > .08) k.el.currentTime = c;
  }
  if (end) {
    if (cur + 1 >= P.items.length) { T = total(); stop(); paint(); return; }
    halt(d); cur++; act = 1 - act; const n = P.items[cur]; if (decks[act].id !== n.id + '|' + n.in) load(decks[act], cur, n.in);
    T = startOf(cur); clock0 = performance.now(); go(decks[act]); showDeck(); ready();
  }
  extras(false); paint(); follow(); raf = requestAnimationFrame(tick);
}

// ---------- pictures, GIFs, videos and sounds over the main track ----------
const live = new Map(); // overlay or sound id -> {el, gain, box}
function extras(force) {
  if (!P) return; const all = new Set();
  for (const o of P.overlays) {
    all.add(o.id); let x = live.get(o.id); const on = T >= o.start && T < o.end && !o.hidden, moving = o.kind === 'gif' || o.kind === 'video';
    if (!x || x.asset !== o.asset) {
      const box = x?.box || document.createElement('div'); if (!x) { box.className = 'ov'; box.dataset.id = o.id; }
      const el = document.createElement(moving ? 'video' : 'img'); if (moving) { el.playsInline = true; el.muted = o.kind === 'gif'; el.loop = o.kind === 'gif'; el.preload = 'auto'; } el.draggable = false; el.src = assetUrl(o.asset);
      box.replaceChildren(el, ...['nw', 'ne', 'sw', 'se'].map(c => { const b = document.createElement('b'); b.dataset.c = c; return b; })); if (!x) $('#ovl').append(box);
      x = {el, box, asset: o.asset, gain: o.kind === 'video' ? wire(el, (graph(), ctx.destination)) : null}; live.set(o.id, x);
    }
    const picked = sel?.id === o.id; x.box.style.display = on || picked && !playing ? '' : 'none'; x.box.style.opacity = on ? 1 : .4; x.el.style.opacity = o.opacity ?? 1;
    x.box.classList.toggle('sel', picked);
    if (moving) {
      const d = o.kind === 'gif' ? x.el.duration || 1 : 1e9, want = ((o.offset || 0) + clamp(T - o.start, 0, 1e9)) % d; if (x.gain) x.gain.gain.value = o.muted ? 0 : o.volume ?? 1;
      if (on && playing) { if (x.el.paused) { jump(x.el, want); x.el.play().catch(() => {}); } else if (!x.el.seeking && Math.abs(x.el.currentTime - want) > .25 && Math.abs(x.el.currentTime - want) < d - .3) x.el.currentTime = want; }
      else { if (!x.el.paused) x.el.pause(); if (force && (on || picked)) jump(x.el, want); }
    }
  }
  for (const s of P.sounds) {
    all.add(s.id); let x = live.get(s.id); if (!x) { const el = new Audio(assetUrl(s.asset)); el.preload = 'auto'; x = {el, asset: s.asset, gain: wire(el, (graph(), ctx.destination))}; live.set(s.id, x); }
    const on = T >= s.at && T < s.at + s.duration && !s.muted, want = (s.offset || 0) + T - s.at; let v = s.volume ?? 1;
    if (s.fadeIn > 0) v *= clamp((T - s.at) / s.fadeIn, 0, 1); if (s.fadeOut > 0) v *= clamp((s.at + s.duration - T) / s.fadeOut, 0, 1); x.gain.gain.value = v;
    if (on && playing) { if (x.el.paused || Math.abs(x.el.currentTime - want) > .15 && !x.el.seeking) { x.el.currentTime = want; x.el.play().catch(() => {}); } } else if (!x.el.paused) x.el.pause();
  }
  for (const [id, x] of live) if (!all.has(id)) { drop(x); live.delete(id); }
  // Stacking follows the list's order.
  P.overlays.forEach((o, i) => { live.get(o.id).box.style.zIndex = i; });
}
function drop(x) { if (x.el.pause) { x.el.pause(); x.el.removeAttribute('src'); x.el.load(); } else x.el.removeAttribute('src'); x.box?.remove(); }
let fr = {w: 1, h: 1};
function shape() {
  const f = P.items[0] && src.get(key(P.items[0])), w = f?.width || 1920, h = f?.height || 1080, [a, b] = {'16:9': [16, 9], '9:16': [9, 16], '1:1': [1, 1], '4:3': [4, 3]}[P.aspect] || [w, h];
  const st = $('#stage').getBoundingClientRect(), k = Math.min((st.width - 24) / a, (st.height - 24) / b); fr = {w: a * k, h: b * k, ratio: a / b, px: Math.min(w, h)};
  Object.assign($('#frame').style, {width: fr.w + 'px', height: fr.h + 'px', left: (st.width - fr.w) / 2 + 'px', top: (st.height - fr.h) / 2 + 'px'});
}
/** Everything that depends on the current time. */
function paint() {
  const D = total(); $('#head').style.transform = `translateX(${T * pps}px)`; $('#tNow').textContent = time(T);
  for (const o of P.overlays) { const b = live.get(o.id)?.box; if (b) Object.assign(b.style, {left: o.x * 100 + '%', top: o.y * 100 + '%', width: o.w * 100 + '%', height: o.h * 100 + '%'}); }
  let f = 0; if (P.fadeIn > 0 && T < P.fadeIn) f = 1 - T / P.fadeIn; if (P.fadeOut > 0 && T > D - P.fadeOut) f = Math.max(f, 1 - (D - T) / P.fadeOut);
  $('#fade').style.opacity = f; if (mainGain) mainGain.gain.value = 1 - f;
}

// ================= changes, undo, saving =================
let undoS = [], redoS = [], saveT = 0, dirty = false;
function mark() { undoS.push(JSON.stringify(P)); if (undoS.length > 200) undoS.shift(); redoS = []; }
/** Make a change that can be undone. */
function edit(fn, opt = {}) { mark(); fn(); changed(opt); }
function changed({where} = {}) { if (sel && !find()) sel = null; T = clamp(where ?? T, 0, total()); decks.forEach(d => d.id = ''); renderAll(); seek(T); touch(); }
function history(from, to) { if (!from.length) return; const media = P.media; to.push(JSON.stringify(P)); P = JSON.parse(from.pop()); for (const m of media) if (!P.media.some(x => x.asset === m.asset)) P.media.push(m); $('#aspect').value = P.aspect; Promise.all(P.items.map(source)).then(() => changed()).catch(app.fail); }
function touch() { dirty = true; $('#saved').textContent = 'Saving'; clearTimeout(saveT); saveT = setTimeout(flush, 500); $('#undo').disabled = !undoS.length; $('#redo').disabled = !redoS.length; }
function untouched() {
  const i = P.items[0]; return clipName && P.items.length === 1 && i.kind === 'clip' && i.name === clipName && i.in < .04 && i.out > (src.get(key(i))?.duration || 0) - .04 && (i.speed || 1) === 1 && (i.volume ?? 1) === 1 && !i.muted
    && !P.overlays.length && !P.sounds.length && !P.media.length && !P.fadeIn && !P.fadeOut && P.aspect === 'auto' && Object.values(P.volumes).every(v => v === 1);
}
async function flush() {
  clearTimeout(saveT); if (!dirty || !P) return; dirty = false; const e = JSON.parse(JSON.stringify(P));
  try { if (clipName) await app.call('saveEdit', {name: clipName, edit: untouched() ? null : e}); else await app.call('saveProject', {project: projectId, edit: e}); if (!dirty) $('#saved').textContent = 'Saved'; }
  catch (x) { dirty = true; $('#saved').textContent = 'Not saved'; app.fail(x); }
}
async function leave() {
  if (leave.on) return; leave.on = true; stop(); await flush();
  for (const d of decks) { d.v.removeAttribute('src'); d.v.load(); d.img.removeAttribute('src'); for (const k of d.tracks) { k.el.removeAttribute('src'); k.el.load(); } } for (const x of live.values()) drop(x); live.clear();
  try { await ctx?.close(); } catch {} app.closeEditor();
}

// ================= timeline =================
let pps = 20, snapOn = true, rowsNow = [];
const box = $('#lanes'), view = () => box.clientWidth;
const fitPps = () => Math.max(.02, (view() - 60) / Math.max(total(), 1)), maxPps = () => Math.max(240, fitPps() * 4);
function setZoom(z, keepX) { const x = keepX ?? clamp(T * pps - box.scrollLeft, 0, view()), t = (box.scrollLeft + x) / pps; $('#zoom').value = clamp(z, 0, 100); zoomed(); box.scrollLeft = t * pps - x; }
function zoomed() { const z = +$('#zoom').value, f = fitPps(); $('#zoom').style.setProperty('--p', z + '%'); pps = f * (maxPps() / f) ** (z / 100); renderRows(); paint(); }
/** Which row each overlay and sound goes in: never two at once in one row, and later ones above. */
function pack(list, a, b, stacked) {
  const rows = []; list.forEach((x, i) => { let r = 0; if (stacked) { for (let k = 0; k < i; k++) if (list[k].start < b(x) && a(x) < list[k].end) r = Math.max(r, list[k]._r + 1); } else while (rows[r]?.some(y => a(y) < b(x) && a(x) < b(y))) r++; (rows[r] = rows[r] || []).push(x); Object.defineProperty(x, '_r', {value: r, writable: true, configurable: true, enumerable: false}); }); return rows;
}
const LBL = {image: 'Picture', gif: 'GIF', video: 'Video', text: 'Text'};
function renderRows() {
  if (!P) return; const D = total(), w = Math.max(D * pps + 200, view()), px = v => (v * pps).toFixed(1) + 'px';
  const ov = pack(P.overlays, o => o.start, o => o.end, true).reverse(), so = pack(P.sounds, s => s.at, s => s.at + s.duration), on = x => sel?.id === x.id ? 'sel' : '';
  const blk = (c, x, a, l, text, style = '') => `<div class="bk ${c} ${on(x)}" data-id="${x.id}" style="left:${px(a)};width:${Math.max(l * pps, 6).toFixed(1)}px;${style}"><em data-e="l"></em><span>${text}</span><em data-e="r"></em></div>`;
  let h = '', hd = '<div class="hd rul"></div>', a = 0;
  for (const r of ov.length ? ov : [[]]) { h += `<div class="ln" data-k="o">${r.map(o => blk('o' + (o.hidden ? ' off' : ''), o, o.start, o.end - o.start, esc(o.kind === 'text' ? o.text : o.name || LBL[o.kind]))).join('')}${r.length ? '' : '<span class="tip">Text, pictures, GIFs and videos on top go here</span>'}</div>`; hd += `<div class="hd">${icon('layers')}On top</div>`; }
  h += '<div class="ln main" data-k="i">' + P.items.map(it => { const l = len(it), s = blk('m', it, a, l, esc(bare(it.name || 'Video')) + ((it.speed || 1) !== 1 ? ` ${it.speed}x` : '') + (it.muted ? ', muted' : ''), thumb(it)); a += l; return s; }).join('') + (P.items.length ? '' : '<span class="tip">Clips and videos play one after the other here</span>') + '</div>';
  hd += `<div class="hd main">${icon('clips')}Video</div>`;
  for (const r of so.length ? so : [[]]) { h += `<div class="ln" data-k="s">${r.map(s => blk('s' + (s.muted ? ' off' : ''), s, s.at, s.duration, esc(bare(s.name || 'Sound')))).join('')}${r.length ? '' : '<span class="tip">Sounds and music go here</span>'}</div>`; hd += `<div class="hd">${icon('music')}Sound</div>`; }
  $('#rows').innerHTML = h; $('#heads').innerHTML = hd; $('#inner').style.width = w + 'px'; $('#tAll').textContent = '/ ' + time(D); drawRuler();
  $('#moms').innerHTML = moments().map(([t, x]) => `<i data-t="${t}" style="left:${px(t)}" title="${esc(x)}"></i>`).join('');
}
/** What happened in the clips on the timeline: when, and what it was. */
function moments() {
  const r = []; let a = 0;
  for (const i of P.items) { for (const m of i.kind === 'clip' && app.clips.find(c => c.name === i.name)?.marks || []) if (m.at >= i.in && m.at <= i.out) r.push([a + (m.at - i.in) / (i.speed || 1), m.text || 'Marked']); a += len(i); }
  return r;
}
const thumb = it => { const u = it.kind === 'asset' ? (isPic(it.asset) ? '/asset/' + enc(it.asset) : '/asset/' + enc(it.asset + '.jpg')) : '/thumb/' + enc(it.name); return `background-image:url('${u.replace(/'/g, '%27')}')`; };
function drawRuler() {
  const c = $('#ruler'), w = view(), dp = devicePixelRatio || 1; if (!w) return; if (c.width !== Math.round(w * dp)) { c.width = Math.round(w * dp); c.height = 26 * dp; c.style.width = w + 'px'; }
  const g = c.getContext('2d'), cs = getComputedStyle(document.documentElement), step = [.1, .2, .5, 1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 1800].find(s => s * pps >= 74) || 3600, x0 = box.scrollLeft, sub = step / 5;
  g.setTransform(dp, 0, 0, dp, 0, 0); g.clearRect(0, 0, w, 26); g.font = '11px Bahnschrift,Segoe UI'; g.fillStyle = cs.getPropertyValue('--muted'); g.strokeStyle = cs.getPropertyValue('--line2'); g.beginPath();
  for (let k = Math.floor(x0 / pps / sub); k * sub * pps < x0 + w; k++) { const x = Math.round(k * sub * pps - x0) + .5, big = k % 5 === 0; g.moveTo(x, big ? 12 : 20); g.lineTo(x, 26); if (big) { const t = k * sub, m = Math.floor(t / 60); g.fillText(step < 1 ? `${m}:${(t - m * 60).toFixed(1).padStart(4, '0')}` : `${m}:${String(Math.round(t - m * 60)).padStart(2, '0')}`, x + 4, 12); } } g.stroke();
}
box.onscroll = () => { drawRuler(); $('#heads').scrollTop = box.scrollTop; };
function follow() { const x = T * pps; if (x < box.scrollLeft || x > box.scrollLeft + view() - 30) box.scrollLeft = x - 60; }
box.addEventListener('wheel', e => { if (e.ctrlKey) { e.preventDefault(); setZoom(+$('#zoom').value - e.deltaY / 12, e.clientX - box.getBoundingClientRect().left); } else if (!e.shiftKey && Math.abs(e.deltaY) > Math.abs(e.deltaX) && box.scrollHeight <= box.clientHeight) { box.scrollLeft += e.deltaY; e.preventDefault(); } }, {passive: false});
const find = () => sel && [['i', P.items], ['o', P.overlays], ['s', P.sounds]].map(([k, l]) => { const i = l.findIndex(x => x.id === sel.id); return i >= 0 && {k, l, i, x: l[i]}; }).find(Boolean);
function select(id) { sel = id ? {id} : null; for (const b of $$('.bk')) b.classList.toggle('sel', b.dataset.id === id); extras(true); renderInsp(); }
const tAt = e => (e.clientX - $('#inner').getBoundingClientRect().left) / pps;
function edges(skip) { const p = [0, T, ...moments().map(m => m[0])]; let a = 0; for (const i of P.items) { a += len(i); p.push(a); } for (const o of P.overlays) if (o.id !== skip) p.push(o.start, o.end); for (const s of P.sounds) if (s.id !== skip) p.push(s.at, s.at + s.duration); return p; }
/** Move `t` (or the other end, `t + l`) onto a nearby edge. */
function snap(t, pts, l = 0) {
  let best = null; if (snapOn) for (const p of pts) for (const o of l ? [0, l] : [0]) { const d = Math.abs(p - t - o); if (d * pps < 8 && (!best || d < best.d)) best = {d, t: p - o, p}; }
  const s = $('#snapline'); s.style.display = best ? 'block' : 'none'; if (best) s.style.left = best.p * pps + 'px'; return best ? best.t : t;
}
/** Follow the mouse until it's let go. */
function drag(e, move, done) { const mv = v => move(v), up = v => { removeEventListener('pointermove', mv); removeEventListener('pointerup', up); removeEventListener('pointercancel', up); $('#snapline').style.display = 'none'; done && done(v); }; addEventListener('pointermove', mv); addEventListener('pointerup', up); addEventListener('pointercancel', up); }
const natural = x => { const s = x.kind === 'clip' || x.in !== undefined ? src.get(key(x)) : P.media.find(m => m.asset === x.asset); return s?.still || !s?.duration ? 1e6 : s.duration; };
box.addEventListener('pointerdown', e => {
  if (e.button) return; const b = e.target.closest('.bk');
  if (!b) { const to = e.target.dataset.t; if (e.target.id !== 'ruler' && !to && sel) select(null); const was = playing; if (was) stop(); seek(to ? +to : tAt(e)); return drag(e, v => { seek(snap(tAt(v), edges().filter(p => p !== T))); follow(); }, () => was && play()); }
  e.preventDefault(); if (playing) stop(); if (sel?.id !== b.dataset.id) select(b.dataset.id);
  const f = find(), x = f.x, was = {...x}, side = e.target.dataset.e, x0 = e.clientX, pts = edges(x.id); let on = false;
  const redraw = () => { renderRows(); extras(true); paint(); };
  drag(e, v => {
    const dx = v.clientX - x0; if (!on) { if (Math.abs(dx) < 3) return; on = true; mark(); } const d = dx / pps, sp = x.speed || 1;
    if (f.k === 'i') {
      const s0 = startOf(f.i);
      if (side === 'r') { const t = snap(s0 + (was.out - was.in) / sp + d, pts); x.out = clamp(was.in + (t - s0) * sp, was.in + .1, natural(x)); renderRows(); load(decks[act], f.i, x.out - .02); cur = f.i; showDeck(); }
      else if (side === 'l') { const t = snap(s0 + d, pts); x.in = clamp(was.in + (t - s0) * sp, isPic(x.asset || '') ? was.out - 1e6 : 0, was.out - .1); renderRows(); const el = $(`.bk[data-id="${x.id}"]`); el.style.marginLeft = (x.in - was.in) / sp * pps + 'px'; load(decks[act], f.i, Math.max(0, x.in)); cur = f.i; showDeck(); }
      else {
        const el = $(`.bk[data-id="${x.id}"]`); el.classList.add('lift'); el.style.transform = `translateX(${dx}px)`; const mid = tAt(v); let to = 0, a = 0; P.items.forEach((it, n) => { if (mid > a + len(it) / 2) to = n + 1; a += len(it); });
        drag.to = to; const ins = $('#insert'); ins.style.display = 'block'; ins.style.left = startOf(to) * pps + 'px';
      }
    } else {
      const [A, B] = f.k === 'o' ? [was.start, was.end] : [was.at, was.at + was.duration]; let a = A, z = B;
      if (side === 'l') { a = clamp(snap(A + d, pts), Math.max(0, was.kind === 'video' || f.k === 's' ? A - (was.offset || 0) : 0), B - .1); if (was.kind === 'video' || f.k === 's') x.offset = (was.offset || 0) + a - A; }
      else if (side === 'r') z = clamp(snap(B + d, pts), A + .1, was.kind === 'video' || f.k === 's' ? A + natural(x) - (was.offset || 0) : 1e6);
      else { a = Math.max(0, snap(A + d, pts, B - A)); z = a + B - A; }
      if (f.k === 'o') { x.start = a; x.end = z; } else { x.at = a; x.duration = z - a; } redraw();
    }
  }, () => {
    $('#insert').style.display = 'none'; if (!on) return;
    if (f.k === 'i') { if (!side) { const to = drag.to > f.i ? drag.to - 1 : drag.to; P.items.splice(f.i, 1); P.items.splice(to, 0, x); return changed({where: startOf(to)}); } if (x.in < 0) { x.out -= x.in; x.in = 0; } return changed({where: side === 'l' ? startOf(f.i) : startOf(f.i) + len(x) - .02}); }
    changed();
  });
});

// ---------- tools ----------
function split() {
  const f = find(); if (f && f.k !== 'i') {
    const [a, z] = f.k === 'o' ? [f.x.start, f.x.end] : [f.x.at, f.x.at + f.x.duration];
    if (T > a + .05 && T < z - .05) return edit(() => { const n = {...f.x, id: uid()}; if (f.k === 'o') { n.start = T; f.x.end = T; if (n.kind === 'video') n.offset = (n.offset || 0) + T - a; } else { n.at = T; n.duration = z - T; n.offset = (n.offset || 0) + T - a; f.x.duration = T - a; f.x.fadeOut = 0; n.fadeIn = 0; } f.l.splice(f.i + 1, 0, n); sel = {id: n.id}; });
  }
  const l = at(T), it = P.items[l.i]; if (!it || l.src - it.in < .05 || it.out - l.src < .05) return app.say('Move the playhead to where you want to split');
  edit(() => { const n = {...it, id: uid(), in: l.src}; it.out = l.src; P.items.splice(l.i + 1, 0, n); sel = {id: n.id}; });
}
function trim(left) {
  const f = find(); if (f && f.k !== 'i') { const [a, z] = f.k === 'o' ? [f.x.start, f.x.end] : [f.x.at, f.x.at + f.x.duration]; if (T <= a + .05 || T >= z - .05) return;
    return edit(() => { if (left) { if (f.x.kind === 'video' || f.k === 's') f.x.offset = (f.x.offset || 0) + T - a; f.k === 'o' ? f.x.start = T : (f.x.at = T, f.x.duration = z - T); } else f.k === 'o' ? f.x.end = T : f.x.duration = T - a; }); }
  const l = at(T), it = P.items[l.i]; if (!it || l.src - it.in < .05 && left || it.out - l.src < .05 && !left) return;
  edit(() => { if (left) it.in = l.src; else it.out = l.src; }, {where: left ? startOf(l.i) : T});
}
function del() { const f = find(); if (f) edit(() => { f.l.splice(f.i, 1); sel = null; }); }
function dup() { const f = find(); if (f) edit(() => { const n = {...f.x, id: uid()}; if (f.k === 'o') { n.x = clamp(n.x + .03, -1, 1); n.y = clamp(n.y + .03, -1, 1); } if (f.k === 's') n.at += n.duration; f.l.splice(f.i + 1, 0, n); sel = {id: n.id}; }); }

// ================= media bin =================
let tab = 'media';
function renderBin() {
  for (const b of $$('[data-tab]')) b.classList.toggle('on', b.dataset.tab === tab);
  const tile = (m, d, cls, pic, nm, l) => `<div class="md ${cls}" draggable="true" data-m='${esc(JSON.stringify(d))}' title="${esc(nm)}"><div class="th">${pic}${l ? `<span class="len">${app.clock(l)}</span>` : ''}</div><span class="nm cut">${esc(bare(nm))}</span><button class="add" title="Add to the timeline" aria-label="Add ${esc(bare(nm))} to the timeline">${icon('plus')}</button></div>`;
  $('#binList').innerHTML = tab === 'media'
    ? P.media.map(m => tile(m, {asset: m.asset}, m.kind === 'audio' ? '' : 'pic', m.kind === 'audio' ? icon('music') : `<img src="/asset/${enc(m.asset + (m.kind === 'image' ? '' : '.jpg'))}" alt="" loading="lazy" draggable="false">${m.kind === 'gif' ? '<span class="marks"><span class="mk">GIF</span></span>' : ''}`, m.name, m.kind === 'image' ? 0 : m.duration)).join('') || '<p class="hint">Import videos, GIFs, pictures and sounds from your PC. They show up here, and you can use each one as often as you like.</p>'
    : app.clips.slice(0, 200).map(c => tile(c, {clip: c.name}, '', `<img src="/thumb/${enc(c.name)}?v=${c.modified}" alt="" loading="lazy" draggable="false">`, c.name, c.duration)).join('') || '<p class="hint">Your clips show up here.</p>';
}
/** Put a clip or imported file on the timeline. lane: 'i' main track, 'o' on top, 's' sound. */
async function place(m, lane, t, index) {
  const c = m.clip && app.clips.find(c => c.name === m.clip), a = m.asset && P.media.find(x => x.asset === m.asset); if (!c && !a) return;
  if (a?.kind === 'audio') return edit(() => { const s = {id: uid(), asset: a.asset, name: a.name, at: Math.max(0, t ?? T), offset: 0, duration: Math.max(.2, a.duration), volume: 1, fadeIn: 0, fadeOut: 0}; P.sounds.push(s); sel = {id: s.id}; });
  if (lane === 'o' && c) lane = 'i';
  if (a && (lane === 'o' || !lane && a.kind !== 'video' && P.items.length)) {
    const w0 = a.width || 400, h0 = a.height || 300, r = w0 / h0; let w = a.kind === 'video' ? .4 : Math.min(.35, w0 / (fr.px * fr.ratio || 1920)); let h = w * fr.ratio / r; if (h > .6) { h = .6; w = h * r / fr.ratio; }
    const start = Math.max(0, t ?? (T >= total() - .1 ? Math.max(0, total() - 3) : T)), l = a.kind === 'image' ? 4 : a.kind === 'gif' ? Math.max(3, a.duration) : a.duration;
    return edit(() => { const o = {id: uid(), kind: a.kind, asset: a.asset, name: a.name, x: .5 - w / 2, y: .5 - h / 2, w, h, start, end: Math.min(start + l, Math.max(total(), start + .5)), offset: 0, opacity: 1, volume: 1}; P.overlays.push(o); sel = {id: o.id}; });
  }
  const it = c ? {id: uid(), kind: 'clip', name: c.name, in: 0, out: c.duration} : {id: uid(), kind: 'asset', asset: a.asset, name: a.name, in: 0, out: a.kind === 'image' ? 4 : a.duration || 2};
  try { wait(src.has(key(it)) ? '' : 'Opening'); const s = await source(it); if (!a || a.kind !== 'image') it.out = s.duration || it.out; } catch (e) { wait(''); return app.fail(e); } wait('');
  edit(() => { const n = index ?? P.items.length; P.items.splice(n, 0, it); sel = {id: it.id}; T = startOf(n); });
}
// A picture that can't be loaded disappears, so its tile stays plain.
$('#binList').addEventListener('error', e => { if (e.target.tagName === 'IMG') e.target.remove(); }, true);
$('#binList').onclick = e => { const m = e.target.closest('.md'); if (m && e.target.closest('.add')) place(JSON.parse(m.dataset.m)); };
$('#binList').ondblclick = e => { const m = e.target.closest('.md'); if (m && !e.target.closest('.add')) place(JSON.parse(m.dataset.m)); };
$('#binList').addEventListener('dragstart', e => { const m = e.target.closest('.md'); if (m) { e.dataTransfer.setData('text/x-media', m.dataset.m); e.dataTransfer.effectAllowed = 'copy'; } });
$('#binList').oncontextmenu = e => { const m = e.target.closest('.md'), d = m && JSON.parse(m.dataset.m); if (!d?.asset) return; app.menu(e, [{text: 'Add to the timeline', icon: 'plus', run: () => place(d)}, {text: 'Put on top of the video', icon: 'layers', run: () => place(d, 'o')}, '-', {text: 'Remove', icon: 'trash', bad: true, run: () => { if ([...P.items, ...P.overlays, ...P.sounds].some(x => x.asset === d.asset)) return app.say('It is still used on the timeline'); P.media = P.media.filter(x => x.asset !== d.asset); renderBin(); touch(); }}]); };
const insertAt = t => { let n = 0, a = 0; P.items.forEach((it, i) => { if (t > a + len(it) / 2) n = i + 1; a += len(it); }); return n; };
box.addEventListener('dragover', e => { if (![...e.dataTransfer.types].includes('text/x-media')) return; e.preventDefault(); e.dataTransfer.dropEffect = 'copy'; const k = e.target.closest('.ln')?.dataset.k, i = $('#insert'); i.style.display = 'block'; i.style.left = (k === 'i' ? startOf(insertAt(tAt(e))) : tAt(e)) * pps + 'px'; });
box.addEventListener('dragleave', () => $('#insert').style.display = 'none');
box.addEventListener('drop', e => { $('#insert').style.display = 'none'; const d = e.dataTransfer.getData('text/x-media'); if (!d) return; e.preventDefault(); const k = e.target.closest('.ln')?.dataset.k || 'i', t = tAt(e); place(JSON.parse(d), k === 's' ? undefined : k, t, k === 'o' ? undefined : insertAt(t)); });
$('#stage').addEventListener('dragover', e => { if ([...e.dataTransfer.types].includes('text/x-media')) e.preventDefault(); });
$('#stage').addEventListener('drop', e => { const d = e.dataTransfer.getData('text/x-media'); if (d) { e.preventDefault(); place(JSON.parse(d), P.items.length ? 'o' : 'i'); } });
async function importFiles() {
  try {
    const r = await app.call('importAssets', {}, p => wait(`Importing, ${Math.round(p * 100)}%`)); wait('');
    if (r.failed.length) app.say(r.failed[0], 'bad', 7000); if (!r.added.length) return;
    P.media.push(...r.added); tab = 'media'; renderBin(); touch(); if (!P.items.length) for (const a of r.added) await place({asset: a.asset}, a.kind === 'audio' ? undefined : 'i');
  } catch (e) { wait(''); app.fail(e); }
}

// ================= text =================
async function drawText(o) {
  const W = 1920 * Math.min(1, fr.ratio / (16 / 9)) || 1080, px = Math.round(o.size / 100 * 1080 * 1.35), pad = Math.round(px * .32), font = `${o.bold ? 700 : 400} ${px}px ${o.font || 'Segoe UI'}, "Segoe UI Emoji"`;
  const c = document.createElement('canvas'), g = c.getContext('2d'); g.font = font; const ls = (o.text || ' ').split('\n'), w = Math.ceil(Math.max(...ls.map(l => g.measureText(l || ' ').width))) + pad * 2, lh = Math.round(px * 1.22);
  c.width = w; c.height = lh * ls.length + pad * 1.4; g.font = font; g.textBaseline = 'top'; if (o.box) { g.fillStyle = o.back || '#000000b0'; g.fillRect(0, 0, c.width, c.height); }
  g.lineJoin = 'round'; g.textAlign = 'center'; ls.forEach((l, i) => { const y = pad * .7 + i * lh + px * .06; if (o.outline) { g.strokeStyle = '#000'; g.lineWidth = px * .13; g.strokeText(l, w / 2, y); } g.fillStyle = o.color || '#ffffff'; g.fillText(l, w / 2, y); });
  o.asset = await app.call('textAsset', {dataUrl: c.toDataURL('image/png')});
  const cx = o.x + o.w / 2, cy = o.y + o.h / 2, k = Math.min(1, .96 * W / w); o.w = w * k / W; o.h = c.height * k / (W / fr.ratio); o.x = cx - o.w / 2; o.y = cy - o.h / 2;
}
async function addText() {
  if (!P.items.length) return app.say('Add a video or picture first'); const start = T >= total() - .1 ? Math.max(0, total() - 3) : T;
  const o = {id: uid(), kind: 'text', text: 'Your text', size: 6, color: '#ffffff', bold: true, box: false, outline: true, font: 'Segoe UI', x: .4, y: .74, w: .2, h: .1, start, end: Math.min(start + 4, total()), opacity: 1};
  try { await drawText(o); } catch (e) { return app.fail(e); } edit(() => { P.overlays.push(o); sel = {id: o.id}; }); $('#insp textarea')?.select();
}

// ================= picture =================
$('#ovl').addEventListener('pointerdown', e => {
  const b = e.target.closest('.ov'); if (!b || e.button) return; e.preventDefault(); e.stopPropagation(); if (playing) stop(); select(b.dataset.id);
  const o = find().x, w = {...o}, c = e.target.dataset.c, x0 = e.clientX, y0 = e.clientY; let on = false; const gv = $('.guide.v'), gh = $('.guide.h');
  drag(e, v => {
    const dx = (v.clientX - x0) / fr.w, dy = (v.clientY - y0) / fr.h; if (!on) { if (Math.hypot(v.clientX - x0, v.clientY - y0) < 3) return; on = true; mark(); }
    if (c) { const k = Math.max(.03, (w.w + (c.includes('e') ? dx : -dx)) / w.w); o.w = Math.max(.02, w.w * k); o.h = w.h * (o.w / w.w); o.x = c.includes('w') ? w.x + w.w - o.w : w.x; o.y = c.includes('n') ? w.y + w.h - o.h : w.y; }
    else { o.x = clamp(w.x + dx, .02 - o.w, .98); o.y = clamp(w.y + dy, .02 - o.h, .98); const cx = snapOn && Math.abs(o.x + o.w / 2 - .5) * fr.w < 7, cy = snapOn && Math.abs(o.y + o.h / 2 - .5) * fr.h < 7; if (cx) o.x = .5 - o.w / 2; if (cy) o.y = .5 - o.h / 2; gv.style.display = cx ? 'block' : 'none'; gh.style.display = cy ? 'block' : 'none'; }
    paint();
  }, () => { gv.style.display = gh.style.display = 'none'; if (on) { touch(); renderInsp(); } });
});
$('#frame').addEventListener('click', e => { if (e.target.closest('.ov')) return; if (sel) select(null); else playing ? stop() : play(); });

// ================= inspector =================
const pct = v => Math.round(v * 100) + '%', sec = v => (+v).toFixed(1) + ' s';
const rng = (f, l, v, a, b, st, show) => `<div class="fd"><label for="f-${esc(f)}" title="${esc(l)}">${esc(l)}</label><input type="range" id="f-${esc(f)}" data-f="${esc(f)}" min="${a}" max="${b}" step="${st}" value="${v}" style="--p:${clamp((v - a) / (b - a) * 100, 0, 100)}%"><output>${show(v)}</output></div>`;
const chk = (f, l, v) => `<div class="fd"><span>${l}</span><label class="switch"><input type="checkbox" data-f="${f}" ${v ? 'checked' : ''} aria-label="${l}"><span></span></label></div>`;
const num = (f, l, v) => `<div class="fd"><label for="f-${f}">${l}</label><input type="number" id="f-${f}" data-f="${f}" step="0.1" min="0" value="${(+v).toFixed(2)}"><span class="muted">s</span></div>`;
function mixer() {
  const t = new Map(); for (const i of P.items) for (const m of src.get(key(i))?.mix || []) t.set(m.id, m.label); if (!t.size) return '';
  return '<h3>Recorded sound</h3>' + [...t].map(([id, l]) => rng('mix:' + id, l, P.volumes[id] ?? 1, 0, 2, .05, pct)).join('');
}
function renderInsp() {
  const f = find(), b = $('#insp'); let h = '';
  if (!f) h = `<h3>Whole video</h3>${rng('fadeIn', 'Fade in', P.fadeIn, 0, 5, .1, sec)}${rng('fadeOut', 'Fade out', P.fadeOut, 0, 5, .1, sec)}${mixer()}
    <h3>Keys</h3><div class="keys">${[['Space', 'Play or pause'], ['S', 'Split at the playhead'], ['Q', 'Trim the start'], ['W', 'Trim the end'], ['Del', 'Delete what is selected'], ['Ctrl + D', 'Duplicate'], ['Arrows', 'One frame, with Shift one second'], ['Ctrl + wheel', 'Zoom the timeline']].map(([k, t]) => `<span><kbd>${k}</kbd></span><span>${t}</span>`).join('')}</div>`;
  else if (f.k === 'i') {
    const x = f.x, s = src.get(key(x)); h = `<h3><span class="cut">${esc(bare(x.name))}</span></h3>` + (s?.still ? num('length', 'Length', len(x)) : num('in', 'Starts at', x.in) + num('out', 'Ends at', x.out) + `<div class="fd"><span>Speed</span><div class="seg" data-sp>${[.25, .5, 1, 1.5, 2, 4].map(v => `<button data-v="${v}" class="${(x.speed || 1) === v ? 'on' : ''}" style="padding:0 6px">${v}x</button>`).join('')}</div></div>`)
      + `<div class="fd"><span>Picture</span><div class="seg" data-fit><button data-v="fit" class="${x.fit !== 'fill' ? 'on' : ''}">Fit</button><button data-v="fill" class="${x.fit === 'fill' ? 'on' : ''}">Fill</button></div></div>` + (s?.still ? '' : rng('volume', 'Volume', x.volume ?? 1, 0, 2, .05, pct) + chk('muted', 'Mute', x.muted)) + mixer();
  } else if (f.k === 'o') {
    const x = f.x; h = `<h3><span class="cut">${esc(x.kind === 'text' ? 'Text' : bare(x.name) || LBL[x.kind])}</span></h3>`;
    if (x.kind === 'text') h += `<textarea data-t="text" aria-label="Text" maxlength="500">${esc(x.text)}</textarea><div class="fd"><label for="tf">Font</label><select id="tf" data-t="font" style="flex:1;height:28px">${['Segoe UI', 'Bahnschrift', 'Impact', 'Georgia', 'Consolas', 'Comic Sans MS'].map(n => `<option ${x.font === n ? 'selected' : ''}>${n}</option>`).join('')}</select></div>${rng('size', 'Size', x.size, 2, 20, .5, v => (+v).toFixed(1))}
      <div class="fd"><label for="tc">Color</label><input type="color" id="tc" data-t="color" value="${esc(x.color || '#ffffff')}"></div><div class="fd"><span>Style</span><label class="small" style="display:flex;gap:5px;align-items:center;width:auto;color:var(--text)"><input type="checkbox" data-t="bold" ${x.bold ? 'checked' : ''}>Bold</label><label class="small" style="display:flex;gap:5px;align-items:center"><input type="checkbox" data-t="outline" ${x.outline ? 'checked' : ''}>Outline</label><label class="small" style="display:flex;gap:5px;align-items:center"><input type="checkbox" data-t="box" ${x.box ? 'checked' : ''}>Box</label></div>`;
    else h += rng('scale', 'Size', x.w, .03, 1.5, .01, pct);
    h += rng('opacity', 'Opacity', x.opacity ?? 1, 0, 1, .05, pct) + num('start', 'From', x.start) + num('end', 'Until', x.end) + (x.kind === 'video' ? rng('volume', 'Volume', x.volume ?? 1, 0, 2, .05, pct) + chk('muted', 'Mute', x.muted) : '') + chk('hidden', 'Hide', x.hidden)
      + `<div class="fd" style="align-items:flex-start;margin-top:6px"><span>Position</span><div class="nine">${[0, 1, 2].map(r => [0, 1, 2].map(c => `<button data-pos="${c},${r}" aria-label="${['Top', 'Middle', 'Bottom'][r]} ${['left', 'center', 'right'][c]}"></button>`).join('')).join('')}</div></div><div class="fd" style="margin-top:6px"><span>Order</span><button class="sm" data-z="1" ${f.i === f.l.length - 1 ? 'disabled' : ''}>Forward</button><button class="sm" data-z="-1" ${f.i ? '' : 'disabled'}>Back</button></div>${x.kind === 'text' ? '' : '<div class="fd" style="margin-top:6px"><span></span><button class="sm" data-full>Fill the picture</button></div>'}`;
  } else { const x = f.x; h = `<h3><span class="cut">${esc(bare(x.name))}</span></h3>${rng('volume', 'Volume', x.volume ?? 1, 0, 2, .05, pct)}${chk('muted', 'Mute', x.muted)}${rng('fadeIn', 'Fade in', x.fadeIn || 0, 0, 5, .1, sec)}${rng('fadeOut', 'Fade out', x.fadeOut || 0, 0, 5, .1, sec)}${num('at', 'Starts at', x.at)}`; }
  b.innerHTML = h;
}
let held = false; // one undo step per slider drag
const insp = $('#insp');
insp.addEventListener('input', e => {
  const t = e.target, k = t.dataset.f; if (t.type !== 'range' || !k) return; if (!held) { mark(); held = true; }
  const v = +t.value, f = find(), x = f?.x || P; t.style.setProperty('--p', (v - t.min) / (t.max - t.min) * 100 + '%'); t.nextElementSibling.textContent = k.startsWith('fade') ? sec(v) : k === 'size' ? v.toFixed(1) : pct(v);
  if (k.startsWith('mix:')) P.volumes[k.slice(4)] = v; else if (k === 'scale') { const r = x.h / x.w, cx = x.x + x.w / 2, cy = x.y + x.h / 2; x.w = v; x.h = v * r; x.x = cx - x.w / 2; x.y = cy - x.h / 2; } else x[k] = v;
  const it = P.items[cur]; if (it) gains(decks[act], it); extras(false); paint();
});
insp.addEventListener('change', async e => {
  const t = e.target, k = t.dataset.f, f = find(), x = f?.x || P;
  if (t.type === 'range') { held = false; if (k === 'size') { try { await drawText(x); } catch (z) { app.fail(z); } } renderRows(); extras(true); paint(); return touch(); }
  if (t.dataset.t) { mark(); x[t.dataset.t] = t.type === 'checkbox' ? t.checked : t.value; try { await drawText(x); } catch (z) { app.fail(z); } renderRows(); extras(true); paint(); return touch(); }
  if (t.type === 'checkbox') return edit(() => x[k] = t.checked);
  if (t.type === 'number') { const v = +t.value; if (!isFinite(v)) return renderInsp();
    edit(() => { if (k === 'length') x.out = x.in + Math.max(.1, v); else if (k === 'in') x.in = clamp(v, 0, x.out - .1); else if (k === 'out') x.out = clamp(v, x.in + .1, natural(x)); else if (k === 'start') x.start = clamp(v, 0, x.end - .1); else if (k === 'end') x.end = Math.max(x.start + .1, v); else if (k === 'at') x.at = Math.max(0, v); }); }
});
insp.addEventListener('click', e => {
  const b = e.target.closest('button'); if (!b) return; const f = find(), x = f.x;
  if (b.closest('[data-sp]')) edit(() => x.speed = +b.dataset.v); else if (b.closest('[data-fit]')) edit(() => x.fit = b.dataset.v);
  else if (b.dataset.pos) edit(() => { const [c, r] = b.dataset.pos.split(',').map(Number); x.x = [.03, .5 - x.w / 2, .97 - x.w][c]; x.y = [.04, .5 - x.h / 2, .96 - x.h][r]; });
  else if (b.dataset.z) edit(() => { const n = f.i + +b.dataset.z; f.l.splice(f.i, 1); f.l.splice(n, 0, x); }); else if ('full' in b.dataset) edit(() => { const r = x.w / x.h, k = Math.min(1 / x.w, 1 / x.h); x.w *= k; x.h = x.w / r; x.x = .5 - x.w / 2; x.y = .5 - x.h / 2; });
});

// ================= everything else =================
function renderAll() { $('#nothing').classList.toggle('hidden', P.items.length > 0); $('#frame').style.visibility = P.items.length ? '' : 'hidden'; shape(); $('#undo').disabled = !undoS.length; $('#redo').disabled = !redoS.length; for (const i of ['share', 'shareMore', 'toLib']) $('#' + i).disabled = !P.items.length; zoomed(); renderInsp(); }
for (const [id, i, t] of [['back', 'back'], ['undo', 'undo'], ['redo', 'redo'], ['toLib', 'clips', 'Save as a new clip'], ['shareMore', 'down'], ['import', 'plus', 'Import'], ['addText', 'text', 'Text'], ['toStart', 'frameb'], ['toEnd', 'framef'], ['split', 'split', 'Split'], ['dup', 'copy', 'Duplicate'], ['del', 'trash', 'Delete'], ['snap', 'snap', 'Snap'], ['zOut', 'minus'], ['zIn', 'plus'], ['play', 'play']]) $('#' + id).innerHTML = icon(i) + (t ? `<span>${t}</span>` : '');
const target = () => app.S.config.upload_target; $('#share').innerHTML = icon('upload') + (target() === 'none' ? 'Export' : 'Upload to ' + app.sites[target()]);
async function send(to) { await flush(); const t = to || target(); if (t === 'youtube') return app.youtubeDialog(clipName ? [clipName] : [], projectId ? {id: projectId, name: $('#title').value} : undefined);
  try { await app.call('share', clipName ? {names: [clipName], target: t} : {project: projectId, target: t, title: $('#title').value}); } catch (e) { app.fail(e); } }
const on = (id, f) => $('#' + id).onclick = f, frame = n => { if (playing) stop(); seek(T + n / FPS); follow(); };
on('back', leave); on('undo', () => history(undoS, redoS)); on('redo', () => history(redoS, undoS)); on('play', () => playing ? stop() : play()); on('toStart', () => frame(-1)); on('toEnd', () => frame(1));
on('split', split); on('trimL', () => trim(true)); on('trimR', () => trim(false)); on('dup', dup); on('del', del); on('import', importFiles); on('addText', addText); on('toLib', () => send('library')); on('share', () => send());
on('zIn', () => setZoom(+$('#zoom').value + 12)); on('zOut', () => setZoom(+$('#zoom').value - 12)); const snapBtn = () => $('#snap').classList.toggle('on', snapOn); on('snap', () => { snapOn = !snapOn; snapBtn(); }); snapBtn();
on('shareMore', e => app.menu(e.currentTarget, [{text: 'Upload to Medal', icon: 'upload', run: () => send('medal')}, {text: 'Upload to Streamable', icon: 'upload', run: () => send('streamable')}, {text: 'Upload to YouTube', icon: 'upload', run: () => send('youtube')}, '-', app.S.config.lab?.discord && {text: 'Copy for Discord', icon: 'copy', run: () => send('discord')}, {text: 'Export a file', icon: 'download', run: () => send('export')}]));
$('#zoom').oninput = () => setZoom(+$('#zoom').value); $('#aspect').onchange = e => edit(() => P.aspect = e.target.value);
$('#title').onkeydown = e => { if (e.key === 'Enter') e.target.blur(); };
$('#title').onchange = async e => {
  const v = e.target.value.trim(); if (!v) return e.target.value = bare(clipName);
  try {
    if (projectId) return await app.call('saveProject', {project: projectId, title: v}); if (v === bare(clipName)) return;
    // Windows won't rename a file that is being read, so let go of it first.
    stop(); await flush(); const old = clipName, t = T; for (const d of decks) { d.v.removeAttribute('src'); d.v.load(); d.key = d.id = ''; } await new Promise(r => setTimeout(r, 60));
    try { clipName = await app.call('rename', {name: old, title: v}); } finally { src.delete('c:' + old); for (const p of [P, firstEdit]) for (const i of p.items) if (i.name === old && i.kind === 'clip') i.name = clipName; undoS = undoS.map(s => s.replaceAll(JSON.stringify(old), JSON.stringify(clipName))); redoS = redoS.map(s => s.replaceAll(JSON.stringify(old), JSON.stringify(clipName))); app.call('openClip', {name: clipName}); await source({kind: 'clip', name: clipName}); e.target.value = bare(clipName); renderAll(); seek(t); }
  } catch (x) { app.fail(x); }
};
for (const b of $$('[data-tab]')) b.onclick = () => { tab = b.dataset.tab; renderBin(); };
document.addEventListener('pointerdown', () => app.closeMenu(), true); document.addEventListener('contextmenu', e => { if (!e.target.matches('input,textarea')) e.preventDefault(); });
$('#sizer').onpointerdown = e => { const h0 = $('#tl').offsetHeight, y = e.clientY; drag(e, v => { const h = clamp(h0 + y - v.clientY, 170, innerHeight - 330); $('#ed').style.setProperty('--tl', h + 'px'); localStorage.tl = h; }); };
if (localStorage.tl) $('#ed').style.setProperty('--tl', clamp(+localStorage.tl, 170, Math.max(170, innerHeight - 330)) + 'px');
new ResizeObserver(() => { if (P) { shape(); zoomed(); } }).observe($('#stage'));
addEventListener('keydown', e => {
  if (e.target.matches('input:not([type=range]):not([type=checkbox]),textarea,select')) { if (e.key === 'Escape') e.target.blur(); return; } if (!P) return;
  const k = e.key.toLowerCase(), c = e.ctrlKey; const act = c && k === 'z' && !e.shiftKey ? () => history(undoS, redoS) : c && (k === 'y' || k === 'z') ? () => history(redoS, undoS) : c && k === 'd' ? dup : c && k === 's' ? flush : c ? null
    : {' ': () => playing ? stop() : play(), s: split, q: () => trim(true), w: () => trim(false), delete: del, backspace: del, n: () => $('#snap').click(), arrowleft: () => frame(e.shiftKey ? -FPS : -1), arrowright: () => frame(e.shiftKey ? FPS : 1), home: () => seek(0), end: () => seek(total()), '+': () => $('#zIn').click(), '=': () => $('#zIn').click(), '-': () => $('#zOut').click(), escape: () => sel ? select(null) : null}[k];
  if (act) { e.preventDefault(); act(); }
});
open();
