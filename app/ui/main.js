import { call, $, el, icon, plural, size, ago, rootOf, words, hideTip } from './kit.js';
import * as apps from './apps.js';
import * as changes from './changes.js';
import * as files from './files.js';
import * as look from './look.js';
import * as settings from './settings.js';
import * as space from './space.js';

const { parentOf } = look;
const PAGES = { map: 'looking', apps: 'apps', files: 'files', changes: 'changes', space: 'space' };
// Drives keep their colour, in the order Windows lists them.
const driveColour = (root) => {
  const n = drives.findIndex((d) => d.root === root) + 1;
  return n > 8 ? 0 : n;
};
const busy = (d) => d.work === 'scanning' || d.work === 'waiting';

let drives = [];
let mode = 'map';         // which page, as in PAGES
let path = '';            // '' is all drives
let view = null;          // what the map and list are showing
let found = null;         // search results, when searching
const lastPlace = {};     // where you were on each drive
let past = [], future = [];
let asked = 0;            // drops answers that arrive after you've moved on
let looking = 0;          // the same for searches

// ---- moving around ----

async function go(to, { remember = true, as = mode, choose } = {}) {
  if (remember && (to !== path || as !== mode)) { past.push([path, mode]); future = []; }
  const same = mode === as;
  path = to;
  mode = as;
  if (to) lastPlace[rootOf(to)] = to;
  $('search').value = '';
  apps.look('');
  files.look('');
  found = null;
  looking++;
  hideTip();
  say('');
  await refresh({ choose, arrive: same });
}

async function refresh(how) {
  const mine = ++asked;
  // The other pages ask for what they show themselves.
  if (mode !== 'map') { view = null; return draw(how); }
  const drive = drives.find((d) => path && d.root === rootOf(path));
  let next;
  if (drive && !drive.scannedAt) {
    const items = drive.work === 'scanning' ? await call('live', { root: drive.root }) : [];
    next = { live: true, items, bytes: items.reduce((n, i) => n + i.bytes, 0), files: drive.filesSeen };
  } else {
    try {
      next = await call('folder', { path });
    } catch (e) {
      if (mine !== asked) return;
      const up = parentOf(path);
      say(String(e));
      if (path) { path = up; return refresh(how); }
      return;
    }
  }
  if (mine !== asked) return;
  view = next;
  draw(how);
}

async function reveal(item) {
  try { await call('reveal', { path: item.path }); } catch (e) { say(String(e)); }
}
// Anything after a line break is a reason, for those who point at the text.
function say(text) {
  const [first, ...why] = text.split('\n');
  $('notice').textContent = first;
  $('notice').title = why.join('\n');
  $('notice').hidden = !text;
}

// ---- drives ----

// Buttons stay where they are and only what they say changes, or a click that
// is held while they are drawn again would be lost.
const cards = new Map(); // by drive, '' is all drives
function newCard(root) {
  const ring = el('span'), name = el('b'), warn = icon('warn'), words = new Text();
  const b = el('button', {}, ring, el('span', { className: 'text' }, name, el('small', {}, warn, words)));
  b.parts = { ring, name, warn, words };
  b.dataset.root = root;
  // First click returns to where you were on that drive, the next goes to the top.
  b.onclick = () => go(!root ? '' : rootOf(path) === root || mode !== 'map' ? root : lastPlace[root] || root);
  cards.set(root, b);
  return b;
}

function drawDrives() {
  const here = path ? rootOf(path) : '';
  const used = drives.reduce((n, d) => n + d.total - d.free, 0);
  const total = drives.reduce((n, d) => n + d.total, 0);
  const card = ({ root, letter, title, share, note, low, work, sweep }) => {
    const b = cards.get(root) || newCard(root);
    const { ring, name, warn, words } = b.parts;
    b.className = `drive${low ? ' low' : ''}${work ? ' busy' : ''}`;
    ring.className = `ring k${root ? driveColour(root) : 0}`;
    ring.textContent = letter;
    ring.style.setProperty('--p', Math.min(1, share));
    if (sweep) ring.style.setProperty('--sweep', sweep);
    name.textContent = title;
    warn.toggleAttribute('hidden', !low);
    words.data = note;
    b.title = root ? `${letter}: ${title}, ${note}` : 'Every drive together';
    b.setAttribute('aria-label', b.title);
    b.setAttribute('aria-current', String(here === root));
    return b;
  };
  // The first ring shows every drive's share of everything stored.
  let turn = 0;
  const stops = drives.map((d) => {
    const from = turn;
    turn += (d.total - d.free) / (total || 1);
    const n = driveColour(d.root);
    return `${n ? `var(--c${n})` : 'var(--none)'} ${from}turn ${turn}turn`;
  });
  const row = [
    card({ root: '', letter: '', title: 'All drives', share: 1, note: `${size(total - used)} free`, sweep: `conic-gradient(${[...stops, 'var(--track) 0'].join(', ')})` }),
    ...drives.map((d) => {
      const low = d.work === 'idle' && d.free < d.total * 0.1;
      const scanning = d.work === 'scanning';
      const note = scanning ? `Scanning ${Math.round(d.progress * 100)}%`
        : d.work === 'waiting' ? 'Waiting to scan'
          : d.work === 'loading' ? 'Loading last scan' : `${size(d.free)} free`;
      return card({ root: d.root, letter: d.root[0], title: d.label, share: scanning ? d.progress : (d.total - d.free) / (d.total || 1), note, low, work: busy(d) });
    }),
  ];
  for (const [root, b] of cards) if (!row.includes(b)) { b.remove(); cards.delete(root); }
  // Only a new drive is put in. The others are never moved.
  row.forEach((b, n) => { if ($('drives').children[n] !== b) $('drives').insertBefore(b, $('drives').children[n] || null); });
}

