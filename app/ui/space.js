// The Free up space page, from safest to most careful: what can go without
// anyone noticing, the Recycle Bin, project folders that take work to get back,
// and last the biggest things, which are only for looking at.
//
// Nothing starts ticked, and nothing moves without a yes in the dialog.
import { call, $, el, icon, plural, size, rootOf, ask, key, span, words } from './kit.js';
import { chosen as settings } from './settings.js';

// What someone would notice afterwards matters more than what the files are.
const GROUPS = [
  { key: 'temp', name: 'Temporary files', pic: 'clock', k: 6, after: 'Leftovers from apps and installers that nothing has used for a week.' },
  { key: 'web', name: 'Saved copies of websites', pic: 'globe', k: 3, after: 'Sites may open a bit slower the first time. You stay signed in.' },
  { key: 'games', name: 'Game graphics cache', pic: 'game', k: 5, after: 'Games may start slower the first time. Your saves and settings stay.' },
  { key: 'apps', name: 'App caches', pic: 'app', k: 1, after: 'Some apps may open a bit slower once. Your files and settings stay.' },
  { key: 'downloads', name: 'Downloads kept by coding tools', pic: 'down', k: 4, after: 'Everything you installed with pip or npm keeps working.' },
  { key: 'admin', name: 'Only for an administrator', pic: 'lock', k: 0, after: '' },
];
const groupOf = (o) => (o.admin ? 'admin' : o.group);
const KINDS = [
  { kind: 'Programs', k: 3, pic: 'app', say: 'Uninstall the ones you don\'t use.', go: 'Open the Apps page' },
  { kind: 'Games', k: 2, pic: 'game', say: 'Uninstall the ones you\'ve finished. Most saves stay.', go: 'Open the Apps page' },
  { kind: 'Photos, video, sound', k: 1, pic: 'picture', say: 'Yours to keep, or to move to a drive with more room.' },
  { kind: 'Your files', k: 4, pic: 'folder', say: 'Only you know what you still need here.' },
  { kind: 'AI models', k: 5, pic: 'down', say: 'Delete the ones you no longer use, in the app you got them with.' },
  { kind: 'App data', k: 6, pic: 'app', say: 'Settings and files that apps keep for you. Clear these inside the app, not by hand.' },
  { kind: 'Virtual disks', k: 7, pic: 'drive', say: 'Used by tools such as Docker. Deleting one loses everything in it.' },
  { kind: 'Windows', k: 8, pic: 'drive', say: 'Leave this to Windows. It has a clean-up page of its own.', go: ['Open Windows\' clean-up', 'storage'] },
];
const SHOWN = 8;

let app;                   // what main.js lends us
let root = '';             // '' is every drive
let drives = [];
let data = null;
let old = true;            // the lists no longer match the drives
let loading = false;
let loadedAt = 0;
let working = null;        // a clean-up in progress
let result = null;         // how the last one went
let returning = false;     // putting things back
const picked = new Set();  // what the user ticked, by path
const open = new Set();    // groups and things shown in full
const all = new Set();     // kinds listed to the end

const total = (list) => list.reduce((n, i) => n + i.bytes, 0);
const here = (path) => !root || rootOf(path) === root;
const inside = (path, folder) => path === folder || path.startsWith(folder + '\\');
const can = (o) => !o.open && !o.admin;
const windows = (page) => call('open_windows', { page }).catch((e) => app.say(String(e)));

export function begin(given) {
  app = given;
  // Things may have been deleted or put back while the window was behind others.
  addEventListener('focus', () => { if (!$('space').hidden) renew(3); });
}
function renew(seconds) {
  if (!loading && !working && !$('ask').open && (old || Date.now() - loadedAt > seconds * 1000)) load();
}
export function stale() { old = true; }

export function show(where, now) {
  const moved = where !== root;
  root = where;
  drives = now;
  // A tick that can't be seen could clear something by mistake.
  if (moved) picked.clear();
  // Only the bar changes during a clean-up.
  if (moved || !advance()) draw(moved);
  renew(30);
}

