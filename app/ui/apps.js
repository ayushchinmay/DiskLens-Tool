// The Apps view: every app on the left, and every folder the chosen one uses
// on the right. It changes nothing on a drive.
import { face } from './faces.js';
import { ago, call, $, el, icon, plural, size, rootOf, ask, key, leaf, percent, placeOf, span, split, tip, moveTip, hideTip, words } from './kit.js';

// Same colours as on the Free up space page.
const ROLES = [
  { key: 'program', name: 'The app itself', k: 3, advice: 'Put there by its installer. Uninstall the app rather than deleting these.' },
  { key: 'data', name: 'Settings and data', k: 6, advice: 'Settings, sign-ins, downloads and caches. Deleting these by hand can reset the app.' },
  { key: 'elsewhere', name: 'On your drives', k: 1, advice: 'Folders outside the usual places. Look inside before you decide anything.' },
  { key: 'yours', name: 'Your files and saves', k: 4, advice: 'Your work or saved games. Uninstalling usually leaves these behind.' },
];
const KINDS = [
  { key: '', name: 'All' }, { key: 'app', name: 'Apps' }, { key: 'game', name: 'Games' }, { key: 'tool', name: 'Tools' },
  { key: 'windows', name: 'Windows' }, { key: 'unknown', name: 'No app found' },
];
const SMALL = 10 * 2 ** 20;

let app;                   // what main.js lends us
let root = '';             // '' is every drive
let drives = [];
let data = null;
let old = true;            // the list no longer matches the drives
let loading = false;
let loadedAt = 0;
let kind = '';
let wanted = '';           // search text
let all = false;           // small ones too
let chosen = '';           // name of the app on the right
let now = null;            // that app, with only what is on the chosen drive
const open = new Set();    // places shown in full, by path
const inner = new Map();   // what is in them, once asked for

const total = (list) => list.reduce((n, i) => n + i.bytes, 0);

export function begin(given) {
  app = given;
  // Something may have been uninstalled while the window was behind others.
  addEventListener('focus', () => { if (!$('apps').hidden) renew(5); });
}
function renew(seconds) {
  if (!loading && !$('ask').open && (old || Date.now() - loadedAt > seconds * 1000)) load();
}
export function stale() { old = true; }

export function show(where, now) {
  const moved = where !== root;
  root = where;
  drives = now;
  draw(moved);
  renew(60);
}

export function look(text) {
  if (text.trim().toLowerCase() === wanted) return;
  wanted = text.trim().toLowerCase();
  draw(true);
}

async function load() {
  loading = true;
  old = false;
  try { data = await call('apps'); inner.clear(); } catch (e) { app.say(String(e)); }
  loading = false;
  loadedAt = Date.now();
  draw();
  // A scan finished while this was being worked out.
  if (old && !$('apps').hidden) load();
}

function draw(top = false) {
  if ($('apps').hidden) return;
  const was = $('one').dataset.name;
  // In a very short window the whole panel scrolls, not just its list.
  const both = ['#who', '#one'].map((s) => [$(s.slice(1)), document.querySelector(`${s} .scroll`)]);
  const keep = both.map((p) => p.map((e) => e?.scrollTop || 0));
  const focus = document.activeElement?.dataset?.key;
  drawOne(drawWho());
  for (const path of open) fetchInner(path);
  const stay = [!top, was === $('one').dataset.name];
  ['#who', '#one'].forEach((s, n) => [$(s.slice(1)), document.querySelector(`${s} .scroll`)].forEach((e, m) => { if (e) e.scrollTop = stay[n] ? keep[n][m] : 0; }));
  if (focus) $('apps').querySelector(`[data-key="${CSS.escape(focus)}"]`)?.focus({ preventScroll: true });
}

function blank(where, title, text) {
  where.className = 'panel blank';
  where.dataset.name = '';
  where.replaceChildren(el('h1', {}, title), el('p', {}, text));
}

// ---- every app ----

