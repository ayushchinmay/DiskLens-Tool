// Small helpers shared by every view.

export const call = (name, args) => window.__TAURI__.core.invoke(name, args);
export const $ = (id) => document.getElementById(id);

// Text always goes in as text, never as HTML: file names can hold anything.
export function el(tag, props = {}, ...kids) {
  const e = document.createElement(tag);
  const { style, ...rest } = props;
  Object.assign(e, rest);
  for (const k in style) e.style.setProperty(k, style[k]);
  e.append(...kids.filter((k) => k != null));
  return e;
}
export function icon(name) {
  const s = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  const u = document.createElementNS('http://www.w3.org/2000/svg', 'use');
  u.setAttribute('href', '#i-' + name);
  s.setAttribute('aria-hidden', 'true');
  s.append(u);
  return s;
}

const count = new Intl.NumberFormat();
// A point or a comma, whichever this PC uses.
const tenths = new Intl.NumberFormat(undefined, { minimumFractionDigits: 1, maximumFractionDigits: 1 });
export const plural = (n, one) => `${count.format(n)} ${one}${n === 1 ? '' : 's'}`;
// Same units as File Explorer: 1 GB = 1024 MB.
export function size(b) {
  if (b == null) return 'New';
  const units = ['bytes', 'KB', 'MB', 'GB', 'TB'];
  let i = 0;
  while (b >= 1000 && i < 4) { b /= 1024; i++; }
  return `${i === 0 || b >= 100 ? Math.round(b) : tenths.format(b)} ${units[i]}`;
}
export function ago(seconds) {
  const m = Math.round((Date.now() / 1000 - seconds) / 60);
  if (m < 1) return 'just now';
  if (m < 60) return `${m} min ago`;
  if (m < 60 * 36) return `${Math.round(m / 60)} h ago`;
  return `${Math.round(m / 1440)} days ago`;
}

/// A day someone remembers as a number of days, and after that its date.
export const since = (seconds) => (Date.now() / 1000 - seconds < 60 * 86400 ? ago(seconds) : `on ${day(seconds)}`);

export const rootOf = (path) => path.slice(0, 2) + '\\';
export const upOf = (p) => { const u = p.slice(0, p.lastIndexOf('\\')); return u.length < 3 ? `${u}\\` : u; };
export const leaf = (p) => p.split('\\').at(-1);
export const span = (days) => (days >= 730 ? plural(Math.floor(days / 365), 'year') : days >= 60 ? plural(Math.floor(days / 30), 'month') : plural(days, 'day'));
export const words = (list) => (list.length > 1 ? `${list.slice(0, -1).join(', ')} and ${list.at(-1)}` : list[0]);

// Lets a button keep the keyboard focus when the list is drawn again.
export function key(node, name) { node.dataset.key = name; return node; }

// Shows a question and returns what the chosen button says, or '' if closed.
export function ask(title, body, buttons) {
  const d = $('ask');
  return new Promise((done) => {
    let answer = '';
    d.replaceChildren(el('h2', { id: 'ask-title' }, title), ...body.filter(Boolean),
      el('div', { className: 'buttons' }, ...buttons.map((b) => el('button', { className: `pill ${b.look || ''}`, autofocus: !!b.first, onclick: async () => {
        if (b.run) return b.run();
        answer = b.say;
        d.close();
      } }, b.text))));
    d.className = '';
    d.onclick = null;
    d.onclose = () => done(answer);
    d.showModal();
  });
}

/// Where a folder is, in the words people use for it.
export function placeOf(path) {
  const p = path.toLowerCase();
  const drive = path.slice(0, 2);
  const found = p.match(/\\users\\[^\\]+\\appdata\\(local|roaming|locallow)\\/);
  if (found) return { local: 'AppData, Local', roaming: 'AppData, Roaming', locallow: 'AppData, LocalLow' }[found[1]];
  if (p.includes('\\steamapps\\')) return `Steam library on ${drive}`;
  if (/^.:\\program files( \(x86\))?\\common files\\/.test(p)) return 'Common Files';
  if (/^.:\\program files( \(x86\))?\\/.test(p)) return drive === 'C:' ? 'Program Files' : `Program Files on ${drive}`;
  if (/^.:\\programdata\\/.test(p)) return 'ProgramData';
  if (/\\my games\\/.test(p)) return 'Documents, My Games';
  if (/\\saved games\\/.test(p)) return 'Saved Games';
  if (/\\documents\\/.test(p)) return 'Documents';
  if (/^.:\\users\\[^\\]+\\[^\\]+$/.test(p)) return 'Your user folder';
  return `${drive} drive`;
}

