// The Files view: types of file on the left, and the biggest files, or files
// that are there more than once, on the right.
import * as copies from './copies.js';
import { face } from './faces.js';
import { call, $, el, icon, key, plural, size, percent, rootOf, day, split, saveTable, upOf, leaf } from './kit.js';

// Fixed, so a type keeps its colour. The rest are neutral.
const K = { 'Videos': 2, 'Pictures': 1, 'Games': 5, 'AI models': 6, 'Archives and installers': 4, 'Programs': 3, 'Virtual disks': 7, 'Music and sound': 8 };
const colour = (kind) => K[kind] || 0;

let app;                   // what main.js lends us
let root = '';             // '' is every drive
let drives = [];
let data = null;
let old = true;
let text = '';
let only = '';             // one type, or one ending such as .mp4
let tab = 'big';           // or 'copies'
let asked = 0;
let waiting = false;       // for the answer to the last question
const open = new Set();    // types showing their endings

export function begin(given) {
  app = given;
  copies.begin(given, { named, allTypes: () => choose(only), redraw: () => draw(), shown: () => !$('files').hidden && tab === 'copies' });
}
export function stale() { old = true; }
export function show(where, now) {
  const moved = where !== root;
  root = where;
  drives = now;
  if (moved || old) { if (moved) only = ''; load(moved); } else { draw(); if (tab === 'copies') copies.show(root, drives, text, only); }
}
export function look(want) {
  if (want.trim() === text) return;
  text = want.trim();
  if (!$('files').hidden) load();
}

async function load(moved) {
  const mine = ++asked;
  old = false;
  if (!moved || !data) draw();
  // Another drive's numbers may stay for a blink, which is calmer than an
  // empty page, but no longer than that.
  else setTimeout(() => { if (mine === asked && waiting) { data = null; draw(); } }, 200);
  waiting = true;
  try {
    const got = await call('files', { root, text, only });
    if (mine !== asked) return;
    waiting = false;
    data = got;
    draw(true);
    if (tab === 'copies') copies.show(root, drives, text, only);
  } catch (e) { app.say(String(e)); }
}

function draw(top) {
  if ($('files').hidden) return;
  const keep = top ? 0 : document.querySelector('#top .scroll')?.scrollTop || 0;
  const left = document.querySelector('#types .scroll')?.scrollTop || 0;
  const focus = document.activeElement?.dataset?.key;
  drawTypes();
  drawTop();
  const [a, b] = [document.querySelector('#top .scroll'), document.querySelector('#types .scroll')];
  if (a) a.scrollTop = keep;
  if (b) b.scrollTop = left;
  if (focus) $('files').querySelector(`[data-key="${CSS.escape(focus)}"]`)?.focus({ preventScroll: true });
}

function blank(where, title, words) {
  where.className = 'panel blank';
  where.replaceChildren(el('h1', {}, title), el('p', {}, words));
}

function choose(what) {
  only = only === what ? '' : what;
  load();
}
// What the user picked, in the middle of a sentence.
const named = (what) => (what === '.' ? 'files without an ending' : what.startsWith('.') ? `${what} files` : what === 'Everything else' ? 'other files' : what.toLowerCase().replace(/^ai /, 'AI '));

const here = () => drives.filter((d) => !root || d.root === root);
const unscanned = () => here().every((d) => !d.scannedAt);

// ---- types ----

function drawTypes() {
  const box = $('types');
  if (unscanned()) {
    return here().some((d) => d.work !== 'idle') ? blank(box, 'Waiting for the scan', 'The biggest files show up here when it finishes.')
      : blank(box, root ? `${root.slice(0, 2)} has not been scanned yet` : 'Nothing has been scanned yet', 'Scan first, then the biggest files show up here.');
  }
  if (!data) return blank(box, 'Sorting files by type', 'This takes a moment.');
  const kinds = data.kinds.filter((k) => k.bytes > 0);
  const all = kinds.reduce((n, k) => n + k.bytes, 0);
  const list = kinds.slice().sort((a, b) => b.bytes - a.bytes);
  const most = Math.max(1, ...list.map((k) => k.bytes));
  box.className = 'panel';
  box.replaceChildren(
    el('header', {},
      el('strong', {}, size(all)), el('span', {}, text ? `in files that match "${text}"` : `in files of 1 MB or more${root ? ` on drive ${root[0]}` : ''}`),
      split(list.map((k) => ({ k: colour(k.name), name: k.name, bytes: k.bytes, dim: only && !holds(k), go: () => choose(k.name) })), { near: () => box })),
    el('div', { className: 'scroll' },
      ...list.flatMap((k) => [type(k, most), ...(open.has(k.name) ? k.ends.map((e) => ending(k, e, most)) : [])]),
      text ? null : el('p', { className: 'foot' }, `${size(data.small)} more is in files under 1 MB.`)));
}
const holds = (k) => only === k.name || k.ends.some((e) => `.${e[0]}` === only);