async function load() {
  loading = true;
  old = false;
  draw();
  try { data = await call('space'); } catch (e) { app.say(String(e)); }
  for (const p of picked) if (!data?.offers.some((o) => o.path === p && can(o))) picked.delete(p);
  loading = false;
  loadedAt = Date.now();
  draw();
  // Another scan finished while this was being worked out.
  if (old && !$('space').hidden) load();
}

const offers = (safe) => (data?.offers || []).filter((o) => here(o.path) && o.safe === safe);
const bins = () => (data?.bins || []).filter((b) => here(b.root));

function draw(top = false) {
  const page = $('space');
  if (page.hidden) return;
  const at = top ? 0 : page.scrollTop;
  const focus = document.activeElement?.dataset?.key;
  const mine = drives.filter((d) => !root || d.root === root);
  page.replaceChildren(...(!data ? [blank('Working out what can go', 'This takes a few seconds.')]
    : mine.every((d) => !d.scannedAt) ? [unscanned(mine)]
      : [outcome(), safe(mine), bin(), projects(), biggest()]).filter(Boolean));
  page.scrollTop = at;
  if (focus) page.querySelector(`[data-key="${CSS.escape(focus)}"]`)?.focus({ preventScroll: true });
}

const blank = (title, text, button) => el('section', { className: 'panel blank' }, el('h1', {}, title), el('p', {}, text), button || null);
const unscanned = (mine) => (mine.some((d) => d.work !== 'idle') ? blank('Waiting for the scan', 'What you can clear shows up here when it finishes.')
  : blank(root ? `${root.slice(0, 2)} has not been scanned yet` : 'Nothing has been scanned yet', 'Scan first, and this page shows what you can clear. Scanning only looks.',
    key(el('button', { className: 'pill main', onclick: () => app.scan() }, root ? `Scan ${root.slice(0, 2)}` : 'Scan all drives'), 'scan')));

function toggle(name) {
  open.has(name) ? open.delete(name) : open.add(name);
  draw();
}
function arrow(name, what) {
  const b = key(el('button', { className: 'icon arrow', title: open.has(name) ? 'Show less' : 'Show what is in it', ariaLabel: `${what}, details`, ariaExpanded: String(open.has(name)), onclick: () => toggle(name) }, icon('more')), `arrow ${name}`);
  return b;
}

// ---- what can go without anyone noticing ----

function safe(mine) {
  const list = offers(true);
  const free = list.filter(can);
  const on = free.filter((o) => picked.has(o.path));
  const shut = [...new Set(list.filter((o) => o.open).map((o) => o.close))];
  const locked = list.filter((o) => o.admin);
  // What to say first: what can go now, later, or not from here.
  const [head, say] = free.length ? [size(total(free)), 'is safe to clear']
    : shut.length ? [size(total(list.filter((o) => o.open))), `can go once you close ${words(shut)}`]
      : locked.length ? [size(total(locked)), 'can go, but only an administrator can remove it'] : ['All clear', 'There are no leftovers worth clearing.'];
  const notYet = mine.filter((d) => !d.scannedAt).map((d) => d.root.slice(0, 2));
  return el('section', { className: 'panel', ariaLabel: 'Safe to clear' },
    el('header', {},
      el('strong', {}, head), el('span', {}, say),
      list.length ? el('p', {}, 'Your files, programs, games and sign-ins all stay. Everything goes to the Recycle Bin first, so you can put it back.') : null,
      shut.length && free.length ? el('p', { className: 'wait' }, icon('warn'), `${words(shut)} ${shut.length > 1 ? 'are' : 'is'} open. Close ${shut.length > 1 ? 'them' : 'it'} to clear another ${size(total(list.filter((o) => o.open)))}.`) : null,
      notYet.length ? el('p', {}, `${words(notYet)} ${notYet.length > 1 ? 'have' : 'has'} not been scanned, so ${notYet.length > 1 ? 'they are' : 'it is'} not in here.`) : null),
    list.length ? el('div', { className: 'rows' }, ...GROUPS.map((g) => [g, list.filter((o) => groupOf(o) === g.key)]).sort((a, b) => gain(b[1]) - gain(a[1])).map((g) => group(...g))) : null,
    list.length ? action(on, key(el('button', { className: 'pill', disabled: !free.length || !!working, onclick: () => pick(free, on.length < free.length) }, on.length < free.length || !free.length ? 'Select all' : 'Select none'), 'all')) : null);
}

