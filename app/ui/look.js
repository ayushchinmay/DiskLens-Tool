// The Map page: the map on the left, and on the right the same folders as a
// list that unfolds, with more about whatever is selected.
import { face } from './faces.js';
import * as map from './map.js';
import * as settings from './settings.js';
import { call, $, el, icon, key, plural, size, percent, rootOf, since, tip, moveTip, hideTip, menu, saveTable } from './kit.js';

const COLOURS = 8;
const SIDE = 'side width';
// How long ago: what the key says, and what a row has room for.
const AGES = [['Past week', 'Week'], ['Past month', 'Month'], ['Past 6 months', '6 mo'], ['Past 2 years', '2 yrs'], ['Older', 'Older']];

let app;                   // what main.js lends us
let path = '';             // '' is all drives
let view = null;           // what the map and list are showing
let found = null;          // search results, when searching
let drives = [];
let picked = null;         // the selected item
let pointed = null;
let places = new Map();    // every item on the map and in the list, by path
const open = new Set();    // folders unfolded in the list
const given = new Map();   // colours, by the folder they were given in
const known = new Map();   // what the app says about a path
let as = 'blocks';         // or 'rings'
let ages = false;          // coloured by age

export const parentOf = (p) => {
  if (p.length <= 3) return '';
  const up = p.slice(0, p.lastIndexOf('\\'));
  return up.length < 3 ? up + '\\' : up;
};
const nameOf = (p) => (p ? p.split('\\').filter(Boolean).at(-1) : 'All drives');

export function begin(lent) {
  app = lent;
  map.begin({
    hover: (n, e) => { light(n); if (n) return about(n, e); round++; hideTip(); },
    pick: (n) => pick(n),
    open: enter,
    menu: options,
    up: () => path && app.go(parentOf(path), path),
  });
  $('map').addEventListener('keydown', onKey);
  for (const s of ['blocks', 'rings']) $(`as-${s}`).onclick = () => settings.set({ map: s });
  $('by-age').onclick = () => settings.set({ ages: !ages });
  $('ages').replaceChildren(el('b', {}, 'Added or changed'), ...AGES.map(([text], n) => el('span', { className: `a${n + 1}` }, el('i', {}), text)));
  settings.follow((s) => {
    const [was, turned] = [as, !!s.ages !== ages];
    as = s.map === 'rings' ? 'rings' : 'blocks';
    ages = !!s.ages;
    map.style(s);
    $('by-age').setAttribute('aria-pressed', String(ages));
    for (const b of ['blocks', 'rings']) $(`as-${b}`).setAttribute('aria-pressed', String(as === b));
    if (!view || $('looking').hidden) return;
    drawMap();
    if (turned) { drawList(); drawCard(); }
    if (was !== as || turned) map.zoom(null, null);
  });
  $('save').onclick = save;
  $('up').onclick = () => path && app.go(parentOf(path), path);
  $('side').addEventListener('keydown', (e) => {
    if (e.key !== 'Escape' || !picked) return;
    e.stopPropagation();
    const row = rowOf(picked);
    pick(null);
    row?.focus({ preventScroll: true });
  });
  divider();
  new ResizeObserver(() => { if (view && !$('looking').hidden && !$('map').classList.contains('blank')) map.redraw(); }).observe($('map'));
}
export function stale() { known.clear(); }

// ---- new things to show ----