// ---- toolbar ----

function drawBar() {
  const find = { apps: 'Search apps', files: 'Search files, like *.mp4' }[mode] || 'Search all drives';
  $('search').placeholder = find;
  $('search').setAttribute('aria-label', find);
  for (const t in PAGES) $(`to-${t}`).setAttribute('aria-current', String(mode === t));

  const mine = path ? drives.filter((d) => d.root === rootOf(path)) : drives;
  const working = mine.filter(busy);
  const done = mine.filter((d) => d.scannedAt);
  const fresh = mine.length > 0 && done.length === mine.length;
  // A refresh is over in a moment, so it says so on the button instead.
  const checking = !working.length && mine.some((d) => d.work === 'refreshing');
  const slow = mine.filter((d) => d.scannedAt && !d.quick).map((d) => d.root.slice(0, 2));
  const quick = fresh && slow.length < mine.length;
  $('stop').hidden = !working.length;
  $('scan').hidden = working.length > 0 && working.length === mine.length;
  $('scan').disabled = !mine.length || checking;
  $('scan').className = fresh ? '' : 'main';
  const one = path && rootOf(path).slice(0, 2);
  $('scan').textContent = checking ? 'Refreshing' : !fresh ? `Scan ${one || 'all drives'}` : `${quick ? 'Refresh' : 'Rescan'}${one ? '' : ' all'}`;
  $('scan').title = !fresh ? '' : [
    quick ? `Reads only the folders that changed (F5). ${slow.length ? `${words(slow)} ${slow.length > 1 ? 'need' : 'needs'} a full scan, which takes longer.` : ''}` : "Reads every folder, because Windows' list of changes doesn't go back to the last scan.",
    quick ? 'Ctrl+F5 reads every folder again.' : ''].filter(Boolean).map((t) => t.trim()).join('\n');
  if (working.length) {
    const files = working.reduce((n, d) => n + d.filesSeen, 0);
    $('when').textContent = files ? `${plural(files, 'file')} so far` : 'Starting';
  } else if (done.length) {
    const oldest = Math.min(...done.map((d) => d.scannedAt));
    $('when').textContent = `Updated ${ago(oldest)}`;
  } else $('when').textContent = '';
}

// ---- pages ----

function draw(how) {
  drawDrives();
  drawBar();
  for (const p in PAGES) $(PAGES[p]).hidden = mode !== p;
  const root = path && rootOf(path);
  if (mode === 'map') look.show({ path, view, found, drives }, how);
  else ({ apps, files, changes, space })[mode].show(root, drives);
}

// ---- keeping up with scans ----

let next;
// Checks again at once, such as after starting or stopping a scan.
function soon() { clearTimeout(next); next = setTimeout(tick, 100); }
async function tick() {
  try {
    const before = new Map(drives.map((d) => [d.root, d]));
    drives = await call('drives');
    const mine = (d) => !path || d.root === rootOf(path);
    const finished = drives.some((d) => mine(d) && d.scannedAt !== before.get(d.root)?.scannedAt);
    const changed = drives.length !== before.size;
    if (changed || drives.some((d) => d.scannedAt !== before.get(d.root)?.scannedAt)) { for (const p of [space, apps, files, changes, look]) p.stale(); }
    const watching = path && drives.some((d) => mine(d) && !d.scannedAt && busy(d));
    for (const d of drives) {
      const old = before.get(d.root);
      if (d.problem && d.problem !== old?.problem) say(`${d.root.slice(0, 2)} ${d.problem}`);
    }
    if (path && !drives.some(mine)) { await go(''); say('That drive was disconnected.'); }
    else if (found && (finished || changed)) await search();
    else if (!found && ((mode === 'map' && !view) || finished || changed || watching)) await refresh();
    else { drawDrives(); drawBar(); }
    if (mode === 'changes') changes.show(path && rootOf(path), drives);
  } catch (e) { say(String(e)); }
  clearTimeout(next);
  next = setTimeout(tick, drives.some((d) => d.work === 'refreshing') ? 200 : drives.some((d) => d.work !== 'idle') ? 500 : 4000);
}

