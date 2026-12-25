// Themes, layout options and icons, shared by the main page and the editor.
'use strict';

const THEMES = {
  dark: {name: 'Dark', base: 'dark', colors: {bg: '#0f1012', panel: '#16171a', text: '#ecedf0', line: '#2b2d33', accent: '#ff5a36', button: '#ff5a36'}},
  light: {name: 'Light', base: 'light', colors: {bg: '#eff0f3', panel: '#ffffff', text: '#17191e', line: '#d3d6dd', accent: '#cf3d18', button: '#e2491f'}},
  midnight: {name: 'Midnight', base: 'dark', colors: {bg: '#0a0e17', panel: '#111828', text: '#e6ebf5', line: '#243049', accent: '#5b9bff', button: '#4687f5'}},
};
const COLOR_NAMES = {accent: 'Accent', button: 'Buttons', bg: 'Background', panel: 'Panels', text: 'Text', line: 'Lines'};
const LAYOUT = {side: 'left', density: 'comfortable', card: 260, corners: 'sharp', motion: true, view: 'grid', scale: 100, sort: 'new', group: 'day', friends: true, start: 'library', folded: []};

const Color = {
  rgb: h => [1, 3, 5].map(i => parseInt(h.slice(i, i + 2), 16)),
  hex: a => '#' + a.map(v => Math.round(Math.min(255, Math.max(0, v))).toString(16).padStart(2, '0')).join(''),
  mix: (a, b, t) => { const x = Color.rgb(a), y = Color.rgb(b); return Color.hex(x.map((v, i) => v + (y[i] - v) * t)); },
  lum: h => { const [r, g, b] = Color.rgb(h).map(v => (v /= 255) <= .04045 ? v / 12.92 : ((v + .055) / 1.055) ** 2.4); return .2126 * r + .7152 * g + .0722 * b; },
  contrast: (a, b) => { const [x, y] = [Color.lum(a), Color.lum(b)].sort((p, q) => q - p); return (x + .05) / (y + .05); },
  on: h => Color.contrast('#ffffff', h) >= 3.6 ? '#ffffff' : '#14100e',
};

const Theme = {
  ui: {},
  get layout() { return Object.assign({}, LAYOUT, this.ui.layout); },
  custom(id) { return (this.ui.themes || []).find(t => t.id === id); },
  /** The theme in use: {name, base, colors}. */
  current() {
    let id = this.ui.theme || 'dark';
    if (id === 'system') id = matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark';
    return this.custom(id) || THEMES[id] || THEMES.dark;
  },
  /** Every color the pages use, worked out from the theme's six. */
  vars(t) {
    const c = Object.assign({}, THEMES[t.base === 'light' ? 'light' : 'dark'].colors, t.colors), m = Color.mix;
    const light = Color.lum(c.bg) > .3;
    return {
      bg: c.bg, panel: c.panel, text: c.text, line: c.line, accent: c.accent, button: c.button,
      sunk: m(c.bg, light ? '#000000' : '#000000', light ? .035 : .3),
      raised: m(c.panel, c.text, light ? .045 : .055), hover: m(c.panel, c.text, light ? .08 : .1),
      line2: m(c.line, c.text, .16), muted: m(c.text, c.panel, .36), dim: m(c.text, c.panel, .52),
      'accent-weak': m(c.panel, c.accent, light ? .1 : .16), 'accent-line': m(c.panel, c.accent, .5),
      'button-h': m(c.button, light ? '#000000' : '#ffffff', .13), 'on-button': Color.on(c.button), 'on-accent': Color.on(c.accent),
      ok: light ? '#177a45' : '#4cc38a', warn: light ? '#8f5a00' : '#f0b04a', bad: light ? '#c02339' : '#ff6b7d',
      'seg-a': m(c.panel, c.text, light ? .2 : .24), light: light ? 1 : 0,
    };
  },
  apply(doc = document, theme = this.current()) {
    const v = this.vars(theme), l = this.layout, r = doc.documentElement;
    for (const k in v) r.style.setProperty('--' + k, v[k]);
    r.style.colorScheme = v.light ? 'light' : 'dark';
    r.dataset.side = l.side; r.dataset.density = l.density; r.dataset.corners = l.corners; r.dataset.motion = l.motion ? 'on' : 'off';
    r.style.setProperty('--card', l.card + 'px');
    r.style.fontSize = l.scale + '%';
    return {bg: v.panel, text: v.text, line: v.line, dark: !v.light, round: l.corners === 'soft'};
  },
};