/// What a group gives now. What has to wait comes after that.
const gain = (list) => total(list.filter(can)) || -1 / (1 + total(list));

function group(g, list) {
  if (!list.length) return null;
  const rows = merge(list);
  const free = list.filter(can);
  const on = free.filter((o) => picked.has(o.path)).length;
  // Only what can go now, so that the sizes add up to the one at the top.
  const bytes = size(total(free.length ? free : list));
  // Nothing to tick where nothing can go from here.
  const box = g.key === 'admin' ? el('span', { className: 'no-tick' }) : tick(free, on, `${g.name}, ${bytes}`, g.key);
  const shut = [...new Set(list.filter((o) => o.open).map((o) => o.close))];
  // One thing by itself needs no list.
  const single = rows.length === 1 && g.key === 'temp';
  const wait = shut.length ? `Close ${words(shut)} to clear this.` : 'Delete these in File Explorer. Windows asks for permission first.';
  return el('div', { className: `group k${g.k}${free.length ? '' : ' shut'}` },
    el('div', { className: 'head' },
      el('label', {}, box, el('span', { className: 'chip' }, icon(g.pic)),
        el('span', { className: 'label' }, el('b', {}, g.name), el('small', {}, free.length ? g.after : wait))),
      el('span', { className: 'size' }, bytes),
      single ? el('span', { className: 'arrow' }) : arrow(g.key, g.name)),
    open.has(g.key) && !single ? el('div', { className: 'inner' }, ...rows.map(offer)) : null);
}

// One browser has several caches. Those belong in one row.
function merge(list) {
  const rows = new Map();
  for (const o of list) {
    const name = o.safe ? o.title : o.path;
    if (!rows.has(name)) rows.set(name, []);
    rows.get(name).push(o);
  }
  return [...rows.values()].sort((a, b) => total(b) - total(a));
}

function tick(list, on, name, k) {
  const box = key(el('input', { type: 'checkbox', checked: list.length > 0 && on === list.length, indeterminate: on > 0 && on < list.length, disabled: !!working || !list.length, ariaLabel: name }), `tick ${k}`);
  box.onchange = () => pick(list, on < list.length);
  return box;
}

function offer(row) {
  const o = row[0];
  const free = row.filter(can);
  const box = o.admin ? el('span', { className: 'no-tick' }) : tick(free, free.filter((r) => picked.has(r.path)).length, o.title, o.path);
  const idle = o.idleDays == null ? '' : o.idleDays < 1 ? ' You worked on it today.' : ` Not changed for ${span(o.idleDays)}.`;
  return el('div', { className: `item${can(o) ? '' : ' wait'}${o.admin ? ' locked' : ''}`, title: row.map((r) => r.path).join('\n') },
    el('label', {}, box, el('span', { className: 'label' }, el('b', {}, o.title),
      el('small', {}, o.open ? `${o.close} is open. Close it to clear this.` : o.why + idle))),
    key(el('button', { className: 'icon reveal', title: 'Show in File Explorer', ariaLabel: `Show ${o.title} in File Explorer`, onclick: () => app.reveal(o) }, icon('open')), `reveal ${o.path}`),
    el('span', { className: 'size' }, size(total(row))));
}

function pick(list, on) {
  for (const o of list) on ? picked.add(o.path) : picked.delete(o.path);
  draw();
}