/// The apps with something on the chosen drive, counting only what is there.
function here() {
  const list = data.apps.map((a) => {
    const spots = root ? a.spots.filter((s) => rootOf(s.path) === root) : a.spots;
    return { ...a, spots, bytes: total(spots) };
  });
  return list.filter((a) => a.spots.length).sort((a, b) => b.bytes - a.bytes);
}
const matches = (a) => !wanted || [a.name, a.maker, ...a.parts, ...a.spots.map((s) => s.path)].some((t) => t.toLowerCase().includes(wanted));

const bar = (spots, near) => split(ROLES.map((r) => ({
  k: r.k, name: r.name, bytes: total(spots.filter((s) => s.role === r.key)),
  go: near && (() => $('one').querySelector(`[data-part="${r.name}"]`)?.scrollIntoView({ block: 'start', behavior: 'smooth' })),
})), { near });

function drawWho() {
  const box = $('who');
  if (!data) { blank(box, 'Sorting folders into apps', 'This takes a moment.'); return null; }
  const mine = drives.filter((d) => !root || d.root === root);
  if (mine.every((d) => !d.scannedAt)) {
    const busy = mine.some((d) => d.work !== 'idle');
    blank(box, busy ? 'Waiting for the scan' : root ? `${root.slice(0, 2)} has not been scanned yet` : 'Nothing has been scanned yet', busy ? 'Your apps will show up here when it finishes.' : 'Scan first, then DiskLens Tool can tell you which app uses what.');
    return null;
  }
  const every = here();
  const fit = every.filter(matches);
  const list = fit.filter((a) => !kind || a.kind === kind);
  const big = all || wanted ? list : list.filter((a) => a.bytes >= SMALL);
  const some = big.length ? big : list;
  const one = list.find((a) => a.name === chosen) || some[0];
  const whole = data.drives.filter((d) => (!root || d.root === root) && d.bytes != null).reduce((n, d) => n + d.bytes, 0);
  const most = Math.max(1, ...list.map((a) => a.bytes));
  const scrolled = [];
  for (const a of some) scrolled.push(who(a, most, a === one));
  if (list.length > some.length) {
    const rest = list.length - some.length;
    scrolled.push(key(el('button', { className: 'pill more', onclick: () => { all = true; draw(); } }, `Show ${rest} more under 10 MB`), 'more'));
  }
  if (!list.length) scrolled.push(el('div', { className: 'empty' }, wanted ? 'No app matches that.' : 'Nothing here.'));
  const sorted = data.answers.length;
  box.className = 'panel';
  box.replaceChildren(
    el('header', {},
      el('strong', {}, size(total(list))), el('span', {}, `of the ${size(whole)} in use${root ? ` on drive ${root[0]}` : ''}`, kind || wanted ? '' : '. The rest is mostly your own files.'),
      el('div', { className: 'kinds', role: 'group', ariaLabel: 'Show' }, ...KINDS.map((k) => {
        const of = fit.filter((a) => !k.key || a.kind === k.key);
        if (!of.length && k.key !== kind && k.key) return null;
        const b = key(el('button', { onclick: () => { kind = k.key; all = false; draw(true); } }, k.name, el('b', {}, size(total(of)))), `kind ${k.key}`);
        b.setAttribute('aria-pressed', String(kind === k.key));
        return b;
      })),
      el('div', { className: 'key' }, ...ROLES.map((r) => el('span', { className: `k${r.k}` }, el('i', {}), r.name)))),
    el('div', { className: 'scroll' }, ...scrolled),
    ...(sorted ? [el('footer', {}, el('span', {}, `You sorted ${plural(sorted, 'folder')} yourself.`), key(el('button', { className: 'pill', onclick: askAnswers }, 'Change'), 'sorted'))] : []));
  return one;
}

function who(a, most, on) {
  const b = key(el('button', { className: 'app', title: a.name, onclick: () => choose(a) },
    face(a), el('b', {}, a.name), el('span', { className: 'size' }, size(a.bytes)),
    el('small', {}, a.spots.length === 1 ? placeOf(a.spots[0].path) : `${a.spots.length} places`),
    el('span', { className: 'share' }, el('span', { style: { width: `${(a.bytes / most) * 100}%` } }, bar(a.spots)))), `app ${a.name}`);
  b.setAttribute('aria-current', String(on));
  b.addEventListener('keydown', (e) => {
    const next = { ArrowDown: b.nextElementSibling, ArrowUp: b.previousElementSibling }[e.key];
    if (!next?.classList.contains('app')) return;
    e.preventDefault();
    next.focus();
    next.click();
  });
  return b;
}
function choose(a) {
  chosen = a.name;
  for (const b of $('who').querySelectorAll('.app')) b.setAttribute('aria-current', String(b.dataset.key === `app ${a.name}`));
  drawOne(a);
  $('one').scrollTop = 0;
}