function type(k, most) {
  const b = key(el('button', { className: `type k${colour(k.name)}`, onclick: () => choose(k.name) },
    el('i', {}), el('b', {}, k.name), el('small', {}, plural(k.count, 'file')), el('span', { className: 'size' }, size(k.bytes)),
    el('span', { className: 'share' }, el('i', { style: { width: `${(k.bytes / most) * 100}%` } }))), `type ${k.name}`);
  b.dataset.part = k.name;
  b.setAttribute('aria-pressed', String(only === k.name));
  const t = key(el('button', { className: `icon turn${open.has(k.name) ? ' on' : ''}`, title: 'Show endings', ariaLabel: `Endings of ${k.name}`, onclick: () => { open.has(k.name) ? open.delete(k.name) : open.add(k.name); draw(); } }, icon('more')), `turn ${k.name}`);
  t.setAttribute('aria-expanded', String(open.has(k.name)));
  return el('div', { className: 'type-row' }, t, b);
}
function ending(k, [end, bytes, count], most) {
  const name = end ? `.${end}` : 'No ending';
  const b = key(el('button', { className: `type end k${colour(k.name)}`, onclick: () => choose(end ? name : '.') },
    el('i', {}), el('b', {}, name), el('small', {}, plural(count, 'file')), el('span', { className: 'size' }, size(bytes)),
    el('span', { className: 'share' }, el('i', { style: { width: `${(bytes / most) * 100}%` } }))), `end ${name}`);
  b.setAttribute('aria-pressed', String(only === (end ? name : '.')));
  return el('div', { className: 'type-row' }, el('span', {}), b);
}

// ---- files ----

function drawTop() {
  const box = $('top');
  if (!data || unscanned()) return blank(box, '', '');
  const tabs = el('div', { className: 'kinds', role: 'group' }, ...[['big', 'Biggest files'], ['copies', 'Copies']].map(([id, name]) => {
    const b = key(el('button', { onclick: () => { if (tab === id) return; tab = id; draw(true); if (id === 'copies') copies.show(root, drives, text, only); } }, name), `tab ${id}`);
    b.setAttribute('aria-pressed', String(tab === id));
    return b;
  }));
  box.className = 'panel';
  if (tab === 'copies') return copies.draw(box, tabs);
  const most = Math.max(1, ...data.rows.map((r) => r.bytes));
  box.replaceChildren(
    el('header', {},
      el('strong', {}, size(data.bytes)), el('span', {}, `in ${plural(data.count, 'file')}${only ? `, ${named(only)} only` : ''}`),
      el('div', { className: 'row-of' }, tabs, only ? key(el('button', { className: 'pill', onclick: () => choose(only) }, 'Show all types'), 'all types') : null,
        data.rows.length ? key(el('button', { className: 'icon', title: 'Save this list as a spreadsheet', ariaLabel: 'Save this list as a spreadsheet', onclick: save }, icon('down')), 'save') : null)),
    el('div', { className: 'scroll' },
      ...data.rows.map((r) => row(r, most)),
      !data.rows.length ? el('div', { className: 'empty' }, text ? 'No file of 1 MB or more matches that. Use * for anything, as in *.mp4.' : 'No big files here.') : null,
      data.count > data.rows.length ? el('p', { className: 'foot' }, `Showing the biggest ${data.rows.length} of ${plural(data.count, 'file')}.`) : null));
}

function row(r, most) {
  return el('div', { className: `change k${colour(r.kind)}` },
    face(r.app || { name: leaf(r.path), icons: [] }),
    key(el('button', { className: 'to', title: `${r.path}\nClick to see it on the map`, onclick: () => app.openInMap(upOf(r.path), r.path) },
      el('b', {}, leaf(r.path), r.app ? el('i', {}, r.app.name) : null), el('small', { className: 'where' }, upOf(r.path))), `file ${r.path}`),
    el('span', { className: 'size' }, size(r.bytes), r.modified > 0 ? el('small', { title: 'Last changed' }, day(r.modified)) : null),
    el('button', { className: 'icon reveal', title: 'Show in File Explorer', ariaLabel: `Show ${leaf(r.path)} in File Explorer`, onclick: () => app.reveal(r) }, icon('open')),
    el('span', { className: 'share', title: r.kind }, el('i', { style: { width: `${(r.bytes / most) * 100}%` } })));
}

async function save() {
  try {
    const at = await saveTable('biggest files', ['Path', 'Type', 'Bytes', 'Size', 'App', 'Last changed'],
      data.rows.map((r) => [r.path, r.kind, r.bytes, size(r.bytes), r.app?.name || '', r.modified > 0 ? new Date(r.modified * 1000).toISOString().slice(0, 10) : '']));
    app.say(`Saved as ${at}`);
  } catch (e) { app.say(String(e)); }
}
