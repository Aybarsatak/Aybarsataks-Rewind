// Messages: conversations on the left, the open one on the right. New messages arrive by
// themselves; older ones are read when somebody scrolls up to them. Nothing is stored here.
'use strict';
const ct = {status: 'off', list: new Map(), q: '', drafts: new Map(), out: new Map(), typing: new Map()};
let rm = null; // the open conversation: {id, items, more, busy, err, line, edit}
const unreadChats = () => [...ct.list.values()].filter(c => c.unread).length;
const inFriends = id => friends?.find(f => f.id === id);
const EMOJI = [...'😀😂🤣😊😍😎🤔😮😢😭😡🥳😴🙃👀💀👍👎👏🙌🙏💪🤝✌️👋🔥💯🎉🏆🎯🎮🎧⚡💥❤️💔💙✅❌'].reduce((l, c) => { if (c === '\ufe0f') l[l.length - 1] += c; else l.push(c); return l; }, []), QUICK = ['👍', '❤️', '😂', '😮', '😢', '🔥'];

/** Bring `box` to show these [key, html] pairs, touching only what changed. */
function patch(box, list) {
  const old = new Map([...box.children].map(e => [e.dataset.k, e])); let at = box.firstElementChild;
  for (const [k, h] of list) {
    let e = old.get(String(k)); old.delete(String(k));
    if (!e || e._h !== h) { const t = document.createElement('template'); t.innerHTML = h.trim(); const n = t.content.firstElementChild; n.dataset.k = k; n._h = h; if (e) { if (at === e) at = n; e.replaceWith(n); } e = n; }
    if (e === at) at = at.nextElementSibling; else box.insertBefore(e, at);
  }
  for (const e of old.values()) e.remove();
}

// ---------- what arrives ----------
async function chatStart() { ct.list = new Map(); ct.status = 'off'; for (const k of ['drafts', 'out', 'typing']) ct[k].clear(); if (socialOn() && signedIn()) await chatAll(); }
async function chatAll() {
  try { const r = await medal('chats'); ct.status = r.status; ct.list = new Map(r.chats.map(c => [c.id, c])); } catch { return; }
  renderNav(); if (view === 'chats') { roomsPaint(); chatHead(); }
}
function chatEvent(d) {
  const id = d.message?.chat || d.chat?.id || d.chat;
  if (d.type === 'status') { ct.status = d.status; if (view === 'chats') { roomsPaint(); chatHead(); } return; }
  if (d.type === 'all') return chatAll().then(() => { if (rm?.items) readMessages(); for (const [c, l] of ct.out) for (const m of l) if (m.state === 'failed' && m.lost) sendOut(c, m); });
  if (d.type === 'chat' || d.type === 'message') ct.list.set(d.chat.id, d.chat);
  if (d.type === 'left') { ct.list.delete(id); if (rm?.id === id) roomShut(); }
  if (d.type === 'message') { typed(id, d.message.from, false); took(d.message); }
  if (d.type === 'gone' && rm?.id === id && rm.items) { rm.items = rm.items.filter(m => m.id !== d.id && !(d.temp && m.temp === d.temp)); roomPaint(); }
  if (d.type === 'typing') { typed(id, d.user, d.on, d.name); return; }
  renderNav(); if (view === 'chats') { roomsPaint(); if (rm?.id === id) { chatHead(); roomPaint(); } seen(); }
}
/** Somebody writes right now. It ends by itself when nothing follows. */
function typed(chat, user, on, name) {
  const k = chat + '/' + user, t = ct.typing.get(k); if (!t && !on) return; clearTimeout(t?.timer); ct.typing.delete(k);
  if (on) ct.typing.set(k, {chat, name, timer: setTimeout(() => typed(chat, user, false), 6000)}); if (view === 'chats' && rm?.id === chat) typingPaint();
}
/** Put a message where it belongs. */
function took(m) {
  const o = ct.out.get(m.chat); if (o && m.temp) ct.out.set(m.chat, o.filter(x => x.temp !== m.temp)); if (rm?.id !== m.chat || !rm.items) return;
  const i = rm.items.findIndex(x => x.id === m.id || m.temp && x.temp === m.temp); if (i >= 0) rm.items[i] = m; else { rm.items.push(m); rm.items.sort((a, b) => a.at - b.at); }
}
/** The open conversation counts as read while somebody looks at it. */
function seen() { const c = rm && ct.list.get(rm.id); if (view !== 'chats' || !c?.unread || c.pending || !document.hasFocus() || document.hidden || !rm.items) return; c.unread = false; renderNav(); roomsPaint(); medal('readChat', {chat: c.id}).catch(() => {}); }
addEventListener('focus', seen);