function progress(foot) {
  const [bar, now, stop] = foot.children;
  bar.firstChild.style.setProperty('width', `${(working.done / Math.max(1, working.total)) * 100}%`);
  now.textContent = working.stop ? 'Stopping after this one' : working.now || 'Starting';
  stop.disabled = working.stop;
}
// Moves the bar without drawing the page again, or a click on Stop that is held
// meanwhile would be lost. Says whether there was a bar to move.
function advance() {
  const feet = working ? $('space').querySelectorAll('footer.working') : [];
  feet.forEach(progress);
  return feet.length > 0;
}

function action(on, more) {
  if (working) {
    const foot = el('footer', { className: 'working' }, el('div', { className: 'bar' }, el('i')), el('span'),
      key(el('button', { className: 'pill', onclick: () => call('stop_cleaning') }, 'Stop'), 'stop'));
    progress(foot);
    return foot;
  }
  return el('footer', {}, more || null, key(el('button', { className: 'go', disabled: !on.length || loading, onclick: () => askClean(on) },
    on.length ? `Move ${size(total(on))} to the Recycle Bin` : 'Tick what you want to clear'), more ? 'go' : 'go projects'));
}

// ---- the Recycle Bin ----

const undo = () => bins().filter((b) => b.undo);
// Registry entries are on no drive, so they show whichever drives are chosen.
const undoCount = () => undo().reduce((n, b) => n + b.undo, 0) + (data?.registry || 0);

function bin() {
  const thrown = bins();
  const ourCount = undoCount();
  if (!thrown.length && !ourCount) return null;
  const items = thrown.reduce((n, b) => n + b.items, 0);
  return el('section', { className: 'panel', ariaLabel: 'Recycle Bin' }, el('div', { className: 'rows' }, el('div', { className: 'group k2' }, el('div', { className: 'head' },
    el('span', { className: 'chip' }, icon('bin')),
    el('span', { className: 'label' }, el('b', {}, 'Recycle Bin'), el('small', {}, items ? `${plural(items, 'deleted thing')}. They take up space until the bin is emptied.` : 'Empty.')),
    ...(items ? [el('span', { className: 'size' }, size(total(thrown))),
      el('button', { className: 'pill', onclick: () => windows('bin') }, 'Look inside'),
      key(el('button', { className: 'pill', disabled: !!working, onclick: askEmpty }, 'Empty'), 'empty')] : [])),
  ourCount && !result?.count ? el('div', { className: 'inner' }, el('div', { className: 'item' },
    el('span', { className: 'label' }, el('b', {}, undo().length ? `${plural(ourCount, 'thing')} cleared here` : 'Registry entries cleared here'), el('small', {}, `Something not right? This puts ${ourCount > 1 || !undo().length ? 'them back where they were' : 'it back where it was'}.`)),
    key(el('button', { className: 'pill', disabled: !!working || loading, onclick: putBack }, returning ? 'Putting back' : 'Put back'), 'put back'))) : null)));
}

// ---- project folders ----

function projects() {
  const list = offers(false);
  if (!list.length) return null;
  const on = list.filter((o) => picked.has(o.path));
  const shown = open.has('projects');
  return el('section', { className: 'panel', ariaLabel: 'For developers' },
    el('div', { className: 'rows' }, el('div', { className: 'group k7' },
      el('div', { className: 'head' }, el('span', { className: 'chip' }, icon('code')),
        el('span', { className: 'label' }, el('b', {}, 'For developers'), el('small', {}, 'Packages and build files in code projects. After clearing one, that project needs a new install or build.')),
        el('span', { className: 'size' }, size(total(list))), arrow('projects', 'For developers')),
      shown ? el('div', { className: 'inner' }, ...merge(list).map(offer)) : null)),
    shown ? action(on) : null);
}

// ---- asking first ----