// 16-px line icons.
const ICONS = {
  play: '<path d="M4 2.5v11l9-5.5z" fill="currentColor" stroke="none"/>', pause: '<path d="M4 3h3v10H4zM9 3h3v10H9z" fill="currentColor" stroke="none"/>',
  clips: '<path d="M2 3h12v10H2zM5 3v10M11 3v10M2 8h3M11 8h3"/>', camera: '<path d="M2 5h3l1-2h4l1 2h3v8H2z"/><circle cx="8" cy="9" r="2.3"/>',
  layers: '<path d="M8 2l6 3-6 3-6-3zM2 8.2l6 3 6-3M2 11.2l6 3 6-3"/>', archive: '<path d="M2 3h12v3H2zM3 6v7h10V6M6.5 8.5h3"/>',
  gear: '<path d="M2 4h6M12 4h2M2 8h2M8 8h6M2 12h7M13 12h1"/><circle cx="10" cy="4" r="1.7"/><circle cx="6" cy="8" r="1.7"/><circle cx="11" cy="12" r="1.7"/>',
  friends: '<circle cx="6" cy="5.200" r="2.500"/><path d="M1.500 13.300c0-2.500 2-4 4.500-4s4.500 1.500 4.500 4M10.300 2.900a2.400 2.400 0 010 4.600M12.200 9.700c1.500.6 2.300 1.900 2.300 3.600"/>',
  bolt: '<path d="M9 2L4 9h3.500L7 14l5-7H8.500z"/>',
  comment: '<path d="M2 3h12v8H8l-3 3v-3H2z"/>', star: '<path d="M8 2l1.8 3.9 4.2.5-3.1 2.9.8 4.2L8 11.4l-3.7 2.1.8-4.2L2 6.4l4.2-.5z"/>',
  search: '<circle cx="7" cy="7" r="4.2"/><path d="M10.2 10.2L14 14"/>', grid: '<path d="M2 2h5v5H2zM9 2h5v5H9zM2 9h5v5H2zM9 9h5v5H9z"/>', list: '<path d="M2 4h12M2 8h12M2 12h12"/>',
  upload: '<path d="M8 10.5V2.5M4.8 5.5L8 2.3l3.2 3.2M2.5 10v3.5h11V10"/>', download: '<path d="M8 2.5v8M4.8 7.3L8 10.5l3.2-3.2M2.5 11v2.5h11V11"/>',
  folder: '<path d="M2 3.5h4.5L8 5h6v8H2z"/>', trash: '<path d="M2.5 4h11M6 4V2.5h4V4M4 4l.6 9.5h6.8L12 4M6.6 6.5v4.5M9.4 6.5v4.5"/>',
  edit: '<path d="M2.5 13.5l.8-3.2 7.6-7.6 2.4 2.4-7.6 7.6zM9.3 4.3l2.4 2.4"/>', link: '<path d="M6.5 9.5l3-3M7 4.5L8.8 2.7a2.6 2.6 0 013.7 3.7L10.7 8.200M9 11.500l-1.800 1.800a2.600 2.600 0 01-3.700-3.700L5.300 7.800"/>',
  copy: '<path d="M5.500 5.500h8v8h-8zM10.500 5.500v-3h-8v8h3"/>', external: '<path d="M9 2.500h4.500V7M13.300 2.700L7.500 8.500M11.500 9v4.500h-9v-9H7"/>',
  x: '<path d="M3.500 3.500l9 9M12.500 3.500l-9 9"/>', check: '<path d="M3 8.500l3.300 3.300L13 5"/>', down: '<path d="M4 6l4 4 4-4"/>', plus: '<path d="M8 3v10M3 8h10"/>', minus: '<path d="M3 8h10"/>',
  back: '<path d="M9.500 3.500L5 8l4.500 4.500M5 8h8.500"/>', tag: '<path d="M2.500 2.500h5.500l5.500 5.500-5.500 5.500L2.500 8z"/><circle cx="5.500" cy="5.500" r=".8"/>',
  monitor: '<path d="M2 3h12v8H2zM5.500 13.500h5M8 11v2.500"/>', split: '<path d="M8 1.500v13M5.500 4.500H2v7h3.500M10.500 4.500H14v7h-3.500"/>', undo: '<path d="M5.500 3L2.500 6l3 3M2.500 6H10a3.500 3.500 0 010 7H6"/>',
  redo: '<path d="M10.500 3l3 3-3 3M13.500 6H6a3.500 3.500 0 000 7h4"/>', image: '<path d="M2 3h12v10H2zM2 11l3.500-3.500L9 11l2-2 3 3"/><circle cx="10.500" cy="6" r="1"/>', music: '<path d="M6 12V3.500l7-1.300v8.300"/><circle cx="4.500" cy="12" r="1.600"/><circle cx="11.500" cy="10.500" r="1.600"/>',
  text: '<path d="M3 5V3h10v2M8 3v10M6 13h4"/>', volume: '<path d="M2.500 6v4H5l3.500 3V3L5 6zM11 5.500a3.500 3.500 0 010 5"/>', mute: '<path d="M2.500 6v4H5l3.500 3V3L5 6zM11 6l3 4M14 6l-3 4"/>',
  snap: '<path d="M4 2.500v5a4 4 0 008 0v-5M4 5.500h2.500M9.500 5.500H12M6.500 2.500v5a1.500 1.500 0 003 0v-5M4 2.500h2.500M9.500 2.500H12"/>', eye: '<path d="M1.500 8S4 3.700 8 3.700 14.500 8 14.500 8 12 12.300 8 12.300 1.500 8 1.500 8z"/><circle cx="8" cy="8" r="1.800"/>',
  sound: '<path d="M2 7v2M5 4.500v7M8 2.500v11M11 5v6M14 7v2"/>', refresh: '<path d="M13 8a5 5 0 11-1.500-3.500M13 2v3h-3"/>', palette: '<path d="M2.500 2.500h4v11h-4zM6.500 6.500l4-4 3 3-7 7"/>', dots: '<path d="M3 8h.01M8 8h.01M13 8h.01" stroke-width="2.200"/>', restore: '<path d="M2 3h12v3H2zM3 6v7h10V6M8 12V7.800M6 9.500l2-2 2 2"/>',
  home: '<path d="M2.300 7.300L8 2.500l5.700 4.800M4 6.200v7.300h8V6.200M6.700 13.500V9.700h2.600v3.800"/>', bell: '<path d="M4 11.300V7a4 4 0 018 0v4.300l1.300 1.200H2.700zM6.700 14.300h2.600"/>',
  heart: '<path d="M8 13.300L2.900 8.200a2.900 2.900 0 010-4.200 2.900 2.900 0 014.200 0l.9.9.9-.9a2.900 2.900 0 014.200 0 2.900 2.900 0 010 4.200z"/>', send: '<path d="M2.300 8.200L13.700 2.300l-3 11.400-3.200-4.600zM7.500 9.100l6-6.500"/>',
  user: '<circle cx="8" cy="5.200" r="2.700"/><path d="M2.800 13.500c0-2.600 2.200-4.200 5.200-4.200s5.200 1.600 5.200 4.200"/>', userplus: '<circle cx="6.500" cy="5.200" r="2.500"/><path d="M1.700 13.300c0-2.400 2-3.900 4.800-3.900 1 0 1.900.2 2.600.5M12 9.300v4.600M9.700 11.600h4.600"/>',
  usercheck: '<circle cx="6.500" cy="5.200" r="2.500"/><path d="M1.700 13.300c0-2.400 2-3.900 4.800-3.900 1 0 1.900.2 2.600.5M9.700 11.900l1.700 1.700 3-3.300"/>', flag: '<path d="M3.500 14V2.500h8.700l-2 2.900 2 2.900H3.500"/>',
  block: '<circle cx="8" cy="8" r="5.600"/><path d="M4.100 4.100l7.800 7.800"/>', pin: '<path d="M5.500 2.500h5l-.8 4.300 2.300 2.500H4l2.300-2.500zM8 9.500V14"/>', reply: '<path d="M6 4L2.500 7.500 6 11M2.700 7.500H9a4.500 4.500 0 014.500 4.500v1"/>',
  flask: '<path d="M6.300 2.500h3.400M7 2.700v3.800L3.200 13.500h9.600L9 6.500V2.700M5.200 10.500h5.600"/>', smile: '<circle cx="8" cy="8" r="5.600"/><path d="M5.500 9.300a2.900 2.900 0 005 0M6.200 6.200v.1M9.800 6.200v.1"/>',
  leave: '<path d="M7 2.500H2.500v11H7M6 8h7.300M10.500 5.200L13.300 8l-2.800 2.800"/>', lock: '<path d="M3.500 7.500h9v6h-9zM5.500 7.300V5.200a2.500 2.500 0 015 0v2.100"/>', globe: '<circle cx="8" cy="8" r="5.600"/><path d="M2.500 8h11M8 2.500c1.700 1.600 2.400 3.500 2.400 5.500S9.700 11.900 8 13.500C6.300 11.900 5.600 10 5.600 8S6.300 4.100 8 2.500"/>',
  at: '<circle cx="8" cy="8" r="2.300"/><path d="M10.300 5.700v3.200c0 1 .6 1.600 1.500 1.600s1.800-.8 1.800-2.500a5.600 5.600 0 10-2.300 4.500"/>', up: '<path d="M4 10l4-4 4 4"/>', right: '<path d="M6 4l4 4-4 4"/>', left: '<path d="M10 4L6 8l4 4"/>',
  attach: '<path d="M2 3h12v7M2 3v10h6M5 3v10M2 8h3M12 11v5M9.500 13.500h5"/>', mutebell: '<path d="M4 11.300V7a4 4 0 016.500-3.100M12 7v4.300l1.300 1.200H2.700M6.700 14.300h2.600M2.500 2.500l11 11"/>', clock: '<circle cx="8" cy="8" r="5.600"/><path d="M8 4.800V8l2.300 1.500"/>',
  frameb: '<path d="M11 3L5.500 8l5.500 5zM4 3v10"/>', framef: '<path d="M5 3l5.500 5L5 13zM12 3v10"/>', power: '<path d="M8 2v6M4.500 4.300a5 5 0 107 0"/>', game: '<path d="M4 5h8l2 7h-2.500L10 10H6l-1.500 2H2zM5 7.500h2M6 6.500v2M10.500 7.500h.01"/>',
};
const icon = (n, cls = '') => `<svg class="i ${cls}" viewBox="0 0 16 16" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.300" stroke-linecap="square" stroke-linejoin="miter">${ICONS[n] || ''}</svg>`;
