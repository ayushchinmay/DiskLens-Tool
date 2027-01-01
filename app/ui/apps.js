// The Apps view: every app on the left, and every folder the chosen one uses
// on the right. It changes nothing on a drive.
import { face } from './faces.js';
import { call, $, el, icon, plural, size, rootOf, ask, key, placeOf, span, split, words } from './kit.js';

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
  try { data = await call('apps'); } catch (e) { app.say(String(e)); }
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
  const one = drawWho();
  drawOne(one);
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
  const b = key(el('button', { className: 'app', onclick: () => choose(a) },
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
  return '';
}

function drawOne(a) {
  const box = $('one');
  if (!a) return blank(box, data ? 'Pick an app' : '', data ? 'Its folders show up here.' : '');
  const inside = a.parts.filter((p) => p !== a.name).sort();
  const clear = a.spots.reduce((n, s) => n + s.clear, 0);
  const where = [...new Set(a.spots.filter((s) => s.clear).map((s) => rootOf(s.path)))];
  const buttons = [];
  if (a.steamId) buttons.push(key(el('button', { className: 'pill', onclick: () => call('open_steam', { id: a.steamId }).catch((e) => app.say(String(e))) }, 'Open in Steam'), 'remove'));
  else if (a.kind === 'app') buttons.push(key(el('button', { className: 'pill', title: 'Opens Windows\' own list. DiskLens Tool never uninstalls anything itself.', onclick: () => call('open_windows', { page: 'apps' }).catch((e) => app.say(String(e))) }, 'Uninstall in Windows Settings'), 'remove'));
  const note = about(a);
  box.className = 'panel';
  box.dataset.name = a.name;
  box.replaceChildren(
    el('header', {},
      el('div', { className: 'title' }, face(a, true), el('div', {}, el('h1', {}, a.name), a.maker && a.maker !== a.name ? el('small', {}, a.maker) : null)),
      el('strong', {}, size(a.bytes)), el('span', {}, `in ${plural(a.spots.length, 'place')}${root ? ` on drive ${root[0]}` : ''}`),
      bar(a.spots, () => box),
      note ? el('p', {}, note) : null,
      inside.length > 1 ? el('details', { className: 'parts' }, el('summary', {}, `Covers ${plural(inside.length, 'installed item')}`), el('p', {}, `${words(inside)}.`)) : null,
      buttons.length ? el('div', { className: 'buttons' }, ...buttons) : null),
    el('div', { className: 'scroll' },
      clear >= SMALL ? el('div', { className: 'outcome clear' }, el('span', {}, el('b', {}, size(clear)), ' of this is safe to clear.'),
        key(el('button', { className: 'pill', onclick: () => app.openSpace(where.length === 1 ? where[0] : '') }, 'Free up space'), 'clear')) : null,
      // The biggest group first, since that's where the space went.
      ...ROLES.map((r) => [r, a.spots.filter((s) => s.role === r.key)]).sort((x, y) => total(y[1]) - total(x[1])).map(([r, spots]) => role(r, a, spots))));
}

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

function spot(s, a) {
  const leaf = s.path.split('\\').at(-1);
  const tags = [];
  if (s.clear >= SMALL) tags.push(el('em', { className: 'safe' }, `${size(s.clear)} is safe to clear`));
  if (s.how === 'you') tags.push(el('em', {}, 'Sorted by you'));
  if (s.how === 'name') tags.push(el('em', { className: 'care', title: 'Nothing recorded this folder, but it has the same name as the app.' }, icon('warn'), 'Matched by name only'));
  if (years(s) > 365) tags.push(el('em', {}, `Unchanged for ${span(Math.floor(years(s)))}`));
  const unsure = ['name', 'none', 'you'].includes(s.how);
  const fix = a.kind === 'windows' ? null : key(el('button', { className: `whose${unsure ? '' : ' quiet'}`, onclick: () => askWhose(s, a) }, a.kind === 'unknown' ? 'I know whose this is' : 'Wrong app?'), `whose ${s.path}`);
  return el('div', { className: 'spot' },
    key(el('button', { className: 'to', title: 'Open in the map', onclick: () => app.openInMap(s.path) },
      el('b', {}, leaf, el('i', {}, placeOf(s.path))), el('small', {}, s.path)), `spot ${s.path}`),
    el('span', { className: 'size' }, size(s.bytes)),
    el('button', { className: 'icon reveal', title: 'Show in File Explorer', ariaLabel: `Show ${leaf} in File Explorer`, onclick: () => app.reveal(s) }, icon('open')),
    s.tip ? el('p', {}, s.tip) : null,
    tags.length || (unsure && fix) ? el('span', { className: 'tags' }, ...tags, unsure ? fix : null) : null,
    unsure ? null : fix);
}

// ---- putting mistakes right ----

async function answer(path, name) {
  app.say('');
  try { await call('answer', { path, app: name }); } catch (e) { app.say(String(e)); }
  await load();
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
  await load();
}