// ---- one app ----

const years = (s) => (s.modified > 0 ? (Date.now() / 1000 - s.modified) / 86400 : 0);

function about(a) {
  if (a.kind === 'unknown') {
    const saves = a.spots.every((s) => s.role === 'yours');
    const quiet = Math.min(...a.spots.map(years));
    return [saves ? 'The game itself isn\'t installed, only its saves are left.'
      : 'Nothing installed matches this. It may be left over from something you removed, or belong to a program that never told Windows it was there.',
    quiet > 180 ? ` Nothing in it has changed for ${span(Math.floor(quiet))}.` : '', saves ? '' : ' Look inside before you delete it.'].join('');
  }
  if (a.kind === 'tool') return 'Not in Windows\' list of installed apps, which is normal for developer tools.';
  if (a.kind === 'windows') return 'Windows looks after this itself. Leave it alone.';
  const quiet = Math.min(...a.spots.map((s) => years(s) || 0));
  return quiet > 180 ? `Nothing in its folders has changed for ${span(Math.floor(quiet))}.` : '';
}

function drawOne(a) {
  const box = $('one');
  now = a;
  hideTip();
  if (!a) return blank(box, data ? 'Pick an app' : '', data ? 'Its folders show up here.' : '');
  const inside = a.parts.filter((p) => p !== a.name).sort();
  const clear = a.spots.reduce((n, s) => n + s.clear, 0);
  const where = [...new Set(a.spots.filter((s) => s.clear).map((s) => rootOf(s.path)))];
  const go = (text, name, title, run) => key(el('button', { className: 'pill', title, onclick: () => run().catch((e) => app.say(String(e))) }, text), name);
  const remove = a.steamId ? go('Open in Steam', 'remove', '', () => call('open_steam', { id: a.steamId }))
    : a.kind === 'app' ? go('Uninstall in Windows', 'remove', 'Opens Windows\' own list of apps. DiskLens Tool never uninstalls anything itself.', () => call('open_windows', { page: 'apps' })) : null;
  const note = about(a);
  const picture = links(a);
  box.className = 'panel';
  box.dataset.name = a.name;
  box.replaceChildren(
    el('header', {},
      el('div', { className: 'title' }, face(a, true), el('div', {}, el('h1', {}, a.name), a.maker && a.maker !== a.name ? el('small', {}, a.maker) : null), remove),
      el('strong', {}, size(a.bytes)), el('span', {}, `in ${plural(a.spots.length, 'place')}${root ? ` on drive ${root[0]}` : ''}`),
      bar(a.spots, () => box),
      note ? el('p', {}, note) : null,
      inside.length > 1 ? el('details', { className: 'parts' }, el('summary', {}, `Covers ${plural(inside.length, 'installed item')}`), el('p', {}, `${words(inside)}.`)) : null),
    el('div', { className: 'scroll' },
      clear >= SMALL ? el('div', { className: 'outcome clear' }, el('span', {}, el('b', {}, size(clear)), ' of this is safe to clear.'),
        key(el('button', { className: 'pill', onclick: () => app.openSpace(where.length === 1 ? where[0] : '') }, 'Free up space'), 'clear')) : null,
      picture,
      // The biggest group first, since that's where the space went.
      ...ROLES.map((r) => [r, a.spots.filter((s) => s.role === r.key)]).sort((x, y) => total(y[1]) - total(x[1])).map(([r, spots]) => role(r, a, spots))));
}

/// Draws the right side again, and nothing moves.
function again() {
  const box = $('one');
  const at = [box.scrollTop, box.querySelector('.scroll')?.scrollTop || 0];
  const focus = document.activeElement?.dataset?.key;
  drawOne(now);
  box.scrollTop = at[0];
  const list = box.querySelector('.scroll');
  if (list) list.scrollTop = at[1];
  if (focus) box.querySelector(`[data-key="${CSS.escape(focus)}"]`)?.focus({ preventScroll: true });
}

