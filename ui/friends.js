// Medal friends: who's online, and tagging them in clips.
'use strict';
let friends = null, frError = '', frAt = 0, frBusy = false;
const wideEnough = matchMedia('(min-width: 1500px)');
/** Is there room for the friends next to everything else? The clip page has its own side panel. */
const panelOn = () => wideEnough.matches && Theme.layout.friends && view !== 'viewer';
const profileOf = f => 'https://medal.tv/u/' + enc(f.name);

function placeFriends() { $('#app').classList.toggle('three', panelOn()); $('#friends').classList.toggle('hidden', !panelOn()); if (panelOn()) { paintFriends(); loadFriends(); } }
wideEnough.addEventListener('change', placeFriends);
async function loadFriends(now) {
  if (!S?.medal) { friends = null; frError = ''; return paintFriends(); }
  if (frBusy || !now && Date.now() - frAt < 55e3) return;
  frBusy = true; if (now) paintFriends();
  try { friends = await call('friends'); frError = ''; } catch (e) { frError = e.message; }
  frBusy = false; frAt = Date.now(); paintFriends(); renderNav();
}
setInterval(() => { if (!document.hidden && !$('#edframe') && (panelOn() || view === 'friends')) loadFriends(); }, 6e4);

const face = f => `<span class="face">${esc((f.name[0] || '?').toUpperCase())}${f.picture ? `<img src="${esc(f.picture)}" alt="" loading="lazy" referrerpolicy="no-referrer" onerror="this.remove()">` : ''}</span>`;
const doing = f => f.game ? 'Playing ' + f.game : f.online ? 'Online' : 'Offline';
const person = f => `<button class="fr ${f.online ? 'here' : ''}" data-friend="${esc(f.id)}" data-tagdrop>${face(f)}<span class="grow"><b class="cut">${esc(f.name)}</b><small class="cut">${esc(doing(f))}</small></span></button>`;
function people() {
  if (!S?.medal) return `<div class="note"><p>Sign in to Medal to see which friends are online and to tag them in your clips.</p><button data-medalin>${icon('friends')}Sign in to Medal</button></div>`;
  if (frError && !friends) return `<div class="note"><p>${esc(frError)}.</p><button data-frload>${icon('refresh')}Try again</button></div>`;
  if (!friends) return '<div class="bar wait" style="margin:6px 8px"><i></i></div>';
  if (!friends.length) return '<div class="note"><p>No friends on Medal yet. People count as friends once you follow each other there.</p></div>';
  const on = friends.filter(f => f.online), off = friends.filter(f => !f.online), part = (t, l) => l.length ? `<h3>${t}<span>${l.length}</span></h3><div class="frs">${l.map(person).join('')}</div>` : '';
  return part('Online', on) + part('Offline', off);
}
function paintFriends() {
  if (panelOn()) $('#friends').innerHTML = `<header><b>Friends</b><button class="plain sm sq" data-frload title="Refresh" aria-label="Refresh" ${frBusy ? 'disabled' : ''}>${icon('refresh')}</button><button class="plain sm sq" data-frhide title="Hide this panel" aria-label="Hide this panel">${icon('x')}</button></header><div class="list">${people()}</div>`;
  if (view === 'friends') { $('#frCount').textContent = friends ? `${friends.filter(f => f.online).length} of ${friends.length} online` : ''; $('#frList').innerHTML = people(); }
}
function friendsClick(e) {
  const b = e.target.closest('button'); if (!b) return; const d = b.dataset;
  if ('medalin' in d) { show('settings'); return goSection('sharing'); }
  if ('frload' in d) return loadFriends(true);
  if ('frhide' in d) { setLayout({friends: false}); placeFriends(); return say('Hidden. You can bring it back in Settings, Appearance.'); }
  const f = friends?.find(f => f.id === d.friend); if (!f) return;
  const n = clips.filter(c => c.tagged.some(t => t.id === f.id)).length;
  menu(b, [picked.size && {text: `Tag in ${plural(picked.size, 'selected clip')}`, icon: 'tag', run: () => tag([...picked], f, true)}, n && {text: `Show ${plural(n, 'clip')} with ${f.name}`, icon: 'clips', run: () => { filter = {kind: 'friend', value: f.id, label: 'With ' + f.name}; picked.clear(); show('library'); }},
    {text: 'Open on Medal', icon: 'external', run: () => call('openUrl', {url: profileOf(f)}).catch(fail)}]);
}
$('#friends').onclick = $('#frList').onclick = friendsClick;
$('#frLoad').innerHTML = icon('refresh') + 'Refresh'; $('#frLoad').onclick = () => loadFriends(true);
// Clips can be dropped on a friend.
for (const box of [$('#friends'), $('#frList')]) {
  for (const [ev, on] of [['dragover', true], ['dragleave', false]]) box.addEventListener(ev, e => { const n = e.target.closest('[data-tagdrop]'); if (n) { e.preventDefault(); n.classList.toggle('drop', on); } });
  box.addEventListener('drop', e => { const n = e.target.closest('[data-tagdrop]'); if (!n) return; e.preventDefault(); n.classList.remove('drop'); const names = JSON.parse(e.dataTransfer.getData('text/x-rewind') || '[]'); if (names.length) tag(names, friends.find(f => f.id === n.dataset.friend), true); });
}