// ---------- sending ----------
function sendMessage(chat, text, c) { const m = {temp: crypto.randomUUID(), chat, text, clip: c, at: Date.now(), from: S.medal}; ct.out.set(chat, [...(ct.out.get(chat) || []), m]); sendOut(chat, m); }
async function sendOut(chat, m) {
  m.state = 'sending'; roomPaint(true);
  try { const r = await medal('send', {chat, text: m.text, clip: m.clip?.id, temp: m.temp}); took(r); if (!ct.list.has(chat)) await chatAll(); } catch (e) { m.state = 'failed'; m.err = e.message; m.lost = /connection/.test(e.message); }
  roomPaint(); if (view === 'chats') roomsPaint();
}

// ---------- the page ----------
PAGES.chats = {
  async open(arg) {
    rm = null; pg.innerHTML = `<div class="chat"><aside class="rooms"><header>${backButton()}<h1>Messages</h1><button class="sq plain" data-ch="new" title="New message" aria-label="New message">${icon('edit')}</button></header><label class="find">${icon('search')}<input type="text" id="chq" placeholder="Search" aria-label="Search conversations and friends" spellcheck="false"></label><div class="list"></div></aside><section class="room"></section></div>`;
    $('#chq').value = ct.q; if (!signedIn()) { pg.innerHTML = `<div class="top"><h1>Messages</h1></div><div class="scroll">${signInNote('Then you can write to your friends here.')}</div>`; return; }
    roomsPaint(); roomShut(); if (!friends) loadFriends(); if (ct.me?.id !== S.medal) medal('profile', {id: 'me'}).then(p => { ct.me = p; roomPaint(); }, () => {}); medal('connect').catch(() => {}); await chatAll(); if (view !== 'chats') return;
    if (arg?.user) return writeToUser(arg.user, arg.name); if (arg?.chat && ct.list.has(arg.chat)) return openRoom(arg.chat);
    const last = [...ct.list.values()].filter(c => !c.pending).sort((a, b) => b.at - a.at)[0]; if (last && !arg?.chat) openRoom(last.id); else if (arg?.chat) say('This conversation doesn\'t exist any more', 'bad');
  },
  close() { clearInterval(tick); keepDraft(); rm = null; medal('lookAt', {chat: ''}).catch(() => {}); }
};
let tick;
async function writeToUser(user, name) {
  const box = pg.querySelector('.room'); if (box) box.innerHTML = `<div class="empty"><h2>Opening the conversation</h2>${esc(name || '')}<div class="bar wait" style="margin-top:14px"><i></i></div></div>`;
  try { const c = await medal('chatWith', {user}); ct.list.set(c.id, c); if (view === 'chats') { roomsPaint(); openRoom(c.id); } } catch (e) { if (view === 'chats') { roomShut(); fail(e); } }
}
const hour = ms => new Date(ms).toLocaleTimeString([], {hour: '2-digit', minute: '2-digit'});
const roomTime = ms => { const d = dayName(ms); return d === 'Today' ? hour(ms) : d === 'Yesterday' ? d : new Date(ms).toLocaleDateString([], {month: 'short', day: 'numeric'}); };
const roomFace = c => c.group ? `<span class="face">${icon('friends')}</span>` : face(c.with[0] || {name: c.name, picture: c.picture});
const gist = m => !m ? '' : (m.with?.[0]?.type === 'clip' || m.clip ? 'Clip: ' + (m.clip?.title || m.with[0].title) : m.with?.[0]?.type === 'image' && !m.text ? 'Picture' : m.text.replace(/\s+/g, ' '));
function roomsPaint() {
  const box = pg.querySelector('.rooms .list'); if (!box) return; const q = ct.q.trim().toLowerCase(), all = [...ct.list.values()].filter(c => c.name.toLowerCase().includes(q)).sort((a, b) => b.at - a.at), out = [];
  const line = c => { const o = (ct.out.get(c.id) || []).at(-1), m = o || c.last, me = m?.from === S.medal, who = me ? 'You: ' : c.group && m ? (c.with.find(w => w.id === m.from)?.name || '') + ': ' : ''; return [c.id, `<button class="fr rm ${inFriends(c.with[0]?.id)?.online && !c.group ? 'here' : ''} ${rm?.id === c.id ? 'on' : ''} ${c.unread ? 'new' : ''}" data-room="${esc(c.id)}">${roomFace(c)}<span class="grow"><span class="ln"><b class="cut grow">${esc(c.name || 'Conversation')}</b><time>${c.at ? roomTime(m?.at || c.at) : ''}</time></span><span class="ln"><small class="cut grow">${o?.state === 'failed' ? '<span style="color:var(--bad)">Not sent</span>' : esc(m ? who + gist(m) : 'No messages yet')}</small>${c.muted ? icon('mutebell') : ''}${c.unread ? '<i class="dotb"></i>' : ''}</span></span></button>`]; };
  const asks = all.filter(c => c.pending), rest = all.filter(c => !c.pending);
  if (asks.length) out.push(['h1', '<h3>Want to write to you</h3>'], ...asks.map(line)); if (asks.length && rest.length) out.push(['h2', '<h3>Conversations</h3>']); out.push(...rest.map(line));
  if (q) { const l = (friends || []).filter(f => f.name.toLowerCase().includes(q) && !rest.some(c => !c.group && c.with[0]?.id === f.id)).slice(0, 8); if (l.length) out.push(['h3', '<h3>Friends</h3>'], ...l.map(f => ['f' + f.id, `<button class="fr ${f.online ? 'here' : ''}" data-write="${esc(f.id)}">${face(f)}<span class="grow"><b class="cut">${esc(f.name)}</b><small class="cut">${esc(doing(f))}</small></span></button>`])); }
  if (!out.length) out.push(['none', `<div class="note">${ct.status === 'connecting' ? '<div class="bar wait"><i></i></div>' : ct.status === 'offline' ? '<p>There\'s no connection to your messages right now.</p><button data-ch="connect">Try now</button>' : ct.status === 'refused' ? '<p>Medal didn\'t accept your sign-in for messages. Sign in to Medal again.</p><button data-medalin>Settings</button>' : q ? '<p>Nobody by that name.</p>' : `<p>No messages yet.</p><button data-ch="new">${icon('edit')}Write to a friend</button>`}</div>`]); patch(box, out);
}
function roomShut() { rm = null; const box = pg.querySelector('.room'); if (box) box.innerHTML = '<div class="empty"><h2>Your messages</h2>Pick a conversation, or write to a friend. Messages are the same ones as in Medal\'s own app.</div>'; }
const keepDraft = () => { const t = pg.querySelector('.write textarea'); if (t && rm) t.value.trim() ? ct.drafts.set(rm.id, t.value) : ct.drafts.delete(rm.id); };
let typingAt = 0;
function openRoom(id) {
  keepDraft(); const c = ct.list.get(id), box = pg.querySelector('.room'); if (!c || !box) return; rm = {id, items: null, more: false, line: c.unread ? c.seen || 0 : null}; viewArg = {chat: id};
  box.innerHTML = `<header class="top"></header><div class="line hidden"></div><div class="scroll msgs"><div class="mlist"></div></div><div class="typing small"></div><form class="cbox write"><button type="button" class="plain sq" data-ch="clip" title="Send a clip" aria-label="Send a clip">${icon('attach')}</button><textarea rows="1" maxlength="4000" aria-label="Message"></textarea><button type="button" class="plain sq" data-ch="emoji" title="Emoji" aria-label="Emoji">${icon('smile')}</button><button class="primary sq" title="Send (Enter)" aria-label="Send">${icon('send')}</button></form>`;
  const form = box.querySelector('form'), ta = form.querySelector('textarea'), w = writer(ta, {send: () => form.requestSubmit(), people: () => [], change: () => { if (Date.now() - typingAt > 3000 && ta.value) { typingAt = Date.now(); medal('typing', {chat: id}).catch(() => {}); } }});
  form.onsubmit = e => { e.preventDefault(); const t = ta.value.trim(); if (!t) return; w.clear(); ct.drafts.delete(id); if (typingAt) medal('typing', {chat: id, on: false}).catch(() => {}); typingAt = 0; sendMessage(id, t); };
  ta.value = ct.drafts.get(id) || ''; ta.placeholder = `Message ${c.name}`; w.grow(); chatHead(); typingPaint(); roomPaint(true); roomsPaint(); ta.focus(); medal('lookAt', {chat: id}).catch(() => {});
  box.querySelector('.msgs').addEventListener('scroll', e => { const b = e.target; if (!rm) return; rm.low = b.scrollHeight - b.scrollTop - b.clientHeight < 90; if (b.scrollTop < 240 && rm.more && !rm.busy) readMessages(true); }, {passive: true});
  box.querySelector('.msgs').addEventListener('load', () => { if (rm?.low) low(); }, true); clearInterval(tick); tick = setInterval(() => { if (!document.hidden) { chatHead(); roomsPaint(); } }, 6e4); readMessages();
}
async function readMessages(older) {
  const me = rm; if (!me || me.busy) return; me.busy = true;
  try {
    const r = await medal('messages', {chat: me.id, before: older ? me.items[0]?.id : undefined}); if (me !== rm) return; const had = me.items || [], ids = new Set(had.map(m => m.id));
    if (!older) for (const m of r.items) { const i = had.findIndex(x => x.id === m.id); if (i >= 0) had[i] = m; } me.items = [...had, ...r.items.filter(m => !ids.has(m.id))].sort((a, b) => a.at - b.at); if (older || !had.length) me.more = r.more; me.err = '';
  } catch (e) { if (me === rm) { me.err = e.message; if (older) me.more = false; } }
  me.busy = false; if (me === rm) { roomPaint(!older && me.low !== false, older); seen(); }
}
function chatHead() {
  const c = rm && ct.list.get(rm.id), h = pg.querySelector('.room>.top'); if (!c || !h) return; const p = c.with[0], f = inFriends(p?.id), off = ct.status !== 'on';
  h.innerHTML = `<div class="fr ${f?.online ? 'here' : ''}" style="padding:0">${c.group ? roomFace(c) : `<button class="facebtn" data-person="${esc(p?.id)}">${roomFace(c)}</button>`}<span class="grow"><b class="cut">${c.group ? esc(c.name) : `<a data-person="${esc(p?.id)}">${esc(c.name)}</a>`}</b><small class="cut">${esc(c.group ? plural(c.with.length + 1, 'person').replace('persons', 'people') + ': ' + c.with.map(w => w.name).join(', ') : f ? doing(f) + (f.online ? '' : '. They get your message when they\'re back') : 'Not in your friends')}</small></span></div><button class="sq plain" data-ch="mute" title="${c.muted ? 'Muted. Turn news on again' : 'Mute'}" aria-label="Mute">${icon(c.muted ? 'mutebell' : 'bell')}</button><button class="sq plain" data-ch="menu" aria-label="More">${icon('dots')}</button>`;
  const l = pg.querySelector('.room>.line'); l.classList.toggle('hidden', !off && !c.pending); const w = pg.querySelector('.write'); w.classList.toggle('hidden', c.pending);
  l.innerHTML = c.pending ? `<span class="grow">${esc(c.name)} wants to write to you. They only learn that you've read it when you accept.</span><button class="sm primary" data-ch="accept">Accept</button><button class="sm" data-ch="decline">Decline</button>` : ct.status === 'refused' ? '<span class="grow">Medal didn\'t accept your sign-in for messages. Sign in to Medal again.</span><button class="sm" data-medalin>Settings</button>' : `<span class="grow">${ct.status === 'connecting' ? 'Connecting' : 'No connection to your messages. What you write is sent when it\'s back.'}</span>${ct.status === 'connecting' ? '' : '<button class="sm" data-ch="connect">Try now</button>'}`;
}
function typingPaint() { const t = pg.querySelector('.typing'), l = [...ct.typing.values()].filter(t => t.chat === rm?.id).map(t => t.name); if (t) t.textContent = l.length ? `${l.slice(0, 3).join(', ')} ${l.length > 1 ? 'are' : 'is'} writing` : ''; }
const low = () => { const b = pg.querySelector('.msgs'); if (b) b.scrollTop = b.scrollHeight; };
const clipCard = w => { const c = w.clip; return `<button class="ccard" data-watch="${esc(w.id)}"><span class="th">${c?.thumb ? `<img src="${esc(c.thumb)}" alt="" loading="lazy">` : ''}<i class="go">${icon('play')}</i>${c?.length ? `<span class="len">${clock(c.length)}</span>` : ''}</span><span class="grow"><b class="cut">${esc(c?.title || w.title || 'Clip')}</b><small class="cut">${c ? `${esc(c.by?.name || '')}${c.game ? ', ' + esc(c.game.name) : ''}` : 'Clip on Medal'}</small></span></button>`; };
const linked = new Map(); // clips that only came as a link
function clipOfLink(id) {
  if (!linked.has(id)) { linked.set(id, null); if (linked.size > 60) linked.delete(linked.keys().next().value); medal('clip', {id}).then(c => { linked.set(id, c); roomPaint(); }, () => {}); } return linked.get(id);
}
function bubble(m, prev, c) {
  const me = m.from === S.medal, top = !prev || prev.system || prev.from !== m.from || m.at - prev.at > 3e5 || dayName(prev.at) !== dayName(m.at), who = me ? {id: S.medal, name: 'You', picture: ''} : c.with.find(w => w.id === m.from) || {id: m.from, name: 'Someone', picture: ''};
  if (m.system) return `<p class="sys">${esc(m.text)}</p>`; const clipsIn = (m.with || []).filter(w => w.type === 'clip'), links = [...m.text.matchAll(/https?:\/\/[^\s<>"]+/g)].map(x => clipIn(x[0])).filter(Boolean); let text = m.text;
  // A clip's own link isn't worth reading when the clip is right below.
  for (const u of m.text.match(/https?:\/\/[^\s<>"]+/g) || []) if (clipIn(u)) text = text.replace(u, '').trim(); const cards = m.clip ? [{id: m.clip.id, clip: m.clip}] : [...clipsIn, ...links.filter(id => !clipsIn.some(w => w.id === id)).map(id => ({id, clip: clipOfLink(id)}))];
  const reacts = Object.entries(m.reacts || {}).map(([k, l]) => `<button class="react ${l.includes(S.medal) ? 'on' : ''}" data-react="${esc(k)}" title="${esc(l.map(id => id === S.medal ? 'You' : c.with.find(w => w.id === id)?.name || 'Someone').join(', '))}">${esc(k)} ${l.length}</button>`).join('');
  return `<article class="ms ${top ? 'head' : ''} ${m.state || ''} ${me ? 'mine' : ''}" data-m="${esc(m.id || m.temp)}">${top ? me ? face(ct.me || {name: 'You'}) : `<button class="facebtn" data-person="${esc(who.id)}">${face(who)}</button>` : `<time class="at" title="${esc(full(m.at))}">${hour(m.at)}</time>`}<div class="grow">${top ? `<header>${me ? '<b>You</b>' : `<b><a data-person="${esc(who.id)}">${esc(who.name)}</a></b>`}<time title="${esc(full(m.at))}">${hour(m.at)}</time></header>` : ''}
    ${rm.edit === m.id && m.id ? '<form class="cbox in" data-in="edit"><textarea rows="1" maxlength="4000"></textarea><button class="sm primary">Save</button><button class="sm" type="button" data-ch="stop">Cancel</button></form>' : (m.with || []).filter(w => w.type === 'quote').map(w => `<div class="quote"><b>${w.from === S.medal ? 'You' : esc(c.with.find(x => x.id === w.from)?.name || w.name || 'Someone')}</b> <span>${esc(w.text.replace(/\s+/g, ' ').trim() || (w.clip ? 'Clip' : 'Picture'))}</span></div>`).join('') + (text ? `<p>${rich(text, c.with)}${m.edited ? ' <span class="dim">edited</span>' : ''}</p>` : '')}${cards.map(clipCard).join('')}${(m.with || []).map(w => w.type === 'image' ? `<img class="pic" src="${esc(w.url)}" alt="Picture" loading="lazy" data-pic>` : w.type === 'link' && !clipIn(w.url) ? `<a class="lcard" data-url="${esc(w.url)}">${w.picture ? `<img src="${esc(w.picture)}" alt="" loading="lazy">` : ''}<span class="cut">${esc(w.title || w.url)}</span></a>` : '').join('')}
    ${reacts ? `<div class="reacts">${reacts}</div>` : ''}${m.state === 'failed' ? `<p class="small" style="color:var(--bad)">Not sent: ${esc(m.err)}. <a data-ch="again">Try again</a> or <a data-ch="drop">remove it</a></p>` : ''}</div>${m.id && rm.edit !== m.id ? `<span class="tools">${QUICK.slice(0, 3).map(e => `<button class="plain xs" data-react="${e}">${e}</button>`).join('')}<button class="plain xs" data-ch="more" aria-label="More">${icon('dots')}</button></span>` : ''}</article>`;
}
function roomPaint(down, older) {
  const c = rm && ct.list.get(rm.id), box = pg.querySelector('.msgs'); if (!c || !box) return; const l = [...(rm.items || []), ...(ct.out.get(rm.id) || [])], out = []; let prev = null, line = rm.line;
  if (!rm.items) out.push(['wait', rm.err ? `<p class="sys">${esc(rm.err)}. <a data-ch="reload">Try again</a></p>` : '<div class="bar wait" style="margin:20px auto;width:240px"><i></i></div>']);
  else if (!l.length) out.push(['none', `<div class="empty"><h2>Say hello</h2>This is the start of your conversation${c.group ? '' : ` with ${esc(c.name)}`}.</div>`]); else if (rm.more) out.push(['older', '<div class="bar wait" style="margin:14px auto;width:160px"><i></i></div>']);
  for (const m of l) {
    if (!prev || dayName(prev.at) !== dayName(m.at)) out.push(['day' + new Date(m.at).toDateString(), `<div class="day"><span>${dayName(m.at)}</span></div>`]);
    if (line != null && m.from !== S.medal && m.at > line) { out.push(['line', '<div class="day fresh"><span>New</span></div>']); line = prev = null; } out.push([m.temp || m.id, bubble(m, prev, c)]); prev = m;
  }
  const lastMine = (rm.items || []).findLast(m => m.from === S.medal), read = !c.group && c.with[0]?.read; if (lastMine && lastMine === l.at(-1) && read >= lastMine.at) out.push(['seen', '<p class="seen small">Seen</p>']);
  const near = box.scrollHeight - box.scrollTop - box.clientHeight < 90, from = box.scrollHeight - box.scrollTop; patch(box.firstElementChild, out); if (older) box.scrollTop = box.scrollHeight - from; else if (down || near) low(); rm.low = down || near && !older;
  const f = box.querySelector('.cbox.in'); if (f && !f.onsubmit) { const m = rm.items.find(m => m.id === rm.edit), t = f.firstChild; t.value = m.text; const w = writer(t, {send: () => f.requestSubmit(), people: () => []}); w.grow(); t.focus(); t.setSelectionRange(t.value.length, t.value.length);
    f.onsubmit = async e => { e.preventDefault(); const text = t.value.trim(); if (!text) return; try { if (text !== m.text) { await medal('editMessage', {id: m.id, text}); m.text = text; m.edited = true; } rm.edit = null; roomPaint(); } catch (x) { fail(x); } }; }
}

// ---------- what can be done ----------
async function newMessage() {
  let p = null; await pickPeople({title: 'Write to', ok: 'Close', has: () => false, pick: x => { p = x; $('.shade .dlg').requestSubmit(); }}); if (p) writeToUser(p.id, p.name);
}
/** Pick one of your own clips: on Medal, or in the library (uploaded first when it isn't there yet). */
async function attachClip() {
  const chat = rm.id, p = new Pager(next => medal('clipsOf', {id: 'me', next})); let where = 'medal', picked1 = null;
  const v = await dialog({title: 'Send one of your clips', wide: true, ok: 'Close', cancel: null, html: '<div class="seg" style="margin-bottom:12px"><button type="button" data-at="medal">On Medal</button><button type="button" data-at="pc">On this PC</button></div><div class="pickclip"></div><p class="small" style="margin:12px 0 0" data-note></p>', ready: (f, end) => {
    const l = f.querySelector('.pickclip'), tile = (id, img, t, sub) => `<button type="button" class="ccard" data-id="${esc(id)}"><span class="th"><img src="${esc(img)}" alt="" loading="lazy"></span><span class="grow"><b class="cut">${esc(t)}</b><small class="cut">${esc(sub)}</small></span></button>`;
    const draw = () => { for (const b of f.querySelectorAll('[data-at]')) b.classList.toggle('on', b.dataset.at === where); f.querySelector('[data-note]').textContent = where === 'pc' ? 'A clip that isn\'t on Medal yet is uploaded first, so that only people with the link can watch it. It\'s sent by itself afterwards.' : '';
      l.innerHTML = where === 'pc' ? clips.slice(0, 150).map(c => tile(c.name, `/thumb/${enc(c.name)}?v=${c.modified}`, bare(c.name), `${clock(c.duration)}${c.uploads.some(u => u.target === 'medal') ? ', on Medal' : ''}`)).join('') || '<p class="muted">No clips in your library yet.</p>'
        : p.items.map(c => tile(c.id, c.thumb, c.title, `${clock(c.length)}, ${WHO_SEES[c.privacy] || ''}`)).join('') + (p.err ? `<p class="muted">${esc(p.err)}.</p>` : p.busy ? '<div class="bar wait"><i></i></div>' : p.more ? '<button type="button" data-on>Show more</button>' : p.items.length ? '' : '<p class="muted">You have no clips on Medal yet.</p>'); };
    p.paint = () => { if (where === 'medal') draw(); }; f.addEventListener('click', e => { const b = e.target.closest('[data-at],[data-id],[data-on]'); if (!b) return; if (b.dataset.at) { where = b.dataset.at; return draw(); } if ('on' in b.dataset) return p.load(); picked1 = b.dataset.id; end({}); }); p.load(true); draw();
  }});
  if (!v || !picked1) return; if (where === 'medal') { const c = p.items.find(c => c.id === picked1); if (c.privacy === 'private' && !await ask('Only you can watch this clip', 'It is private on Medal, so the others will only see that there is a clip. Change who can watch it on the clip\'s page.', 'Send anyway')) return; return sendMessage(chat, '', c); }
  try { const id = await call('medalId', {name: picked1}); if (id) return sendMessage(chat, '', await medal('clip', {id})); await call('share', {names: [picked1], target: 'medal', privacy: S.config.medal_privacy === 'public' ? 'public' : 'unlisted', sendTo: ['chat/' + chat]}); say('Uploading it first. It is sent as soon as that\'s done.', '', 5000); } catch (e) { fail(e); }
}
function emojiBox(at, put) {
  closeMenu(); const m = menuEl = document.createElement('div'); m.className = 'menu emoji'; m.innerHTML = EMOJI.map(e => `<button type="button">${e}</button>`).join(''); document.body.append(m); const r = at.getBoundingClientRect();
  m.style.left = clamp(r.right - m.offsetWidth, 8, innerWidth - m.offsetWidth - 8) + 'px'; m.style.top = Math.max(8, r.top - m.offsetHeight - 6) + 'px'; m.onclick = e => { const b = e.target.closest('button'); if (b) { closeMenu(); put(b.textContent); } };
}
async function react(m, e) {
  const l = m.reacts?.[e] || [], on = !l.includes(S.medal), set = (on) => { const x = (m.reacts ||= {})[e] || []; const n = on ? [...x, S.medal] : x.filter(i => i !== S.medal); n.length ? m.reacts[e] = n : delete m.reacts[e]; roomPaint(); }; set(on);
  try { await medal('react', {id: m.id, react: e, on}); } catch (x) { set(!on); fail(x); }
}
async function leaveRoom(c, sure) { if (!sure && !await ask(`Delete the conversation with ${c.name}?`, c.group ? 'You leave the group and it disappears from your list.' : 'It disappears from your list. The other one keeps their messages.', 'Delete', true)) return; try { await medal('leaveChat', {chat: c.id}); ct.list.delete(c.id); if (rm?.id === c.id) roomShut(); roomsPaint(); renderNav(); } catch (e) { fail(e); } }
function messageMenu(at, m, c) {
  const me = m.from === S.medal, who = c.with.find(w => w.id === m.from);
  menu(at, [{text: 'React', icon: 'smile', run: () => setTimeout(() => emojiBox(at.getBoundingClientRect ? at : {getBoundingClientRect: () => ({right: at.clientX, top: at.clientY})}, e => react(m, e)))}, m.text && {text: 'Copy text', icon: 'copy', run: () => { call('copyText', {text: m.text}); say('Copied'); }}, me && m.text && {text: 'Edit', icon: 'edit', run: () => { rm.edit = m.id; roomPaint(); }},
    !me && {text: 'Report', icon: 'flag', run: async () => report({id: m.id, name: `${who?.name || 'this'}'s message`, user: inFriends(m.from) || (who && {...who}), kinds: [['message', '']], send: v => medal('reportMessage', {chat: c.id, id: m.id, from: m.from, text: m.text, why: v.why})})},
    me && {text: 'Delete', icon: 'trash', bad: true, run: async () => { if (!await ask('Delete this message?', 'It disappears for everyone in the conversation.', 'Delete', true)) return; try { await medal('deleteMessage', {id: m.id}); if (rm?.items) { rm.items = rm.items.filter(x => x !== m && x.id !== m.id); roomPaint(); } } catch (e) { fail(e); } }}]);
}
pg.addEventListener('click', async e => {
  if (view !== 'chats') return; const b = e.target.closest('button,a,[data-pic]'); if (!b) return; const d = b.dataset, c = rm && ct.list.get(rm.id), key = b.closest('[data-m]')?.dataset.m, m = key && rm?.items?.find(m => m.id === key), o = key && ct.out.get(rm.id)?.find(m => m.temp === key);
  if (d.room) return d.room !== rm?.id && openRoom(d.room); if (d.write) { ct.q = $('#chq').value = ''; return writeToUser(d.write, inFriends(d.write)?.name); } if (d.watch) return go('watch', {id: d.watch}); if (d.react && m) return react(m, d.react);
  if ('pic' in d) return dialog({title: 'Picture', wide: true, ok: 'Close', cancel: null, html: `<img src="${esc(b.src)}" alt="" style="max-width:100%;max-height:66vh;display:block;margin:auto">`});
  switch (d.ch) {
    case 'new': return newMessage(); case 'clip': return attachClip(); case 'connect': ct.status = 'connecting'; chatHead(); roomsPaint(); return medal('connect').catch(fail); case 'reload': rm.err = ''; roomPaint(); return readMessages();
    case 'emoji': return emojiBox(b, x => { const t = pg.querySelector('.write textarea'); t.setRangeText(x, t.selectionStart, t.selectionEnd, 'end'); t.focus(); t.oninput(); });
    case 'mute': try { ct.list.set(c.id, await medal('muteChat', {chat: c.id, on: !c.muted})); chatHead(); roomsPaint(); renderNav(); } catch (x) { fail(x); } return;
    case 'accept': try { ct.list.set(c.id, await medal('acceptChat', {chat: c.id})); chatHead(); roomsPaint(); seen(); pg.querySelector('.write textarea')?.focus(); } catch (x) { fail(x); } return; case 'decline': return leaveRoom(c, true);
    case 'again': return o && sendOut(rm.id, o); case 'drop': ct.out.set(rm.id, ct.out.get(rm.id).filter(x => x !== o)); roomPaint(); return roomsPaint(); case 'stop': rm.edit = null; return roomPaint(); case 'more': return m && messageMenu(b, m, c);
    case 'menu': { const w = c.with[0]; return menu(b, [!c.group && {text: 'Profile', icon: 'user', run: () => go('person', w.id)}, {text: c.muted ? 'Turn news on again' : 'Mute', icon: c.muted ? 'bell' : 'mutebell', run: () => pg.querySelector('[data-ch=mute]').click()}, {text: 'Send a clip', icon: 'attach', run: attachClip}, '-', !c.group && {text: 'Block', icon: 'block', bad: true, run: async () => { try { await personAct('block', inFriends(w.id) || await medal('profile', {id: w.id})); } catch (x) { fail(x); } }}, {text: c.group ? 'Leave the group' : 'Delete the conversation', icon: 'leave', bad: true, run: () => leaveRoom(c)}]); }
  }
});
pg.addEventListener('contextmenu', e => { const k = e.target.closest('.ms'), m = k && rm?.items?.find(m => m.id === k.dataset.m); if (m) { e.preventDefault(); messageMenu(e, m, ct.list.get(rm.id)); } });
pg.addEventListener('input', e => { if (e.target.id === 'chq') { ct.q = e.target.value; roomsPaint(); } });
