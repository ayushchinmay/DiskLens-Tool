// Draws the map: blocks inside blocks, or rings around rings. It only draws,
// and says what is where. look.js decides what a click does.
import { $, size } from './kit.js';
import { treemap } from './treemap.js';

const FONT = '"Segoe UI Variable Text", "Segoe UI", system-ui, sans-serif';
const TITLE = '"Segoe UI Variable Display", "Segoe UI", system-ui, sans-serif';
const calm = matchMedia('(prefers-reduced-motion: reduce)');
const light = matchMedia('(prefers-color-scheme: light)');
const plain = matchMedia('(forced-colors: active)');

let on;                    // what look.js wants to hear about
let box, under, over;      // the page element and its two canvases
let pen, mark;             // what draws on them: the map, and the outlines
let wide = 0, high = 0, dots = 1;
let tops = [];
let centre = null;         // what the middle of the rings says
let shape = 'blocks';
let turn = 0;              // goes up with every drawing, so stale places don't count
let hot = null, picked = null;
let running = 0;
let shades = new Map();
let vivid = false, full = false;   // chosen in Settings
let aged = false;          // coloured by age instead of by folder

export function begin(hears) {
  on = hears;
  box = $('map');
  [under, over] = ['under', 'over'].map((c) => Object.assign(document.createElement('canvas'), { className: c }));
  pen = under.getContext('2d');
  mark = over.getContext('2d');
  const spot = (e) => { const r = over.getBoundingClientRect(); return [e.clientX - r.left, e.clientY - r.top]; };
  over.addEventListener('mousemove', (e) => {
    const n = at(...spot(e));
    if (n !== hot) { hot = n; outline(); }
    on.hover(n, e);
  });
  over.addEventListener('mouseleave', () => { hot = null; outline(); on.hover(null); });
  over.addEventListener('click', (e) => { box.focus({ preventScroll: true }); inMiddle(...spot(e)) ? on.up() : on.pick(at(...spot(e))); });
  over.addEventListener('dblclick', (e) => { const n = at(...spot(e)); if (n) on.open(n); });
  over.addEventListener('contextmenu', (e) => { const n = at(...spot(e)); if (n) { on.pick(n); on.menu(n, e.clientX, e.clientY); } });
  for (const q of [light, plain]) q.addEventListener('change', () => { shades = new Map(); redraw(); });
}

/// How it looks, from Settings.
export function style(s) {
  vivid = s.colours === 'vivid';
  full = s.detail === 'more';
  shades = new Map();
}

/// Draws these things, biggest first. Each may hold more in `inside`.
export function draw(items, { as, middle, grow, byAge }) {
  const was = grow ? new Map(tops.map((t) => [t.path, [t.x, t.y, t.w, t.h]])) : null;
  tops = items;
  shape = as;
  centre = middle;
  aged = byAge;
  if (!box.contains(under)) box.replaceChildren(under, over);
  fitWindow();
  layOut();
  cancelAnimationFrame(running);
  if (!was?.size || calm.matches || shape !== 'blocks') { paint(); return; }
  // While scanning, blocks grow smoothly instead of jumping.
  const goal = tops.map((t) => [t.x, t.y, t.w, t.h]);
  const began = performance.now();
  const step = (now) => {
    const part = Math.min(1, (now - began) / 420), ease = 1 - (1 - part) ** 3;
    tops.forEach((t, i) => { const a = was.get(t.path) || goal[i]; [t.x, t.y, t.w, t.h] = goal[i].map((g, n) => a[n] + (g - a[n]) * ease); });
    paint();
    if (part < 1) running = requestAnimationFrame(step);
  };
  step(began);
}
export function redraw() { if (box?.contains(under) && tops.length) { fitWindow(); layOut(); paint(); } }
export function point(n) { if (n !== hot) { hot = n; outline(); } }
export function pick(n) { picked = n; outline(); }
export const placeOn = (n) => (n && n.turn === turn ? { x: n.x, y: n.y, w: n.w, h: n.h } : null);
export const room = () => [wide, high];