const shortFriend = f => ({id: f.id, name: f.name, picture: f.picture || ''});
async function tag(names, f, on, quiet) {
  try { await call('tagFriend', {names, friend: shortFriend(f), on}); if (on && !quiet) say(names.length > 1 ? `${f.name} is tagged in ${names.length} clips` : `${f.name} is tagged`); return true; } catch (e) { fail(e); return false; } finally { await refresh(); }
}
/** Pick who's in one or more clips. */
async function tagDialog(names) {
  if (!S?.medal) { if (await ask('Sign in to Medal first', 'Your friends come from your Medal account. Sign in once in Settings.', 'Go to Settings')) { show('settings'); goSection('sharing'); } return; }
  if (!friends) await loadFriends(true); if (!friends) return say(frError || 'Your friends could not be loaded', 'bad', 7000);
  const has = id => names.every(n => clip(n)?.tagged.some(t => t.id === id)), gone = names.flatMap(n => clip(n)?.tagged || []).filter((t, i, a) => !friends.some(f => f.id === t.id) && a.findIndex(x => x.id === t.id) === i);
  const up = names.some(n => clip(n)?.uploads.some(u => u.target === 'medal')), all = [...friends, ...gone];
  await dialog({title: names.length > 1 ? `Who's in these ${names.length} clips?` : "Who's in this clip?", ok: 'Done', cancel: null,
    html: all.length ? `<input type="text" class="tagfind" placeholder="Search friends" aria-label="Search friends" spellcheck="false"><div class="taglist"></div><p class="small" style="margin:12px 0 0">${up ? 'Clips that are on Medal are updated there right away.' : 'They are tagged on Medal when you upload the clip there.'}</p>` : '<p>No friends on Medal yet. People count as friends once you follow each other there.</p>',
    ready: f => {
      const q = f.querySelector('.tagfind'), l = f.querySelector('.taglist'); if (!l) return;
      const draw = () => { const t = q.value.trim().toLowerCase(); l.innerHTML = all.filter(p => p.name.toLowerCase().includes(t)).map(p => `<button type="button" class="fr ${p.online ? 'here' : ''}" data-id="${esc(p.id)}" aria-pressed="${has(p.id)}">${face(p)}<span class="grow"><b class="cut">${esc(p.name)}</b><small class="cut">${esc(doing(p))}</small></span>${has(p.id) ? icon('check', 'ck') : ''}</button>`).join('') || '<p class="muted small" style="padding:10px">Nobody by that name.</p>'; };
      q.oninput = draw; q.onkeydown = e => { if (e.key === 'Enter') { e.preventDefault(); l.querySelector('button')?.click(); } };
      l.onclick = async e => { const b = e.target.closest('button'); if (!b) return; const p = all.find(x => x.id === b.dataset.id), y = l.scrollTop; for (const x of l.children) x.disabled = true; await tag(names, p, !has(p.id), true); draw(); l.scrollTop = y; };
      draw();
    }});
}
