// The settings page, themes and start-up.
'use strict';
const SECTIONS = [['recording', 'Recording', 'monitor'], ['keys', 'Hotkeys and sounds', 'sound'], ['shotset', 'Screenshots', 'camera'], ['auto', 'Automatic clips', 'bolt'], ['lab', 'Extra clip settings', 'clips'], ['sharing', 'Sharing and accounts', 'upload'], ['people', 'Friends and privacy', 'friends'], ['storage', 'Storage and archive', 'archive'],
  ['look', 'Appearance', 'palette'], ['updates', 'Updates', 'refresh'], ['about', 'General', 'gear']];
const LENGTHS = [[15, '15 s'], [30, '30 s'], [60, '1 min'], [120, '2 min'], [180, '3 min'], [300, '5 min'], [0, 'Whole session']];

const row = (label, note, ctl, cls = '') => `<div class="sr ${cls}"><div class="l"><b>${label}</b>${note ? `<small>${note}</small>` : ''}</div><div class="c">${ctl}</div></div>`;
const seg = (key, opts, cur) => `<div class="seg" data-seg="${key}">${opts.map(([v, l]) => `<button data-v="${esc(JSON.stringify(v))}" class="${v === cur ? 'on' : ''}" aria-pressed="${v === cur}">${esc(l)}</button>`).join('')}</div>`;
const sw = (key, on, label) => `<label class="switch"><input type="checkbox" data-set="${key}" ${on ? 'checked' : ''} aria-label="${esc(label)}"><span></span></label>`;
const sel = (key, opts, cur) => `<select data-set="${key}" ${typeof cur === 'number' ? 'data-num' : ''}>${opts.map(([v, l]) => `<option value="${esc(v)}" ${v === cur ? 'selected' : ''}>${esc(l)}</option>`).join('')}</select>`;
const slider = (id, v, min, max, step, unit, attrs = '') => `<input type="range" id="${id}" min="${min}" max="${max}" step="${step}" value="${v}" style="width:180px;--p:${(v - min) / (max - min) * 100}%" ${attrs}><span class="mono" data-out="${id}" style="width:52px;text-align:right">${v}${unit}</span>`;

let medalChallenge = null, archive = null, listening = '', paneSec = 'recording', ytBusy = false;
async function loadSettings() {
  try { S = await call('getSettings'); } catch (e) { return fail(e); }
  if (view === 'settings') renderSettings(); if (view === 'library') renderBar();
  socialStart();
}
async function save(config, quiet) {
  try {
    const r = await call('setSettings', {config}); S = r.settings;
    if (r.restarted && !quiet) say('Recording restarted with the new settings'); pollStatus();
  } catch (e) { fail(e); }
  if (view === 'settings') renderSettings(); if ('social' in config) { socialStart(); renderNav(); }
}
function goSection(id) { paneSec = id; const e = $('#s-' + id), b = $('.set'); if (e) { b.scrollTop = e.offsetTop - b.offsetTop - 14; markSection(); } }
function markSection() {
  const b = $('.set'); if (!b) return; let cur = SECTIONS[0][0];
  for (const [id] of SECTIONS) if ($('#s-' + id).offsetTop - b.offsetTop <= b.scrollTop + 60) cur = id;
  paneSec = cur; for (const n of $$('.set nav .nv')) n.classList.toggle('on', n.dataset.s === cur);
}

