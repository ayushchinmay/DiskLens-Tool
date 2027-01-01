// App icons. Each is asked for once, when it first comes on screen.
import { call, el, icon } from './kit.js';

// Two rows have no program behind them to take a picture from.
const OWN = { Windows: 'app', 'Temporary files': 'clock' };
const pictures = new Map();  // by app: an image, or null when there is none
const queue = [];
let fetching = 0;
// Only asks for the ones on screen.
const seen = new IntersectionObserver((list) => {
  for (const e of list.filter((x) => x.isIntersecting)) { seen.unobserve(e.target); queue.push(e.target.app); }
  fetchNext();
});

export function face(a, big = false) {
  const f = el('span', { className: `face${big ? ' big' : ''}`, ariaHidden: 'true' }, OWN[a.name] ? icon(OWN[a.name]) : (a.name.match(/[\p{L}\p{N}]/u)?.[0] || '?').toUpperCase());
  f.app = a;
  if (OWN[a.name]) return f;
  if (pictures.get(a.name)) wear(f); else if (!pictures.has(a.name) && a.icons.length) seen.observe(f);
  return f;
}
function wear(f) {
  const from = pictures.get(f.app.name);
  f.classList.add('real', ...(from.className ? [from.className] : []));
  f.replaceChildren(from.cloneNode());
}
async function fetchNext() {
  while (fetching < 3 && queue.length) {
    const { name, icons } = queue.shift();
    if (pictures.has(name)) continue;
    pictures.set(name, null);
    fetching++;
    picture(name, icons).then((c) => {
      if (!c) return;
      pictures.set(name, c);
      for (const f of document.querySelectorAll('.face')) if (f.app?.name === name && !f.classList.contains('real')) wear(f);
    }).catch(() => {}).finally(() => { fetching--; fetchNext(); });
  }
}
async function picture(name, sources) {
  // Windows draws a frame around small icons at any size above this.
  const got = await call('icon', { sources, name, size: 48 });
  if (got.byteLength < 9) return null;
  const head = new DataView(got);
  const [w, h] = [head.getUint32(0, true), head.getUint32(4, true)];
  const dots = new Uint8ClampedArray(got, 8);
  // All-black and all-white pictures would vanish on a page of their own colour.
  let [darkest, lightest] = [255, 0];
  for (let i = 0; i < dots.length; i += 4) {
    if (dots[i + 3] < 200) continue;
    const light = dots[i] * 0.3 + dots[i + 1] * 0.59 + dots[i + 2] * 0.11;
    darkest = Math.min(darkest, light);
    lightest = Math.max(lightest, light);
  }
  const c = el('canvas', { width: w, height: h });
  c.getContext('2d', { willReadFrequently: true }).putImageData(new ImageData(dots, w, h), 0, 0);
  // An image takes far less memory than a canvas for every row.
  return el('img', { src: c.toDataURL(), alt: '', draggable: false, className: lightest < 90 ? 'dark' : darkest > 200 ? 'light' : '' });
}
