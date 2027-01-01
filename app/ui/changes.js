// The What changed view: the graph on top, new files on the left, and what
// grew or shrank since an earlier scan on the right.
import * as graph from './graph.js';
import { face } from './faces.js';
import { call, $, el, icon, plural, size, ago, rootOf, key, placeOf, words } from './kit.js';

const SPANS = [[1, '24 hours'], [3, '3 days'], [7, '7 days'], [30, '30 days']];
const BASES = [['last', 'Previous scan'], ['day', 'A day ago'], ['week', 'A week ago'], ['month', 'A month ago'], ['first', 'First scan']];
const SHOWN = 30;

let app;                   // what main.js lends us
let root = '';             // '' is every drive
let drives = [];
let data = null;
let old = true;            // a scan finished since this was worked out
let loading = false;
let days = 3;
let base = 'last';
let drawn = '';            // what is on screen, to skip needless redraws
let moment = null;         // one stretch of time picked on the graph, with its files
const all = new Set();     // lists shown in full

const sum = (list, of) => list.reduce((n, i) => n + of(i), 0);
const signed = (n) => (n < 0 ? '−' : '+') + size(Math.abs(n));

export function begin(given) {
  app = given;
  graph.begin(given, async (when) => {
    moment = when && { ...when, drives: null };
    all.delete('new');
    show(root, drives);
    if (!when) return;
    try {
      const got = await call('arrived', { from: when.from, to: when.to });
      if (moment?.from !== when.from) return;
      moment.drives = new Map(got);
    } catch (e) { app.say(String(e)); moment = null; }
    drawn = '';
    show(root, drives);
  });
}
export function stale() { old = true; graph.stale(); if (moment) { moment = null; graph.unpick(); } }

export function show(where, now) {
  if (where !== root) { root = where; all.clear(); moment = null; }
  drives = now;
  graph.show(where);
  if (old && !loading) load();
  // Called on every tick, so that free space stays right.
  const state = JSON.stringify([root, days, base, loading, [...all], moment?.from, !!moment?.drives, mine().map((d) => [d.root, d.scannedAt, d.work, Math.round(since(d) / 5e7)])]);
  if (state !== drawn || $('new').childElementCount === 0) { drawn = state; draw(); }
}

async function load() {
  loading = true;
  old = false;
  try { data = await call('changes'); } catch (e) { app.say(String(e)); }
  loading = false;
  drawn = '';
  if (!$('changes').hidden) show(root, drives);
}

const mine = () => drives.filter((d) => !root || d.root === root);
const here = () => (data || []).filter((d) => !root || d.root === root);
/// How much the space in use moved after the scan.
const since = (d) => { const s = data?.find((x) => x.root === d.root); return s ? d.total - d.free - s.used : 0; };
const onDrive = () => (root ? ` on drive ${root[0]}` : '');

function blank(box, title, text, button) {
  box.className = 'panel blank';
  box.replaceChildren(el('h1', {}, title), el('p', {}, text), ...(button ? [button] : []));
}
const rescan = (word = mine().some((d) => d.quick) ? 'Refresh' : 'Rescan') => key(el('button', { className: 'pill main', onclick: () => app.scan() }, `${word} ${root ? root.slice(0, 2) : 'all'}`), 'rescan');

function draw() {
  const keep = ['#new', '#since'].map((s) => document.querySelector(`${s} .scroll`)?.scrollTop || 0);
  const focus = document.activeElement?.dataset?.key;
  drawNew();
  drawSince();
  ['#new', '#since'].forEach((s, n) => { const e = document.querySelector(`${s} .scroll`); if (e) e.scrollTop = keep[n]; });
  if (focus) $('changes').querySelector(`[data-key="${CSS.escape(focus)}"]`)?.focus({ preventScroll: true });
}

function pills(list, chosen, name, pick) {
  return el('div', { className: 'kinds', role: 'group' }, ...list.map(([id, text, more]) => {
    const b = key(el('button', { onclick: () => { pick(id); all.delete(name); show(root, drives); $('changes').querySelector(`#${name} .scroll`)?.scrollTo(0, 0); } }, text, more ? el('b', {}, more) : null), `${name} ${id}`);
    b.setAttribute('aria-pressed', String(id === chosen));
    return b;
  }));
}

// The last folder name a person can read. Many apps use long codes or dates.
function readable(path) {
  const names = path.split('\\').slice(1);
  // Inside the bin, folders are named after the account and a random code.
  if (/^\$recycle\.bin$/i.test(names[0]) && names.length < 4) return 'Recycle Bin';
  const code = (n) => /^[0-9a-f]{16,}/i.test(n) || /^[\d._-]+$/.test(n);
  return names.findLast((n) => n && !code(n)) || names.at(-1) || path;
}
const short = (name, most = 34) => (name.length > most ? `${name.slice(0, most - 13)}…${name.slice(-12)}` : name);