function renderSettings() {
  const box = $('#settings'), c = S.config, keep = $('.set')?.scrollTop, focus = document.activeElement?.id;
  const mons = S.monitors.length ? S.monitors : [{index: 0, label: 'Monitor 1', w: 0, h: 0, sizes: []}], mon = i => mons.find(m => m.index === i) || mons[0], M = mon(c.monitor), M2 = mon(c.monitor2);
  const ri = [480, 720, 1080, 1440].indexOf(c.resolution), sizeOf = m => m.sizes[ri] ? `${m.sizes[ri][0]} × ${m.sizes[ri][1]}` : '', capped = m => m.w && Math.min(m.w, m.h) < c.resolution;
  const used = c.dual && mons.length > 1 ? [M, M2] : [M];
  box.innerHTML = `<div class="top"><h1>Settings</h1></div><div class="set"><nav aria-label="Settings sections">${SECTIONS.map(([id, l, i]) => `<button class="nv" data-s="${id}">${icon(i)}<span>${l}</span></button>`).join('')}</nav><div class="setb">

  <section class="sec" id="s-recording"><h2>Recording</h2>
    ${row('Clip length', 'How much is saved when you press the hotkey', seg('clip_seconds', LENGTHS, c.clip_seconds))}
    ${c.clip_seconds === 0 ? row('Keep at most', `Needs up to ${(c.session_hours * (c.fps === 60 ? 6.5 : 4) * (c.dual ? 2 : 1)).toFixed(0)} GB of temporary disk space. Older parts are dropped.`, seg('session_hours', [[1, '1 hour'], [2, '2 hours'], [4, '4 hours'], [8, '8 hours']], c.session_hours), 'sub2') : ''}
    ${row('Quality', used.map(m => `${esc(m.label)} is recorded at ${sizeOf(m)}${capped(m) ? `, because it has fewer than ${c.resolution} lines` : ''}`).join('. ') + '.', seg('resolution', [[480, '480p'], [720, '720p'], [1080, '1080p'], [1440, '1440p']], c.resolution))}
    ${row('Detail', 'More detail means bigger files', seg('quality', [[18, 'Best'], [21, 'High'], [25, 'Balanced'], [29, 'Small files']], c.quality))}
    ${row('Frame rate', '', seg('fps', [[30, '30 fps'], [60, '60 fps']], c.fps))}
    ${row('Monitor', 'Sound is recorded from every app on every monitor', '')}
    <div class="mons" style="padding-top:0">${mons.map(m => `<button class="mon ${m.index === c.monitor ? 'on' : ''}" data-mon="${m.index}"><b>${esc(m.label)}</b><small>${esc(m.name || '')}</small><small>${m.w} × ${m.h}, ${m.hz} Hz${m.primary ? ', main' : ''}</small></button>`).join('')}</div>
    ${mons.length > 1 ? row('Record two monitors at once', 'One key press saves a clip of each, named “Clip 1 - Monitor 1” and “Clip 1 - Monitor 2”. Uses about twice the disk space and graphics card work.', sw('dual', c.dual, 'Record two monitors')) + (c.dual ? row('Second monitor', '', sel('monitor2', mons.filter(m => m.index !== c.monitor).map(m => [m.index, m.label]), c.monitor2), 'sub2') : '') : ''}
    ${row('Video encoder', status.encoder ? `In use: ${esc(status.encoder)}` : 'Automatic uses your graphics card', sel('encoder', [['auto', 'Automatic'], ['nvidia', 'NVIDIA (NVENC)'], ['amd', 'AMD (AMF)'], ['intel', 'Intel (Quick Sync)'], ['cpu', 'Processor (slower)']], c.encoder))}
    ${row('Apps without their own sound track', 'For audio routers that replay everything, like SteelSeries Sonar. Program names separated by commas.', `<input type="text" id="ignore" value="${esc(c.ignore_apps.join(', '))}" style="width:300px">`)}
    <h3 class="sh">Games</h3>${gameRows(c)}
  </section>

  <section class="sec" id="s-keys"><h2>Hotkeys and sounds</h2>
    ${row('Save a clip', 'Works in games and in the background', `<button class="key ${listening === 'hotkey' ? 'listen' : ''}" data-key="hotkey">${listening === 'hotkey' ? 'Press a key' : esc(prettyKey(c.hotkey))}</button>`)}
    ${row('Take a screenshot', 'There is no hotkey for this unless you choose one', `<button class="key ${listening === 'shot_hotkey' ? 'listen' : ''}" data-key="shot_hotkey">${listening === 'shot_hotkey' ? 'Press a key' : c.shot_hotkey ? esc(prettyKey(c.shot_hotkey)) : 'None'}</button>${c.shot_hotkey ? '<button data-clearkey>Remove</button>' : ''}`)}
    ${row('Pop-up when a clip is saved', `Says “Rewind clipped your last ${c.clip_seconds ? c.clip_seconds >= 60 ? plural(c.clip_seconds / 60, 'minute') : c.clip_seconds + ' seconds' : '30 minutes'}” in the corner of the screen for a moment. It never shows up in your clips.`, `<button data-do="testpopup">${icon('eye')}Show it</button>` + sw('popup', c.popup, 'Pop-up when a clip is saved'))}
    ${row('Play a sound when saving a clip', '', sw('beep', c.beep, 'Clip sound'))}
    ${row('Volume', '', slider('vol', c.sound_volume, 0, 100, 1, '%'))}
    ${row('Sound', c.custom_sound ? 'Your own sound' : "Rewind's sound", `<button data-do="sound">Choose a file</button>${c.custom_sound ? '<button data-do="sounddef">Use Rewind\'s sound</button>' : ''}<button data-do="test">${icon('play')}Test</button>`)}
  </section>

  <section class="sec" id="s-shotset"><h2>Screenshots</h2>
    ${row('Which screen', '', sel('shot_monitor', [...mons.map(m => [m.index, m.label]), ...(mons.length > 1 ? [[-1, 'All monitors, one picture each']] : [])], c.shot_monitor))}
    ${row('Save to', esc(S.shotsDir), `<button data-do="shotsdir">Change</button>${c.shots_dir ? '<button data-do="shotsdef">Default</button>' : ''}<button data-do="shotsopen" title="Open folder" aria-label="Open folder" class="sq">${icon('folder')}</button>`)}
  </section>

  <section class="sec" id="s-auto"><h2>Automatic clips</h2>${autoRows(c)}</section>

  <section class="sec" id="s-lab"><h2>Extra clip settings</h2>${labRows(c)}</section>

  <section class="sec" id="s-sharing"><h2>Sharing and accounts</h2>
    ${row('Upload button sends clips to', '', seg('upload_target', [['medal', 'Medal'], ['streamable', 'Streamable'], ['youtube', 'YouTube'], ['none', 'A file']], c.upload_target))}
    ${row('Upload every new clip by itself', 'Right after it is saved', sw('auto_upload', c.auto_upload, 'Automatic upload'))}
    ${row('Copy the link when an upload finishes', '', sw('copy_link', c.copy_link, 'Copy link'))}
    ${accounts(c)}
  </section>

  <section class="sec" id="s-people"><h2>Friends and privacy</h2>${people(c)}</section>

  <section class="sec" id="s-storage"><h2>Storage and archive</h2>
    ${row('Clips folder', esc(c.clips_dir || S.clipsDir) + (c.clips_dir && c.clips_dir !== S.clipsDir ? '<br>Used after Rewind restarts' : ''), `<button data-do="clipsdir">Change</button>${c.clips_dir ? '<button data-do="clipsdef">Default</button>' : ''}<button data-do="clipsopen" class="sq" title="Open folder" aria-label="Open folder">${icon('folder')}</button>`)}
    ${row('Archive old clips', 'Packs clips you have not opened, edited or shared for a while into ZIP files in your clips folder. Nothing is deleted: you can restore any of them from the Archive page.', sw('archive', c.archive, 'Archive old clips'))}
    ${row('After', '', seg('archive_months', [[3, '3 months'], [6, '6 months'], [9, '9 months']], c.archive_months), 'sub2')}
    ${row('Also shrink the videos', 'Video barely gets smaller in a ZIP. This also re-encodes it, which saves a lot more space but loses a little picture quality for good.', sw('archive_shrink', c.archive_shrink, 'Shrink archived videos'), 'sub2')}
    <div class="box" id="arcBox"></div>
  </section>

  <section class="sec" id="s-look"><h2>Appearance</h2><div id="lookBox"></div></section>
  <section class="sec" id="s-updates"><h2>Updates</h2><div id="updBox"></div></section>

  <section class="sec" id="s-about"><h2>General</h2>
    ${row('Start with Windows', 'Starts hidden, next to the clock', sw('start_with_windows', c.start_with_windows, 'Start with Windows'))}
    ${row('Windows notifications', 'When an upload is finished and this window is closed', sw('notifications', c.notifications, 'Notifications'))}
    ${row('Send feedback to', 'Where emails from the Feedback form go. Leave it empty to reach Rewind\'s developer.', `<input type="email" id="fbTo" placeholder="Rewind\'s developer" value="${esc(c.feedback_email)}" style="width:240px">`)}
    ${row('Feedback', 'Ideas, problems, anything', `<button data-do="feedback">${icon('comment')}Write feedback</button>`)}
    ${row(`Rewind ${esc(S.version)}${S.profile ? ` (${esc(S.profile)})` : ''}`, 'Free and open source, MIT license', '<button data-do="github">GitHub page</button>')}
    ${row('Delete everything', 'Removes Rewind, its shortcuts, settings and sign-ins from this PC', '<button class="bad" data-do="wipe">Delete everything</button>')}
  </section></div></div>`;
  renderLook(); renderUpdates(); renderArchiveInfo(); renderPrivacy(); gameSeen(); autoSeen();
  const b = $('.set'); if (keep != null) b.scrollTop = keep; b.onscroll = markSection; markSection();
  if (focus) document.getElementById(focus)?.focus();
}

