// Uninstalling an app, in one dialog after another: its own uninstaller first,
// and then whatever that left behind. Nothing starts ticked, and what goes can
// be put back.
import { call, $, el, icon, key, plural, size, ask, leaf } from './kit.js';

const HOW = {
  own: 'This starts its own uninstaller. Some ask questions first, and some begin right away.',
  windows: 'This opens Windows\' list of apps. Find it there and choose Uninstall.',
  missing: 'Its uninstaller is missing. This opens an older list of Windows. Double-click it there to take it off the list.',
  steam: 'This opens Steam, which asks you to confirm.',
  epic: 'Open the Epic Games Launcher, find it in your library and choose Uninstall.',
};
const WAIT = {
  own: 'Follow the steps in its uninstaller.',
  windows: 'Find it in Windows\' list and choose Uninstall.',
  missing: 'Double-click it in the list that opened, and choose Yes.',
  steam: 'Confirm it in Steam.',
  epic: 'Uninstall it in the Epic Games Launcher.',
};
const SORTS = [
  { key: 'program', name: 'Leftover program files', k: 3, say: 'Nothing needs these any more.' },
  { key: 'data', name: 'Settings and data', k: 6, say: 'May hold sign-ins, history or things you made in the app. Keep them if you might install it again.' },
  { key: 'unsure', name: 'Maybe from this app', k: 1, say: 'Other apps may use these, so they stay. Look inside before you delete one yourself.' },
  { key: 'admin', name: 'Only for an administrator', k: 0, say: 'Delete these in File Explorer. Windows asks for permission first.' },
  { key: 'yours', name: 'Your files and saves', k: 4, say: 'These stay where they are.' },
];
// What is in the registry. It has no size worth telling.
const TRACES = {
  settings: { name: 'Its settings', say: 'May hold a licence key or progress in a game. Keep them if you might install it again.' },
  links: { name: 'Links that lead nowhere', say: 'They pointed to the app, such as to start it with Windows or to open a kind of file.' },
  everyone: { name: 'For everyone on this PC', say: 'Only an administrator can remove these, so they stay.' },
};
const can = (l) => l.sort === 'program' || l.sort === 'data';
const total = (list) => list.reduce((n, i) => n + i.bytes, 0);
const entries = (n) => (n === 1 ? '1 registry entry' : plural(n, 'registry entrie'));
const pause = (ms) => new Promise((r) => setTimeout(r, ms));
const bar = () => el('div', { className: 'bar' }, el('i'));
const DONE = { text: 'Done', say: '', look: 'main', first: true };

let app;                   // what main.js lends us
export function begin(given) { app = given; }

export async function uninstall(a) {
  const item = await choose(a);
  if (!item) return;
  app.say('');
  try { await steps(item); } catch (e) { $('ask').close(); app.say(String(e)); }
  await app.recount();
}

async function steps({ token, way, name }) {
  const number = await call('uninstall', { item: token });
  const stop = {};
  const going = untilGone(number, stop);
  stop.now = await during(`Uninstalling ${name}`, [bar(), el('p', {}, `${WAIT[way]} This goes on by itself when it's done.`),
    el('p', { className: 'quiet' }, 'Changed your mind? Cancel it there, then stop waiting here.')], [{ text: 'Stop waiting', say: '' }], going);
  if (stop.now) return;
  await going;

  const looking = call('left_behind', { number });
  if (await during(`${name} is uninstalled`, [bar(), el('p', {}, 'Looking for what it left behind.')], [{ text: 'Skip this', say: '' }], looking)) return;
  const chosen = await askLeft(name, await looking);
  if (!chosen) return;

  await call('clear_left', { number, ...chosen });
  const now = el('p', { className: 'path' });
  const moving = untilMoved(now);
  await during('Clearing up', [bar(), now], [{ text: 'Stop', run: () => call('stop_cleaning') }], moving);
  await told(await moving);
}

/// Shows a dialog for as long as `work` takes. Says whether the user closed it
/// before that.
async function during(title, body, buttons, work) {
  let early = true;
  const over = () => { if (early) { early = false; $('ask').close(); } };
  work.then(over, over);
  await ask(title, body, buttons);
  const closed = early;
  early = false;
  return closed;
}

// ---- which one ----

async function choose(a) {
  const many = a.items.length > 1;
  let item = many ? null : a.items[0];
  const how = el('p');
  const care = el('p', { className: 'note' }, icon('warn'), el('span', {}, 'Other apps may need this to run. If you aren\'t sure, keep it.'));
  const tell = () => {
    how.textContent = item ? HOW[item.way] : 'Pick one first.';
    care.hidden = !item?.shared;
  };
  tell();
  const rows = many ? a.items.map((i) => {
    const box = el('input', { type: 'radio', name: 'which' });
    box.onchange = () => { item = i; tell(); $('ask').querySelector('.main').disabled = false; };
    return el('label', { className: 'line' }, box, el('span', {}, el('b', {}, i.name)));
  }) : [];
  const asked = ask(many ? `What do you want to uninstall from ${a.name}?` : `Uninstall ${item.name}?`, [
    many ? el('div', { className: 'lines tall' }, ...rows) : null,
    how, care,
    el('p', {}, 'After that, you see what it left behind and choose what goes.'),
  ], [{ text: 'Cancel', say: '', first: true }, { text: 'Uninstall', say: 'yes', look: 'main' }]);
  $('ask').querySelector('.main').disabled = many;
  return await asked ? item : null;
}

