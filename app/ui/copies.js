// Copies on the Files page: files that hold exactly the same, whatever they are
// called, and clearing the ones the user picks.
//
// Nothing starts ticked, one of each always stays, and nothing moves without a
// yes in the dialog.
import { call, el, icon, key, plural, size, day, ask, upOf, leaf } from './kit.js';

const MORE = 100;          // sets to list at first, and with each "Show more"

let app;                   // what main.js lends us
let page;                  // what files.js lends us
let root = '';             // '' is every drive
let drives = [];
let text = '';
let only = '';             // one type, or one ending such as .mp4
let most = MORE;
let data = null;
let asked = 0;
let timer;
let seen = '';             // what `data` was asked about
let meter = null;          // the progress bar on screen
let working = null;        // a clean-up in progress
let result = null;         // how the last one went
let returning = false;     // putting things back
const picked = new Map();  // what the user ticked: 'set file' to both

const id = (t, f) => `${t.id} ${f.id}`;
// Clearing one of these could stop something from working.
const needed = (f) => !!f.app || f.needed;
// "pictures on drive E", for a drive and a type that may both be empty.
const what = (s) => `${s.only ? page.named(s.only) : s.root ? 'files' : 'all files'}${s.root ? ` on drive ${s.root[0]}` : ''}`;
const total = (list) => list.reduce((n, p) => n + p.file.bytes, 0);

export function begin(given, lent) {
  app = given;
  page = lent;
  // Some may have been deleted or moved while the window was behind others.
  addEventListener('focus', () => { if (page.shown() && data?.number && !data.running && !working) load(); });
}

export function show(where, now, want, type) {
  // A tick that can't be seen could clear something by mistake.
  if (where !== root || want !== text || type !== only) { picked.clear(); most = MORE; }
  [root, drives, text, only] = [where, now, want, type];
  load();
}

async function load() {
  const mine = ++asked;
  clearTimeout(timer);
  let got;
  try { got = await call('copies', { root, text, only, most }); } catch (e) { return app.say(String(e)); }
  if (mine !== asked) return;
  if (got.number !== data?.number || got.running) picked.clear();
  const about = [root, text, only, most].join('|');
  const same = (got.running || got.busy != null) && seen === about && ['number', 'running', 'busy', 'stopped', 'count'].every((k) => JSON.stringify(data?.[k]) === JSON.stringify(got[k]));
  seen = about;
  data = got;
  const there = new Set(got.sets.flatMap((t) => t.files.map((f) => id(t, f))));
  for (const k of picked.keys()) if (!there.has(k)) picked.delete(k);
  if (!page.shown()) return;
  if (!same || (got.running && !advance())) page.redraw();
  if (got.running || got.busy != null) timer = setTimeout(load, 500);
}

async function find() {
  result = null;
  app.say('');
  try { await call('find_copies', { root, only }); } catch (e) { app.say(String(e)); }
  load();
}

// ---- drawing ----

export function draw(box, tabs) {
  const again = data?.number && !data.running && !working;
  const wider = data?.running && (data.scope.only !== only || data.scope.root !== root);
  const row = el('div', { className: 'row-of' }, tabs,
    only ? key(el('button', { className: 'pill', onclick: page.allTypes }, 'Show all types'), 'all types') : null,
    wider ? key(el('button', { className: 'pill', title: 'Stops comparing everything else, so this is quicker', onclick: find }, `Compare only ${what({ root, only })}`), 'narrow') : null,
    again ? key(el('button', { className: 'pill', onclick: find }, 'Look again'), 'again') : null);
  if (!data) return box.replaceChildren(el('header', {}, el('strong', {}, 'Looking'), row));
  if (!data.number) {
    return box.replaceChildren(el('header', {}, el('strong', {}, 'Copies'), row), ...[undoLine()].filter(Boolean),
      el('div', { className: 'start' }, el('h1', {}, 'Find files you have twice'),
        el('p', {}, root ? `This looks for copies of ${only ? `the ${page.named(only)}` : 'what is'} on drive ${root[0]}${drives.length > 1 ? ', also on your other drives' : ''}. It compares what is in the files, whatever they are called. You can keep using your PC.`
          : only ? `This looks at ${page.named(only)} only, which is quicker. It compares what is in them, whatever they are called. You can keep using your PC.`
            : `This compares what is in your files, whatever they are called. It can take a while. You can keep using your PC. To be quicker, pick ${drives.length > 1 ? 'a drive or a type' : 'a type on the left'} first.`),
        data.busy ? el('p', {}, `The app is comparing ${what(data.busy)} now. Starting this stops that.`) : null,
        key(el('button', { className: 'pill main', onclick: find }, 'Find copies'), 'find')));
  }
  const sets = data.sets;
  const none = !sets.length;
  box.replaceChildren(
    el('header', {},
      el('strong', {}, !none ? size(data.extra) : data.running ? 'Looking' : data.stopped ? 'None so far' : 'No copies'),
      none ? null : el('span', {}, `in copies${only || root ? ` of ${what({ root, only })}` : ''}${data.running ? ' so far' : ''}`),
      row,
      data.running ? el('p', {}, 'You can keep using your PC.') : none ? null : el('p', {}, 'These hold exactly the same. Tick the ones you don\'t need. One of each always stays.'),
      data.stopped && !data.running ? el('p', {}, 'You stopped early, so there may be more.') : null),
    el('div', { className: 'scroll' }, ...[
      outcome() || undoLine(),
      ...sets.map(set),
      none && !data.running ? el('div', { className: 'empty' }, text ? 'No copies match that.' : data.stopped ? 'None were found before you stopped.' : only || root ? `No copies of ${what({ root, only })} were found.` : 'None of your files of 1 MB or more is there twice.') : null,
      data.count > sets.length ? key(el('button', { className: 'pill more', onclick: () => { most += MORE; load(); } }, `Show more of ${plural(data.count, 'set')}`), 'more') : null,
      data.running ? null : el('p', { className: 'foot' }, ['Files under 1 MB are not compared, nor what belongs to Windows, apps and games.',
        data.unread ? `${plural(data.unread, 'file')} could not be read, mostly because something is using ${data.unread > 1 ? 'them' : 'it'}.` : ''].filter(Boolean).join(' ')),
    ].filter(Boolean)),
    ...[footer(none)].filter(Boolean));
}