// ---------- accounts ----------
function accounts(c) {
  const input = (id, type, ph, ac, w = 180) => `<input type="${type}" id="${id}" placeholder="${ph}" autocomplete="${ac}" style="width:${w}px">`;
  let h = '';
  h += S.medal ? row('Medal', `Signed in (account ${esc(S.medal)})`, '<button data-do="medalout">Sign out</button>')
    : medalChallenge ? row('Medal', 'Enter the code from your authenticator app', `${input('mCode', 'text', '123456', 'one-time-code', 110)}<label style="display:flex;gap:6px;align-items:center" class="small"><input type="checkbox" id="mRec">Recovery code</label><button class="primary" data-do="medalcode">Verify</button><button data-do="medalcancel">Cancel</button>`)
    : row('Medal', 'Not signed in', input('mLogin', 'text', 'Email or username', 'username') + input('mPass', 'password', 'Password', 'current-password') + '<button class="primary" data-do="medalin">Sign in</button>');
  h += row('Who sees new clips on Medal', 'For friends only, choose “Only with the link” and send them the clip', seg('medal_privacy', [['public', 'Everyone'], ['unlisted', 'Only with the link'], ['private', 'Only me']], c.medal_privacy), 'sub2');
  h += '<p class="small muted" style="margin:10px 0">Medal has no official way for other apps to upload, so Rewind talks to it the way Medal\'s own app does. It can stop working when Medal changes something. Your password only goes to Medal and isn\'t kept. If you sign in to Medal with Google or Discord, set a Medal password first.</p>';
  h += S.streamable ? row('Streamable', 'Signed in as ' + esc(S.streamable), '<button data-do="strout">Sign out</button>')
    : row('Streamable', 'Not signed in. Your login is kept in Windows Credential Manager because Streamable needs it for every upload.', input('sEmail', 'email', 'Email', 'username') + input('sPass', 'password', 'Password', 'current-password') + '<button class="primary" data-do="strin">Sign in</button>');
  if (S.youtube) h += row('YouTube', 'Connected' + (typeof S.youtube === 'string' && S.youtube !== 'Connected' ? ' to ' + esc(S.youtube) : ''), '<button data-do="ytout">Disconnect</button>');
  else if (ytBusy) h += row('YouTube', 'Finish signing in in your browser', '<button data-do="ytcancel">Cancel</button>');
  else if (S.youtubeClient) h += row('YouTube', 'Ready to connect. Google asks for your permission in the browser.', '<button data-do="ytforget">Change Google key</button><button class="primary" data-do="ytin">Connect YouTube</button>');
  else h += row('YouTube', 'Needs a free Google key that you create once', '<button data-do="ytsetup">Set up YouTube</button>');
  h += row('YouTube videos are', '', seg('youtube_privacy', [['private', 'Private'], ['unlisted', 'Unlisted'], ['public', 'Public']], c.youtube_privacy), 'sub2');
  return h;
}
async function youtubeSetup() {
  const v = await dialog({title: 'Set up YouTube', wide: true, ok: 'Save', html: `<p>Google only lets apps upload to YouTube with a key from a Google Cloud project. It's free and takes about five minutes.</p>
    <ol style="color:var(--muted);padding-left:20px;line-height:1.7;margin:0 0 14px"><li><a data-url="https://console.cloud.google.com/projectcreate">Create a project</a> in Google Cloud.</li><li>Turn on the <a data-url="https://console.cloud.google.com/apis/library/youtube.googleapis.com">YouTube Data API v3</a>.</li>
    <li>Fill in the <a data-url="https://console.cloud.google.com/auth/overview">consent screen</a> (type External) and add your own Google account under Audience, Test users.</li><li><a data-url="https://console.cloud.google.com/auth/clients">Create a client</a> of the type Desktop app, then copy its ID and secret here.</li></ol>
    <label class="f">Client ID<input type="text" data-f="clientId" spellcheck="false" autocomplete="off"></label><label class="f">Client secret<input type="password" data-f="secret" autocomplete="off"></label>
    <p class="small">Both are kept in Windows Credential Manager. Until Google has reviewed a project, videos uploaded through it stay private, and the sign-in runs out after 7 days while the consent screen is in testing.</p>`,
    ready: f => f.querySelectorAll('[data-url]').forEach(a => a.onclick = () => call('openUrl', {url: a.dataset.url}).catch(fail)), check: v => call('youtubeClient', v)});
  if (v) loadSettings();
}