// A folder, whose it is, and how much.
function row({ path, who, text = [], when, amount, share, k, tip, gone, more = '' }) {
  const leaf = short(readable(path));
  // The app's name says more than a folder called `images`.
  const name = el('b', {}, who ? who.name : leaf, el('i', {}, who ? leaf : path.length > 3 ? placeOf(path) : ''));
  return el('div', { className: `change${k ? ` k${k}` : ''}` },
    face(who || { name: leaf, icons: [] }),
    key(el('button', { className: 'to', disabled: !!gone, title: `${path}${more ? `\n${more}` : ''}`, onclick: () => app.openInMap(path) },
      name, el('small', { className: 'where' }, path), ...text.filter(Boolean).map((t) => el('small', { className: 'more-text' }, t))), `row ${path} ${amount}`),
    el('span', { className: 'size' }, amount, when ? el('small', {}, when) : null),
    gone ? el('span', {}) : el('button', { className: 'icon reveal', title: 'Show in File Explorer', ariaLabel: `Show ${leaf} in File Explorer`, onclick: () => app.reveal({ path }) }, icon('open')),
    el('span', { className: 'share' }, el('i', { style: { width: `${share * 100}%` } })),
    tip ? el('p', {}, tip) : null);
}

function some(list, name, draw) {
  const few = all.has(name) ? list : list.slice(0, SHOWN);
  return [...few.map(draw), list.length > few.length ? key(el('button', { className: 'pill more', onclick: () => { all.add(name); show(root, drives); } }, `Show ${list.length - few.length} more`), `more ${name}`) : null].filter(Boolean);
}

// ---- new files ----

function drawNew() {
  const box = $('new');
  if (!data) return blank(box, 'Looking for what is new', 'This takes a moment.');
  const scanned = here();
  if (!scanned.length && mine().some((d) => d.work !== 'idle')) return blank(box, 'Waiting for the scan', 'New files are listed here when it finishes.');
  if (!scanned.length) return blank(box, root ? `${root.slice(0, 2)} has not been scanned yet` : 'Nothing has been scanned yet', 'After a scan, files that appeared lately are listed here.', rescan('Scan'));
  const dated = scanned.filter((d) => d.fresh.length);
  const undated = scanned.filter((d) => !d.fresh.length).map((d) => d.root.slice(0, 2));
  if (!dated.length) return blank(box, 'Rescan to see new files', 'The last scan is from before DiskLens Tool noted when files appeared.', rescan('Rescan'));
  const of = (n) => dated.map((d) => d.fresh.find((f) => f.days === n));
  const now = moment ? dated.map((d) => moment.drives?.get(d.root)).filter(Boolean) : of(days);
  const list = now.flatMap((f) => f.rows).sort((a, b) => b.bytes - a.bytes);
  const total = sum(now, (f) => f.bytes);
  const most = Math.max(1, ...list.map((r) => r.bytes));
  const rest = total - sum(list, (r) => r.bytes);
  // Free space that moved after the scan can't be explained yet.
  const moved = mine().filter((d) => d.work === 'idle' && Math.abs(since(d)) > 3e8).map((d) => [d, since(d)]);
  box.className = 'panel';
  box.replaceChildren(
    el('header', {},
      el('h2', {}, 'New files'),
      el('p', { className: 'pane-note' }, 'What was added, and is still here.'),
      el('strong', {}, moment && !moment.drives ? 'Looking' : size(total)), el('span', {}, `added${onDrive()}${moment ? `, ${moment.text}` : ` in the last ${SPANS.find(([n]) => n === days)[1]}`}`),
      moment ? el('div', { className: 'kinds' }, key(el('button', { onclick: () => { moment = null; graph.unpick(); show(root, drives); } }, 'Back to recent files'), 'recent'))
        : pills(SPANS.map(([n, text]) => [n, text, size(sum(of(n), (f) => f.bytes))]), days, 'new', (n) => { days = n; }),
      undated.length ? el('p', {}, `Rescan ${words(undated)} to include ${undated.length > 1 ? 'them' : 'it'}.`) : null),
    el('div', { className: 'scroll' },
      moved.length ? el('div', { className: 'outcome clear' }, el('span', {}, ...moved.map(([d, n]) => el('div', {}, el('b', {}, `${d.root.slice(0, 2)} has ${size(Math.abs(n))} ${n > 0 ? 'less' : 'more'} free`), ' than when this was worked out.'))), rescan()) : null,
      ...some(list, 'new', (r) => row({
        path: r.path, who: r.app, amount: size(r.bytes), share: r.bytes / most, k: 3, tip: r.tip, when: ago(r.newest),
        more: `${words(r.biggest.slice(0, 2).map((n) => short(n)))}${r.files > 2 ? ` and ${plural(r.files - Math.min(2, r.biggest.length), 'more file')}` : ''}`,
      })),
      !list.length && !(moment && !moment.drives) ? el('div', { className: 'empty' }, total ? 'Only small things.' : 'No new files in that time.') : null,
      el('p', { className: 'foot' }, `${list.length && rest > 0 ? `${size(rest)} more in small amounts. ` : ''}Only files of 1 MB or more.`)));
}

