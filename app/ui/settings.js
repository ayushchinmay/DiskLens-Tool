// What the user chose, and the window where they choose it. Every choice takes
// effect at once.
import { call, $, el, icon, key } from './kit.js';

let app;                   // what main.js lends us
let trouble = '';          // what went wrong, said where the user is looking
export let chosen = {};
const heard = [];

/// Runs this now and after every change.
export function follow(f) { heard.push(f); }

export async function begin(lent) {
  app = lent;
  chosen = await call('settings');
  $('gear').onclick = open;
  for (const f of heard) f(chosen);
}

/// Changes some choices, and shows everything again if other places count now.
export async function set(some) {
  const was = chosen;
  chosen = { ...chosen, ...some };
  try { await call('set_settings', { new: chosen }); } catch (e) {
    chosen = was;
    tell(String(e));
  }
  for (const f of heard) f(chosen);
  if ('skip' in some || 'skipDownloads' in some || 'skipWindows' in some) await app.recount();
  if ($('ask').open && $('ask').className === 'settings') draw();
}

function tell(text) {
  if (!$('ask').open || $('ask').className !== 'settings') return app.say(text);
  trouble = text;
  draw();
}

const same = (a, b) => a.toLowerCase() === b.toLowerCase();
export const skips = (path) => (chosen.skip || []).some((p) => same(p, path));
export const skip = (path) => set({ skip: [...(chosen.skip || []).filter((p) => !same(p, path)), path] });
export const unskip = (path) => set({ skip: chosen.skip.filter((p) => !same(p, path)) });

// ---- the window ----

function open() {
  const d = $('ask');
  d.className = 'settings';
  trouble = '';
  draw();
  d.onclose = () => { d.className = ''; };
  // A click beside it closes it. Nothing here needs saving.
  d.onclick = (e) => { if (e.target === d && e.detail) d.close(); };
  d.showModal();
}

function draw() {
  const d = $('ask');
  const focus = document.activeElement?.dataset?.key;
  const at = d.scrollTop;
  const pick = (name, what, list) => el('div', { className: 'line' }, el('b', { id: `set-${what}` }, name),
    el('div', { className: 'kinds', role: 'group', ariaLabel: name }, ...list.map(([id, text]) => {
      const b = key(el('button', { onclick: () => set({ [what]: id }) }, text), `${what} ${id}`);
      const now = list.some((l) => l[0] === chosen[what]) ? chosen[what] : list[0][0];
      b.setAttribute('aria-pressed', String(id === now));
      return b;
    })));
  const turn = (what, name, more) => el('label', { className: 'line' },
    el('span', {}, el('b', {}, name), more ? el('small', {}, more) : null),
    key(el('input', { type: 'checkbox', className: 'switch', role: 'switch', checked: !!chosen[what], onchange: (e) => set({ [what]: e.target.checked }) }), what));
  d.replaceChildren(
    el('h2', { id: 'ask-title' }, 'Settings'),
    el('h3', {}, 'Look'),
    el('div', { className: 'lines' },
      pick('Theme', 'theme', [['', 'Same as Windows'], ['light', 'Light'], ['dark', 'Dark']]),
      pick('Map colours', 'colours', [['', 'Soft'], ['vivid', 'Vivid']]),
      pick('Folders on the map', 'detail', [['', 'Fewer'], ['more', 'More']])),
    el('h3', {}, 'Places to ignore'),
    el('p', {}, 'DiskLens Tool won\'t add these to your totals or suggest clearing them. Your files stay where they are.'),
    el('div', { className: 'lines' },
      turn('skipDownloads', 'My Downloads folder'),
      turn('skipWindows', 'Windows\' own files'),
      ...(chosen.skip || []).map((p) => el('div', { className: 'line' },
        el('span', { className: 'path' }, p),
        key(el('button', { className: 'pill', ariaLabel: `Stop ignoring ${p}`, onclick: () => unskip(p) }, 'Remove'), `skip ${p}`))),
      el('div', { className: 'line' }, key(el('button', { className: 'pill', onclick: async () => {
        trouble = '';
        const path = await call('pick_folder');
        if (path && path.length <= 3) return tell('A whole drive can\'t be ignored. Choose a folder on it.');
        if (path) await skip(path);
      } }, icon('folder'), 'Choose a folder to ignore'), 'add'))),
    trouble ? el('p', { className: 'note', role: 'alert' }, icon('warn'), el('span', {}, trouble)) : '',
    el('h3', {}, 'Scanning'),
    el('div', { className: 'lines' },
      turn('fast', 'Faster full scans', 'Windows asks for your permission before each one. It only reads your drives.')),
    el('div', { className: 'buttons' }, key(el('button', { className: 'pill main', onclick: () => d.close() }, 'Done'), 'done')));
  d.scrollTop = at;
  const back = focus && [...d.querySelectorAll('[data-key]')].find((n) => n.dataset.key === focus);
  (back || d.querySelector('[data-key="done"]')).focus({ preventScroll: true });
}