async function start(full = false, fast = false) {
  const roots = (path ? drives.filter((d) => d.root === rootOf(path)) : drives).filter((d) => d.work === 'idle').map((d) => d.root);
  say('');
  // A refresh reads next to nothing, so only full scans are worth asking for.
  const long = roots.filter((r) => full || !drives.some((d) => d.root === r && d.scannedAt && d.quick));
  if (long.length && (fast || settings.chosen.fast)) {
    await call('scan_fast', { roots: long });
    const rest = roots.filter((r) => !long.includes(r));
    if (rest.length) await call('scan', { roots: rest, full: false });
  } else await call('scan', { roots, full });
  drives = await call('drives');
  if (view?.live) await refresh(); else { drawDrives(); drawBar(); }
  soon();
}

let typing;
$('search').addEventListener('input', () => {
  clearTimeout(typing);
  typing = setTimeout(() => {
    const text = $('search').value;
    if (mode === 'apps') return apps.look(text);
    if (mode === 'files') return files.look(text);
    return search();
  }, 150);
});
async function search() {
  const text = $('search').value;
  const mine = ++looking;
  if (!text.trim()) { found = null; return refresh(); }
  let got;
  try { got = await call('search', { text }); } catch (e) { return say(String(e)); }
  if (mine !== looking) return;
  if (mode !== 'map') { past.push([path, mode]); future = []; mode = 'map'; }
  found = got;
  draw();
}

$('to-map').onclick = () => go(path, { as: 'map' });
for (const p of ['apps', 'files', 'changes', 'space']) $(`to-${p}`).onclick = () => go(path && rootOf(path), { as: p });
const lent = {
  say, reveal, driveColour,
  go: (to, choose) => go(to, { as: 'map', choose }),
  scan: () => start(),
  scanFast: () => start(false, true),
  openInMap: (p, choose) => go(p, { as: 'map', choose }),
  recount: async () => { for (const p of [space, apps, files, changes, look]) p.stale(); await (found ? search() : refresh()); },
  openSpace: (root) => go(root, { as: 'space' }),
  openApps: (root) => go(root, { as: 'apps' }),
};
for (const p of [look, space, apps, files, changes]) p.begin(lent);
$('scan').onclick = () => start();
$('stop').onclick = async () => {
  const mine = drives.filter((d) => busy(d) && (!path || d.root === rootOf(path)));
  await Promise.all(mine.map((d) => call('stop', { root: d.root })));
  soon();
};
function back() { step(past, future); }
function forward() { step(future, past); }
function step(from, to) {
  if (!from.length) return;
  to.push([path, mode]);
  const [place, as] = from.pop();
  go(place, { remember: false, as });
}
addEventListener('mouseup', (e) => { if (document.querySelector('dialog[open]')) return; if (e.button === 3) back(); if (e.button === 4) forward(); });
addEventListener('keydown', (e) => {
  const inSearch = document.activeElement === $('search');
  if (document.querySelector('dialog[open]')) return;
  const letter = e.ctrlKey && !e.altKey ? e.key.toLowerCase() : '';
  // Keys of the browser inside the window. Loading the page again would hide
  // a clean-up that is still going.
  if (['r', 'p', 'g', 'u', 'j', 's', 'o'].includes(letter) || ['F3', 'F7'].includes(e.key)) e.preventDefault();
  else if (letter === 'f') { e.preventDefault(); $('search').select(); }
  else if (e.key === 'Escape' && (found || inSearch)) { $('search').value = ''; found = null; looking++; apps.look(''); files.look(''); refresh(); $('search').blur(); }
  else if (e.altKey && e.key === 'ArrowLeft') back();
  else if (e.altKey && e.key === 'ArrowRight') forward();
  else if (e.key === 'F5') { e.preventDefault(); start(e.ctrlKey); }
  else if (!inSearch && mode === 'map' && !found && e.key === 'Backspace' && path) go(parentOf(path), { choose: path });
});
addEventListener('contextmenu', (e) => { if (e.target !== $('search')) e.preventDefault(); });
settings.begin(lent).catch((e) => say(String(e))).finally(tick);