// ---------- friends and privacy ----------
const TELL = [['alert_messages', 'New messages', ''], ['alert_requests', 'Friend requests', 'New ones, and when somebody accepts yours'], ['alert_comments', 'Comments on your clips', ''], ['alert_replies', 'Replies to your comments', 'And when somebody mentions you'], ['alert_likes', 'Likes', 'On your clips and comments'], ['alert_tags', 'Being tagged in a clip', ''], ['alert_friend_clips', 'New clips from friends', '']];
function people(c) {
  const main = row('Friends, feed and messages', 'They come from your Medal account. Switched off, Rewind asks Medal for none of it and the pages disappear.', sw('social', c.social, 'Friends, feed and messages')); if (!c.social) return main;
  return main + row('Keep looking while this window is closed', 'So messages and requests reach you while you play. It needs next to no memory.', sw('social_background', c.social_background, 'Keep looking in the background'))
    + `<h3 class="sh">Pop-ups</h3>` + TELL.map(([k, t, n]) => row(t, n, sw(k, c[k], t))).join('') + row('Wait while I play', 'In a full-screen game, only the one about your saved clip is shown. The others wait in Notifications.', sw('quiet_in_game', c.quiet_in_game, 'No pop-ups in games'))
    + `<h3 class="sh">What others can do and see</h3><div id="privBox"></div>`;
}
let priv = null, privAt = 0, privErr = '', privFor = '';
async function renderPrivacy(fresh) {
  const box = $('#privBox'); if (!box) return; if (!signedIn()) { box.innerHTML = row('Your Medal account', 'These settings belong to it', '<button data-s="sharing">Sign in to Medal</button>'); return; }
  if (privFor !== S.medal) { priv = null; privErr = ''; privFor = S.medal; privAt = 0; } privPaint(); if (!fresh && Date.now() - privAt < 6e4) return; privAt = Date.now();
  try { priv = {...await medal('privacy'), hidden: await medal('hiddenCount')}; privErr = ''; } catch (e) { privErr = e.message; } privPaint();
}
function privPaint() {
  const box = $('#privBox'), p = priv; if (!box) return; const opt = (k, o, cur) => seg('', o, cur).replace('data-seg=""', `data-priv="${k}"`), wait = privErr ? '<button data-do="privagain">Try again</button>' : '<div class="bar wait" style="width:120px"><i></i></div>';
  const tick = (k, on, t) => `<label class="switch"><input type="checkbox" data-priv="${k}" ${on ? 'checked' : ''} aria-label="${esc(t)}"><span></span></label>`;
  box.innerHTML = (privErr ? `<p class="small" style="color:var(--bad)">${esc(privErr)}.</p>` : '')
    + row('Who can tag you in clips', 'You\'re told about each one and decide whether to keep it', p ? opt('tags', [['EVERYONE', 'Everyone'], ['FOLLOWING', 'People I follow'], ['NOBODY', 'Nobody']], p.tags) : wait)
    + row('Who can message you', 'Others can\'t start a conversation with you', p ? opt('chatsOnlyFollowing', [[false, 'Everyone'], [true, 'People I follow']], !!p.chatsOnlyFollowing) : wait)
    + row('Show which game I play', 'On your Medal profile, to your friends', p ? tick('status', p.status, 'Show which game I play') : wait)
    + row('Show what I do on Medal', 'Such as which clips you watch and like', p ? tick('activity', p.activity !== 'NOBODY', 'Show what I do on Medal') : wait)
    + row('Who can send friend requests', 'Medal lets everyone follow you and has no setting for it. You can decline requests, and block people for good.', '<button data-do="blocked">Blocked people</button>')
    + row('Hidden clips', p?.hidden ? `You hid ${plural(p.hidden, 'clip')} in your feed` : 'Clips you hide in your feed can be brought back here', `<button data-do="unhide" ${p?.hidden ? '' : 'disabled'}>Show them again</button>`)
    + row('What works with your account', 'Medal has no official way for other apps to do this, so something can stop working when Medal changes it. This tries everything once and only reads.', `<button data-do="medalcheck">Check</button>`)
    + '<p class="small muted" style="margin:10px 0">These settings are kept by Medal and also apply in its own app. Your sign-in is kept in Windows Credential Manager. Messages and friends are never written to your disk.</p>';
}
async function setPriv(k, v) { const was = priv[k]; priv[k] = v; privPaint(); try { await medal('setPrivacy', {[k]: v}); } catch (e) { priv[k] = was; privPaint(); fail(e); } }
async function medalCheck() {
  let list = null; const chat = {off: 'Switched off', connecting: 'Still connecting', offline: 'No connection', refused: 'Medal said no', on: 'No answer'};
  const v = await dialog({title: 'What works with your account', wide: true, ok: 'Copy the result', cancel: 'Close', html: '<div class="chk"><div class="bar wait"><i></i></div></div><p class="small" style="margin:12px 0 0">The result holds no names, clips or messages, only which kinds of answers Medal gave. You can send it with Feedback when something doesn\'t work.</p>', ready: f => {
    const b = f.querySelector('[data-ok]'); b.disabled = true; medal('check').then(l => { list = l; b.disabled = false; f.querySelector('.chk').innerHTML = l.map(x => `<div class="ln">${icon(x.ok ? 'check' : 'x', x.ok ? 'yes' : 'no')}<span class="grow">${esc(x.name)}</span><span class="small muted">${x.ok ? 'Works' : chat[x.status] || (x.status ? `Medal answered ${esc(x.status)}` : 'No answer')}</span></div>`).join(''); }, e => f.querySelector('.chk').innerHTML = `<p>${esc(e.message)}.</p>`);
  }});
  if (v && list) { call('copyText', {text: `Rewind ${S.version}, Medal check\n` + list.map(x => `${x.ok ? 'ok ' : 'NO '} ${x.name} (${x.status}) ${x.fields}`).join('\n')}); say('Copied'); }
}

