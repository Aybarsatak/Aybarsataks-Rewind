// Clips of other people: the feed, the player, comments, profiles, notifications, and clips
// you're in. Everything is asked from Medal when a page needs it and dropped when it's left.
'use strict';

// ---------- text other people wrote ----------
/** Names of mentioned people and links work; everything else stays exactly the text it was. */
function rich(t, names = []) {
  return String(t).split(/(<@[\w-]{1,64}>|https?:\/\/[^\s<>"]+)/g).map((p, i) => {
    if (!(i % 2)) return esc(p);
    const who = p.match(/^<@(.+)>$/)?.[1]; if (who) return `<a data-person="${esc(who)}">@${esc((names.find(n => n.id === who) || friends?.find(f => f.id === who))?.name || 'someone')}</a>`;
    const tail = p.match(/[.,!?)\]'»]+$/)?.[0] || '', u = tail ? p.slice(0, -tail.length) : p;
    return `<a data-url="${esc(u)}" title="${esc(u)}">${clipIn(u) ? 'Clip on Medal' : esc(u.replace(/^https?:\/\/(www\.)?/, '').slice(0, 60))}</a>${esc(tail)}`;
  }).join('');
}
/** The clip a Medal link leads to. */
const clipIn = u => /^https?:\/\/(?:www\.)?medal\.tv\/(?:[a-z]{2}(?:-[a-z]{2})?\/)?(?:games\/[^/?#\s]+\/)?clips?\/([\w-]{1,64})/i.exec(u || '')?.[1];
async function openLink(u) {
  const id = clipIn(u), who = /^https:\/\/(?:www\.)?medal\.tv\/(?:u|users)\/([^/?#\s]{1,64})/i.exec(u)?.[1];
  if (id) return go('watch', {id}); if (who) return go('person', {name: decodeURIComponent(who)});
  const dlg = !/^https:\/\/(medal\.tv|streamable\.com|youtu\.be)\//.test(u) && await dialog({title: 'Open this link in your browser?', ok: 'Open', html: `<pre>${esc(u)}</pre><p>Somebody sent this link. Only open it if you know where it leads.</p>`});
  if (dlg !== null) call('openUrl', {url: u, asked: !!dlg}).catch(fail);
}

// ---------- lists that grow while you scroll ----------
class Pager {
  constructor(read) { Object.assign(this, {read, items: [], next: null, at: 0, err: '', busy: false, turn: 0, paint: null}); }
  get more() { return !this.at || this.next != null; }
  async load(fresh) {
    if (this.busy && !fresh || !fresh && !this.more) return; fresh ||= !this.at;
    const turn = ++this.turn; this.busy = true; this.err = ''; this.paint?.('busy'); let r;
    try { r = await this.read(fresh ? null : this.next); } catch (e) { if (turn === this.turn) { this.err = e.message; this.busy = false; this.paint?.('busy'); } return; }
    if (turn !== this.turn) return; const had = fresh ? [] : this.items, ids = new Set(had.map(x => x.id)), add = r.items.filter(x => !ids.has(x.id));
    Object.assign(this, {items: [...had, ...add], next: r.next ?? null, info: r, at: Date.now(), busy: false}); this.paint?.(fresh ? 'all' : 'more', add);
  }
}
/** What a page had loaded, for when somebody comes back to it within a few minutes. */
const kept = new Map();
function keep(key, make) {
  const old = kept.get(key), v = old && Date.now() - old.born < 3e5 ? old : Object.assign(make(), {born: Date.now()});
  kept.delete(key); kept.set(key, v); while (kept.size > 8) kept.delete(kept.keys().next().value); return v;
}

let grids = []; // the lists of clips on the screen
/** Show a pager's clips as cards in `box`. */
function clipGrid(box, pager, {show = () => true, empty, head, by = true} = {}) {
  const scroll = pg.querySelector('.scroll'); let most = 240, dry = 0;
  box.innerHTML = '<div></div><div class="pack feed"></div><div class="tail"></div>'; const [h, g, t] = box.children;
  const fit = () => g.style.setProperty('--cols', Math.max(1, Math.min(columns(scroll), g.childElementCount || 1)));
  const on = () => { if (!pager.busy && !pager.err && pager.more && g.childElementCount < most && dry < 6 && t.getBoundingClientRect().top < innerHeight + 600) pager.load(); };
  const paint = (kind = 'all', add = []) => {
    if (head) h.innerHTML = head();
    if (kind === 'all') g.innerHTML = pager.items.filter(show).map(c => mcard(c, by)).join('');
    if (kind === 'more') { const l = add.filter(show); dry = l.length ? 0 : dry + 1; g.insertAdjacentHTML('beforeend', l.map(c => mcard(c, by)).join('')); }
    const n = g.childElementCount;
    t.innerHTML = pager.err ? n ? `<p class="muted">${esc(pager.err)}. <a data-on>Try again</a></p>` : tryAgain(pager.err, 'data-on') : pager.busy || !pager.at ? n ? kind === 'busy' && pager.more ? '<div class="bar wait"><i></i></div>' : '' : waiting : pager.more ? n >= most || dry >= 6 ? '<button data-on>Show more</button>' : '' : n ? n > 11 ? '<p class="muted small">That\'s everything.</p>' : '' : empty();
    fit(); requestAnimationFrame(on);
  };
  t.onclick = e => { if (e.target.closest('[data-on]')) { most += 240; dry = 0; pager.load(); } };
  pager.paint = paint; scroll.addEventListener('scroll', on, {passive: true}); const ro = new ResizeObserver(fit); ro.observe(scroll);
  const me = {pager, paint, show, close() { pager.paint = null; ro.disconnect(); scroll.removeEventListener('scroll', on); grids = grids.filter(x => x !== me); }}; grids.push(me);
  if (pager.at) paint(); else { paint('busy'); pager.load(true); } return me;
}
const closeGrids = () => { for (const g of [...grids]) g.close(); endPeek(); };

// ---------- one clip as a card ----------
const WHO_SEES = {public: 'Everyone', unlisted: 'People with the link', private: 'Only you'}, WHO_TALKS = {open: 'Everyone', 'followers-only': 'People who follow you', 'following-only': 'People you follow', closed: 'Nobody'};
const gameName = g => g ? `<span class="gm">${g.icon ? `<img src="${esc(g.icon)}" alt="" loading="lazy">` : icon('game')}<span class="cut">${esc(g.name)}</span></span>` : '';
const mcard = (c, by = true) => `<article class="card mc" data-mc="${esc(c.id)}" role="button" tabindex="0" aria-label="${esc(c.title)}"><div class="th">${c.thumb ? `<img src="${esc(c.thumb)}" alt="" loading="lazy">` : ''}
    <span class="len">${clock(c.length)}</span><div class="marks">${c.privacy && c.privacy !== 'public' ? `<span class="mk">${c.privacy === 'private' ? 'Private' : 'Unlisted'}</span>` : ''}</div><button class="fav" tabindex="-1" data-cmenu title="More" aria-label="More">${icon('dots')}</button></div>
  <div class="inf">${by && c.by ? `<button class="facebtn" data-person="${esc(c.by.id)}" tabindex="-1" title="${esc(c.by.name)}">${face(c.by)}</button>` : ''}<div class="grow"><b class="cut">${esc(c.title)}</b><small class="cut">${by && c.by ? `<a data-person="${esc(c.by.id)}">${esc(c.by.name)}</a>, ` : ''}${since(c.at)}</small>
    <div class="ln">${gameName(c.game)}<span class="grow"></span><button class="plain xs like ${c.liked ? 'on' : ''}" data-like aria-label="Like" title="Like">${icon('heart')}<span>${short(c.likes)}</span></button><span class="xs">${icon('comment')}${short(c.comments)}</span></div></div></div>
  ${c.ask ? `<div class="ask"><span class="grow small">Is this you?</span><button class="sm primary" data-keep>Yes, keep it</button><button class="sm" data-untagme>Remove me</button></div>` : ''}</article>`;
const clipIs = id => [wt?.c, ...grids.flatMap(g => g.pager.items)].find(c => c?.id === id);
async function likeClip(c) {
  const on = !c.liked, draw = () => { for (const b of pg.querySelectorAll(`[data-mc="${CSS.escape(c.id)}"] [data-like]`)) { b.classList.toggle('on', c.liked); b.lastElementChild.textContent = short(c.likes); } };
  const set = v => { for (const x of [c, ...grids.flatMap(g => g.pager.items).filter(x => x.id === c.id && x !== c)]) { x.liked = v; x.likes = Math.max(0, x.likes + (v ? 1 : -1)); } draw(); };
  set(on); try { await medal('like', {id: c.id, on}); } catch (e) { set(!on); fail(e); }
}
const copyLink = c => { call('copyText', {text: c.url}); say('Link copied'); };
async function sendClip(c) {
  const to = new Map(), v = await pickPeople({title: `Send “${c.title}” to`, ok: 'Send', cancel: 'Cancel', has: id => to.has(id), pick: (p, on) => on ? to.set(p.id, p) : to.delete(p.id)}); if (!v || !to.size) return;
  try { for (const u of to.keys()) await medal('send', {chat: (await medal('chatWith', {user: u})).id, text: '', clip: c.id}); say(`Sent to ${to.size === 1 ? [...to.values()][0].name : plural(to.size, 'friend')}`); } catch (e) { fail(e); }
}
function clipMenu(at, c) {
  const mine = c.by?.id === S.medal, inIt = !mine && c.tags.some(t => t.id === S.medal);
  menu(at, [view !== 'watch' && {text: 'Play', icon: 'play', run: () => watch(c)}, !mine && c.by && {text: `${c.by.name}'s profile`, icon: 'user', run: () => go('person', c.by.id)}, {text: 'Send to friends', icon: 'send', run: () => sendClip(c)}, {text: 'Copy link', icon: 'copy', run: () => copyLink(c)}, {text: 'Open on Medal', icon: 'external', run: () => call('openUrl', {url: c.url}).catch(fail)}, '-',
    mine && {text: 'Change title, visibility, comments', icon: 'edit', run: () => editClip(c)}, mine && {text: "Who's in it", icon: 'friends', run: () => tagMedalClip(c)}, inIt && {text: 'Remove me from this clip', icon: 'x', run: () => untagMe(c)},
    view === 'home' && {text: 'Hide this clip', icon: 'eye', run: () => hideClip(c)}, !mine && {text: 'Report', icon: 'flag', run: () => report({id: c.id, name: c.title, user: c.by, kinds: [['clip', 'The video'], ['clipTitle', 'Its title']]})}, mine && {text: 'Delete from Medal', icon: 'trash', bad: true, run: () => deleteMedalClip(c)}]);
}
const opts = (o, cur) => Object.entries(o).map(([k, t]) => `<option value="${k}" ${k === cur ? 'selected' : ''}>${t}</option>`).join('');
async function editClip(c) {
  const v = await dialog({title: 'Change this clip on Medal', wide: true, ok: 'Save', html: `<label class="f">Title<input type="text" data-f="title" maxlength="200" value="${esc(c.title)}"></label><label class="f">Description<textarea data-f="text" maxlength="2000">${esc(c.text)}</textarea></label>
      <label class="f">Who can watch it<select data-f="privacy">${opts(WHO_SEES, c.privacy)}</select></label><label class="f">Who can comment<select data-f="commenting">${opts(WHO_TALKS, c.commenting || 'open')}</select></label>
      <p class="small" style="margin:0">Medal has nothing between “people with the link” and “everyone”. For friends only, keep it on “people with the link” and send it to them.</p>`,
    check: async v => { Object.assign(c, await medal('setClip', {id: c.id, ...v})); }});
  if (v) { say('Saved on Medal'); for (const g of grids) g.paint(); if (view === 'watch') watchPaint(); }
}
async function deleteMedalClip(c) {
  if (!await ask('Delete this clip from Medal?', `“${c.title}” disappears from Medal with its likes and comments, for good. A copy in your library stays.`, 'Delete from Medal', true)) return;
  try { await medal('deleteClip', {id: c.id}); for (const g of grids) { g.pager.items = g.pager.items.filter(x => x.id !== c.id); g.paint(); } for (const k of kept.values()) k.born = 0; say('Deleted from Medal'); if (view === 'watch') back(); } catch (e) { fail(e); }
}
async function hideClip(c, on = true) {
  try { await medal('hide', {id: c.id, on}); } catch (e) { return fail(e); }
  for (const g of grids) { g.pager.items = g.pager.items.filter(x => x.id !== c.id); g.paint(); } say('Hidden. Settings, Friends and privacy brings hidden clips back.', '', 5000);
}
const tagMedalClip = c => pickPeople({title: "Who's in this clip?", note: 'They are told about it on Medal.', extra: c.tags, has: id => c.tags.some(t => t.id === id), pick: async (p, on) => {
  try { await medal('tag', {clip: c.id, user: p.id, on}); c.tags = on ? [...c.tags, shortFriend(p)] : c.tags.filter(t => t.id !== p.id); if (view === 'watch') watchPaint(); } catch (e) { fail(e); }}});
async function untagMe(c, sure) {
  if (!sure && !await ask('Remove yourself from this clip?', `You won't be shown as being in “${c.title}” any more. The clip itself stays.`, 'Remove me')) return;
  try { await medal('tag', {clip: c.id, user: 'me', on: false}); c.tags = c.tags.filter(t => t.id !== S.medal); if (view === 'featured') for (const g of grids) { g.pager.items = g.pager.items.filter(x => x.id !== c.id); g.paint(); } if (view === 'watch') watchPaint(); kept.delete('featured'); say('You are not tagged in it any more'); } catch (e) { fail(e); }
}
async function keepTag(c) { try { await medal('keep', {id: c.id}); c.kept = true; c.ask = false; for (const g of grids) g.paint(); if (view === 'watch') watchPaint(); } catch (e) { fail(e); } }
const watch = c => go('watch', {id: c.id, list: grids.find(g => g.pager.items.includes(c))});
pg.addEventListener('click', e => {
  const u = e.target.closest('[data-url]'); if (u) return openLink(u.dataset.url);
  const k = e.target.closest('[data-mc]'); if (!k || e.target.closest('[data-person]')) return; const c = clipIs(k.dataset.mc), has = s => e.target.closest(`[data-${s}]`); if (!c) return;
  if (has('like')) return likeClip(c); if (has('cmenu')) return clipMenu(has('cmenu'), c); if (has('keep')) return keepTag(c); if (has('untagme')) return untagMe(c, true);
  if (k.classList.contains('mc')) watch(c);
});
pg.addEventListener('keydown', e => { const k = e.target.closest('.mc'); if (k && e.target === k && e.key === 'Enter') { const c = clipIs(k.dataset.mc); if (c) watch(c); } });
pg.addEventListener('contextmenu', e => { const k = e.target.closest('.mc'), c = k && clipIs(k.dataset.mc); if (c) { e.preventDefault(); clipMenu(e, c); } });
// One of the extras: a clip plays without sound while the mouse rests on it.
let peek = null, peekTimer;
function endPeek() { clearTimeout(peekTimer); if (peek) { peek.pause(); peek.removeAttribute('src'); peek.load(); peek.remove(); peek = null; } }
pg.addEventListener('mouseover', e => {
  const k = S?.config.lab?.hover_play && e.target.closest('.mc .th'); if (!k || k.contains(e.relatedTarget)) return; endPeek(); const c = clipIs(k.closest('.mc').dataset.mc); if (!c?.small) return;
  peekTimer = setTimeout(() => { peek = document.createElement('video'); Object.assign(peek, {muted: true, loop: true, playsInline: true, src: c.small}); k.append(peek); peek.play().catch(() => {}); }, 450);
});
pg.addEventListener('mouseout', e => { const k = e.target.closest('.mc .th'); if (k && !k.contains(e.relatedTarget)) endPeek(); });

// ---------- Home: what friends shared ----------
const FEED = {shared: 'Recently shared', newest: 'Newest', likes: 'Most popular', views: 'Most watched'};
const feed = {who: 'friends', sort: 'shared', game: null};
const feedKey = () => `home:${feed.who}:${feed.sort}:${feed.game?.id || ''}`;
/** A menu of games: those in the clips on the screen, and any other by name. */
function gameMenu(at, cur, pick) {
  const seen = new Map(); for (const c of grids.flatMap(g => g.pager.items)) if (c.game?.id && !seen.has(c.game.id)) seen.set(c.game.id, c.game); if (cur) seen.set(cur.id, cur);
  menu(at, [{text: 'All games', on: !cur, run: () => pick(null)}, seen.size && '-', ...[...seen.values()].sort((a, b) => a.name.localeCompare(b.name)).slice(0, 14).map(g => ({text: g.name, on: cur?.id === g.id, run: () => pick(g)})), '-', {text: 'Another game', icon: 'search', run: async () => { const g = await findGame(); if (g) pick(g); }}]);
}
async function findGame() {
  let found = null;
  const v = await dialog({title: 'Find a game', ok: 'Search', html: '<label class="f">Name<input type="text" data-f="q" spellcheck="false" maxlength="60"></label><div class="taglist hidden"></div>', ready: (f, end) => f.querySelector('.taglist').onclick = e => { const b = e.target.closest('button'); if (b) end(found[+b.dataset.i]); },
    check: async (v, f) => { found = await medal('findGame', {q: v.q}); const l = f.querySelector('.taglist'); l.classList.remove('hidden'); l.innerHTML = found.map((g, i) => `<button type="button" class="fr" data-i="${i}">${gameName(g)}</button>`).join('') || '<p class="muted small" style="padding:10px">Medal knows no game by that name.</p>'; return false; }});
  return v?.id ? v : null;
}
PAGES.home = {
  open(arg, y) {
    if (arg?.game !== undefined) feed.game = arg.game;
    pg.innerHTML = `<div class="top">${backButton()}<h1>Home</h1><div class="seg" id="feWho"><button data-who1="friends">Friends</button><button data-who1="following">Following</button></div><span class="grow"></span><button class="plain" data-fe="game"></button><button class="plain" data-fe="sort"></button><button data-fe="refresh" title="Look for new clips">${icon('refresh')}<span class="lbl">Refresh</span></button></div><div class="scroll"></div>`;
    this.draw(y);
  },
  draw(y = 0) {
    const box = pg.querySelector('.scroll'); closeGrids(); if (!signedIn()) { box.innerHTML = signInNote('Then clips your friends share show up here.'); return; }
    for (const b of pg.querySelectorAll('[data-who1]')) b.classList.toggle('on', b.dataset.who1 === feed.who);
    pg.querySelector('[data-fe=game]').innerHTML = `${feed.game ? esc(feed.game.name) : 'All games'}${icon('down')}`; pg.querySelector('[data-fe=sort]').innerHTML = FEED[feed.sort] + icon('down');
    const {who, sort, game} = feed, st = keep(feedKey(), () => ({pager: new Pager(next => medal('feed', {who, sort, game: game?.id, next}))}));
    clipGrid(box, st.pager, {empty: () => st.pager.info?.people === 0 ? `<div class="empty"><h2>${who === 'friends' ? 'No friends yet' : 'You follow nobody yet'}</h2>Clips your friends share on Medal show up here.<br><button class="primary" data-findpeople>Find people</button></div>` : `<div class="empty"><h2>Nothing here yet</h2>${game ? `None of them has shared a clip of ${esc(game.name)}.` : 'None of them has shared a clip.'}</div>`});
    box.scrollTop = y;
  },
  close: closeGrids,
};
pg.addEventListener('click', e => {
  const b = e.target.closest('button'); if (!b) return; if ('findpeople' in b.dataset) return go('friends', {tab: 'find', word: ''}); if (view !== 'home') return;
  const again = () => PAGES.home.draw(); if (b.dataset.who1) { feed.who = b.dataset.who1; again(); }
  if (b.dataset.fe === 'refresh') grids[0]?.pager.load(true); if (b.dataset.fe === 'game') gameMenu(b, feed.game, g => { feed.game = g; again(); });
  if (b.dataset.fe === 'sort') menu(b, Object.entries(FEED).map(([k, t]) => ({text: t, on: feed.sort === k, run: () => { feed.sort = k; again(); }})));
});

// ---------- the player ----------
let wt = null; // {id, c, list, cm, err, again}
PAGES.watch = {
  async open(a) {
    const c = clipIs(a.id) || a.list?.pager.items.find(c => c.id === a.id); wt = {id: a.id, c, list: a.list};
    pg.innerHTML = `<div class="top">${backButton()}<h1 class="cut" id="wtTitle"></h1><span class="grow"></span><span id="wtActs" style="display:contents"></span></div><div class="body two"><div class="screen"><video controls autoplay playsinline controlslist="nodownload noremoteplayback" disablepictureinpicture></video></div><div class="side"><div class="about" data-mc=""></div><div class="talk"></div></div></div>`;
    const v = pg.querySelector('video'), me = wt; v.volume = +(localStorage.volume ?? 1); v.muted = localStorage.muted === '1'; v.loop = !localStorage.goOn;
    v.onvolumechange = () => { localStorage.volume = v.volume; localStorage.muted = v.muted ? '1' : ''; }; v.onended = () => step(1, true);
    // An address only works for a while: ask for a new one once.
    v.onerror = async () => { if (!v.getAttribute('src') || me !== wt) return; if (me.again) { me.err = 'This video can\'t be played here'; return watchPaint(); } me.again = true; const at = v.currentTime; me.c = null; await load(); if (me.c && me === wt) { v.src = videoOf(me.c); v.currentTime = at; v.play().catch(() => {}); } };
    const start = () => { if (me === wt && me.c && !v.getAttribute('src')) { if (me.c.poster) v.poster = me.c.poster; v.src = videoOf(me.c); } };
    const load = async () => { try { const n = await medal('clip', {id: me.id}); if (me.c) { delete n.video; delete n.small; delete n.poster; } me.c = Object.assign(me.c || {}, n); } catch (e) { me.err = e.message; } if (me === wt) watchPaint(); };
    // What the two of you are to each other: known for friends, asked for everybody else.
    const whose = async () => { const by = me.c?.by; if (!by || by.id === S.medal || 'follows' in by) return; const f = friends?.find(f => f.id === by.id); try { Object.assign(by, f || await medal('profile', {id: by.id})); } catch { return; } if (me === wt) watchPaint(); };
    watchPaint(); start(); await load(); start(); whose(); if (me === wt && me.c) { me.cm = openComments(pg.querySelector('.talk'), me.id, me.c); }
  },
  close() { const v = pg.querySelector('video'); if (v) { v.onerror = null; v.pause(); v.removeAttribute('src'); v.load(); } wt?.cm?.close(); wt = null; }
};
const videoOf = c => localStorage.small && c.small || c.video;
function watchPaint() {
  const c = wt?.c, box = pg.querySelector('.about'); if (!box) return; if (!c) { box.innerHTML = wt.err ? `<p class="muted" style="margin:0">${esc(wt.err)}.</p>` : '<div class="bar wait"><i></i></div>'; $('#wtTitle').textContent = wt.err ? 'Clip' : ''; return; }
  const mine = c.by?.id === S.medal, inIt = c.tags.some(t => t.id === S.medal), l = wt.list?.pager.items.filter(wt.list.show) || [], i = l.findIndex(x => x.id === c.id), b = c.by && 'follows' in c.by ? bond(c.by) : ''; box.dataset.mc = c.id;
  $('#wtTitle').textContent = c.title;
  $('#wtActs').innerHTML = `${i >= 0 && l.length > 1 ? `<button class="plain sq" data-step="-1" title="Previous clip (P)" aria-label="Previous clip" ${i ? '' : 'disabled'}>${icon('up')}</button><button class="plain sq" data-step="1" title="Next clip (N)" aria-label="Next clip" ${i < l.length - 1 || wt.list.pager.more ? '' : 'disabled'}>${icon('down')}</button>` : ''}
    ${mine ? `<button data-w="edit">${icon('edit')}<span class="lbl">Change</span></button>` : ''}<button data-w="send">${icon('send')}<span class="lbl">Send</span></button><button data-w="copy">${icon('copy')}<span class="lbl">Copy link</span></button><button class="plain sq" data-w="more" aria-label="More">${icon('dots')}</button>`;
  box.innerHTML = `${wt.err ? `<p class="small" style="color:var(--bad);margin:0 0 10px">${esc(wt.err)}. <a data-w="web">Open it on Medal</a></p>` : ''}
    <div class="by" data-who="${esc(c.by?.id || '')}"><button class="facebtn" data-person="${esc(c.by?.id || '')}">${face(c.by)}</button><div class="grow"><b class="cut"><a data-person="${esc(c.by?.id || '')}">${esc(c.by?.name || 'Someone')}</a></b><small>${since(c.at)}</small></div>${b === 'none' || b === 'asked' ? `<button class="sm" data-p="${b === 'none' ? 'add' : 'accept'}">${b === 'none' ? icon('userplus') + 'Add friend' : 'Accept request'}</button>` : ''}</div>
    <h2>${esc(c.title)}</h2>${c.text ? `<p class="txt">${rich(c.text)}</p>` : ''}
    <div class="chips">${c.game ? `<button class="chip" data-w="game">${gameName(c.game)}</button>` : ''}${mine && c.privacy ? `<button class="chip" data-w="edit">${icon(c.privacy === 'public' ? 'globe' : 'lock')}${WHO_SEES[c.privacy]}</button>` : ''}${c.tags.map(t => `<button class="chip" data-person="${esc(t.id)}">${icon('user')}${esc(t.name)}</button>`).join('')}${mine ? `<button class="chip" data-w="tag">${icon('plus')}${c.tags.length ? 'Change' : "Who's in it"}</button>` : ''}</div>
    ${inIt && !mine ? c.kept === false || c.ask ? '<div class="ask"><span class="grow small">You\'re tagged in this clip.</span><button class="sm primary" data-keep>Keep</button><button class="sm" data-untagme>Remove me</button></div>' : '<p class="small muted" style="margin:0 0 10px">You\'re in this clip. <a data-untagme>Remove me</a></p>' : ''}
    <div class="ln"><button class="sm like ${c.liked ? 'on' : ''}" data-like title="Like (L)">${icon('heart')}<span>${short(c.likes)}</span></button><a class="small muted" data-w="likers">Who liked it</a><span class="grow"></span><span class="small muted">${c.views === 1 ? '1 view' : short(c.views) + ' views'}</span></div>`;
}
async function step(d, auto) {
  const l = wt?.list, at = () => l.pager.items.filter(l.show), i = l ? at().findIndex(c => c.id === wt.id) : -1; if (i < 0) return;
  if (d > 0 && i + 1 >= at().length && l.pager.more) await l.pager.load(); const n = at()[i + d]; if (n && wt) show('watch', {id: n.id, list: l}); else if (!auto) say(d > 0 ? 'That was the last one' : 'That was the first one');
}
async function peopleDialog(title, read) {
  const p = new Pager(from => read(from || 0));
  await dialog({title, ok: 'Close', cancel: null, html: '<div class="taglist"></div>', ready: (f, end) => {
    const l = f.querySelector('.taglist'); p.paint = () => l.innerHTML = p.items.map(x => `<button type="button" class="fr ${x.online ? 'here' : ''}" data-id="${esc(x.id)}">${face(x)}<span class="grow"><b class="cut">${esc(x.name)}</b><small class="cut">${esc(doing(x))}</small></span></button>`).join('') + (p.err ? `<p class="muted small">${esc(p.err)}.</p>` : p.busy ? '<div class="bar wait"><i></i></div>' : p.more ? '<button type="button" data-on>Show more</button>' : p.items.length ? '' : '<p class="muted small" style="padding:10px">Nobody yet.</p>');
    l.onclick = e => { const b = e.target.closest('button'); if (!b) return; if ('on' in b.dataset) return p.load(); end(null); go('person', b.dataset.id); }; p.load(true);
  }});
}
pg.addEventListener('click', e => {
  const b = e.target.closest('[data-w],[data-step]'); if (!b || !wt?.c) return; const c = wt.c; if (b.dataset.step) return step(+b.dataset.step);
  ({edit: () => editClip(c), send: () => sendClip(c), copy: () => copyLink(c), web: () => call('openUrl', {url: c.url}).catch(fail), tag: () => tagMedalClip(c), likers: () => peopleDialog('Liked by', from => medal('likers', {id: c.id, from})), game: () => { feed.game = c.game; go('home', {game: c.game}); },
    more: () => { const go1 = !!localStorage.goOn, sm = !!localStorage.small, v = pg.querySelector('video'); clipMenu(b, c); menuEl.insertAdjacentHTML('afterbegin', `<button data-own="next">${icon(go1 ? 'check' : '', 'ck')}<span>Play the next clip by itself</span></button><button data-own="small">${icon(sm ? 'check' : '', 'ck')}<span>Smaller picture, less data</span></button><hr>`);
      for (const o of menuEl.querySelectorAll('[data-own]')) o.onclick = x => { x.stopPropagation(); closeMenu(); if (o.dataset.own === 'next') { localStorage.goOn = go1 ? '' : '1'; v.loop = go1; } else { localStorage.small = sm ? '' : '1'; const t = v.currentTime; v.src = videoOf(c); v.currentTime = t; v.play().catch(() => {}); } }; }}[b.dataset.w])();
});
addEventListener('keydown', e => {
  if (view !== 'watch' || !wt || e.target.matches?.('input,textarea,select') || $('.shade') || $('#edframe') || e.ctrlKey || e.altKey) return; const k = e.key.toLowerCase();
  if (k === 'n') step(1); if (k === 'p') step(-1); if (k === 'l' && wt.c) likeClip(wt.c);
});

// ---------- comments ----------
/** What was typed, with the names of mentioned people as Medal wants them, and back. */
const toRaw = (t, who) => [...who].sort((a, b) => b[0].length - a[0].length).reduce((s, [n, id]) => s.split('@' + n).join(`<@${id}>`), t);
const fromRaw = (raw, names, who) => raw.replace(/<@([\w-]{1,64})>/g, (all, id) => { const n = names.find(n => n.id === id)?.name; if (!n) return all; who.set(n, id); return '@' + n; });
/** A text box that grows, sends with Enter, and suggests names after an @. */
function writer(ta, {send, who = new Map(), people = () => friends || [], change}) {
  let list = null; const grow = () => { ta.style.height = 'auto'; ta.style.height = Math.min(ta.scrollHeight + 2, 160) + 'px'; }, shut = () => { list?.remove(); list = null; };
  const put = b => { const at = ta.selectionStart, a = ta.value.slice(0, at).replace(/@[^\s@]*$/, '@' + b.dataset.n + ' '); who.set(b.dataset.n, b.dataset.id); ta.value = a + ta.value.slice(at); ta.setSelectionRange(a.length, a.length); shut(); ta.focus(); };
  ta.oninput = () => {
    grow(); change?.(); shut(); const q = /(?:^|\s)@([^\s@]{0,24})$/.exec(ta.value.slice(0, ta.selectionStart))?.[1]; if (q === undefined) return;
    const l = people().filter((p, i, a) => p?.name && p.id !== S.medal && p.name.toLowerCase().includes(q.toLowerCase()) && a.findIndex(x => x.id === p.id) === i).slice(0, 6); if (!l.length) return;
    list = document.createElement('div'); list.className = 'menu names'; list.innerHTML = l.map((p, i) => `<button type="button" tabindex="-1" class="${i ? '' : 'at'}" data-id="${esc(p.id)}" data-n="${esc(p.name)}">${face(p, 'tiny')}<span class="cut">${esc(p.name)}</span></button>`).join(''); document.body.append(list);
    const r = ta.getBoundingClientRect(); list.style.left = r.left + 'px'; list.style.top = Math.max(8, r.top - list.offsetHeight - 6) + 'px'; list.onpointerdown = e => { e.preventDefault(); const b = e.target.closest('button'); if (b) put(b); };
  };
  ta.onblur = () => setTimeout(shut, 100);
  ta.onkeydown = e => {
    if (list) { const bs = [...list.children], i = bs.findIndex(b => b.classList.contains('at')), n = {ArrowDown: 1, ArrowUp: -1}[e.key]; if (n) { e.preventDefault(); bs[i].classList.remove('at'); bs[(i + n + bs.length) % bs.length].classList.add('at'); return; } if (e.key === 'Enter' || e.key === 'Tab') { e.preventDefault(); return put(bs[i]); } if (e.key === 'Escape') { e.stopPropagation(); return shut(); } }
    if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) { e.preventDefault(); send(); }
  };
  return {who, grow, get raw() { return toRaw(ta.value.trim(), who); }, clear() { ta.value = ''; who.clear(); grow(); }};
}
/** The comments of a clip, in `box`. Without `c`, what's known about the clip is asked first. */
function openComments(box, id, c) {
  const st = {sort: localStorage.talkSort || 'likes', items: null, next: null, open: new Map(), err: '', reply: null, edit: null}; let alive = true, timer, busy = false;
  const mine = () => c?.by?.id === S.medal, all = () => [...(st.items || []), ...[...st.open.values()].flatMap(o => o.items)], find = i => all().find(m => m.id === i), parentOf = m => st.items.find(x => x.id === m.id || st.open.get(x.id)?.items.includes(m));
  box.innerHTML = `${wt ? '' : '<div class="ln lead"></div>'}<div class="cbar"><b class="grow"></b><button class="plain sm" data-c="sort"></button><button class="plain sm sq" data-c="refresh" title="Refresh" aria-label="Refresh">${icon('refresh')}</button></div><div class="clist"></div><form class="cbox"><textarea rows="1" maxlength="2000" placeholder="Write a comment" aria-label="Write a comment"></textarea><button class="primary sq" title="Send (Enter)" aria-label="Send">${icon('send')}</button></form>`;
  const list = box.querySelector('.clist'), form = box.querySelector('.cbox'), ta = form.firstChild; let inner = null;
  const known = () => [...all().map(m => m.user), ...(friends || [])].filter(Boolean), w = writer(ta, {send: () => form.requestSubmit(), people: known});
  const one = (m, deep) => { const o = st.open.get(m.id), own = m.user?.id === S.medal, left = m.replies - (o?.items.length || 0); return `<article class="cm2" data-cm="${esc(m.id)}">${m.gone ? face({name: '?'}) : `<button class="facebtn" data-person="${esc(m.user?.id)}" tabindex="-1">${face(m.user)}</button>`}<div class="grow">
      <header>${m.gone ? '<span class="muted">Deleted comment</span>' : `<a class="cut" data-person="${esc(m.user?.id)}">${esc(m.user?.name)}</a>${m.user?.id === c?.by?.id ? '<span class="tag a">Creator</span>' : ''}`}${since(m.at)}${m.edited ? '<span class="dim">edited</span>' : ''}${m.pinned ? `<span class="dim" title="Pinned by the creator">${icon('pin')}</span>` : ''}</header>
      ${st.edit === m.id ? '<form class="cbox in" data-in="edit"><textarea rows="1" maxlength="2000"></textarea><button class="sm primary">Save</button><button class="sm" type="button" data-c="shut">Cancel</button></form>' : m.text ? `<p>${rich(m.text, m.names)}</p>` : ''}${m.gifs.map(g => `<img class="gif" src="${esc(g)}" alt="GIF" loading="lazy">`).join('')}
      ${m.gone || st.edit === m.id ? '' : `<footer><button class="plain xs like ${m.liked ? 'on' : ''}" data-c="like" aria-label="Like">${icon('heart')}<span>${m.likes || ''}</span></button>${canTalk() ? '<button class="plain xs" data-c="reply">Reply</button>' : ''}<button class="plain xs" data-c="menu" aria-label="More">${icon('dots')}</button></footer>`}
      ${o ? o.items.map(r => one(r, true)).join('') : ''}${st.reply?.at === m.id ? `<form class="cbox in" data-in="reply"><textarea rows="1" maxlength="2000" placeholder="Reply to ${esc(m.user?.name || '')}"></textarea><button class="sm primary">Reply</button><button class="sm" type="button" data-c="shut">Cancel</button></form>` : ''}
      ${!deep && left > 0 ? `<button class="plain xs more" data-c="replies" ${o?.busy ? 'disabled' : ''}>${icon('down')}${o ? 'Show more replies' : `Show ${plural(m.replies, 'reply').replace('replys', 'replies')}`}</button>` : !deep && o?.items.length ? `<button class="plain xs more" data-c="fold">${icon('up')}Hide replies</button>` : ''}</div></article>`; };
  const canTalk = () => mine() || c?.commenting !== 'closed';
  const paint = () => {
    if (!alive) return; const y = list.scrollTop, n = c?.comments || st.items?.length || 0;
    if (!wt && c) box.querySelector('.lead').innerHTML = `<span class="small">${icon('heart')}${short(c.likes)}</span><span class="small" title="${c.views === 1 ? '1 view' : short(c.views) + ' views'}">${icon('eye')}${short(c.views)}</span><span class="grow"></span><button class="sm" data-c="clip">${icon(c.privacy === 'public' ? 'globe' : 'lock')}${WHO_SEES[c.privacy] || 'On Medal'}</button><button class="sm sq plain" data-c="web" title="Open on Medal" aria-label="Open on Medal">${icon('external')}</button>`;
    box.querySelector('.cbar b').textContent = n ? plural(n, 'comment') : 'Comments'; box.querySelector('[data-c=sort]').innerHTML = (st.sort === 'likes' ? 'Most liked' : 'Newest') + icon('down');
    list.innerHTML = st.err && !st.items ? `<p class="muted">${esc(st.err)}. <a data-c="refresh">Try again</a></p>` : !st.items ? '<div class="bar wait"><i></i></div>' : (st.items.map(m => one(m)).join('') || `<p class="muted">${canTalk() ? 'No comments yet. Write the first one.' : 'No comments.'}</p>`) + (st.next ? '<button class="sm" data-c="more">Show more</button>' : '');
    list.scrollTop = y; form.classList.toggle('hidden', !canTalk()); inner = null; const f = list.querySelector('.cbox.in'); if (!f) return;
    const t = f.firstChild, who = new Map(), m = find(f.closest('[data-cm]').dataset.cm); t.value = f.dataset.in === 'edit' ? fromRaw(m.text, m.names, who) : st.reply.text; if (st.reply?.who) who.set(...st.reply.who);
    inner = writer(t, {send: () => f.requestSubmit(), who, people: known}); inner.grow(); t.focus(); t.setSelectionRange(t.value.length, t.value.length);
  };
  const load = async (more, quiet) => {
    if (busy) return; busy = true; const was = st.items;
    try {
      const r = await medal('comments', {clip: id, sort: st.sort, next: more ? st.next : undefined}); if (!alive || !quiet && was !== st.items) return;
      if (more) { const ids = new Set(st.items.map(m => m.id)); st.items.push(...r.items.filter(m => !ids.has(m.id))); st.next = r.next; }
      else if (quiet && st.items) {
        // Only what changed: new ones on top, the rest stays where somebody is reading it.
        const fresh = r.items.filter(m => { const o = st.items.find(x => x.id === m.id); if (o) Object.assign(o, m); return !o; }), gone = r.next ? [] : st.items.filter(m => !r.items.some(x => x.id === m.id)); if (gone.length) st.items = st.items.filter(m => !gone.includes(m)); st.items.unshift(...fresh); if (c) c.comments = Math.max(0, c.comments + fresh.length - gone.length);
        for (const [i, o] of st.open) { const p = st.items.find(m => m.id === i); if (p && p.replies > o.items.length && o.next == null) await replies(p, true); }
      } else { st.items = r.items; st.next = r.next; st.open.clear(); } st.err = '';
    } catch (e) { st.err = e.message; if (more) fail(e); } finally { busy = false; } if (!quiet || !st.edit && !st.reply) paint();
  };
  const replies = async (m, quiet) => {
    const o = st.open.get(m.id) || {items: [], next: 0}; o.busy = true; st.open.set(m.id, o); if (!quiet) paint();
    try { const r = await medal('replies', {id: m.id, from: quiet ? 0 : o.next || o.items.length}), ids = new Set(o.items.map(x => x.id)); o.items.push(...r.items.filter(x => !ids.has(x.id))); o.items.sort((a, b) => a.at - b.at); o.next = r.next; if (r.next == null) m.replies = o.items.length; } catch (e) { if (!quiet) fail(e); } o.busy = false; if (!quiet) paint();
  };
  const post = async (text, parent, btn) => {
    if (!text) return false; btn.disabled = true;
    try {
      const m = await medal('comment', {clip: id, parent: parent?.id, text}); if (!m) { btn.disabled = false; await load(); return true; } m.names = m.names.length ? m.names : known().filter(p => text.includes(`<@${p.id}>`)); m.user = m.user?.name && m.user.name !== 'Someone' ? m.user : {id: S.medal, name: 'You', picture: ''};
      if (parent) { const o = st.open.get(parent.id) || {items: [], next: null}; if (!st.open.has(parent.id) && parent.replies) { st.open.set(parent.id, o); await replies(parent, true); } st.open.set(parent.id, o); if (!o.items.some(x => x.id === m.id)) { o.items.push(m); parent.replies++; } } else st.items = [m, ...(st.items || []).filter(x => x.id !== m.id)];
      if (c) c.comments++; return true;
    } catch (e) { fail(e); return false; } finally { btn.disabled = false; }
  };
  box.onsubmit = async e => {
    e.preventDefault(); const f = e.target, b = f.querySelector('button');
    if (f === form) { if (await post(w.raw, null, b)) { w.clear(); paint(); list.scrollTop = 0; ta.focus(); } return; }
    const m = find(f.closest('[data-cm]').dataset.cm), text = inner.raw; if (f.dataset.in === 'reply') { st.reply.text = f.firstChild.value; if (await post(text, parentOf(m), b)) { st.reply = null; paint(); } return; }
    if (!text) return; b.disabled = true; try { await medal('editComment', {id: m.id, text}); m.names = [...m.names, ...known()].filter(p => text.includes(`<@${p.id}>`)); m.text = text; m.edited = true; st.edit = null; paint(); } catch (x) { fail(x); b.disabled = false; }
  };
  box.onclick = async e => {
    const b = e.target.closest('[data-c]'); if (!b) { const p = e.target.closest('[data-person]'), u = e.target.closest('[data-url]'); if (!pg.contains(box)) { if (p) go('person', p.dataset.person); if (u) openLink(u.dataset.url); } return; }
    const m = find(b.closest('[data-cm]')?.dataset.cm), what = b.dataset.c;
    if (what === 'sort') return menu(b, [['likes', 'Most liked'], ['newest', 'Newest']].map(([k, t]) => ({text: t, on: st.sort === k, run: () => { localStorage.talkSort = st.sort = k; st.items = null; paint(); load(); }})));
    if (what === 'refresh') { st.items = null; paint(); return load(); } if (what === 'more') { b.disabled = true; return load(true); } if (what === 'web') return call('openUrl', {url: c.url}).catch(fail); if (what === 'clip') { await editClip(c); return paint(); }
    if (what === 'shut') { st.reply = st.edit = null; return paint(); } if (what === 'replies') return replies(m); if (what === 'fold') { st.open.delete(m.id); return paint(); }
    if (what === 'reply') { const top = parentOf(m) === m; st.edit = null; st.reply = {at: m.id, text: top ? '' : `@${m.user.name} `, who: top ? null : [m.user.name, m.user.id]}; return paint(); }
    if (what === 'like') { const flip = () => { m.liked = !m.liked; m.likes = Math.max(0, m.likes + (m.liked ? 1 : -1)); b.classList.toggle('on', m.liked); b.lastElementChild.textContent = m.likes || ''; }; flip(); return medal('likeComment', {id: m.id, on: m.liked}).catch(x => { flip(); fail(x); }); }
    if (what === 'menu') { const own = m.user?.id === S.medal, top = parentOf(m) === m; return menu(b, [m.text && {text: 'Copy text', icon: 'copy', run: () => call('copyText', {text: fromRaw(m.text, m.names, new Map())})}, own && {text: 'Edit', icon: 'edit', run: () => { st.reply = null; st.edit = m.id; paint(); }}, mine() && top && {text: m.pinned ? 'Unpin' : 'Pin to the top', icon: 'pin', run: async () => { try { await medal('pinComment', {id: m.id, on: !m.pinned}); for (const x of st.items) x.pinned = false; m.pinned = !m.pinned; await load(); } catch (x) { fail(x); } }},
      !own && {text: 'Report', icon: 'flag', run: () => report({id: m.id, name: `${m.user.name}'s comment`, user: {...m.user}, kinds: [['comment', 'The comment']]})}, (own || mine()) && {text: 'Delete', icon: 'trash', bad: true, run: async () => {
        if (!await ask('Delete this comment?', own ? 'It disappears for everyone.' : `You can do that because it's on your clip. ${m.user.name} isn't told.`, 'Delete', true)) return;
        try { await medal('deleteComment', {clip: id, id: m.id}); const p = parentOf(m); if (p === m) { if (m.replies) Object.assign(m, {gone: true, text: '', gifs: [], user: null}); else st.items = st.items.filter(x => x !== m); } else { const o = st.open.get(p.id); o.items = o.items.filter(x => x !== m); p.replies = Math.max(0, p.replies - 1); } if (c) c.comments = Math.max(0, c.comments - 1); paint(); } catch (x) { fail(x); } }}]); }
  };
  timer = setInterval(() => { if (!document.hidden && !st.edit && !st.reply && st.items && !$('#edframe')) load(false, true); }, 3e4);
  paint(); if (!c) medal('clip', {id}).then(x => { c = x; if (alive) paint(); }, () => {}); load();
  return {id, close() { alive = false; clearInterval(timer); box.onclick = box.onsubmit = null; box.innerHTML = ''; }};
}

// ---------- profiles ----------
let pn = null; // {id, p, tab, clips, tagged, people, which, games, game, err}
const PN_TABS = {clips: 'Clips', tagged: 'In clips of others', people: 'Friends and followers'};
PAGES.person = {
  open(arg, y) {
    const by = typeof arg === 'object' && arg ? arg : {id: arg}, id = by.id === S.medal ? 'me' : by.id, key = 'person:' + (id || '@' + by.name);
    pn = keep(key, () => ({id, name: by.name, tab: 'clips', which: 'mutual', game: null})); pn.grid = null;
    pg.innerHTML = `<div class="top">${backButton()}<h1>${id === 'me' ? 'My profile' : 'Profile'}</h1><span class="grow"></span><button data-pn="refresh">${icon('refresh')}<span class="lbl">Refresh</span></button></div><div class="scroll"><div class="hero"></div><div class="strip pt"></div><div class="pbody"></div></div>`;
    if (!signedIn()) { pg.querySelector('.scroll').innerHTML = signInNote('Then profiles show up here.'); return; }
    personPaint(); if (pn.p) personTab(y); else this.load();
  },
  async load() {
    const me = pn; try { const p = await medal('profile', me.id ? {id: me.id} : {name: me.name}); me.p = Object.assign(me.p || {}, p); me.id ||= p.id; me.err = ''; } catch (e) { me.err = e.message; }
    if (me !== pn) return; personPaint(); if (!me.p) return; personTab(); medal('games', {id: me.p.id}).then(g => { me.games = g.filter(x => x.name); if (me === pn) personPaint(); }, () => {});
  },
  close() { closeGrids(); pn = null; }
};
function personPaint() {
  const box = pg.querySelector('.hero'), p = pn?.p; if (!box) return; if (!p) { box.innerHTML = pn.err ? tryAgain(pn.err, 'data-pn="refresh"') : waiting; pg.querySelector('.pt').classList.add('hidden'); return; } const f = friends?.find(f => f.id === p.id); if (f) Object.assign(p, {online: f.online, game: f.game, seen: f.seen, busy: f.busy});
  const me = p.id === S.medal, b = bond(p); pg.querySelector('.pt').classList.remove('hidden');
  box.innerHTML = `<div class="cover">${p.cover ? `<img src="${esc(p.cover)}" alt="">` : ''}</div><div class="id ${p.online ? 'here' : ''}" data-who="${esc(p.id)}">${face(p, 'big')}<div class="grow"><h2>${esc(p.name)}</h2><p class="muted">${p.shown && p.shown !== p.name ? esc(p.shown) + ', ' : ''}${esc(me ? 'This is you' : doing(p))}${b === 'friend' ? ', your friend' : b === 'sent' ? ', request sent' : b === 'asked' && !p.declined ? ', wants to be your friend' : b === 'blocked' ? ', blocked' : ''}</p>
      ${p.bio ? `<p class="txt">${rich(p.bio)}</p>` : me ? '<p class="muted">Write something about yourself with “Edit profile”.</p>' : ''}<p class="nums"><a data-pn="followers"><b>${short(p.followers)}</b> follower${p.followers === 1 ? '' : 's'}</a><a data-pn="following"><b>${short(p.following)}</b> following</a><span><b>${short(p.clips)}</b> public clip${p.clips === 1 ? '' : 's'}</span>${p.likes ? `<span><b>${short(p.likes)}</b> like${p.likes === 1 ? '' : 's'}</span>` : ''}${p.joined ? `<span class="muted">Here since ${new Date(p.joined).toLocaleDateString([], {month: 'long', year: 'numeric'})}</span>` : ''}</p></div>
      <div class="acts2">${me ? `<button class="primary" data-pn="edit">${icon('edit')}Edit profile</button><button data-pn="privacy">${icon('lock')}Who sees what</button>` : bondButtons(p).replaceAll('class="sm', 'class="') + (b === 'none' || b === 'sent' ? `<button data-p="write">${icon('comment')}Message</button>` : '')}<button class="sq plain" data-pmenu aria-label="More">${icon('dots')}</button></div></div>
    ${pn.games?.length ? `<div class="chips fav2"><span class="small muted">Plays most</span>${pn.games.slice(0, 8).map(g => `<button class="chip ${pn.game?.id === g.id ? 'on' : ''}" data-pgame="${esc(g.id)}" title="${g.clips ? plural(g.clips, 'clip') : ''}">${gameName(g)}</button>`).join('')}</div>` : ''}`;
  pg.querySelector('.pt').innerHTML = `<div class="seg">${Object.entries(PN_TABS).map(([k, t]) => `<button data-ptab="${k}" class="${pn.tab === k ? 'on' : ''}">${t}</button>`).join('')}</div>${pn.tab === 'people' ? `<div class="seg">${Object.entries(me ? {followers: 'Followers', following: 'Following'} : {mutual: 'You both know', followers: 'Followers', following: 'Following'}).map(([k, t]) => `<button data-pwhich="${k}" class="${pn.which === k ? 'on' : ''}">${t}</button>`).join('')}</div>` : ''}${pn.game && pn.tab !== 'people' ? `<button class="sm" data-pgame="">${esc(pn.game.name)}${icon('x')}</button>` : ''}`;
}
function personTab(y = 0) {
  const me = pn, p = me.p, box = pg.querySelector('.pbody'), own = p.id === S.medal, g = me.game?.id || ''; closeGrids(); if (own && me.which === 'mutual') me.which = 'followers'; personPaint(); if (p.blocked) { box.innerHTML = '<div class="empty"><h2>Blocked</h2>You blocked this person, so their clips aren\'t shown.</div>'; return; }
  if (me.tab === 'people') {
    const key = 'people-' + me.which, l = me.people = me[key] ||= new Pager(from => medal('people', {id: p.id, which: me.which, from: from || 0}));
    l.paint = () => { if (me !== pn || me.people !== l) return; box.innerHTML = `<div class="people">${l.err ? `<p class="muted">${esc(l.err)}. <a data-pn="people">Try again</a></p>` : !l.at ? '<div class="bar wait"><i></i></div>' : l.items.length ? `<div class="frs">${l.items.map(x => personCard(x, crowd(x))).join('')}</div>` : '<p class="muted">Nobody here.</p>'}${l.at && l.more ? `<p><button data-pn="people" ${l.busy ? 'disabled' : ''}>Show more</button></p>` : ''}</div>`; };
    l.at ? l.paint() : l.load(true);
  } else {
    const kind = me.tab === 'clips' ? 'clipsOf' : 'tagged', pager = me[kind + g] ||= new Pager(next => medal(kind, {id: own ? 'me' : p.id, game: g || undefined, next}));
    clipGrid(box, pager, {by: me.tab !== 'clips', empty: () => `<div class="empty"><h2>No clips</h2>${me.game ? `Nothing of ${esc(me.game.name)}.` : me.tab === 'tagged' ? `${own ? 'Nobody has tagged you' : 'Nobody has tagged them'} in a clip yet.` : own ? 'Clips you upload to Medal show up here, also those only you can see.' : 'They haven\'t shared a clip with everyone.'}</div>`});
  } pg.querySelector('.scroll').scrollTop = y;
}
async function editProfile() {
  const p = pn.p, pic = (w, t) => `<button type="button" data-pic="${w}">${icon('image')}${t}</button>`;
  const v = await dialog({title: 'Edit your profile', wide: true, ok: 'Save', html: `<div style="display:flex;gap:8px;margin:0 0 16px">${pic('avatar', 'Change picture')}${pic('cover', 'Change background')}</div><label class="f">Name<input type="text" data-f="name" value="${esc(p.name)}" maxlength="32" spellcheck="false"></label>
      <label class="f">About you<textarea data-f="bio" maxlength="191">${esc(p.bio)}</textarea></label><p class="small" style="margin:0">Everyone on Medal can see this. Your name is also what people search for; Medal decides whether it's free and how often you may change it.</p>`,
    ready: f => f.querySelectorAll('[data-pic]').forEach(b => b.onclick = async () => { b.disabled = true; try { if (await medal('picture', {which: b.dataset.pic})) { say('Changed on Medal. It can take a minute until it shows everywhere.', '', 6000); PAGES.person.load(); } } catch (e) { fail(e); } b.disabled = false; }),
    check: v => medal('editProfile', {...(v.bio.trim() !== p.bio ? {bio: v.bio} : {}), ...(v.name.trim() && v.name.trim() !== p.name ? {name: v.name.trim()} : {})})});
  if (v) { say('Saved on Medal'); PAGES.person.load(); }
}
pg.addEventListener('click', e => {
  const b = e.target.closest('[data-pn],[data-ptab],[data-pwhich],[data-pgame]'); if (!b || !pn) return; const d = b.dataset;
  if (d.ptab) { pn.tab = d.ptab; return personTab(pg.querySelector('.scroll').scrollTop); } if (d.pwhich) { pn.which = d.pwhich; return personTab(pg.querySelector('.scroll').scrollTop); }
  if (d.pgame !== undefined) { pn.game = pn.game?.id === d.pgame ? null : pn.games.find(g => g.id === d.pgame) || null; if (pn.tab === 'people') pn.tab = 'clips'; return personTab(); }
  if (d.pn === 'followers' || d.pn === 'following') { pn.tab = 'people'; pn.which = d.pn; return personTab(pg.querySelector('.scroll').scrollTop); }
  if (d.pn === 'people') return pn.people.load(); if (d.pn === 'edit') return editProfile(); if (d.pn === 'privacy') { show('settings'); return goSection('people'); }
  if (d.pn === 'refresh') { for (const k of Object.keys(pn)) if (pn[k] instanceof Pager) delete pn[k]; pn.err = ''; personPaint(); PAGES.person.load(); }
});

// ---------- clips you're in ----------
const WHEN = {'': 'Any time', 7: 'Last 7 days', 30: 'Last 30 days', 365: 'Last 12 months'}, ft = {game: null, who: '', days: ''};
PAGES.featured = {
  open(arg, y) {
    pg.innerHTML = `<div class="top">${backButton()}<h1>Clips I'm in</h1><span class="count"></span><button data-ft="privacy">${icon('lock')}<span class="lbl">Who can tag me</span></button><button data-ft="refresh">${icon('refresh')}<span class="lbl">Refresh</span></button></div><div class="strip"><button class="plain sm" data-ft="game"></button><button class="plain sm" data-ft="who"></button><button class="plain sm" data-ft="days"></button></div><div class="scroll"></div>`;
    this.draw(y);
  },
  draw(y = 0) {
    const box = pg.querySelector('.scroll'), g = ft.game?.id || '', days = +ft.days; closeGrids(); pg.querySelector('.strip').classList.toggle('hidden', !signedIn()); if (!signedIn()) { box.innerHTML = signInNote('Then clips your friends tagged you in show up here.'); return; }
    const from = days ? Date.now() - days * 864e5 : 0, st = keep(`featured:${g}`, () => ({pager: new Pager(next => medal('tagged', {id: 'me', game: g || undefined, next}))})), all = c => (!ft.who || c.by?.id === ft.who) && c.at >= from;
    pg.querySelector('[data-ft=game]').innerHTML = `${ft.game ? esc(ft.game.name) : 'All games'}${icon('down')}`; pg.querySelector('[data-ft=who]').innerHTML = `${ft.who ? 'By ' + esc(st.pager.items.find(c => c.by?.id === ft.who)?.by.name || 'one person') : 'By anyone'}${icon('down')}`; pg.querySelector('[data-ft=days]').innerHTML = WHEN[ft.days] + icon('down');
    clipGrid(box, st.pager, {show: c => c.kept && all(c), head: () => {
      const l = st.pager.items.filter(c => !c.kept && all(c)); for (const c of l) c.ask = true; pg.querySelector('.count').textContent = l.length ? `${l.length} new` : ''; const some = st.pager.items.some(c => c.kept && all(c));
      return l.length ? `<h2 class="gh">Somebody tagged you<span>Keep the ones that belong here</span></h2><div class="pack feed" style="--cols:${Math.max(1, Math.min(columns(box), l.length))};margin-bottom:26px">${l.map(c => mcard(c)).join('')}</div>${some ? '<h2 class="gh">Kept</h2>' : ''}` : '';
    }, empty: () => st.pager.items.some(c => !c.kept && all(c)) ? '' : `<div class="empty"><h2>No clips here</h2>${ft.game || ft.who || ft.days ? 'Nothing fits these filters.' : 'When a friend tags you in one of their clips, it shows up here and you decide whether to keep it. Nobody is recognized automatically: only people can tag people.'}</div>`});
    box.scrollTop = y;
  },
  close: closeGrids,
};
pg.addEventListener('click', e => {
  const b = e.target.closest('[data-ft]'); if (!b) return; const again = () => PAGES.featured.draw(), l = grids[0]?.pager.items || [];
  if (b.dataset.ft === 'refresh') grids[0]?.pager.load(true); if (b.dataset.ft === 'privacy') { show('settings'); goSection('people'); } if (b.dataset.ft === 'game') gameMenu(b, ft.game, g => { ft.game = g; again(); });
  if (b.dataset.ft === 'who') { const by = new Map(l.map(c => [c.by?.id, c.by])); menu(b, [{text: 'Anyone', on: !ft.who, run: () => { ft.who = ''; again(); }}, by.size && '-', ...[...by.values()].filter(Boolean).slice(0, 20).map(p => ({text: p.name, on: ft.who === p.id, run: () => { ft.who = p.id; again(); }}))]); }
  if (b.dataset.ft === 'days') menu(b, ['', 7, 30, 365].map(d => ({text: WHEN[d], on: String(ft.days) === String(d), run: () => { ft.days = String(d); again(); }})));
});

// ---------- notifications ----------
const KINDS = {request: 'userplus', accepted: 'usercheck', comment: 'comment', reply: 'reply', mention: 'at', like: 'heart', commentlike: 'heart', tag: 'tag', chat: 'comment', medal: 'bell', friendclip: 'clips'};
const notices = new Pager(from => medal('notices', {from: from || 0})); let onlyNew = false;
PAGES.notices = {
  open(arg, y) {
    pg.innerHTML = `<div class="top">${backButton()}<h1>Notifications</h1><div class="seg"><button data-nt="all">All</button><button data-nt="new">Unread</button></div><span class="grow"></span><button data-nt="read">${icon('check')}<span class="lbl">Mark all as read</span></button><button data-nt="clear">${icon('trash')}<span class="lbl">Clear</span></button><button class="sq plain" data-nt="set" title="What you're told about" aria-label="What you're told about">${icon('gear')}</button></div><div class="scroll nts"></div>`;
    if (!signedIn()) { pg.querySelector('.scroll').innerHTML = signInNote('Then news about your clips and friends shows up here.'); return; }
    notices.paint = noticesPaint; noticesPaint(); if (!notices.at || Date.now() - notices.at > 2e4) notices.load(true); pg.querySelector('.scroll').scrollTop = y;
  }, close() { notices.paint = null; }
};
function noticesPaint() {
  const box = pg.querySelector('.nts'); if (!box) return; const l = notices.items.filter(n => !onlyNew || n.unread), y = box.scrollTop; let day = '';
  for (const b of pg.querySelectorAll('[data-nt=all],[data-nt=new]')) b.classList.toggle('on', (b.dataset.nt === 'new') === onlyNew);
  box.innerHTML = !notices.at ? notices.err ? tryAgain(notices.err, 'data-nt="again"') : waiting : `<div class="ntl">${l.map(n => { const d = dayName(n.at), p = n.user, asks = n.kind === 'request' && p && bond(p) === 'asked'; return (d !== day ? `<h3>${day = d}</h3>` : '') + `<div class="nt ${n.unread ? 'new' : ''}" data-ntc="${esc(n.id)}" data-who="${esc(p?.id || '')}"><button class="main">${face({name: p?.name || 'M', picture: n.picture})}<i class="kd">${icon(KINDS[n.kind] || 'bell')}</i><span class="grow"><span>${esc(n.text)}</span><small>${since(n.at)}</small></span></button>${asks ? p.declined ? '<span class="small muted">Declined</span>' : '<button class="sm primary" data-p="accept">Accept</button><button class="sm" data-p="decline">Decline</button>' : ''}<button class="sm sq plain" data-drop1 title="Remove" aria-label="Remove">${icon('x')}</button></div>`; }).join('')
    || `<div class="empty"><h2>${onlyNew ? 'Nothing unread' : 'No notifications'}</h2>Friend requests, comments, replies, likes and tags show up here.</div>`}${notices.more ? `<p><button data-nt="more" ${notices.busy ? 'disabled' : ''}>Show older ones</button></p>` : ''}</div>`; box.scrollTop = y;
}
function openNotice(n) {
  if (n.unread) { n.unread = false; news.unread = Math.max(0, news.unread - 1); noticesPaint(); renderNav(); medal('readNotices', {ids: [n.id]}).catch(() => {}); } const g = n.go || {};
  if (g.to === 'clip') go('watch', {id: g.id}); else if (g.to === 'person') go('person', g.id); else if (g.to === 'chat') go('chats', {chat: g.id}); else if (g.to === 'web') openLink(g.id);
}
pg.addEventListener('click', async e => {
  const b = e.target.closest('button'); if (!b || view !== 'notices') return; const n = notices.items.find(n => n.id === b.closest('[data-ntc]')?.dataset.ntc), w = b.dataset.nt;
  if (n && 'drop1' in b.dataset) { notices.items = notices.items.filter(x => x !== n); if (n.unread) news.unread = Math.max(0, news.unread - 1); noticesPaint(); renderNav(); return medal('dropNotice', {id: n.id}).catch(fail); }
  if (n && b.classList.contains('main')) return openNotice(n);
  if (w === 'all' || w === 'new') { onlyNew = w === 'new'; noticesPaint(); } if (w === 'more') notices.load(); if (w === 'again') notices.load(true); if (w === 'set') { show('settings'); goSection('people'); }
  if (w === 'read') try { await medal('readNotices', {ids: 'all'}); for (const n of notices.items) n.unread = false; news.unread = 0; noticesPaint(); renderNav(); } catch (x) { fail(x); }
  if (w === 'clear' && notices.items.length && await ask('Clear all notifications?', 'They are marked as read on Medal and don\'t show up in Rewind any more.', 'Clear')) try { await medal('clearNotices'); news.unread = 0; await notices.load(true); renderNav(); } catch (x) { fail(x); }
});
function inboxEvent(d) {
  const more = d.unread > news.unread; news.unread = d.unread; renderNav(); if (view === 'notices' && more) notices.load(true); else if (more) notices.at = 0;
  if (more && fr.lists.in) { fr.lists.in.at = 0; } if (more) frList('in');
}

// ---------- start, and somebody else signing in ----------
let whoNow = null;
async function socialStart() {
  const me = socialOn() ? S.medal || '' : null; if (me === whoNow) return; const first = whoNow === null; whoNow = me;
  if (!first) { kept.clear(); fr.lists = {}; Object.assign(news, {unread: 0, requests: 0}); Object.assign(notices, {items: [], at: 0, next: null, turn: notices.turn + 1}); friends = null; frAt = 0; if (PAGES[view]) { trail.length = 0; me === null ? show('library') : show(view, view === 'person' ? 'me' : null); } placeFriends(); }
  chatStart(); if (!me) return renderNav();
  try { news.unread = (await medal('inbox')).unread; renderNav(); } catch {} setTimeout(() => { if (whoNow === me && !document.hidden) { frList('in'); if (!friends) loadFriends(); } }, 1500);
}
