// People on Medal: who your friends are, what you can do with them, and the Friends page.
'use strict';
const medal = (what, args = {}) => call('social', {do: what, ...args});
const socialOn = () => !!S?.config.social, signedIn = () => !!S?.medal;

// ---------- who they are ----------
let friends = null, frError = '', frAt = 0, frBusy = false;
const wideEnough = matchMedia('(min-width: 1500px)');
/** Is there room for the friends next to everything else? Some pages have a side panel of their own. */
const panelOn = () => wideEnough.matches && Theme.layout.friends && socialOn() && !['viewer', 'watch', 'chats', 'friends'].includes(view);
const profileOf = p => 'https://medal.tv/u/' + enc(p.name);

function placeFriends() { $('#app').classList.toggle('three', panelOn()); $('#friends').classList.toggle('hidden', !panelOn()); if (panelOn()) { paintFriends(); loadFriends(); } }
wideEnough.addEventListener('change', placeFriends);
async function loadFriends(now) {
  if (!signedIn()) { friends = null; frError = ''; return paintFriends(); }
  if (frBusy || !now && Date.now() - frAt < 55e3) return;
  frBusy = true; if (now) paintFriends();
  try { friends = await medal('friends'); frError = ''; } catch (e) { frError = e.message; }
  frBusy = false; frAt = Date.now(); paintFriends(); renderNav(); friendsChanged();
}
setInterval(() => { if (!document.hidden && !$('#edframe') && socialOn() && (panelOn() || view === 'friends' || view === 'chats')) loadFriends(); }, 6e4);

const face = (p, cls = '') => `<span class="face ${cls}">${esc(([...(p?.name || '?')][0]).toUpperCase())}${p?.picture ? `<img src="${esc(p.picture)}" alt="" loading="lazy">` : ''}</span>`;
const doing = p => p.game ? 'Playing ' + p.game : p.online ? p.busy ? 'Do not disturb' : 'Online' : !p.seen ? 'Offline' : Date.now() - p.seen < 18e5 ? 'Active ' + ago(p.seen) : 'Last seen ' + ago(p.seen);
/** What you and somebody are to each other. A friend request on Medal is following somebody; a friend follows back. */
const bond = p => p.id === S?.medal ? 'me' : p.blocked ? 'blocked' : p.friend ? 'friend' : p.follows ? 'sent' : p.followed ? 'asked' : 'none';
const needMedal = async () => { if (await ask('Sign in to Medal first', 'Your friends, their clips and your messages come from your Medal account. Sign in once in Settings.', 'Go to Settings')) { show('settings'); goSection('sharing'); } };
const signInNote = what => `<div class="empty"><h2>Sign in to Medal</h2>${what} It uses your Medal account, so your friends don't need Rewind.<br><button class="primary" data-medalin>Sign in to Medal</button></div>`;
const tryAgain = (err, attr = 'data-again') => `<div class="empty"><h2>That didn't work</h2>${esc(err[0].toUpperCase() + err.slice(1))}.<br><button ${attr}>${icon('refresh')}Try again</button></div>`;
const waiting = '<div class="bar wait" style="max-width:420px;margin:11vh auto 0"><i></i></div>';