// ---- since an earlier scan ----

const when = (t) => {
  const d = new Date(t * 1000);
  const time = d.toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
  const day = d.toDateString();
  return day === new Date().toDateString() ? `${time} today` : day === new Date(Date.now() - 864e5).toDateString() ? `${time} yesterday` : `${d.toLocaleDateString([], { day: 'numeric', month: 'short' })}, ${time}`;
};

function drawSince() {
  const box = $('since');
  if (!data) return blank(box, '', '');
  const scanned = here();
  const can = BASES.filter(([id]) => scanned.some((d) => d.since.some((s) => s.key === id)));
  if (!can.length) return blank(box, 'Nothing to compare yet', `DiskLens Tool keeps the folder sizes from every scan. Scan${root ? ` ${root.slice(0, 2)}` : ''} again later, and this shows what grew and what shrank.`);
  const chosen = can.some(([id]) => id === base) ? base : can[0][0];
  const pairs = scanned.map((d) => [d, d.since.find((s) => s.key === chosen)]).filter((p) => p[1]);
  const left = scanned.filter((d) => !pairs.some((p) => p[0] === d)).map((d) => d.root.slice(0, 2));
  const net = sum(pairs, (p) => p[1].delta);
  const rows = pairs.flatMap(([d, s]) => [...s.rows, ...(Math.abs(s.hidden) >= 5e7 ? [{ hidden: d.root, delta: s.hidden }] : []), ...(Math.abs(s.skipped) >= 5e7 ? [{ hidden: d.root, skipped: true, delta: s.skipped }] : [])]).sort((a, b) => Math.abs(b.delta) - Math.abs(a.delta));
  const most = Math.max(1, ...rows.map((r) => Math.abs(r.delta)));
  const rest = net - sum(rows, (r) => r.delta);
  const hidden = scanned.filter((d) => d.hidden > 1e9);
  box.className = 'panel';
  box.replaceChildren(
    el('header', {},
      el('h2', {}, 'Folders that grew or shrank'),
      el('p', { className: 'pane-note' }, 'Folder sizes now, compared with an earlier scan.'),
      el('strong', {}, Math.abs(net) < 1e6 ? 'No change' : signed(net)),
      el('span', {}, pairs.length === 1 ? `on drive ${pairs[0][0].root[0]} since ${when(pairs[0][1].at)}` : `on ${pairs.length} drives since ${{ last: 'the previous scan', day: 'a day ago', week: 'a week ago', month: 'a month ago', first: 'the first scan' }[chosen]}`),
      pills(can, chosen, 'since', (id) => { base = id; }),
      el('div', { className: 'key' }, el('span', { className: 'k2' }, el('i', {}), 'Uses more'), el('span', { className: 'k5' }, el('i', {}), 'Uses less')),
      left.length ? el('p', {}, `${words(left)} ${left.length > 1 ? 'have' : 'has'} no scan to compare with here.`) : null),
    el('div', { className: 'scroll' },
      ...some(rows, 'since', (r) => (r.hidden ? hiddenRow(r, most) : row({
        path: r.path, who: r.app, amount: signed(r.delta), share: Math.abs(r.delta) / most, k: r.delta > 0 ? 2 : 5, gone: r.after == null,
        text: [r.loose ? 'Loose files and small folders in here' : r.after == null ? `Gone. It was ${size(r.before)}` : r.before == null ? 'New, or was under 10 MB' : `${size(r.before)} before, ${size(r.after)} now`],
      }))),
      !rows.length ? el('div', { className: 'empty' }, 'No folder changed by 50 MB or more.') : null,
      el('p', { className: 'foot' }, `${rows.length && Math.abs(rest) > 1e6 ? `Smaller changes add up to ${signed(rest)}. ` : ''}${hidden.length ? `Hidden by Windows: ${words(hidden.map((d) => `${size(d.hidden)} on ${d.root.slice(0, 2)}`))}, mostly restore points.` : ''}`)));
}

function hiddenRow(r, most) {
  const k = r.delta > 0 ? 2 : 5;
  return el('div', { className: `change k${k}` },
    el('span', { className: 'face' }, icon('drive')),
    el('div', { className: 'to' }, el('b', {}, r.skipped ? 'Places you ignore' : 'Hidden by Windows', el('i', {}, `on ${r.hidden.slice(0, 2)}`)),
      el('small', { className: 'more-text' }, r.skipped ? 'You can change which in Settings.' : 'Usually restore points, which also keep copies of files you deleted or changed.')),
    el('span', { className: 'size' }, signed(r.delta)), el('span', {}),
    el('span', { className: 'share' }, el('i', { style: { width: `${(Math.abs(r.delta) / most) * 100}%` } })),
    r.skipped ? null : el('div', { className: 'buttons' }, key(el('button', { className: 'pill', title: 'Windows will ask for permission', onclick: () => call('open_windows', { page: 'restore' }).catch((e) => app.say(String(e))) }, 'See restore point space'), `hidden ${r.hidden}`)));
}