/// Lets the picture grow out of a block, or shrink back into one.
export function zoom(from, to) {
  if (calm.matches || shape !== 'blocks') {
    if (!calm.matches) under.animate([{ opacity: 0.2 }, { opacity: 1 }], 200);
    return;
  }
  const r = from || to;
  if (!r) return;
  const small = `translate(${r.x}px, ${r.y}px) scale(${r.w / wide}, ${r.h / high})`;
  const large = `scale(${wide / r.w}, ${high / r.h}) translate(${-r.x}px, ${-r.y}px)`;
  over.animate([{ opacity: 0 }, { opacity: 0, offset: 0.9 }, { opacity: 1 }], 240);
  under.animate([{ transform: from ? small : large, opacity: 0.35 }, { transform: 'none', opacity: 1 }], { duration: 240, easing: 'cubic-bezier(.2, .8, .3, 1)' });
}

function fitWindow() {
  wide = box.clientWidth;
  high = box.clientHeight;
  dots = devicePixelRatio || 1;
  for (const c of [under, over]) {
    const w = Math.round(wide * dots), h = Math.round(high * dots);
    if (c.width !== w || c.height !== h) { c.width = w; c.height = h; }
  }
}

// ---- where everything goes ----

const snap = (v) => Math.round(v * dots) / dots;
function layOut() {
  turn++;
  if (shape === 'rings') return ringOut();
  for (const b of treemap(tops, 0, 0, wide + 4, high + 4)) block(b.item, b.x, b.y, b.w - 4, b.h - 4, 0);
}

// Only so many levels at once, and nothing too small to point at. Opening a
// folder shows what was left out.
function block(n, x, y, w, h, depth) {
  const [deep, least] = full ? [9, 3] : [4, 7];
  [n.x, n.y] = [snap(x), snap(y)];
  [n.w, n.h] = [snap(x + w) - n.x, snap(y + h) - n.y];
  n.turn = turn;
  n.depth = depth;
  n.head = 0;
  n.kids = null;
  const inside = depth < deep && w >= 30 && h >= 30 && within(n);
  if (!inside) return;
  const head = depth ? (w >= 64 && h >= 44 ? 19 : 0) : (w > 50 && h > 44 ? 27 : 0);
  const pad = depth ? 3 : 4, gap = 2;
  const [inW, inH] = [n.w - pad * 2, n.h - (head || pad) - pad];
  const known = inside.reduce((s, i) => s + i.bytes, 0);
  const all = n.bytes > known ? [...inside, { spare: true, bytes: n.bytes - known }] : inside;
  const fit = treemap(all, n.x + pad, n.y + (head || pad), inW + gap, inH + gap)
    .filter((b) => !b.item.spare && b.w - gap >= least && b.h - gap >= least);
  if (!fit.length) return;
  n.head = head;
  n.kids = fit.map((b) => b.item);
  for (const b of fit) block(b.item, b.x, b.y, b.w - gap, b.h - gap, depth + 1);
}
/// What to draw in a folder. One that only holds another folder shows what is
/// in that one, rather than a frame within a frame.
function within(n) {
  let at = n;
  while (at.inside?.length && at.inside[0].bytes > at.bytes * 0.96) at = at.inside[0];
  return at.inside?.length ? at.inside : null;
}

const THICK = [1.25, 1.1, 0.95, 0.75, 0.55];
let hole = 0, edge = [];
function ringOut() {
  const r = Math.max(40, Math.min(wide, high) / 2 - 8);
  hole = r * 0.25;
  const rings = full ? THICK : THICK.slice(0, 4);
  const least = full ? 2.5 : 6;
  const each = (r - hole) / rings.reduce((a, b) => a + b);
  edge = rings.reduce((list, t) => [...list, list.at(-1) + t * each], [hole]);
  const whole = tops.reduce((s, t) => s + (t.bytes || 0), 0) || 1;
  const go = (list, from, to, of, depth) => {
    let a = from;
    for (const n of list) {
      const end = a + ((n.bytes || 0) / of) * (to - from);
      if ((end - a) * edge[depth + 1] >= least) {
        Object.assign(n, { a0: a, a1: end, turn, depth, kids: n.inside });
        if (n.inside?.length && depth + 1 < rings.length) go(n.inside, a, end, n.bytes || 1, depth + 1);
      }
      a = end;
    }
  };
  go(tops, -Math.PI / 2, Math.PI * 1.5, whole, 0);
}
const inMiddle = (x, y) => shape === 'rings' && Math.hypot(x - wide / 2, y - high / 2) < hole;