// ---------- the panel beside the clips ----------
const rowOf = p => `<button class="fr ${p.online ? 'here' : ''}" data-friend="${esc(p.id)}" data-tagdrop>${face(p)}<span class="grow"><b class="cut">${esc(p.name)}</b><small class="cut">${esc(doing(p))}</small></span></button>`;
function panelList() {
  if (!signedIn()) return `<div class="note"><p>Sign in to Medal to see which friends are online and to tag them in your clips.</p><button data-medalin>${icon('friends')}Sign in to Medal</button></div>`;
  if (frError && !friends) return `<div class="note"><p>${esc(frError)}.</p><button data-frload>${icon('refresh')}Try again</button></div>`;
  if (!friends) return '<div class="bar wait" style="margin:6px 8px"><i></i></div>';
  if (!friends.length) return `<div class="note"><p>No friends on Medal yet.</p><button data-frfind>${icon('userplus')}Find people</button></div>`;
  const part = (t, l) => l.length ? `<h3>${t}<span>${l.length}</span></h3><div class="frs">${l.map(rowOf).join('')}</div>` : '';
  return part('Online', friends.filter(f => f.online)) + part('Offline', friends.filter(f => !f.online));
}
function paintFriends() {
  if (panelOn()) $('#friends').innerHTML = `<header><b>Friends</b><button class="plain sm sq" data-frload title="Refresh" aria-label="Refresh" ${frBusy ? 'disabled' : ''}>${icon('refresh')}</button><button class="plain sm sq" data-frhide title="Hide this panel" aria-label="Hide this panel">${icon('x')}</button></header><div class="list">${panelList()}</div>`;
  if (view === 'friends') frPaint();
}
$('#friends').onclick = e => {
  const b = e.target.closest('button'); if (!b) return; const d = b.dataset;
  if ('medalin' in d) { show('settings'); return goSection('sharing'); }
  if ('frload' in d) return loadFriends(true);
  if ('frfind' in d) { trail.length = 0; return show('friends', {tab: 'find'}); }
  if ('frhide' in d) { setLayout({friends: false}); placeFriends(); return say('Hidden. You can bring it back in Settings, Appearance.'); }
  const p = friends?.find(f => f.id === d.friend); if (p) personMenu(b, p);
};
// Clips can be dropped on a friend.
for (const box of [$('#friends'), pg]) {
  for (const [ev, on] of [['dragover', true], ['dragleave', false]]) box.addEventListener(ev, e => { const n = e.target.closest('[data-tagdrop]'); if (n) { e.preventDefault(); n.classList.toggle('drop', on); } });
  box.addEventListener('drop', e => { const n = e.target.closest('[data-tagdrop]'); if (!n) return; e.preventDefault(); n.classList.remove('drop'); const names = JSON.parse(e.dataTransfer.getData('text/x-rewind') || '[]'), p = friends?.find(f => f.id === (n.dataset.friend || n.dataset.who)); if (names.length && p) tag(names, p, true); });
}