/// Shows a folder, or search results. `choose` is a path to select in it.
export function show(next, { choose, arrive } = {}) {
  const [from, was] = [path, picked?.path];
  const moved = next.path !== path || !!next.found !== !!found;
  const block = arrive && !next.found ? map.placeOn(places.get(next.path)) : null;
  ({ path, view, found, drives } = next);
  paint();
  places = new Map();
  const walk = (list, up, k, depth) => {
    for (const i of list) {
      if (up) { i.up = up; i.path = `${up.path.replace(/\\$/, '')}\\${i.name}`; i.kind = i.file ? 'file' : 'folder'; }
      i.k = up ? k : colourOf(i);
      i.level = depth;
      if (!places.has(i.path)) places.set(i.path, i);
      if (i.inside) walk(i.inside, i, i.k, depth + 1);
    }
  };
  walk(items(), null, 0, 1);
  if (moved) open.clear();
  picked = places.get(choose ?? (moved ? '' : was)) || null;
  pointed = null;
  if (picked) unfold(picked);
  drawCrumbs();
  drawMap();
  drawList();
  drawCard();
  if (moved) $('list').scrollTop = 0;
  if (picked && choose) rowOf(picked)?.scrollIntoView({ block: 'nearest' });
  if (!arrive || view?.live) return;
  // Going in grows out of the folder's block. Going up shrinks back into it.
  const back = from && from !== path && (!path || from.startsWith(path)) ? [...places.values()].find((i) => from === i.path || from.startsWith(`${i.path.replace(/\\$/, '')}\\`)) : null;
  map.zoom(block, block ? null : map.placeOn(back));
}

/// Folders of a first scan that is still going. Search results never are.
const live = () => !found && !!view?.live;
const items = () => (found ? found.items : view?.items) || [];
const whole = () => (found ? 0 : view?.bytes || 0);

// The eight biggest things in a folder each get a colour and keep it while the
// app is open, even if sizes change. Everything smaller is neutral.
function paint() {
  if (found || !view) return;
  if (!given.has(path)) given.set(path, new Map());
  const has = given.get(path);
  const top = view.items.filter((i) => i.bytes > 0 && i.kind !== 'link').slice(0, COLOURS).map((i) => i.path);
  for (const p of [...has.keys()]) if (!top.includes(p)) has.delete(p);
  for (const p of top) {
    if (has.has(p)) continue;
    const used = new Set(has.values());
    let n = 1;
    while (used.has(n)) n++;
    has.set(p, n);
  }
}
function colourOf(item) {
  // Search results come from everywhere, so they wear their drive's colour.
  if (item.kind === 'drive' || found) return app.driveColour(rootOf(item.path));
  return given.get(path)?.get(item.path) || 0;
}

// ---- where you are ----

function drawCrumbs() {
  const parts = [el('button', { onclick: () => app.go('') }, 'All drives')];
  if (path) {
    let p = rootOf(path);
    const add = (text, to) => parts.push(el('i', {}, '›'), el('button', { title: to, onclick: () => app.go(to) }, text));
    add(p.slice(0, 2), p);
    for (const s of path.slice(3).split('\\').filter(Boolean)) {
      p = p.endsWith('\\') ? p + s : `${p}\\${s}`;
      add(s, p);
    }
  }
  $('crumbs').replaceChildren(...(found ? [el('b', {}, 'Search results')] : parts));
  $('up').disabled = !path || !!found;
}

// ---- the map ----

// A first scan only knows sizes until it is done.
const byAge = () => ages && !live();

function blank(title, text) {
  $('ages').hidden = true;
  const m = $('map');
  m.className = 'blank';
  m.replaceChildren(el('h1', {}, title), el('p', {}, text));
}

function drawMap() {
  const list = items();
  const waiting = path && drives.find((d) => d.root === rootOf(path) && !d.scannedAt);
  if (!found && waiting && !list.some((i) => i.bytes > 0)) {
    const [d, on] = [waiting, waiting.root.slice(0, 2)];
    if (d.work === 'scanning') return blank(`Scanning ${on}`, 'Folders will appear here as they are found.');
    if (d.work === 'waiting') return blank(`${on} is waiting to start`, 'Windows may be asking for your permission, or another drive on the same disk goes first.');
    if (d.work === 'loading') return blank('Loading the last scan', '');
    return blank(`${on} has not been scanned yet`, 'Scanning only looks. Nothing on the drive is changed or deleted.');
  }
  const all = list.filter((i) => i.bytes > 0);
  if (!found && view?.moreBytes) all.push({ name: plural(view.moreCount, 'smaller item'), kind: 'rest', path: '', k: 0, bytes: view.moreBytes });
  all.sort((a, b) => b.bytes - a.bytes);
  if (!all.length) {
    if (found) return blank('Nothing found', 'Search covers folders, and files of 1 MB or more, on scanned drives. Use * for anything, as in *.mp4.');
    return blank(view?.blocked ? 'Windows would not open this folder' : 'Nothing here takes up space', '');
  }
  const m = $('map');
  const grow = live() && m.className === 'live';
  m.className = live() ? 'live' : '';
  const middle = found ? { name: 'found', size: plural(found.count, 'match').replace('matchs', 'matches') } : { name: nameOf(path), size: size(view.bytes), up: !!path };
  $('ages').hidden = !byAge();
  map.draw(all, { as, middle, grow, byAge: byAge() });
  map.pick(picked);
}