function set(t) {
  const going = t.files.filter((f) => picked.has(id(t, f))).length;
  // Said once if it goes for all of them, or else next to the ones it is about.
  const all = t.files.every(needed) && t.files.some((f) => !f.app);
  return el('section', { className: 'twin' },
    el('div', { className: 'role' }, el('b', {}, t.name), el('span', { className: 'size', title: 'What you get back if only one stays' }, size(t.extra)),
      el('small', {}, `${t.files.length} times, ${size(t.length)} each`),
      all ? el('small', { className: 'care' }, icon('warn'), 'Apps or projects may need each one where it is.') : null),
    ...t.files.map((f) => one(t, f, going, all)));
}

function one(t, f, going, all) {
  const k = id(t, f);
  const on = picked.has(k);
  const last = !on && going === t.files.length - 1;
  const box = key(el('input', { type: 'checkbox', checked: on, disabled: last || data.running || !!working, ariaLabel: `Clear ${f.path}` }), `copy ${k}`);
  box.onchange = () => { box.checked ? picked.set(k, { set: t, file: f }) : picked.delete(k); page.redraw(); };
  const name = leaf(f.path);
  const about = [name === t.name ? '' : `Called "${name}"`, f.created > 0 ? `Here since ${day(f.created)}` : ''].filter(Boolean).join('. ');
  const who = f.app ? f.app.name : f.needed && !all ? 'An app or project' : '';
  return el('div', { className: 'item', title: last ? 'One always has to stay' : f.path },
    el('label', {}, box, el('span', { className: 'label' }, el('b', {}, upOf(f.path)), el('small', {}, about), who ? el('small', { className: 'care' }, icon('warn'), `${who} may need this one.`) : null)),
    going ? el('span', { className: `fate${on ? '' : ' stays'}` }, on ? 'Goes' : 'Stays') : null,
    el('button', { className: 'icon reveal', title: 'Show in File Explorer', ariaLabel: `Show ${f.path} in File Explorer`, onclick: () => app.reveal(f) }, icon('open')));
}

// How far along the clean-up or the check is, and what to say about it.
function progress() {
  if (working) return [working.done / Math.max(1, working.total), working.stop ? 'Stopping after this one' : working.now || 'Starting'];
  // Reading whole files takes nearly all of the time.
  const part = data.done / Math.max(1, data.total);
  return [[0, part * 0.05, 0.05 + part * 0.15, 0.2 + part * 0.8][data.step],
    data.stopped ? 'Stopping' : data.step < 3 ? 'Looking for files of the same size' : `Comparing, ${size(data.done)} of ${size(data.total)}`];
}
// Moves the bar without drawing anything again, or a click on Stop could fall
// between two buttons.
function advance() {
  if (!meter?.fill.isConnected) return false;
  const [share, words] = progress();
  meter.fill.style.setProperty('width', `${Math.min(1, share) * 100}%`);
  meter.words.textContent = words;
  return true;
}