// ---- pointing at things ----

/// Shows a note beside the mouse. Empty parts are left out.
export function tip(e, ...kids) {
  const t = $('tip');
  t.replaceChildren(...kids.flat().filter(Boolean));
  t.hidden = false;
  moveTip(e);
}
export function moveTip(e) {
  const t = $('tip');
  if (t.hidden) return;
  const r = t.getBoundingClientRect();
  const x = e.clientX + 16 + r.width > innerWidth - 8 ? e.clientX - r.width - 12 : e.clientX + 16;
  const y = e.clientY + 20 + r.height > innerHeight - 8 ? e.clientY - r.height - 12 : e.clientY + 20;
  t.style.left = `${Math.max(8, x)}px`;
  t.style.top = `${Math.max(8, y)}px`;
}
export function hideTip() { $('tip').hidden = true; }

export const percent = (part, whole) => {
  const p = whole ? (part / whole) * 100 : 0;
  return p > 0 && p < 0.1 ? `<${tenths.format(0.1)}%` : `${p < 10 ? tenths.format(p) : Math.round(p)}%`;
};

/// A bar split into parts: `{ k, name, bytes, go }`. Pointing at a part names it
/// and lights up whatever in `near` carries the same name in `data-part`.
export function split(parts, { whole, near, gone = '' } = {}) {
  const all = whole || parts.reduce((n, p) => n + p.bytes, 0);
  const box = el('div', { className: 'split' });
  const light = (name) => {
    for (const i of box.children) i.classList.toggle('dim', name ? i.what !== name : i.was);
    for (const n of near?.()?.querySelectorAll('[data-part]') || []) n.classList.toggle('lit', n.dataset.part === name);
  };
  for (const p of parts.filter((x) => x.bytes > 0)) {
    const i = el('i', { className: `k${p.k}${p.go ? ' can' : ''}`, style: { 'flex-grow': p.bytes / all } });
    i.what = p.name;
    i.was = !!p.dim;
    i.classList.toggle('dim', i.was);
    i.addEventListener('mouseenter', () => light(p.name));
    i.addEventListener('mousemove', (e) => tip(e, el('b', {}, p.name), el('span', {}, `${size(p.bytes)}, ${percent(p.bytes, all)}${gone}`), p.say ? el('span', {}, p.say) : null));
    i.addEventListener('mouseleave', () => { light(''); hideTip(); });
    if (p.go) i.onclick = (e) => { e.stopPropagation(); hideTip(); p.go(); };
    box.append(i);
  }
  return box;
}

/// A small menu at the mouse: `{ text, run }` each.
export function menu(x, y, items) {
  const m = $('menu');
  const back = document.activeElement;
  const close = () => { m.hidden = true; removeEventListener('pointerdown', outside, true); removeEventListener('blur', close); };
  const outside = (e) => { if (!m.contains(e.target)) close(); };
  m.replaceChildren(...items.filter(Boolean).map((i) => el('button', { role: 'menuitem', onclick: () => { close(); back?.focus?.({ preventScroll: true }); i.run(); } }, i.text)));
  m.hidden = false;
  const r = m.getBoundingClientRect();
  m.style.left = `${Math.min(x, innerWidth - r.width - 8)}px`;
  m.style.top = `${Math.min(y, innerHeight - r.height - 8)}px`;
  hideTip();
  m.firstElementChild.focus();
  m.onkeydown = (e) => {
    const at = [...m.children].indexOf(document.activeElement);
    if (e.key === 'ArrowDown') m.children[(at + 1) % m.children.length].focus();
    else if (e.key === 'ArrowUp') m.children[(at - 1 + m.children.length) % m.children.length].focus();
    else if (e.key === 'Escape' || e.key === 'Tab') { close(); back?.focus?.(); } else return;
    e.preventDefault();
    e.stopPropagation();
  };
  addEventListener('pointerdown', outside, true);
  addEventListener('blur', close);
}

/// Saves rows as a spreadsheet file in Downloads, and shows it there.
export async function saveTable(name, head, rows) {
  const cell = (v) => (typeof v === 'number' ? String(v) : `"${String(v).replaceAll('"', '""')}"`);
  const text = [head, ...rows].map((r) => r.map(cell).join(',')).join('\r\n');
  return call('save_table', { name, text });
}
export const day = (seconds) => new Date(seconds * 1000).toLocaleDateString([], { day: 'numeric', month: 'short', year: 'numeric' });