/// Waits until Windows no longer lists it.
async function untilGone(number, stop) {
  let closing = 0;
  while (!stop.now) {
    const s = await call('uninstalling', { number });
    // Some take it off the list first and remove the files after that.
    if (s.gone && (!s.open || ++closing > 10)) return pause(1000);
    await pause(700);
  }
}

// ---- what it left ----

/// Returns which ones should go, by number, or nothing.
async function askLeft(name, { files, registry }) {
  if (!files.some((l) => l.sort !== 'yours') && !registry.some((t) => t.what !== 'everyone')) {
    await ask(`${name} is uninstalled`, [el('p', {}, 'It left nothing behind to clear.'), ...part(SORTS.at(-1), files)], [DONE]);
    return null;
  }
  const on = new Set();
  const main = () => {
    const b = $('ask').querySelector('.main');
    const some = files.filter((l) => on.has(l));
    const notes = registry.filter((t) => on.has(t)).reduce((n, t) => n + t.count, 0);
    b.disabled = !on.size;
    b.textContent = !on.size ? 'Tick what should go' : !notes ? `Move ${size(total(some))} to the Recycle Bin`
      : some.length ? `Clear ${size(total(some))} and ${entries(notes)}` : `Clear ${entries(notes)}`;
  };
  const asked = ask(`${name} is uninstalled`, [
    el('p', {}, 'This is still on your PC.'),
    el('div', { className: 'left' }, ...SORTS.flatMap((s) => part(s, files.filter((l) => l.sort === s.key), on, main)), ...traces(registry, on, main)),
  ], [{ text: 'Leave everything', say: '', first: true }, { text: '', say: 'yes', look: 'main' }]);
  $('ask').className = 'wide';
  main();
  if (!await asked || !on.size) return null;
  const chosen = (list) => [...list.keys()].filter((n) => on.has(list[n]));
  return { files: chosen(files), registry: chosen(registry) };
}

function tick(l, on, changed) {
  const box = el('input', { type: 'checkbox' });
  box.onchange = () => { box.checked ? on.add(l) : on.delete(l); changed(); };
  return box;
}

function traces(list, on, changed) {
  if (!list.length) return [];
  return [
    el('div', { className: 'role k5' }, el('i'), el('b', {}, 'Registry entries'), el('small', {}, 'Notes that Windows keeps about apps. They take up no space, so leaving them does no harm. A backup is made first and kept for 30 days.')),
    el('div', { className: 'lines' }, ...list.map((t) => {
      const { name, say } = TRACES[t.what];
      const more = t.count - Math.min(3, t.some.length);
      return el('div', { className: 'line' }, el(t.what === 'everyone' ? 'div' : 'label', { title: t.some.join('\n') }, t.what === 'everyone' ? null : tick(t, on, changed),
        el('span', {}, el('b', {}, name), el('small', {}, say), ...t.some.slice(0, 3).map((p) => el('small', { className: 'path' }, p)), more ? el('small', { className: 'path' }, `and ${more} more`) : null),
        el('span', { className: 'size' }, t.count > 1 ? String(t.count) : '')));
    })),
  ];
}

function part(s, list, on, changed) {
  if (!list.length) return [];
  return [
    el('div', { className: `role k${s.k}` }, el('i'), el('b', {}, s.name), el('span', { className: 'size' }, size(total(list))), el('small', {}, s.say)),
    el('div', { className: 'lines' }, ...list.map((l) => el('div', { className: 'line' },
      el(can(l) ? 'label' : 'div', { title: l.why }, can(l) ? tick(l, on, changed) : null, el('span', {}, el('b', {}, leaf(l.path)), el('small', {}, l.path)), el('span', { className: 'size' }, size(l.bytes))),
      key(el('button', { className: 'icon', title: 'Show in File Explorer', ariaLabel: `Show ${leaf(l.path)} in File Explorer`, onclick: () => app.reveal(l) }, icon('open')), `left ${l.path}`)))),
  ];
}

/// Waits for the clean-up, and shows what it is at.
async function untilMoved(now) {
  for (;;) {
    const c = await call('cleaning');
    if (!c.running) return c;
    now.textContent = c.stop ? 'Stopping after this one' : c.now;
    await pause(250);
  }
}

async function told(c) {
  const title = c.count ? `Moved ${size(c.moved)} to the Recycle Bin` : c.entries ? `Cleared ${entries(c.entries)}` : 'Nothing was cleared';
  const undo = [c.count ? 'until the Recycle Bin is emptied' : '', c.entries ? `${c.count ? 'and the registry entries ' : ''}for 30 days` : ''].filter(Boolean).join(', ');
  const said = await ask(title, [
    c.count && c.entries ? el('p', {}, `Also cleared ${entries(c.entries)}, after making a backup.`) : null,
    undo ? el('p', {}, `Something not right? Free up space can put it back ${undo}.`) : null,
    c.left.length ? el('p', {}, `${plural(c.left.length, 'thing')} stayed:`) : null,
    c.left.length ? el('div', { className: 'lines tall' }, ...c.left.map((l) => el('div', { className: 'line' }, el('span', {}, el('b', {}, l.path ? leaf(l.path) : l.title), el('small', {}, l.why))))) : null,
  ], [undo ? { text: 'Open Free up space', say: 'space', look: 'left' } : null, DONE].filter(Boolean));
  if (said) app.openSpace('');
}