// ---------- archive ----------
async function renderArchiveInfo(fresh) {
  const b = $('#arcBox'); if (!b) return; if (!archive || fresh) { try { archive = await call('archiveInfo'); } catch { return; } } if (!$('#arcBox')) return;
  const a = archive, saved = Math.max(0, a.before - a.after);
  $('#arcBox').innerHTML = `<p style="margin:0 0 12px">${a.count ? `${plural(a.count, 'clip')} archived. They took ${size(a.before)} and now take ${size(a.after)}: <b style="color:var(--text)">${size(saved)} saved</b>.` : 'Nothing is archived yet.'}
    ${a.due ? ` ${plural(a.due, 'clip')} (${size(a.dueBytes)}) ${a.due === 1 ? 'hasn\'t' : 'haven\'t'} been used for ${S.config.archive_months} months.` : ` No clip has been unused for ${S.config.archive_months} months.`}</p><div style="display:flex;gap:8px"><button data-do="arcrun" ${a.due ? '' : 'disabled'}>Archive now</button><button data-do="arcopen">Open the Archive page</button></div>`;
}

// ---------- themes and layout ----------
function renderLook() {
  const b = $('#lookBox'); if (!b) return; const u = Theme.ui, id = u.theme || 'dark', l = Theme.layout, mine = Theme.custom(id), t = Theme.current();
  const tile = (k, th) => { const v = Theme.vars(th); return `<button class="tm ${id === k ? 'on' : ''}" data-theme="${esc(k)}" aria-pressed="${id === k}"><span class="pv" style="background:${v.bg};border-color:${v.line}"><i style="background:${v.panel};border-color:${v.line}"></i><span><em style="background:${v.text}"></em><u style="background:${v.raised}"></u><u style="background:${v.raised}"></u><u style="background:${v.button};height:9px"></u></span></span><span class="nm"><span class="cut">${esc(th.name)}</span></span></button>`; };
  b.innerHTML = `<div class="themes">${Object.entries(THEMES).map(([k, th]) => tile(k, th)).join('')}${tile('system', {...THEMES[matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark'], name: 'Same as Windows'})}${(u.themes || []).map(th => tile(th.id, th)).join('')}</div>
    ${mine ? `<div class="box"><div style="display:flex;align-items:center;gap:8px"><b class="grow">${esc(mine.name)}</b><button class="sm" data-do="tmname">Rename</button><button class="sm" data-do="tmcopy">Duplicate</button><button class="sm bad" data-do="tmdel">Delete</button></div>
      <div class="pal">${Object.entries(COLOR_NAMES).map(([k, n]) => `<label><input type="color" data-color="${k}" value="${t.colors[k]}">${n}</label>`).join('')}</div><p class="small" id="tmWarn" style="margin:0"></p></div>`
      : row('Your own colors', 'Starts from the theme you are using now', `<button data-do="tmcopy">${icon('palette')}Make my own theme</button>`)}
    ${row('Menu side', '', lay('side', [['left', 'Left'], ['right', 'Right']], l.side))}${row('Spacing', '', lay('density', [['comfortable', 'Comfortable'], ['compact', 'Compact']], l.density))}
    ${row('Corners', '', lay('corners', [['sharp', 'Sharp'], ['soft', 'Rounded']], l.corners))}${row('Clip size in the library', '', slider('cardSize', l.card, 180, 440, 10, ' px'))}
    ${row('Online friends beside your clips', 'When the window is wide enough, for example in full screen', `<label class="switch"><input type="checkbox" id="frPanel" ${l.friends ? 'checked' : ''} aria-label="Online friends beside your clips"><span></span></label>`)}
    ${S.config.social ? row('Start page', 'What you see when Rewind opens', lay('start', [['library', 'My clips'], ['home', 'Home'], ['chats', 'Messages'], ['friends', 'Friends']], l.start)) : ''}
    ${row('Text size', '', lay('scale', [[90, 'Small'], [100, 'Normal'], [112, 'Large'], [125, 'Largest']], l.scale))}${row('Animations', '', `<label class="switch"><input type="checkbox" id="motion" ${l.motion ? 'checked' : ''} aria-label="Animations"><span></span></label>`)}
    ${row('Reset layout', 'Your themes stay', '<button data-do="layreset">Reset</button>')}`;
  themeWarn();
}
const lay = (k, o, cur) => seg('', o, cur).replace('data-seg=""', `data-lay="${k}"`);
function themeWarn() { const w = $('#tmWarn'); if (w) { const v = Theme.vars(Theme.current()), low = Math.min(Color.contrast(v.text, v.bg), Color.contrast(v.text, v.panel)); w.textContent = low < 4.5 ? 'Text is hard to read on this background. Pick colors that are further apart.' : ''; w.style.color = 'var(--warn)'; } }
function pickTheme(id) { Theme.ui.theme = id; saveUi(); renderLook(); }
async function copyTheme() {
  const t = Theme.current(), n = await askText('New theme', 'Name', Theme.custom(Theme.ui.theme) ? t.name + ' 2' : 'My theme', 'Create'); if (!n) return;
  const id = 'c' + Date.now().toString(36); Theme.ui.themes = [...(Theme.ui.themes || []), {id, name: n, base: t.base, colors: {...t.colors}}]; pickTheme(id);
}