function footer(none) {
  if (working || data.running) {
    meter = { fill: el('i'), words: el('span') };
    const stop = () => (working ? call('stop_cleaning') : call('stop_copies', { check: data.number }).then(load));
    const bar = el('footer', {}, el('div', { className: 'bar' }, meter.fill), meter.words,
      key(el('button', { className: 'pill', disabled: working ? working.stop : data.stopped, onclick: stop }, 'Stop'), 'stop'));
    const [share, words] = progress();
    meter.fill.style.setProperty('width', `${Math.min(1, share) * 100}%`);
    meter.words.textContent = words;
    return bar;
  }
  if (none) return null;
  const list = [...picked.values()];
  return el('footer', {}, key(el('button', { className: 'go', disabled: !list.length, onclick: askClear }, list.length ? `Move ${size(total(list))} to the Recycle Bin` : 'Tick what you want to clear'), 'go'));
}

// ---- clearing ----

async function askClear() {
  const list = [...picked.values()];
  const number = data.number;
  const sets = [...new Set(list.map((p) => p.set))];
  const lines = sets.map((t) => {
    const go = list.filter((p) => p.set === t);
    const stay = t.files.filter((f) => !go.some((p) => p.file.id === f.id));
    return el('div', { className: 'line' }, el('span', {}, el('b', {}, t.name),
      ...go.map((p) => el('small', {}, `Goes: ${p.file.path}`)), el('small', {}, `Stays: ${stay[0].path}${stay.length > 1 ? ` and ${stay.length - 1} more` : ''}`)),
    el('span', { className: 'size' }, size(total(go))));
  });
  const needy = list.filter((p) => needed(p.file)).length;
  const yes = await ask(`Move ${plural(list.length, 'file')} to the Recycle Bin?`, [
    el('div', { className: 'lines tall' }, ...lines),
    needy ? el('p', { className: 'after note' }, icon('warn'), el('span', {}, `${needy === 1 ? 'An app or project may need' : 'Apps or projects may need'} ${list.length === 1 ? 'this file' : needy === list.length ? 'these files' : `${needy === 1 ? 'one' : needy} of these files`}. If something stops working, use Put back.`)) : null,
    el('p', { className: 'after' }, 'Nothing is deleted for good yet. This page can put it all back until the Recycle Bin is emptied.'),
  ], [{ text: 'Cancel', say: '', first: true }, { text: 'Move to Recycle Bin', say: 'yes', look: 'main' }]);
  if (!yes) return;
  result = null;
  app.say('');
  try { await call('clear_copies', { check: number, chosen: list.map((p) => [p.set.id, p.file.id]) }); } catch (e) { app.say(String(e)); return load(); }
  watch();
}

async function watch() {
  working = { done: 0, total: 1, now: '' };
  if (page.shown()) page.redraw();
  while (working) {
    const was = working.stop;
    try { working = await call('cleaning'); } catch (e) { app.say(String(e)); break; }
    if (!working.running) break;
    if (page.shown() && (was !== working.stop || !advance())) page.redraw();
    await new Promise((r) => setTimeout(r, 250));
  }
  result = working;
  working = null;
  picked.clear();
  await app.recount();
}

function outcome() {
  if (!result) return null;
  const r = result;
  const [title, words] = r.back != null ? [r.back ? `${plural(r.back, 'file')} put back` : 'Nothing was put back', '']
    : r.count ? [`Moved ${size(r.moved)} to the Recycle Bin`, 'You get the space once the bin is emptied, on the Free up space page.'] : ['Nothing was moved', ''];
  return el('section', { className: 'outcome', role: 'status' },
    el('b', {}, title), words ? el('p', {}, words) : null,
    r.left?.length ? el('details', { open: !r.count && !r.back }, el('summary', {}, `${plural(r.left.length, 'file')} stayed where ${r.left.length > 1 ? 'they were' : 'it was'}`),
      ...r.left.slice(0, 30).map((l) => el('p', { title: l.path }, el('b', {}, l.title), ` ${l.why}`))) : null,
    (r.count || r.left?.length) && data.undo ? el('div', { className: 'buttons' }, key(el('button', { className: 'pill main', disabled: returning, onclick: putBack }, returning ? 'Putting back' : 'Put back'), 'back')) : null,
    key(el('button', { className: 'icon', title: 'Dismiss', ariaLabel: 'Dismiss', onclick: () => { result = null; page.redraw(); } }, '×'), 'dismiss'));
}

function undoLine() {
  if (!data.undo || data.running || working) return null;
  return el('div', { className: 'item undo' }, el('span', { className: 'label' }, el('b', {}, `${plural(data.undo, 'file')} cleared here`), el('small', {}, 'Changed your mind? This puts them back where they were.')),
    key(el('button', { className: 'pill', disabled: returning, onclick: putBack }, returning ? 'Putting back' : 'Put back'), 'back'));
}

async function putBack() {
  if (working || returning) return;
  returning = true;
  app.say('');
  page.redraw();
  try {
    const [back, left] = await call('put_back', { roots: drives.map((d) => d.root), copies: true });
    result = { back, left };
  } catch (e) { app.say(String(e)); }
  returning = false;
  await app.recount();
}