/// The deepest thing drawn at this spot.
function at(x, y) {
  let fits = (n) => x >= n.x && x < n.x + n.w && y >= n.y && y < n.y + n.h;
  let most = Infinity;
  if (shape === 'rings') {
    const r = Math.hypot(x - wide / 2, y - high / 2);
    let a = Math.atan2(y - high / 2, x - wide / 2);
    if (a < -Math.PI / 2) a += Math.PI * 2;
    most = edge.findIndex((e) => r < e) - 1;
    if (r < hole || most < 0) return null;
    fits = (n) => a >= n.a0 && a < n.a1;
  }
  let hit = null;
  for (let list = tops, depth = 0; list && depth <= most; depth++) {
    const n = list.find((i) => i.turn === turn && fits(i));
    if (!n) return shape === 'rings' ? null : hit;
    hit = n;
    list = n.kids;
  }
  return hit;
}

/// The closest folder around this that has a block of its own.
function holder(n) {
  let up = n.up;
  while (up && up.turn !== turn) up = up.up;
  return up || null;
}

/// The next block in the direction of an arrow key.
export function step(n, key) {
  const drawn = (list) => (list || []).filter((i) => i.turn === turn);
  while (n && n.turn !== turn) n = n.up;
  if (!n) return drawn(tops)[0] || null;
  const above = holder(n);
  const list = drawn(above ? above.kids : tops);
  if (key === 'PageUp' || (shape === 'rings' && key === 'ArrowDown')) return above || n;
  if (key === 'PageDown' || (shape === 'rings' && key === 'ArrowUp')) return drawn(n.kids)[0] || n;
  if (shape === 'rings') return list[(list.indexOf(n) + (key === 'ArrowRight' ? 1 : -1) + list.length) % list.length];
  const [dx, dy] = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] }[key];
  const mid = (i) => [i.x + i.w / 2, i.y + i.h / 2];
  const [cx, cy] = mid(n);
  let best = n, least = Infinity;
  for (const i of list) {
    if (i === n) continue;
    const beyond = dx ? (dx > 0 ? i.x >= n.x + n.w - 2 : i.x + i.w <= n.x + 2) : (dy > 0 ? i.y >= n.y + n.h - 2 : i.y + i.h <= n.y + 2);
    if (!beyond) continue;
    const [x, y] = mid(i);
    const far = Math.abs(dx ? x - cx : y - cy) + 2.5 * Math.abs(dx ? y - cy : x - cx);
    if (far < least) { least = far; best = i; }
  }
  return best;
}

// ---- colours ----