// ---- the list ----

function drawList() {
  const list = items();
  const s = $('summary');
  if (found) s.replaceChildren(el('strong', {}, plural(found.count, 'match').replace('matchs', 'matches')), el('span', {}, found.count > list.length ? `showing the biggest ${list.length}` : ''));
  else if (view && (list.length || !view.live)) s.replaceChildren(el('strong', {}, size(whole())), el('span', {}, view.files ? plural(view.files, 'file') : ''));
  else s.replaceChildren(el('span', { style: { 'margin-left': 0 } }, 'Nothing scanned here yet'));

  const most = Math.max(1, ...list.map((i) => i.bytes || 0));
  const rows = [];
  const add = (some) => {
    for (const i of some) {
      rows.push(row(i, most));
      if (!open.has(i.path) || !i.inside) continue;
      add(i.inside);
    }
  };
  add(list);
  const focus = document.activeElement?.item?.path;
  $('list').replaceChildren(...rows);
  if (!list.length && (found || (view && !view.live))) $('list').append(el('div', { className: 'empty' }, found ? 'No matches.' : 'This folder is empty.'));
  // One row takes part when moving with Tab, and the arrow keys do the rest.
  const first = (picked && rowOf(picked)) || $('list').querySelector('[role="treeitem"]');
  if (first) first.tabIndex = 0;
  // After going into a folder its row is gone, and the arrow keys go on here.
  if (focus) ([...$('list').children].find((r) => r.item?.path === focus) || first)?.focus({ preventScroll: true });

  const notes = [];
  if (!found && view) {
    if (view.moreCount) notes.push(`${plural(view.moreCount, 'smaller item')} not listed, ${size(view.moreBytes)} in total.`);
    if (view.shared) notes.push(`${size(view.shared)} here is stored once but listed twice, so it counts elsewhere.`);
    if (view.leftOut > 1e6) notes.push(`${size(view.leftOut)} is ignored, as you chose in Settings.`);
    if (view.unseen > 1e8) {
      notes.push(`${size(view.unseen)} more is hidden by Windows, such as restore points.`);
    }
    if (view.blocked) notes.push('Windows would not open this folder, so this list is from the last scan.');
  }
  const news = !found && drives.length > 0 && drives.every((d) => !d.scannedAt && d.work === 'idle');
  $('foot').replaceChildren(...(news ? [el('p', {}, 'Scan to see what is inside. Scanning only looks. It never changes your files.'),
    el('button', { className: 'pill', onclick: app.scanFast }, 'Scan faster'),
    el('p', {}, 'For this one, Windows asks for your permission.')] : []),
  ...notes.map((n) => el('p', {}, n)));
  $('save').hidden = !list.length || live();
}

const rowOf = (item) => [...$('list').children].find((r) => r.item === item);