// ---------- updates ----------
function renderUpdates() {
  const b = $('#updBox'); if (!b) return; const u = upd, f = u.found, st = u.stage, c = S.config;
  const note = st === 'checking' ? 'Checking' : st === 'error' ? `<span style="color:var(--bad)">${esc(u.error)}</span>` : st === 'downloading' ? `Downloading, ${Math.round(u.progress * 100)}%` : st === 'ready' ? `Rewind ${esc(f.version)} is downloaded and its signature is valid` : st === 'installing' ? 'Installing' : f ? `Rewind ${esc(f.version)} is available (${size(f.size)})` : u.checked ? `You're up to date. Checked ${when(u.checked)}` : 'Not checked yet';
  b.innerHTML = row(`Rewind ${esc(u.current || S.version)}`, note, st === 'downloading' ? '<button data-u="cancel">Cancel</button>' : st === 'ready' ? '<button class="primary" data-u="install">Install and restart</button>' : (f && st !== 'installing' ? '<button data-u="notes">What\'s new</button><button class="primary" data-u="get">Download</button>' : '') + `<button data-u="check" ${['checking', 'installing'].includes(st) ? 'disabled' : ''}>Check now</button>`)
    + (st === 'downloading' ? `<div class="bar"><i style="width:${u.progress * 100}%"></i></div>` : '') + row('Check for updates automatically', 'Rewind looks every half hour and shows a pop-up when a new version is out. You decide when to install it.', sw('auto_update', c.auto_update, 'Automatic update checks'))
    + `<p class="small muted" style="margin:10px 0">Updates only come from Rewind's own GitHub page. Each one is signed, and Rewind refuses to run a file whose signature or checksum doesn't match.${u.signer ? ` Windows confirms that your copy was published by ${esc(u.signer)}, so only updates from the same publisher are accepted.` : ''}</p>`;
}