// ---------- what you can do with somebody ----------
/** Do something about somebody and tell whoever shows them. `p` changes along. */
async function personAct(what, p) {
  const set = v => Object.assign(p, v);
  try {
    if (what === 'write') return go('chats', {user: p.id, name: p.name});
    if (what === 'add' || what === 'accept') { await medal('follow', {id: p.id}); set({follows: true, friend: p.followed === true}); say(p.friend ? `You and ${p.name} are friends now` : `Friend request sent to ${p.name}`); }
    if (what === 'cancel') { await medal('follow', {id: p.id, on: false}); set({follows: false, friend: false}); say('Request taken back'); }
    if (what === 'remove') {
      if (!await ask(`Remove ${p.name} from your friends?`, 'They aren\'t told about it. You stop following each other\'s news from your side; on Medal they may still follow you.', 'Remove', true)) return;
      await medal('follow', {id: p.id, on: false}); await medal('dismiss', {id: p.id}); set({follows: false, friend: false}); say(`${p.name} isn't your friend any more`);
    }
    if (what === 'decline') { await medal('dismiss', {id: p.id}); set({declined: true}); say('Request declined'); }
    if (what === 'block') {
      if (!await ask(`Block ${p.name}?`, 'They can\'t message you or do anything with your clips on Medal any more, and you stop being friends. You can take it back at any time.', 'Block', true)) return;
      await medal('block', {id: p.id}); set({blocked: true, friend: false, follows: false}); say(`${p.name} is blocked`);
    }
    if (what === 'unblock') { await medal('block', {id: p.id, on: false}); set({blocked: false}); say(`${p.name} isn't blocked any more`); }
    frAt = 0; personChanged(p); loadFriends(true);
  } catch (e) { fail(e); }
}
/** Everywhere this person is shown right now. */
function personChanged(p) {
  for (const x of everyone()) if (x.id === p.id && x !== p) Object.assign(x, {follows: p.follows, followed: p.followed, friend: p.friend, blocked: p.blocked, declined: p.declined});
  news.requests = (fr.lists.in?.items || []).filter(x => bond(x) === 'asked' && !x.declined).length || (fr.lists.in ? 0 : news.requests);
  if (fr.lists.blocked) fr.lists.blocked.at = 0; if (fr.lists.out) fr.lists.out.at = 0;
  if (view === 'friends') frPaint(); if (view === 'person') personPaint(); if (view === 'watch') watchPaint(); if (view === 'notices') noticesPaint(); renderNav();
}
function personMenu(at, p) {
  const b = bond(p), n = clips.filter(c => c.tagged.some(t => t.id === p.id)).length, act = (text, ic, what, bad) => ({text, icon: ic, bad, run: () => personAct(what, p)});
  menu(at, [{text: 'Profile', icon: 'user', run: () => go('person', p.id)}, b !== 'blocked' && b !== 'me' && act('Send a message', 'comment', 'write'),
    b === 'friend' && picked.size && {text: `Tag in ${plural(picked.size, 'selected clip')}`, icon: 'tag', run: () => tag([...picked], p, true)},
    n && {text: `Your clips with ${p.name} (${n})`, icon: 'clips', run: () => { trail.length = 0; filter = {kind: 'friend', value: p.id, label: 'With ' + p.name}; picked.clear(); show('library'); }},
    {text: 'Copy profile link', icon: 'copy', run: () => { call('copyText', {text: profileOf(p)}); say('Link copied'); }}, {text: 'Open on Medal', icon: 'external', run: () => call('openUrl', {url: profileOf(p)}).catch(fail)}, b !== 'me' && '-',
    b === 'none' && act('Add friend', 'userplus', 'add'), b === 'asked' && act('Accept the request', 'usercheck', 'accept'), b === 'asked' && !p.declined && act('Decline the request', 'x', 'decline'), b === 'sent' && act('Take the request back', 'x', 'cancel'),
    b === 'friend' && act('Remove from friends', 'x', 'remove', true), b !== 'me' && {text: 'Report', icon: 'flag', run: () => report({id: p.id, name: p.name, user: p, kinds: [['name', 'Their name'], ['picture', 'Their picture'], ['bio', 'The text about them']]})},
    b === 'blocked' ? act('Unblock', 'check', 'unblock') : b !== 'me' && act('Block', 'block', 'block', true)]);
}
const REASONS = {bullying_and_harassment: 'Bullying or harassment', hate_speech: 'Hate speech', violence_or_threats: 'Violence or threats', sexually_explicit_content: 'Sexual content', graphic_violence: 'Graphic violence', privacy: 'Shares private information', suicide_and_self_injury: 'Suicide or self-harm', child_abuse_material: 'Child abuse', terrorism_or_hateful_organizations: 'Terrorism or hateful groups', other: 'Something else'};
/** Report something to Medal. kinds: what it's about, when there's a choice; send(values) replaces the usual way. */
async function report({id, name, user, kinds, send}) {
  const v = await dialog({title: `Report ${name || 'this'}`, ok: 'Send report', bad: true, html: `<p>The report goes to Medal, whose team looks at it. ${esc(name || 'They')} isn't told who sent it.</p>
      ${kinds.length > 1 ? `<label class="f">What is it about<select data-f="what">${kinds.map(([k, t]) => `<option value="${k}">${esc(t)}</option>`).join('')}</select></label>` : ''}
      <label class="f">What's wrong with it<select data-f="reason">${Object.entries(REASONS).map(([k, t]) => `<option value="${k}">${t}</option>`).join('')}</select></label><label class="f">Anything Medal should know<textarea data-f="text" maxlength="1000"></textarea></label>
      ${user && !user.blocked && user.id !== S.medal ? `<label class="c"><input type="checkbox" data-f="block">Also block ${esc(user.name)}</label>` : ''}`,
    check: v => send ? send({...v, why: REASONS[v.reason] + (v.text.trim() ? ': ' + v.text.trim() : '')}) : medal('report', {what: v.what || kinds[0][0], id, reason: v.reason, text: v.text})});
  if (!v) return; say('Report sent to Medal'); if (v.block) try { await medal('block', {id: user.id}); Object.assign(user, {blocked: true, friend: false, follows: false}); personChanged(user); say(`Report sent, ${user.name} is blocked`); loadFriends(true); } catch (e) { fail(e); }
}