function row(item, most) {
  const pic = { folder: 'folder', drive: 'drive', link: 'link', file: 'file' }[item.kind];
  const note = item.leftOut ? 'Ignored, see Settings'
    : found && item.level === 1 ? parentOf(item.path)
    : item.blocked ? 'Windows would not open this folder'
      : item.kind === 'link' ? 'Link to another place, not counted here'
        : live() && !item.bytes ? 'Not reached yet'
          : item.bytes == null ? 'Added since the last scan' : '';
  const unfolds = !!item.inside?.length;
  const none = item.kind === 'link' || item.leftOut || (live() && !item.bytes);
  const r = el('div', { className: `row ${byAge() ? `a${item.age || 0}` : `k${item.k}`}`, tabIndex: -1, title: item.path, style: { '--in': item.level - 1 } },
    unfolds ? el('button', { className: 'turn', tabIndex: -1, ariaHidden: 'true', onclick: (e) => { e.stopPropagation(); fold(item); }, ondblclick: (e) => e.stopPropagation() }, icon('more')) : el('span', {}),
    el('span', { className: 'chip' }, icon(pic)),
    el('span', { className: 'label' }, el('b', {}, item.name), note ? el('small', {}, note) : null),
    el('span', { className: 'size' }, none ? '' : size(item.bytes)),
    el('span', { className: 'part' }, none ? '' : byAge() ? AGES[item.age - 1]?.[1] || '' : whole() && item.bytes ? percent(item.bytes, whole()) : ''),
    el('span', { className: 'share' }, el('i', { style: { width: `${((item.bytes || 0) / most) * 100}%` } })));
  r.item = item;
  r.setAttribute('role', 'treeitem');
  r.setAttribute('aria-level', item.level);
  r.setAttribute('aria-selected', String(item === picked));
  if (unfolds) r.setAttribute('aria-expanded', String(open.has(item.path)));
  r.addEventListener('click', () => pick(item, false));
  r.addEventListener('dblclick', () => enter(item));
  r.addEventListener('contextmenu', (e) => { pick(item, false); options(item, e.clientX, e.clientY); });
  r.addEventListener('mouseenter', () => { map.point(item); });
  r.addEventListener('mouseleave', () => { map.point(null); });
  r.addEventListener('keydown', (e) => {
    const near = { ArrowDown: 'nextElementSibling', ArrowUp: 'previousElementSibling' }[e.key];
    if (near) {
      let to = r[near];
      while (to && !to.item) to = to[near];
      if (to) { to.focus(); pick(to.item, false); }
    } else if (e.key === 'ArrowRight' && unfolds) open.has(item.path) ? r.nextElementSibling.focus() : fold(item);
    else if (e.key === 'ArrowLeft') { if (open.has(item.path)) fold(item); else if (item.up) { rowOf(item.up)?.focus(); pick(item.up, false); } }
    else if (e.key === 'Enter') enter(item);
    else if (e.key === ' ') pick(item, false);
    else return;
    e.preventDefault();
  });
  return r;
}

function fold(item) {
  open.has(item.path) ? open.delete(item.path) : open.add(item.path);
  drawList();
}
function unfold(item) {
  let more = false;
  for (let n = item.up; n; n = n.up) if (!open.has(n.path)) { open.add(n.path); more = true; }
  return more;
}

// Lights up the row of whatever is pointed at, or the closest one on show.
function light(item) {
  if (item === pointed) return;
  pointed = item;
  for (const r of $('list').querySelectorAll('.hot')) r.classList.remove('hot');
  for (let n = item; n; n = n.up) { const r = rowOf(n); if (r) return r.classList.add('hot'); }
}

// ---- selecting ----

function pick(item, scroll = true) {
  if (item?.kind === 'rest') item = null;
  if (item === picked) return;
  const was = picked;
  picked = item;
  map.pick(item);
  if (item && unfold(item)) drawList();
  for (const i of [was, item]) { const r = i && rowOf(i); if (r) { r.setAttribute('aria-selected', String(i === item)); r.tabIndex = i === item ? 0 : -1; } }
  drawCard();
  if (item && scroll) rowOf(item)?.scrollIntoView({ block: 'nearest' });
}

function enter(item) {
  hideTip();
  if (item.kind === 'drive' || (item.kind === 'folder' && !live())) app.go(item.path);
  else if (item.kind === 'file' && (found || item.up)) app.go(parentOf(item.path), item.path);
}