// ---- the picture: the app, its biggest places, and the biggest things there ----

const LINES = 7;           // how many lines high it may get
const LINE = 32;
const SVG = 'http://www.w3.org/2000/svg';

function links(a) {
  const list = a.spots.slice().sort((x, y) => y.bytes - x.bytes);
  const whole = Math.max(1, a.bytes);
  const most = Math.min(list.length, list.length > 5 ? 4 : 5);
  const main = list.slice(0, most).filter((s, n) => !n || s.bytes > whole / 50).map((s) => ({ s, bytes: s.bytes, k: ROLES.find((r) => r.key === s.role).k, kids: [] }));
  const rest = list.slice(main.length);
  // The biggest things first, as long as there is room.
  let room = LINES - main.length - (rest.length ? 1 : 0);
  const kids = main.flatMap((m) => m.s.inside.map((i) => ({ m, ...i }))).filter((i) => i.bytes > whole / 30).sort((x, y) => y.bytes - x.bytes);
  for (const i of kids) {
    if (i.m.kids.length && room-- <= 0) continue;
    i.m.kids.push(i);
  }
  // One thing by itself says no more than the line above it.
  if (main.length + kids.length + rest.length < 3) return null;
  if (rest.length) main.push({ bytes: total(rest), k: 0, kids: [], name: plural(rest.length, 'smaller place') });

  const names = main.map((m) => m.s && leaf(m.s.path).toLowerCase());
  const label = (m) => {
    const own = leaf(m.s.path);
    const same = names.filter((n) => n === own.toLowerCase()).length > 1 || [a.name, a.maker].some((n) => n.toLowerCase() === own.toLowerCase());
    const place = placeOf(m.s.path);
    return same && !place.endsWith(' drive') ? place : own;
  };
  const high = main.reduce((n, m) => n + Math.max(1, m.kids.length), 0) * LINE;
  const box = el('div', { className: 'links', role: 'group', ariaLabel: 'Where its space goes' });
  const [left, right] = [drawing(high), drawing(high)];
  const scale = (high * 0.86) / whole;
  let from = high * 0.07;
  add(left, 'rect', { x: 0, y: from, width: 6, height: high * 0.86, rx: 3, class: 'trunk' });
  const nodes = [];
  let row = 1;
  for (const m of main) {
    const lines = Math.max(1, m.kids.length);
    const top = (row - 1) * LINE;
    const thick = m.bytes * scale;
    const lit = [band(left, [6, from, thick], [100, top + 3 + (lines * LINE - 6) / 2, Math.min(thick, lines * LINE - 6)], m.k)];
    from += thick;
    const held = m.kids.reduce((n, i) => n + i.bytes, 0);
    const space = lines * LINE - 10;
    let at = top + 5;
    m.kids.forEach((i, n) => {
      const part = (i.bytes / Math.max(held, m.bytes * 0.6)) * space;
      lit.push(band(right, [0, at, part], [100, top + n * LINE + LINE / 2, Math.min(part, LINE - 10)], m.k));
      at += part;
      nodes.push(node(a, m, i.name, i.bytes, `${row + n}`, 'small', lit, leaf(m.s.path)));
    });
    nodes.push(node(a, m, m.name || label(m), m.bytes, `${row} / span ${lines}`, 'place', lit, m.s?.path || ''));
    row += lines;
  }
  box.style.setProperty('--lines', row - 1);
  box.append(left, right, ...nodes);
  return box;
}

function node(a, m, name, bytes, rows, look, lit, where) {
  const b = el(m.s ? 'button' : 'div', { className: `node ${look} k${m.k}`, style: { 'grid-row': rows } }, el('b', {}, name), el('span', { className: 'size' }, size(bytes)));
  if (m.s) b.onclick = () => { hideTip(); unfold(m.s.path, true); };
  b.onmouseenter = () => lit.forEach((l) => l.classList.add('lit'));
  b.onmouseleave = () => { lit.forEach((l) => l.classList.remove('lit')); hideTip(); };
  b.onmousemove = (e) => ($('tip').hidden ? tip(e, el('b', {}, name), el('span', {}, `${size(bytes)}, ${percent(bytes, a.bytes)}`), where ? el('span', {}, look === 'small' ? `In ${where}` : where) : null) : moveTip(e));
  return b;
}