const parse = (hex) => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16));
const mix = (a, b, part) => a.map((v, i) => Math.round(v + (b[i] - v) * part));
const css = (c) => `rgb(${c.join(' ')})`;
const light3 = (c) => (c[0] * 0.3 + c[1] * 0.59 + c[2] * 0.11) / 255;
const tint = (n) => look(aged ? `a${n.age || 0}` : n.k);
// Soft versions of each colour, mixed with the page behind it. A folder is a
// quiet tray, and what lies in it is the same colour a little stronger.
function look(k) {
  if (!shades.has(k)) {
    const get = (name) => parse(getComputedStyle(document.documentElement).getPropertyValue(name).trim());
    const age = aged && k !== 'a0';
    const [colour, page] = [get(age ? `--${k}` : k && !aged ? `--c${k}` : '--none'), get('--page')];
    const day = light.matches;
    const mixed = (p) => { const c = mix(page, colour, p); return { fill: css(c), on: light3(c) > (age ? 0.45 : 0.52) ? '#111114' : '#ffffff' }; };
    // Vivid keeps the same order of strengths, closer to the full colour.
    const more = (p) => (vivid ? p + (1 - p) * 0.55 : p);
    const soft = (p) => mixed(more(p));
    // An age is one exact colour at every depth, so it can be compared.
    const same = (p) => (age ? mixed(1) : soft(p));
    shades.set(k, {
      head: same(day ? 0.62 : 0.66),
      trays: (day ? [0.2, 0.28, 0.36, 0.42] : [0.24, 0.32, 0.39, 0.45]).map(soft),
      tile: same(day ? 0.55 : 0.6),
      rings: (day ? [0.74, 0.6, 0.48, 0.38, 0.3] : [0.8, 0.66, 0.54, 0.44, 0.36]).map(same),
    });
  }
  return shades.get(k);
}

// ---- drawing ----

function trace(c, n, by = 0) {
  c.beginPath();
  if (shape === 'rings') {
    const [x, y, r0, r1] = [wide / 2, high / 2, edge[n.depth], edge[n.depth + 1]];
    c.arc(x, y, r1 - by, n.a0, n.a1);
    c.arc(x, y, r0 + by, n.a1, n.a0, true);
    return c.closePath();
  }
  const [w, h] = [n.w - by * 2, n.h - by * 2];
  const r = Math.min(n.depth ? 5 : 11, Math.min(n.w, n.h) / 4);
  if (r < 1.5) c.rect(n.x + by, n.y + by, Math.max(0.5, w), Math.max(0.5, h));
  else c.roundRect(n.x + by, n.y + by, Math.max(0.5, w), Math.max(0.5, h), Math.max(0, r - by));
}

function paint() {
  pen.setTransform(dots, 0, 0, dots, 0, 0);
  pen.clearRect(0, 0, wide, high);
  pen.textBaseline = 'alphabetic';
  const all = [];
  const gather = (list) => { for (const n of list) if (n.turn === turn) { all.push(n); if (n.kids) gather(n.kids); } };
  gather(tops);
  const line = plain.matches ? getComputedStyle(box).getPropertyValue('--ink') : '';
  const page = getComputedStyle(box).getPropertyValue('--page');
  for (const n of all) {
    const c = tint(n);
    trace(pen, n);
    pen.fillStyle = (shape === 'rings' ? c.rings[n.depth] : n.kids ? c.trays[Math.min(n.depth, 3)] : n.depth ? c.tile : c.head).fill;
    pen.fill();
    if (shape === 'blocks' && !n.depth && n.head) {
      // The name of each big folder sits on a strip of its colour.
      pen.save();
      pen.clip();
      pen.fillStyle = c.head.fill;
      pen.fillRect(n.x, n.y, n.w, n.head - 3);
      pen.restore();
    }
    if (shape === 'rings' || line) { trace(pen, n); pen.strokeStyle = line || page; pen.lineWidth = 1.2; pen.stroke(); }
  }
  for (const n of all) shape === 'rings' ? ringName(n) : name(n);
  if (shape === 'rings') middle();
  outline();
}

/// Shortens text with an ellipsis until it fits, or gives up.
function fit(text, most) {
  const full = pen.measureText(text).width;
  if (full <= most) return [text, full];
  let [a, b] = [0, Math.min(text.length, Math.ceil((text.length * most) / full) + 4)];
  while (a < b) {
    const m = (a + b + 1) >> 1;
    if (pen.measureText(`${text.slice(0, m)}…`).width <= most) a = m; else b = m - 1;
  }
  if (a < 2) return ['', 0];
  const cut = `${text.slice(0, a).trimEnd()}…`;
  return [cut, pen.measureText(cut).width];
}