async function askClean(on) {
  const list = data.list;
  const work = on.some((o) => !o.safe);
  const lines = work
    ? merge(on).map((r) => el('div', { className: 'line' }, el('span', {}, el('b', {}, r[0].title), el('small', {}, r[0].why)), el('span', { className: 'size' }, size(total(r)))))
    : GROUPS.map((g) => [g, on.filter((o) => o.group === g.key)]).filter((x) => x[1].length)
      .map(([g, some]) => el('div', { className: 'line' }, el('span', {}, el('b', {}, g.name), el('small', {}, g.key === 'temp' ? 'You shouldn\'t notice anything.' : g.after)), el('span', { className: 'size' }, size(total(some)))));
  const yes = await ask(work ? 'These need work to get back' : `Move ${size(total(on))} to the Recycle Bin?`, [
    el('div', { className: 'lines tall' }, ...lines),
    el('p', { className: 'after' }, 'Nothing is deleted for good yet. This page can put it all back until the Recycle Bin is emptied.'),
  ], [{ text: 'Cancel', say: '', first: true }, { text: 'Move to Recycle Bin', say: 'yes', look: 'main' }]);
  if (!yes) return;
  // The list was redrawn behind the dialog, so what was agreed to may differ.
  if (data.list !== list) return app.say('The list changed while you were deciding. Check it and try again.');
  result = null;
  app.say('');
  try { await call('clean', { list, chosen: on.map((o) => o.id) }); } catch (e) { old = true; app.say(String(e)); return load(); }
  watch();
}

async function watch() {
  working = { done: 0, total: 1, now: '' };
  draw();
  while (working) {
    try { working = await call('cleaning'); } catch (e) { app.say(String(e)); break; }
    if (!working.running) break;
    advance();
    await new Promise((r) => setTimeout(r, 250));
  }
  result = working;
  working = null;
  picked.clear();
  $('space').scrollTop = 0;
  await app.recount();
}

function outcome() {
  if (!result) return null;
  const r = result;
  const [title, text] = r.emptied != null ? [`${size(r.emptied)} freed`, '']
    : r.back != null ? [r.back ? `${plural(r.back, 'thing')} put back` : 'Nothing was put back', '']
      : r.count ? [`Moved ${size(r.moved)} to the Recycle Bin`, 'Use your PC for a while. If all is well, empty the bin to get the space. If not, put it all back.']
        : ['Nothing was moved', ''];
  return el('section', { className: 'outcome', role: 'status' },
    el('b', {}, title), text ? el('p', {}, text) : null,
    r.left?.length ? el('details', { open: r.left.length < 4 }, el('summary', {}, `${plural(r.left.length, 'thing')} stayed where ${r.left.length > 1 ? 'they were' : 'it was'}`),
      ...r.left.slice(0, 30).map((l) => el('p', { title: l.path }, el('b', {}, l.title), `${l.bytes ? `, ${size(l.bytes)}.` : ''} ${l.why}`))) : null,
    r.count && undoCount() ? el('div', { className: 'buttons' }, key(el('button', { className: 'pill main', disabled: returning, onclick: putBack }, returning ? 'Putting it back' : 'Put it all back'), 'back')) : null,
    key(el('button', { className: 'icon', title: 'Dismiss', ariaLabel: 'Dismiss', onclick: () => { result = null; draw(); } }, '×'), 'dismiss'));
}

async function putBack() {
  if (loading || working) return;
  loading = returning = true;
  app.say('');
  draw();
  try {
    const [back, left] = await call('put_back', { roots: undo().map((b) => b.root), copies: false });
    result = { back, left };
  } catch (e) { app.say(String(e)); }
  loading = returning = false;
  await app.recount();
}

async function askEmpty() {
  const thrown = bins().filter((b) => b.items);
  const keep = new Set(thrown.map((b) => b.root));
  const rows = thrown.map((b) => {
    const box = el('input', { type: 'checkbox', checked: true });
    box.onchange = () => { box.checked ? keep.add(b.root) : keep.delete(b.root); $('ask').querySelector('.danger').disabled = !keep.size; };
    return el('label', { className: 'line' }, box, el('b', {}, b.root.slice(0, 2)), el('span', {}, plural(b.items, 'thing')), el('span', { className: 'size' }, size(b.bytes)));
  });
  const yes = await ask('Delete these for good?', [
    el('p', {}, 'This empties the whole Recycle Bin, including everything you deleted yourself. It can\'t be undone.'),
    el('div', { className: 'lines' }, ...rows),
  ], [
    { text: 'Look inside first', look: 'left', run: () => windows('bin') },
    { text: 'Cancel', say: '', first: true },
    { text: 'Delete for good', say: 'yes', look: 'danger' },
  ]);
  if (!yes) return;
  const seen = thrown.filter((b) => keep.has(b.root));
  app.say('');
  const before = total(seen);
  loading = true;
  draw();
  let after = null;
  try { await call('empty_bins', { seen: seen.map((b) => [b.root, b.items, b.bytes]) }); after = before; } catch (e) { app.say(String(e)); }
  result = after == null ? null : { emptied: after };
  loading = false;
  await app.recount();
}