// ---------- the Friends page ----------
const fr = {tab: 'friends', q: '', word: '', lists: {}}, news = {unread: 0, requests: 0};
const FR_TABS = {friends: 'Friends', requests: 'Requests', find: 'Find people', blocked: 'Blocked'};
/** Read one of the lists: in, out (requests), find, suggested, blocked. `from` goes on where it stopped. */
async function frList(k, more) {
  const l = fr.lists[k]; if (l?.busy || !more && l?.at && Date.now() - l.at < 6e4 && (k !== 'find' || l.word === fr.word)) return;
  const word = fr.word, n = fr.lists[k] = {...(more || k !== 'find' ? l : null), busy: true, err: '', word}; frPaint();
  try {
    const args = {from: more ? l.next : 0}, r = await (k === 'blocked' ? medal('blocked').then(items => ({items, next: null})) : k === 'suggested' ? medal('suggested') : k === 'find' ? medal('find', {q: word, ...args}) : medal('requests', {dir: k, ...args}));
    if (fr.lists[k] !== n) return;
    const had = more ? n.items : [], ids = new Set(had.map(p => p.id)); Object.assign(n, {items: [...had, ...r.items.filter(p => !ids.has(p.id))], next: r.next, at: Date.now()});
    if (k === 'in') { news.requests = n.items.length; news.more = r.next != null; renderNav(); }
  } catch (e) { n.err = e.message; } n.busy = false; frPaint();
  if (k === 'find' && fr.word !== word) frList('find');
}
function friendsChanged() { if (view === 'chats') chatHead(); if (view === 'person') personPaint(); }
const BONDS = {friend: `<button class="sm" data-p="write">${icon('comment')}Message</button>`, sent: '<button class="sm" data-p="cancel">Take back</button>', asked: '<button class="sm primary" data-p="accept">Accept</button><button class="sm" data-p="decline">Decline</button>', blocked: '<button class="sm" data-p="unblock">Unblock</button>', none: `<button class="sm" data-p="add">${icon('userplus')}Add friend</button>`, me: ''};
const bondButtons = p => p.declined && bond(p) === 'asked' ? '<span class="small muted">Declined</span><button class="sm" data-p="accept">Accept after all</button>' : BONDS[bond(p)];
const personCard = (p, sub) => `<div class="fr card2 ${p.online ? 'here' : ''}" data-who="${esc(p.id)}" ${p.friend ? 'data-tagdrop' : ''}><button class="who" data-person="${esc(p.id)}">${face(p)}<span class="grow"><b class="cut">${esc(p.name)}</b><small class="cut">${sub || esc(doing(p))}</small></span></button>${bondButtons(p)}<button class="sm sq plain" data-pmenu aria-label="More about ${esc(p.name)}">${icon('dots')}</button></div>`;
const many = (n, w) => `${short(n)} ${w}${n === 1 ? '' : 's'}`;
const crowd = p => p.why ? esc(p.why) : p.online ? esc(doing(p)) : `${many(p.followers, 'follower')}, ${many(p.clips, 'clip')}`;
PAGES.friends = {
  open(arg, y) {
    if (arg?.tab) fr.tab = arg.tab; if (arg?.word !== undefined) fr.word = arg.word;
    pg.innerHTML = `<div class="top">${backButton()}<h1>Friends</h1><span class="count"></span><label class="find" style="width:min(340px,36vw)">${icon('search')}<input type="text" id="frq" spellcheck="false" maxlength="60"></label><button data-frload>${icon('refresh')}<span class="lbl">Refresh</span></button></div><div class="strip"><div class="seg" id="frTabs"></div></div><div class="scroll people"></div>`;
    if (signedIn()) loadFriends(); frTab(fr.tab); pg.querySelector('.scroll').scrollTop = y;
  }
};
function frTab(t) {
  fr.tab = t; viewArg = {tab: t}; const q = $('#frq'); q.value = t === 'find' ? fr.word : t === 'friends' ? fr.q : ''; q.placeholder = t === 'find' ? 'A name on Medal' : 'Search your friends'; q.parentElement.classList.toggle('hidden', !signedIn() || t === 'requests' || t === 'blocked');
  frPaint(); if (!signedIn()) return; renderNav();
  if (t === 'requests') { frList('in'); frList('out'); } if (t === 'blocked') frList('blocked'); if (t === 'find') { fr.word ? frList('find') : frList('suggested'); q.focus(); }
}
const listOf = (l, card, none) => l?.err && !l.items ? `<p class="muted">${esc(l.err)}. <a data-again>Try again</a></p>` : !l?.items ? '<div class="bar wait"><i></i></div>' : !l.items.length ? `<p class="muted">${none}</p>` : `<div class="frs">${l.items.map(card).join('')}</div>`;
const moreOf = (k, l) => l?.next != null ? `<p><button data-more="${k}" ${l.busy ? 'disabled' : ''}>Show more</button></p>` : '';
function frPaint() {
  const box = pg.querySelector('.people'); if (!box || view !== 'friends') return; const L = fr.lists, y = box.scrollTop;
  $('#frTabs').innerHTML = Object.entries(FR_TABS).map(([k, t]) => `<button data-tab="${k}" class="${fr.tab === k ? 'on' : ''}">${t}${k === 'requests' && news.requests ? ` (${news.requests}${news.more ? '+' : ''})` : ''}</button>`).join('');
  pg.querySelector('.count').textContent = friends ? `${friends.filter(f => f.online).length} of ${friends.length} online` : '';
  if (!signedIn()) { box.innerHTML = signInNote('Then your friends, their clips and your messages show up here.'); return; }
  const h = {
    friends: () => {
      if (frError && !friends) return tryAgain(frError, 'data-frload'); if (!friends) return waiting;
      if (!friends.length) return `<div class="empty"><h2>No friends yet</h2>On Medal, two people who follow each other are friends. Look for somebody by name and send them a request.<br><button class="primary" data-tab="find">Find people</button></div>`;
      const q = fr.q.trim().toLowerCase(), l = friends.filter(f => (f.name + ' ' + f.shown).toLowerCase().includes(q)), part = (t, l) => l.length ? `<h3>${t}<span>${l.length}</span></h3><div class="frs">${l.map(p => personCard(p)).join('')}</div>` : '';
      return (l.length ? part('Playing', l.filter(f => f.game)) + part('Online', l.filter(f => f.online && !f.game)) + part('Offline', l.filter(f => !f.online)) : `<div class="empty"><h2>Nobody by that name</h2>None of your friends is called “${esc(fr.q)}”.<br><button data-findword>Search all of Medal</button></div>`);
    },
    requests: () => `<h3>They want to be your friend</h3>${listOf(L.in, p => personCard(p, crowd(p)), 'No open requests.')}${moreOf('in', L.in)}<h3>Sent by you</h3>${listOf(L.out, p => personCard(p, crowd(p)), 'No open requests.')}${moreOf('out', L.out)}
      <p class="small muted hint">On Medal, a friend request means following somebody. You are friends as soon as both follow each other. Medal has no setting for who may follow you, but you can decline here, or block somebody.</p>`,
    find: () => fr.word ? `<h3>Results for “${esc(fr.word)}”</h3>${listOf(L.find?.word === fr.word ? L.find : null, p => personCard(p, crowd(p)), 'Nobody on Medal has a name like that.')}${moreOf('find', L.find)}` : `<h3>People you may know</h3>${listOf(L.suggested && {...L.suggested, items: L.suggested.items?.filter(p => !p.declined)}, p => personCard(p, crowd(p)).replace('data-pmenu', 'data-nothim title="Don\'t suggest" data-x').replace(icon('dots'), icon('x')), 'No suggestions right now. Type a name above to search.')}`,
    blocked: () => `<h3>Blocked people</h3>${listOf(L.blocked, p => personCard(p, 'Can\'t message you or do anything with your clips'), 'You haven\'t blocked anybody.')}`,
  }[fr.tab]();
  if (box.innerHTML !== h) box.innerHTML = h; box.scrollTop = y;
}
/** Everybody some page knows right now; the same person can be there more than once. */
const everyone = () => [friends, ...Object.values(fr.lists).map(l => l?.items), [pn?.p, wt?.c?.by], pn?.people?.items, notices.items.map(n => n.user)].flatMap(l => l || []).filter(p => p && 'follows' in p);
/** The person a click is about. */
const whoIs = id => everyone().find(p => p.id === id);
pg.addEventListener('click', e => {
  const b = e.target.closest('button,a,[data-person]'); if (!b) return; const d = b.dataset, near = b.closest('[data-who]')?.dataset.who;
  if ('medalin' in d) { show('settings'); return goSection('sharing'); }
  if (d.p || 'pmenu' in d) { const p = whoIs(near); if (!p) return; if (d.p) { b.disabled = true; return personAct(d.p, p).finally(() => b.disabled = false); } return personMenu(b, p); }
  if (d.person) return go('person', d.person);
  if (view !== 'friends') return;
  if (d.tab) return frTab(d.tab); if ('frload' in d) { for (const l of Object.values(fr.lists)) if (l) l.at = 0; loadFriends(true); return frTab(fr.tab); }
  if ('again' in d) { for (const l of Object.values(fr.lists)) if (l?.err) l.at = 0; return frTab(fr.tab); }
  if (d.more) return frList(d.more, true); if ('findword' in d) { fr.word = fr.q; return frTab('find'); }
  if ('nothim' in d) { const p = whoIs(near); p.declined = true; frPaint(); medal('dismiss', {id: near, suggestion: true}).catch(fail); }
});
let frTimer;
pg.addEventListener('input', e => {
  if (e.target.id !== 'frq') return; clearTimeout(frTimer);
  if (fr.tab === 'friends') { fr.q = e.target.value; return frPaint(); }
  frTimer = setTimeout(() => { const w = e.target.value.trim(); if (w === fr.word || w.length === 1) return; fr.word = w; frPaint(); w ? frList('find') : frList('suggested'); }, 450);
});
pg.addEventListener('keydown', e => { if (e.target.id === 'frq' && e.key === 'Enter' && fr.tab === 'friends' && fr.q.trim() && !friends?.some(f => f.name.toLowerCase().includes(fr.q.trim().toLowerCase()))) { fr.word = fr.q.trim(); frTab('find'); } });