// ---------- events ----------
const DO = {
  sound: async () => { if (await call('chooseSound')) { say('Clip sound changed'); loadSettings(); } }, sounddef: () => save({custom_sound: false}), test: () => call('testSound'), testpopup: () => call('testPopup'),
  shotsdir: async () => { const p = await call('chooseFolder', {which: 'shots'}); if (p) save({shots_dir: p}); }, shotsdef: () => save({shots_dir: ''}), shotsopen: () => call('openFolder', {which: 'shots'}),
  clipsdir: async () => { const p = await call('chooseFolder', {which: 'clips'}); if (p) save({clips_dir: p}); }, clipsdef: () => save({clips_dir: ''}), clipsopen: () => call('openFolder', {which: 'clips'}),
  medalin: async () => { const r = await call('medalSignIn', {login: $('#mLogin').value.trim(), password: $('#mPass').value}); if (r.done) say('Signed in to Medal'); else medalChallenge = r.challenge; await loadSettings(); $('#mCode')?.focus(); },
  medalcode: async () => { const r = await call('medalCode', {challenge: medalChallenge, code: $('#mCode').value, recovery: $('#mRec').checked}); if (r.done) { medalChallenge = null; say('Signed in to Medal'); loadSettings(); } },
  medalcancel: () => { medalChallenge = null; renderSettings(); }, medalout: async () => { await call('medalSignOut'); loadSettings(); },
  strin: async () => { await call('streamableSignIn', {email: $('#sEmail').value.trim(), password: $('#sPass').value}); say('Signed in to Streamable'); loadSettings(); }, strout: async () => { await call('streamableSignOut'); loadSettings(); },
  ytsetup: youtubeSetup, ytin: async () => { ytBusy = true; renderSettings(); try { await call('youtubeSignIn'); say('YouTube is connected'); } finally { ytBusy = false; loadSettings(); } }, ytcancel: () => call('youtubeCancelSignIn'), ytout: async () => { await call('youtubeSignOut'); loadSettings(); },
  ytforget: async () => { await call('youtubeForgetClient'); await loadSettings(); youtubeSetup(); },
  arcrun: async b => { b.disabled = true; const s = document.createElement('button'); s.textContent = 'Stop'; s.onclick = () => call('archiveStop'); b.after(s); try { const r = await call('archiveNow', {}, p => b.textContent = `Archiving, ${Math.round(p * 100)}%`); say(`${plural(r.archived, 'clip')} archived` + (r.skipped ? `, ${r.skipped} in use or unreadable` : '')); } finally { renderArchiveInfo(true); } },
  arcopen: () => show('archive'), tmcopy: copyTheme,
  tmname: async () => { const t = Theme.custom(Theme.ui.theme), n = await askText('Rename theme', 'Name', t.name); if (n) { t.name = n; pickTheme(t.id); } },
  tmdel: async () => { const t = Theme.custom(Theme.ui.theme); if (await ask(`Delete “${t.name}”?`, 'You go back to the built-in theme it started from.', 'Delete', true)) { Theme.ui.themes = Theme.ui.themes.filter(x => x !== t); pickTheme(t.base); } },
  layreset: () => { Theme.ui.layout = {}; saveUi(); renderLook(); placeFriends(); }, feedback, github: () => call('openUrl', {url: upd.page?.replace(/\/releases$/, '') || 'https://github.com/Aybarsatak/Aybarsataks-Rewind'}),
  wipe: wipe, medalcheck: medalCheck, privagain: () => renderPrivacy(true), blocked: () => signedIn() ? show('friends', {tab: 'blocked'}) : needMedal(),
  unhide: async () => { await medal('unhideAll'); kept.clear(); say('Hidden clips are back in your feed'); renderPrivacy(true); },
};
const setBox = $('#settings');
setBox.onclick = async e => {
  const b = e.target.closest('button'); if (!b) return; const d = b.dataset;
  if (d.s) return goSection(d.s); if (d.u) return updateAction(d.u); if (d.theme) return pickTheme(d.theme);
  if (d.mon !== undefined) { const m = +d.mon, c = S.config; return m !== c.monitor && save(c.dual && m === c.monitor2 ? {monitor: m, monitor2: c.monitor} : {monitor: m}); }
  if (d.v !== undefined) { const v = JSON.parse(d.v), g = b.parentElement.dataset; if (g.priv) return v !== priv[g.priv] && setPriv(g.priv, v); if (g.lay) { setLayout({[g.lay]: v}); return renderLook(); } if (v !== S.config[g.seg]) { if (g.seg === 'archive_months') archive = null; save({[g.seg]: v}); } return; }
  if (d.key) { listening = d.key; return renderSettings(); }
  if ('clearkey' in d) return save({[d.clearkey || 'shot_hotkey']: ''}); if (d.v0) return go(d.v0); if (d.forget) { await call('forgetProgram', {exe: d.forget}).catch(fail); await refresh(); return renderSettings(); }
  if (d.do) { const dis = /^(medalin|medalcode|strin)$/.test(d.do); if (dis) b.disabled = true; try { await DO[d.do](b); } catch (x) { fail(x); if (dis) b.disabled = false; } }
};
setBox.addEventListener('input', e => {
  const t = e.target; if (t.type === 'range') { t.style.setProperty('--p', (t.value - t.min) / (t.max - t.min) * 100 + '%'); $(`[data-out="${t.id}"]`).textContent = t.value + (t.id === 'vol' ? '%' : ' px'); if (t.id === 'cardSize') document.documentElement.style.setProperty('--card', t.value + 'px'); }
  if (t.dataset.color) { Theme.custom(Theme.ui.theme).colors[t.dataset.color] = t.value; Theme.apply(); themeWarn(); }
});
setBox.addEventListener('change', e => {
  const t = e.target, k = t.dataset.set; if (t.dataset.priv) return setPriv(t.dataset.priv, t.dataset.priv === 'activity' ? t.checked ? 'EVERYONE' : 'NOBODY' : t.checked);
  if (t.dataset.lab) return save({lab: {...S.config.lab, [t.dataset.lab]: t.checked}});
  if (k) return save({[k]: t.type === 'checkbox' ? t.checked : 'num' in t.dataset ? +t.value : t.value});
  if (t.id === 'vol') save({sound_volume: +t.value}); if (t.id === 'cardSize') setLayout({card: +t.value}); if (t.id === 'motion') setLayout({motion: t.checked}); if (t.id === 'frPanel') { setLayout({friends: t.checked}); placeFriends(); }
  if (t.id === 'ignore') save({ignore_apps: t.value.split(',').map(s => s.trim().toLowerCase()).filter(Boolean)}); if (t.id === 'fbTo') save({feedback_email: t.value.trim()}).then(() => { if (S.feedbackBad) say('That isn\'t a complete email address', 'bad'); });
  if (t.dataset.color) { saveUi(); renderLook(); }
});
setBox.addEventListener('keydown', e => { if (e.key !== 'Enter') return; const go = {mPass: 'medalin', mCode: 'medalcode', sPass: 'strin'}[e.target.id]; if (go) $(`[data-do=${go}]`).click(); });
// Choosing a hotkey: the next key press is it.
addEventListener('keydown', e => {
  if (!listening) return; e.preventDefault(); e.stopImmediatePropagation();
  if (['Control', 'Shift', 'Alt', 'Meta'].includes(e.key)) return;
  const which = listening; if (e.key === 'Escape') { listening = ''; return renderSettings(); }
  const mods = [e.ctrlKey && 'Ctrl', e.altKey && 'Alt', e.shiftKey && 'Shift', e.metaKey && 'Super'].filter(Boolean), code = e.code.replace(/^Key([A-Z])$/, '$1').replace(/^Digit(\d)$/, '$1');
  if (!mods.length && /^([A-Z0-9]|Space|Enter|Tab|Backspace|Arrow\w+)$/.test(code)) return say('Add Ctrl, Alt or Shift to that key, or use an F-key', 'bad');
  listening = ''; save({[which]: [...mods, code].join('+')});
}, true);
document.addEventListener('pointerdown', e => { if (listening && !e.target.closest('[data-key]')) { listening = ''; renderSettings(); } }, true);