// ---- the biggest things, to look at ----

function biggest() {
  const things = data.things.filter((t) => here(t.path));
  const list = KINDS.map((k) => ({ ...k, things: things.filter((t) => t.kind === k.kind) })).filter((k) => k.things.length)
    .sort((a, b) => total(b.things) - total(a.things));
  if (!list.length) return null;
  const skips = [settings.skipDownloads && 'Downloads', settings.skipWindows && 'Windows\' own files', ...(settings.skip || [])].filter(Boolean);
  return el('section', { className: 'panel', ariaLabel: 'The biggest things' },
    el('header', {}, el('h2', {}, 'Still need space?'),
      el('p', {}, 'Here is what uses the most, for you to decide about. This list only shows things. It never clears them.'),
      skips.length ? el('p', {}, `Ignored, as you chose in Settings: ${skips.slice(0, 3).join(', ')}${skips.length > 3 ? ` and ${skips.length - 3} more` : ''}.`) : null),
    el('div', { className: 'rows' }, ...list.map(kind)));
}

function kind(k) {
  const some = all.has(k.kind) ? k.things : k.things.slice(0, SHOWN);
  return el('div', { className: `group k${k.k}` },
    el('div', { className: 'head' }, el('span', { className: 'chip' }, icon(k.pic)),
      el('span', { className: 'label' }, el('b', {}, k.kind), el('small', {}, k.say)),
      el('span', { className: 'size' }, size(total(k.things))), arrow(k.kind, k.kind)),
    open.has(k.kind) ? el('div', { className: 'inner' },
      k.go ? el('button', { className: 'pill first', onclick: () => app.openApps(root) }, k.go) : null,
      ...some.map(thing),
      k.things.length > some.length ? key(el('button', { className: 'pill more', onclick: () => { all.add(k.kind); draw(); } }, `Show ${k.things.length - some.length} more`), `more ${k.kind}`) : null) : null);
}

function thing(t) {
  const shown = open.has(t.path);
  const going = offers(true).filter((o) => can(o) && inside(o.path, t.path));
  const covered = offers(true).some((o) => can(o) && inside(t.path, o.path));
  const clear = covered ? 'You can clear this at the top of this page.' : going.length ? `You can clear ${size(total(going))} of it at the top of this page.` : '';
  return el('div', { className: 'thing' },
    key(el('button', { className: 'item', title: t.path, ariaExpanded: String(shown), onclick: () => toggle(t.path) },
      el('span', { className: 'label' }, el('b', {}, t.name), el('small', { className: 'path' }, t.path)),
      el('span', { className: 'size' }, size(t.bytes)), icon('more')), `thing ${t.path}`),
    shown ? el('div', { className: 'about' },
      el('p', {}, `${t.what} ${covered ? clear : t.advice}${!covered && clear ? ` ${clear}` : ''}`),
      t.inside.length ? el('ul', {}, ...t.inside.map((i) => el('li', {}, el('span', {}, i.name), el('span', { className: 'size' }, size(i.bytes)), el('i', { style: { width: `${(i.bytes / t.bytes) * 100}%` } })))) : null,
      el('div', { className: 'buttons' },
        t.isFile ? null : el('button', { className: 'pill', onclick: () => app.openInMap(t.path) }, 'See it on the map'),
        el('button', { className: 'pill', onclick: () => app.reveal(t) }, 'Show in File Explorer'))) : null);
}