// Names only what has room for one. Pointing at the rest says what it is.
function name(n) {
  const { x, y, w, h, depth } = n;
  if (n.kids && !n.head) return;
  if (w < (depth ? (full ? 44 : 62) : 40) || h < (depth ? (full ? 18 : 24) : 22)) return;
  const big = !depth;
  const left = x + (big ? 11 : 7);
  const most = w - (big ? 20 : 13);
  const c = tint(n);
  pen.fillStyle = (big ? c.head : n.kids ? c.trays[Math.min(depth, 3)] : c.tile).on;
  pen.globalAlpha = big ? 1 : 0.9;
  pen.font = big ? `650 14px ${TITLE}` : `500 11.5px ${FONT}`;
  const line = y + (big ? 17 : n.kids ? 14 : 16);
  const [text, used] = fit(n.name, most);
  if (text) {
    pen.fillText(text, left, line);
    const amount = size(n.bytes);
    pen.font = `400 ${big ? 13 : 11}px ${FONT}`;
    pen.globalAlpha = 0.7;
    // Sizes only for the big ones, or the map turns into a page of numbers.
    if (n.bytes != null && (big || w * h > 11000) && used + pen.measureText(amount).width + 8 <= most) pen.fillText(amount, left + used + 7, line);
  }
  pen.globalAlpha = 1;
}

function ringName(n) {
  const thick = edge[n.depth + 1] - edge[n.depth];
  const r = (edge[n.depth] + edge[n.depth + 1]) / 2;
  const a = (n.a0 + n.a1) / 2;
  const long = (n.a1 - n.a0) * r;
  if (long < 15 || thick < 24) return;
  pen.font = `${n.depth ? 500 : 650} ${n.depth ? 11 : 12}px ${FONT}`;
  const along = long > 70 && long * 0.9 > thick;
  const [text, used] = fit(n.name, along ? Math.min(long * 0.82, r * 1.2) : thick - 9);
  if (!text) return;
  pen.save();
  pen.translate(wide / 2 + Math.cos(a) * r, high / 2 + Math.sin(a) * r);
  // Keep the text the right way up on every side.
  let tilt = along ? a + Math.PI / 2 : a;
  if (Math.cos(tilt) < 0) tilt += Math.PI;
  pen.rotate(tilt);
  pen.fillStyle = tint(n).rings[n.depth].on;
  pen.fillText(text, -used / 2, 4);
  pen.restore();
}

function middle() {
  const ink = getComputedStyle(box);
  pen.textAlign = 'center';
  pen.fillStyle = ink.getPropertyValue('--ink');
  pen.font = `650 ${Math.min(22, hole / 2.6)}px ${TITLE}`;
  pen.fillText(centre.size, wide / 2, high / 2 + 2);
  pen.fillStyle = ink.getPropertyValue('--ink-2');
  pen.font = `500 12px ${FONT}`;
  pen.fillText(fit(centre.name, hole * 1.6)[0], wide / 2, high / 2 + 19);
  if (centre.up) pen.fillText('↑', wide / 2, high / 2 - hole * 0.45);
  pen.textAlign = 'start';
}

// Outlines sit on their own canvas, so pointing around redraws nothing else.
function outline() {
  if (!mark) return;
  mark.setTransform(dots, 0, 0, dots, 0, 0);
  mark.clearRect(0, 0, wide, high);
  const line = (n, colour, thick, by) => { trace(mark, n, by); mark.strokeStyle = colour; mark.lineWidth = thick; mark.stroke(); };
  if (hot?.turn === turn) {
    // The folders around it, so it is clear what it sits in.
    for (let n = holder(hot); n; n = holder(n)) line(n, 'rgba(255, 255, 255, .38)', 1, 0.5);
    trace(mark, hot);
    mark.fillStyle = 'rgba(255, 255, 255, .16)';
    mark.fill();
    line(hot, 'rgba(255, 255, 255, .9)', 1.5, 0.75);
  }
  let at = picked;
  while (at && at.turn !== turn) at = at.up;
  if (at) line(at, getComputedStyle(box).getPropertyValue('--ink'), 2, 1);
}