// ---------- tagging friends in your own clips ----------
const shortFriend = p => ({id: p.id, name: p.name, picture: p.picture || ''});
async function tag(names, p, on, quiet) {
  try { await call('tagFriend', {names, friend: shortFriend(p), on}); if (on && !quiet) say(names.length > 1 ? `${p.name} is tagged in ${names.length} clips` : `${p.name} is tagged`); return true; } catch (e) { fail(e); return false; } finally { await refresh(); }
}
/** Pick people from the friends. has(id): is picked; pick(person, on) changes that. Resolves to null when it was cancelled. */
async function pickPeople({title, note = '', extra = [], first = () => new Map(), has, pick, ok = 'Done', cancel = null}) {
  if (!signedIn()) { await needMedal(); return null; }
  if (!friends) await loadFriends(true); if (!friends) { say(frError || 'Your friends could not be loaded', 'bad', 7000); return null; }
  const all = [...friends, ...extra.filter((t, i) => !friends.some(f => f.id === t.id) && extra.findIndex(x => x.id === t.id) === i)], hint = first();
  if (hint.size) all.sort((a, b) => (hint.get(b.id)?.n || 0) - (hint.get(a.id)?.n || 0));
  return dialog({title, ok, cancel, html: all.length ? `<input type="text" class="tagfind" placeholder="Search friends" aria-label="Search friends" spellcheck="false"><div class="taglist"></div>${note ? `<p class="small" style="margin:12px 0 0">${note}</p>` : ''}` : '<p>No friends on Medal yet. You can look for people on the Friends page.</p>',
    ready: f => {
      const q = f.querySelector('.tagfind'), l = f.querySelector('.taglist'); if (!l) return;
      const draw = () => { const t = q.value.trim().toLowerCase(); l.innerHTML = all.filter(p => p.name.toLowerCase().includes(t)).map(p => `<button type="button" class="fr ${p.online ? 'here' : ''}" data-id="${esc(p.id)}" aria-pressed="${!!has(p.id)}">${face(p)}<span class="grow"><b class="cut">${esc(p.name)}</b><small class="cut">${esc(hint.get(p.id)?.why || doing(p))}</small></span>${has(p.id) ? icon('check', 'ck') : ''}</button>`).join('') || '<p class="muted small" style="padding:10px">Nobody by that name.</p>'; };
      q.oninput = draw; q.onkeydown = e => { if (e.key === 'Enter') { e.preventDefault(); l.querySelector('button')?.click(); } };
      l.onclick = async e => { const b = e.target.closest('button'); if (!b) return; const p = all.find(x => x.id === b.dataset.id), y = l.scrollTop; for (const x of l.children) x.disabled = true; await pick(p, !has(p.id)); draw(); l.scrollTop = y; };
      draw();
    }});
}
/** Pick who's in one or more clips of the library. */
const tagDialog = names => pickPeople({title: names.length > 1 ? `Who's in these ${names.length} clips?` : "Who's in this clip?", extra: names.flatMap(n => clip(n)?.tagged || []), first: () => likely(names),
  note: names.some(n => clip(n)?.uploads.some(u => u.target === 'medal')) ? 'Clips that are on Medal are updated there right away, and your friends are told.' : 'They are tagged on Medal, and told about it, when you upload the clip there.',
  has: id => names.every(n => clip(n)?.tagged.some(t => t.id === id)), pick: (p, on) => tag(names, p, on, true)});