async function wipe() {
  const v = await dialog({title: 'Delete everything?', bad: true, ok: 'Yes, delete everything', html: `<p>This removes from this PC:</p><ul style="color:var(--muted);line-height:1.7;margin:0 0 14px;padding-left:20px"><li>the Rewind program and its shortcuts</li><li>your settings, themes, edits, projects and categories</li><li>your Medal, Streamable and YouTube sign-ins in Rewind</li></ul>
    <label class="c"><input type="checkbox" data-f="clips">Also move all my clips, archived clips and exported files to the Recycle Bin</label><p class="small" style="margin:0">Without this, they stay where they are. Screenshots always stay.</p>`});
  if (!v) return;
  try { await call('deleteEverything', {clips: v.clips}); document.body.insertAdjacentHTML('beforeend', '<div class="bye"><h1>Rewind has been removed</h1><span class="muted">This window closes by itself in a moment. Thanks for using it.</span></div>'); } catch (e) { fail(e); }
}

// ---------- for the editor's page ----------
window.rewind = {call, say, fail, menu, closeMenu, dialog, ask, askText, clock, size, share, youtubeDialog, closeEditor, get S() { return S; }, get clips() { return clips; }, get ui() { return Theme.ui; }, get jobs() { return jobs; }, sites: SITES};

// ---------- start ----------
(async () => {
  Theme.apply();
  try { S = await call('getSettings'); } catch (e) { return fail(e); }
  Theme.ui = S.config.ui && typeof S.config.ui === 'object' ? S.config.ui : {};
  const chrome = Theme.apply(); if (JSON.stringify(chrome) !== JSON.stringify(Theme.ui.chrome)) saveUi();
  matchMedia('(prefers-color-scheme: light)').addEventListener('change', () => { if (Theme.ui.theme === 'system') { saveUi(); if (view === 'settings') renderLook(); } });
  const first = Theme.layout.start; pollStatus(); show(socialOn() && PAGES[first] ? first : 'library'); await refresh(); socialStart();
  setJobs(await call('jobs')); setUpdate(await call('update')); goTo(await call('startPage'));
})();