const add = (to, tag, set) => { const n = document.createElementNS(SVG, tag); for (const k in set) n.setAttribute(k, set[k]); to.append(n); return n; };
function drawing(high) {
  const s = document.createElementNS(SVG, 'svg');
  s.setAttribute('viewBox', `0 0 100 ${high}`);
  s.setAttribute('preserveAspectRatio', 'none');
  s.setAttribute('aria-hidden', 'true');
  return s;
}
/// A ribbon from one side to the other: `[x, top, thickness]`, and for the far
/// end `[x, middle, thickness]`.
function band(to, [x, y, h], [x2, mid, h2], k) {
  const [a, b] = [Math.max(1.5, h), Math.max(1.5, h2)];
  const [t, m] = [mid - b / 2, (x + x2) / 2];
  return add(to, 'path', { class: `k${k}`, d: `M${x} ${y}C${m} ${y} ${m} ${t} ${x2} ${t}V${t + b}C${m} ${t + b} ${m} ${y + a} ${x} ${y + a}Z` });
}

// ---- its places ----

function role(r, a, spots) {
  if (!spots.length) return null;
  const list = spots.slice().sort((x, y) => y.bytes - x.bytes);
  const box = el('section', { className: `k${r.k}` },
    el('div', { className: 'role' }, el('i', {}), el('b', {}, r.name), el('span', { className: 'size' }, size(total(list))),
      a.kind === 'unknown' || a.kind === 'windows' ? null : el('small', {}, r.advice)),
    ...list.map((s) => spot(s, a)));
  box.dataset.part = r.name;
  return box;
}

/// Shows or hides what is in a place.
async function unfold(path, show = !open.has(path)) {
  show ? open.add(path) : open.delete(path);
  again();
  if (!show) return;
  // Scrolling waits for it, or drawing again would stop it halfway.
  await fetchInner(path);
  const row = $('one').querySelector(`[data-key="${CSS.escape(`spot ${path}`)}"]`);
  row?.closest('.spot').scrollIntoView({ block: 'nearest', behavior: 'smooth' });
}
async function fetchInner(path) {
  if (!open.has(path) || inner.has(path) || !now?.spots.some((s) => s.path === path)) return;
  inner.set(path, null);
  try { inner.set(path, await call('folder', { path })); } catch (e) { inner.set(path, { items: [], problem: String(e) }); }
  if (!$('apps').hidden && now?.spots.some((s) => s.path === path)) again();
}

function spot(s, a) {
  const name = leaf(s.path);
  const shown = open.has(s.path);
  const tags = [];
  if (s.clear >= SMALL) tags.push(el('em', { className: 'safe' }, `${size(s.clear)} is safe to clear`));
  if (s.how === 'you') tags.push(el('em', {}, 'Sorted by you'));
  if (s.how === 'name') tags.push(el('em', { className: 'care', title: 'Nothing recorded this folder, but it has the same name as the app.' }, icon('warn'), 'Matched by name only'));
  if (years(s) > 365) tags.push(el('em', {}, `Unchanged for ${span(Math.floor(years(s)))}`));
  const unsure = ['name', 'none', 'you'].includes(s.how);
  const fix = (look) => (a.kind === 'windows' ? null : key(el('button', { className: look, onclick: () => askWhose(s, a) }, a.kind === 'unknown' ? 'I know whose this is' : 'Wrong app?'), `whose ${s.path}`));
  return el('div', { className: 'spot' },
    key(el('button', { className: 'item', title: s.path, ariaExpanded: String(shown), onclick: () => unfold(s.path) },
      el('span', { className: 'label' }, el('b', {}, el('span', { title: name }, name), el('i', {}, placeOf(s.path))), el('small', { className: 'path' }, s.path)),
      el('span', { className: 'size' }, size(s.bytes)), icon('more')), `spot ${s.path}`),
    tags.length || (unsure && !shown) ? el('span', { className: 'tags' }, ...tags, unsure && !shown ? fix('whose') : null) : null,
    shown ? el('div', { className: 'about' },
      el('p', {}, [s.tip, `${plural(s.files, 'file')}${s.modified > 0 ? `, last changed ${ago(s.modified)}` : ''}.`].filter(Boolean).join(' ')),
      contents(s),
      el('div', { className: 'buttons' },
        key(el('button', { className: 'pill', onclick: () => app.openInMap(s.path) }, 'See it on the map'), `map ${s.path}`),
        key(el('button', { className: 'pill', onclick: () => app.reveal(s) }, 'Show in File Explorer'), `reveal ${s.path}`),
        fix('pill'))) : null);
}

