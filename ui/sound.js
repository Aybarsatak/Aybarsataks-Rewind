// The clip page's sound: how loud each recorded track is, heard while the clip plays.
'use strict';
let snd = null; // {name, v, tracks, vol, last, ctx, master, timer, save}

/** The tracks a clip is heard and shared with. With apps on their own tracks, the one with everything would double them. */
function heard(c) {
  const all = (c.audio || []).map((t, file) => ({...t, file})), apps = all.some(t => t.id.startsWith('app:'));
  return all.filter(t => !apps || t.id !== 'pc');
}
const volOf = id => snd.vol[id] ?? 1;

function renderSound() {
  const b = $('#viewer .snd'); if (!b || !snd) return;
  const row = t => { const v = volOf(t.id), p = Math.round(v * 100); return `<div class="tr ${v ? '' : 'off'}" data-track="${esc(t.id)}"><button class="plain sm sq" data-mute title="${v ? 'Mute' : 'Unmute'}" aria-label="${v ? 'Mute' : 'Unmute'} ${esc(t.label)}">${icon(v ? 'volume' : 'mute')}</button>
    <span class="cut" title="${esc(t.label)}">${esc(t.label)}</span><input type="range" min="0" max="2" step=".05" value="${v}" style="--p:${v * 50}%" aria-label="Volume of ${esc(t.label)}"><output>${p}%</output></div>`; };
  const changed = snd.tracks.some(t => volOf(t.id) !== 1);
  b.innerHTML = `<header><h3>Sound</h3>${changed ? '<button class="plain sm" data-soundreset>Reset</button>' : ''}</header>${snd.tracks.map(row).join('') || '<p class="muted small" style="margin:0">This clip has no sound.</p>'}`;
}

/** Start for a clip. Its own sound plays until the separate tracks are ready. */
async function openSound(c, v) {
  closeSound();
  const s = snd = {name: c.name, v, tracks: heard(c), vol: {...c.volumes}, last: {}};
  renderSound(); if (!s.tracks.length) return;
  let r; try { r = await call('prepare', {name: c.name}); } catch { return; }
  if (snd !== s) return;
  for (const t of s.tracks) { t.el = new Audio('/cache/' + enc(r.files[t.file])); t.el.preload = 'auto'; }
  await Promise.all(s.tracks.map(t => new Promise(ok => { t.el.oncanplay = t.el.onerror = ok; setTimeout(ok, 4000); })));
  if (snd !== s) return;
  s.ctx = new AudioContext(); s.master = s.ctx.createGain(); s.master.connect(s.ctx.destination);
  for (const t of s.tracks) { t.gain = s.ctx.createGain(); s.ctx.createMediaElementSource(t.el).connect(t.gain).connect(s.master); }
  // From here on the tracks are heard instead. The video's own sound still has to go somewhere, or the video stands still.
  const quiet = s.ctx.createGain(); quiet.gain.value = 0; s.ctx.createMediaElementSource(v).connect(quiet).connect(s.ctx.destination);
  const line = () => { for (const t of s.tracks) if (Math.abs(t.el.currentTime - v.currentTime) > .08) t.el.currentTime = v.currentTime; };
  const go = () => { line(); if (!v.paused && !v.seeking) { s.ctx.resume(); for (const t of s.tracks) t.el.play().catch(() => {}); } }, halt = () => s.tracks.forEach(t => t.el.pause());
  v.addEventListener('playing', go); v.addEventListener('seeked', go);
  for (const e of ['pause', 'waiting', 'seeking', 'ended']) v.addEventListener(e, halt);
  v.addEventListener('ratechange', () => s.tracks.forEach(t => t.el.playbackRate = v.playbackRate)); v.addEventListener('volumechange', gains);
  s.timer = setInterval(() => { if (!v.paused && !v.seeking) line(); }, 250);
  gains(); go();
}
function gains() {
  if (!snd?.ctx) return; snd.master.gain.value = snd.v.muted ? 0 : snd.v.volume;
  for (const t of snd.tracks) t.gain.gain.value = volOf(t.id);
}
function closeSound() {
  const s = snd; if (!s) return; saveSound(); snd = null; clearInterval(s.timer);
  for (const t of s.tracks) if (t.el) { t.el.pause(); t.el.removeAttribute('src'); t.el.load(); }
  s.ctx?.close();
}
/** Write waiting changes to the clip. */
async function saveSound() {
  const s = snd; if (!s?.save) return; clearTimeout(s.save); s.save = 0;
  try { await call('setVolumes', {name: s.name, volumes: s.vol}); refresh(); } catch (e) { fail(e); }
}
function setVolume(id, v) { snd.vol[id] = v; gains(); clearTimeout(snd.save); snd.save = setTimeout(saveSound, 350); }

$('#viewer').addEventListener('input', e => {
  const r = e.target.closest('.tr'); if (!r || !snd) return; const v = +e.target.value;
  e.target.style.setProperty('--p', v * 50 + '%'); r.querySelector('output').textContent = Math.round(v * 100) + '%'; r.classList.toggle('off', !v); setVolume(r.dataset.track, v);
});
$('#viewer').addEventListener('change', e => { if (e.target.closest('.tr')) { const f = e.target.closest('.tr').dataset.track; renderSound(); $(`.tr[data-track="${CSS.escape(f)}"] input`)?.focus({focusVisible: false}); } });
$('#viewer').addEventListener('click', e => {
  if (!snd) return;
  if (e.target.closest('[data-soundreset]')) { for (const t of snd.tracks) setVolume(t.id, 1); return renderSound(); }
  if (e.target.closest('[data-mute]')) { const id = e.target.closest('.tr').dataset.track, v = volOf(id); if (v) snd.last[id] = v; setVolume(id, v ? 0 : snd.last[id] || 1); renderSound(); }
});