function options(item, x, y) {
  if (item.kind === 'rest') return;
  menu(x, y, [
    item.kind !== 'file' && item.kind !== 'link' && !live() ? { text: 'Open', run: () => enter(item) } : null,
    { text: 'Show in File Explorer', run: () => app.reveal(item) },
    settings.skips(item.path) ? { text: 'Stop ignoring this', run: () => settings.unskip(item.path) }
      : (item.kind === 'folder' || (item.kind === 'file' && item.bytes >= 2 ** 20)) && !item.leftOut && !live() ? { text: `Ignore this ${item.kind}`, run: () => settings.skip(item.path) } : null,
    { text: 'Copy path', run: () => navigator.clipboard.writeText(item.path).catch(() => app.say('Windows would not copy that.')) },
  ]);
}

function onKey(e) {
  if (['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown', 'PageUp', 'PageDown'].includes(e.key) && !e.altKey) {
    const to = map.step(picked, e.key);
    if (to) pick(to);
  } else if (e.key === 'Enter' && picked) enter(picked);
  else if (e.key === 'Escape' && picked) { e.stopPropagation(); pick(null); }
  else if ((e.key === 'ContextMenu' || (e.shiftKey && e.key === 'F10')) && picked) {
    const [r, p] = [$('map').getBoundingClientRect(), map.placeOn(picked)];
    options(picked, r.left + (p?.x || 0) + 20, r.top + (p?.y || 0) + 20);
  } else return;
  e.preventDefault();
}

// ---- saying what something is ----

/// When it came or changed. A folder holds things of every age, so it says how
/// old most of it is, and whether a real part of it is new.
function aged(item) {
  if (!byAge() || !item.age) return null;
  if (item.since) return el('p', {}, `Added or changed ${since(item.since)}`);
  const most = item.age === AGES.length ? 'Mostly over 2 years old' : `Mostly from the ${AGES[item.age - 1][0].toLowerCase()}`;
  return el('p', {}, item.age > 1 && item.week > item.bytes / 100 ? `${most}, with ${size(item.week)} from the past week` : most);
}

/// What the app knows about a path. Asked for once, then remembered.
function facts(item) {
  if (live() || item.kind === 'rest' || item.kind === 'link') return Promise.resolve(null);
  if (!known.has(item.path)) known.set(item.path, call('about', { path: item.path }).catch(() => null));
  return known.get(item.path);
}
/// What it has to do with, as one line: its app, or else what it is.
function origin(f) {
  if (f?.app) {
    const text = { windows: 'Windows', unknown: 'No app found' }[f.kind] || f.app.name;
    return el('div', { className: 'whose' }, face(f.app), text);
  }
  return f?.what ? el('p', {}, f.what) : null;
}
const cleared = (f) => (f.offered ? 'Safe to clear' : f.clear > 1e7 ? `${size(f.clear)} is safe to clear` : '');

const pause = (ms) => new Promise((r) => setTimeout(r, ms));
let round = 0;             // each time something new is pointed at
let shown = null;
function about(item, e) {
  if (shown === item && !$('tip').hidden) return moveTip(e);
  shown = item;
  const mine = ++round;
  const around = [];
  for (let n = item.up; n; n = n.up) around.unshift(n.name);
  tip(e, [
    el('b', {}, item.name),
    el('span', {}, `${size(item.bytes)}${whole() ? `, ${percent(item.bytes, whole())}` : ''}`),
    around.length ? el('span', { className: 'place' }, around.slice(-3).join(' › ')) : null,
    aged(item)]);
  // Not for everything the mouse only passes over.
  const ready = known.has(item.path) ? Promise.resolve() : pause(90);
  ready.then(() => (mine === round ? facts(item) : null)).then((f) => {
    if (mine !== round || $('tip').hidden || !f) return;
    const t = $('tip');
    t.append(...[origin(f), cleared(f) ? el('p', { className: 'good' }, icon('check'), cleared(f)) : null].filter(Boolean));
    moveTip(e);
  });
}