/** Send clips to friends as a message; what isn't on Medal yet is uploaded first. */
async function sendToFriends(names) {
  const to = new Map(), up = names.filter(n => !clip(n)?.uploads.some(u => u.target === 'medal')).length;
  const v = await pickPeople({title: `Send ${names.length > 1 ? plural(names.length, 'clip') : 'this clip'} to`, ok: 'Send', cancel: 'Cancel', has: id => to.has(id), pick: (p, on) => on ? to.set(p.id, p) : to.delete(p.id),
    note: up ? `${up === names.length ? up === 1 ? 'It is' : 'They are' : `${up} of them ${up === 1 ? 'is' : 'are'}`} uploaded to Medal first, so that only people with the link can watch.` : ''});
  if (!v || !to.size) return; picked.clear(); if (view === 'library') renderClips(); let sent = 0;
  try {
    for (const n of names) {
      const id = await call('medalId', {name: n});
      if (!id) { await saveSound(); await call('share', {names: [n], target: 'medal', privacy: S.config.medal_privacy === 'public' ? 'public' : 'unlisted', sendTo: [...to.keys()]}); continue; }
      for (const u of to.keys()) await medal('send', {chat: (await medal('chatWith', {user: u})).id, text: '', clip: id}); sent++;
    }
    if (sent) say(`Sent to ${to.size === 1 ? [...to.values()][0].name : plural(to.size, 'friend')}`);
  } catch (e) { fail(e); }
}