const FEW = 8;
function contents(s) {
  const f = inner.get(s.path);
  if (!f) return el('p', { className: 'quiet' }, 'Looking inside');
  if (f.problem) return el('p', { className: 'quiet' }, f.problem);
  const list = f.items.filter((i) => i.bytes > 0);
  if (!list.length) return null;
  const rest = list.length - FEW + f.moreCount;
  return el('ul', {}, ...list.slice(0, FEW).map((i) => el('li', { title: i.path }, el('span', {}, i.name), el('span', { className: 'size' }, size(i.bytes)),
    el('i', { style: { width: `${Math.min(100, (i.bytes / Math.max(1, s.bytes)) * 100)}%` } }))),
  rest > 0 ? el('li', { className: 'quiet' }, `and ${plural(rest, 'smaller thing')}`) : null);
}

// ---- putting mistakes right ----

async function answer(path, name) {
  app.say('');
  try { await call('answer', { path, app: name }); } catch (e) { app.say(String(e)); }
  await app.recount();
}

async function askWhose(s, a) {
  const names = data.apps.filter((x) => x.kind !== 'windows' && x.name !== a.name).map((x) => x.name).sort();
  const box = el('input', { type: 'text', className: 'field', placeholder: 'App name', ariaLabel: 'App name', maxLength: 80, spellcheck: false });
  box.setAttribute('list', 'app-names');
  const save = () => $('ask').querySelector('.main');
  box.oninput = () => { save().disabled = !box.value.trim(); };
  box.onkeydown = (e) => { if (e.key === 'Enter' && box.value.trim()) { e.preventDefault(); save().click(); } };
  const asked = ask('Whose folder is this?', [
    el('p', { className: 'path' }, s.path),
    box, el('datalist', { id: 'app-names' }, ...names.map((n) => el('option', { value: n }))),
    el('p', {}, 'This only changes how DiskLens Tool lists it. Nothing is moved.'),
  ], [{ text: 'Not an app\'s folder', say: 'none', look: 'left' }, { text: 'Cancel', say: '' }, { text: 'Save', say: 'save', look: 'main' }]);
  save().disabled = true;
  box.focus();
  const said = await asked;
  if (!said) return;
  const name = said === 'save' ? box.value.trim() : '';
  // Use the name as the list spells it.
  const same = name && data.apps.find((x) => x.name.toLowerCase() === name.toLowerCase());
  if (name) { chosen = same?.name || name; kind = ''; }
  await answer(s.path, same?.name || name);
}

async function askAnswers() {
  const undo = new Set();
  const rows = data.answers.map(([path, name]) => {
    const box = el('input', { type: 'checkbox', checked: true });
    box.onchange = () => { box.checked ? undo.delete(path) : undo.add(path); };
    return el('label', { className: 'line' }, box, el('span', { title: path }, el('b', {}, name || 'Not an app\'s folder'), el('small', {}, path)));
  });
  const said = await ask('Folders you sorted', [
    el('p', {}, 'Untick one to let DiskLens Tool decide again.'), el('div', { className: 'lines tall' }, ...rows),
  ], [{ text: 'Cancel', say: '', first: true }, { text: 'Save', say: 'save', look: 'main' }]);
  if (!said || !undo.size) return;
  for (const path of undo) await call('answer', { path, app: null }).catch((e) => app.say(String(e)));
  await app.recount();
}