function drawCard() {
  const box = $('pick');
  const item = picked;
  box.hidden = !item;
  if (!item) return;
  const trail = [];
  for (let n = item.up; n; n = n.up) trail.unshift(n);
  const more = el('div', {});
  const focus = box.contains(document.activeElement) ? document.activeElement.dataset.key : '';
  box.replaceChildren(...[
    el('header', { title: item.path }, el('h2', {}, item.name), el('span', { className: 'size' }, item.kind === 'link' || item.leftOut ? '' : size(item.bytes)),
      el('button', { className: 'icon', title: 'Close (Esc)', ariaLabel: 'Close', onclick: () => pick(null) }, '×')),
    trail.length ? el('div', { className: 'trail' }, ...trail.flatMap((n, i) => [i ? el('i', {}, '›') : null, el('button', { title: n.path, onclick: () => pick(n) }, n.name)])) : null,
    aged(item),
    more,
    el('div', { className: 'buttons' },
      (item.kind === 'folder' || item.kind === 'drive') && !live() ? key(el('button', { className: 'pill main', title: 'Or double-click it', onclick: () => enter(item) }, 'Open'), 'open') : null,
      key(el('button', { className: 'pill', onclick: () => app.reveal(item) }, 'Show in File Explorer'), 'reveal'))].filter(Boolean));
  if (focus) box.querySelector(`[data-key="${focus}"]`)?.focus({ preventScroll: true });
  facts(item).then((f) => {
    if (picked !== item || !f || !box.contains(more)) return;
    const first = origin(f);
    if (first) more.append(first);
    // Advice only where there is something particular to say.
    if (f.advice) more.append(el('p', {}, f.app && f.what ? `${f.what} ${f.advice}` : f.advice));
    if (cleared(f)) more.append(el('button', { className: 'link good', onclick: () => app.openSpace(rootOf(item.path)) }, icon('check'), cleared(f)));
  });
}

// ---- odds and ends ----

async function save() {
  const list = items();
  const name = found ? 'search' : nameOf(path).replace(/[^\p{L}\p{N} ._-]/gu, '');
  try {
    const at = await saveTable(name, ['Path', 'Type', 'Bytes', 'Size', 'Files', 'Last changed'],
      list.map((i) => [i.path, i.kind, i.bytes ?? 0, size(i.bytes), i.files, i.modified > 0 ? new Date(i.modified * 1000).toISOString().slice(0, 10) : '']));
    app.say(`Saved as ${at}`);
  } catch (e) { app.say(String(e)); }
}

// Drag the line between the map and the list. All the way right hides the list.
function divider() {
  const d = $('divider');
  const [least, usual] = [240, 340];
  const widest = () => Math.max(least, innerWidth - 436);
  // The page keeps a wide list from squeezing out the map in a small window.
  // What was chosen stays, for when there is room again.
  const set = (w, most = widest()) => {
    const to = w < least * 0.6 ? 0 : Math.min(most, Math.max(least, w));
    $('looking').style.setProperty('--side', `${to}px`);
    $('side').hidden = !to;
    d.setAttribute('aria-valuemin', 0);
    d.setAttribute('aria-valuemax', Math.round(Math.max(to, widest())));
    d.setAttribute('aria-valuenow', Math.round(to));
    localStorage.setItem(SIDE, to);
    return to;
  };
  let now = set(Number(localStorage.getItem(SIDE) ?? usual), Infinity);
  d.addEventListener('pointerdown', (e) => {
    d.setPointerCapture(e.pointerId);
    d.onpointermove = (m) => { now = set($('looking').getBoundingClientRect().right - 18 - m.clientX - 7); };
  });
  d.addEventListener('pointerup', () => { d.onpointermove = null; });
  d.addEventListener('dblclick', () => { now = set(now ? 0 : usual); });
  d.addEventListener('keydown', (e) => {
    const by = { ArrowLeft: 30, ArrowRight: -30 }[e.key];
    if (by) { e.preventDefault(); now = set(now ? Math.min(now, widest()) + by : by > 0 ? least : 0); }
    if (e.key === 'Enter') now = set(now ? 0 : usual);
  });
}
