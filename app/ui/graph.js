// The graph on the What changed page: space in use over time as a line, and
// below it how much each day (or hour, or month) added or took away.
import { call, $, el, key, size, tip, hideTip, words } from './kit.js';

const HOUR = 3600;
const RANGES = [
  { id: 'day', text: '24 hours', what: 'hour' },
  { id: 'week', text: '7 days', what: 'day' },
  { id: 'month', text: '30 days', what: 'day' },
  { id: 'year', text: '12 months', what: 'month' },
];
const LEFT = 62, LINE = 84, GAP = 20, BARS = 66, UNDER = 18;
const SVG = 'http://www.w3.org/2000/svg';

let app;                   // what main.js lends us
let root = '';
let data = null;
let range = localStorage.getItem('graph range') || 'month';
let edges = [];
let old = true;
let loading = 0;           // questions not answered yet
let asked = 0;
let loadedAt = 0;
let chosen = -1;           // the stretch of time picked with a click
let at = -1;               // the one pointed at

const signed = (n) => (n < 0 ? '−' : '+') + size(Math.abs(n));
const sum = (list, of) => list.reduce((n, i) => n + of(i), 0);
const now = () => Math.floor(Date.now() / 1000);

/// `onPick` hears about the stretch of time that was clicked, or null.
export function begin(given, onPick) {
  app = { ...given, pick: onPick };
  new ResizeObserver(() => { if (data && !$('changes').hidden) draw(); }).observe($('graph'));
}
export function stale() { old = true; }
export function show(where) {
  if (where !== root) { root = where; unpick(); if (data) draw(); }
  if (!loading && (old || Date.now() - loadedAt > 60000)) load();
}
export function unpick() { if (chosen >= 0) { chosen = -1; if (data) draw(); } }

/// Moments between the bars, on whole local hours, days or months.
function cut() {
  const end = new Date();
  const list = [];
  const d = new Date(end);
  if (range === 'day') { d.setMinutes(0, 0, 0); for (let i = 0; i < 24; i++) list.unshift(Math.floor(d / 1000) - i * HOUR); }
  else if (range === 'year') { for (let i = 0; i < 12; i++) list.unshift(Math.floor(new Date(end.getFullYear(), end.getMonth() - i, 1) / 1000)); }
  // Through the calendar rather than by 24 hours, for when the clocks change.
  else for (let i = 0; i < (range === 'week' ? 7 : 30); i++) list.unshift(Math.floor(new Date(end.getFullYear(), end.getMonth(), end.getDate() - i) / 1000));
  return [...list, now() + 1];
}

async function load() {
  loading++;
  old = false;
  const mine = ++asked;
  const want = cut();
  try {
    const got = await call('past', { edges: want });
    // Another stretch was chosen meanwhile.
    if (mine !== asked) return;
    if (chosen >= 0 && (want.length !== edges.length || want[chosen] !== edges[chosen])) chosen = -1;
    data = got;
    edges = want;
  } catch (e) { app.say(String(e)); } finally { loading--; }
  loadedAt = Date.now();
  if (!$('changes').hidden) draw();
}

const here = () => (data || []).filter((d) => !root || d.root === root);

/// In use at a moment: the last note before it.
function usedAt(d, t) {
  let found = null;
  for (const u of d.used) { if (u[0] > t) break; found = u; }
  return found;
}

// How much one drive moved in a stretch. Known only if it was noted both before
// and during it.
function net(d, i) {
  const [a, b] = [usedAt(d, edges[i]), usedAt(d, edges[i + 1])];
  return a && b && b[0] >= edges[i] && b[0] > a[0] ? { by: b[1] - a[1], from: a[0] } : null;
}

function stretches() {
  const list = here();
  return edges.slice(0, -1).map((from, i) => {
    const moved = list.map((d) => ({ d, n: net(d, i) })).filter((m) => m.n);
    const added = sum(list, (d) => d.added[i]?.bytes || 0);
    const top = new Map();
    for (const d of list) for (const [name, bytes] of d.added[i]?.top || []) top.set(name, (top.get(name) || 0) + bytes);
    return {
      from, to: edges[i + 1], added, moved,
      net: moved.length ? sum(moved, (m) => m.n.by) : null,
      since: moved.length ? Math.min(...moved.map((m) => m.n.from)) : 0,
      top: [...top].sort((a, b) => b[1] - a[1]).slice(0, 3),
    };
  });
}

const label = (t, long) => {
  const d = new Date(t * 1000);
  if (range === 'day') return d.toLocaleTimeString([], { hour: 'numeric', minute: long ? '2-digit' : undefined });
  if (range === 'year') return d.toLocaleDateString([], long ? { month: 'long', year: 'numeric' } : { month: 'short' });
  return d.toLocaleDateString([], long ? { weekday: 'long', day: 'numeric', month: 'long' } : range === 'week' ? { weekday: 'short', day: 'numeric' } : { day: 'numeric', month: 'short' });
};

/// A few round values that cover a range of bytes.
function ticks(low, high, most = 3) {
  const unit = 2 ** (10 * Math.max(0, Math.floor(Math.log2(Math.max(1, high - low)) / 10)));
  const rough = (high - low) / unit / most;
  const ten = 10 ** Math.floor(Math.log10(Math.max(rough, 1e-9)));
  const step = [1, 2, 5, 10].map((n) => n * ten).find((n) => n >= rough) * unit;
  const list = [];
  for (let v = Math.ceil(low / step) * step; v <= high + 1; v += step) list.push(v);
  return list;
}

const round = (text) => text.replace(/[.,]0 /, ' ');
const s = (tag, attrs, ...kids) => {
  const e = document.createElementNS(SVG, tag);
  for (const k in attrs) e.setAttribute(k, attrs[k]);
  e.append(...kids.filter((k) => k != null));
  return e;
};

function draw() {
  const box = $('graph');
  const list = here();
  const all = stretches();
  const wide = box.clientWidth - 36;
  if (wide < 200) return;
  const several = !root && list.length > 1;
  const right = several ? 108 : 14;
  const [start, end] = [edges[0], edges.at(-1)];
  // Every bar gets the same room, so time runs evenly enough between edges.
  const each = (wide - LEFT - right) / all.length;
  const x = (t) => {
    let i = edges.findIndex((e) => e > t) - 1;
    if (i < 0) i = t < start ? 0 : all.length - 1;
    return LEFT + (i + Math.min(1, Math.max(0, (t - edges[i]) / (edges[i + 1] - edges[i])))) * each;
  };
  const tall = LINE + GAP + BARS + UNDER;
  const svg = s('svg', { viewBox: `0 0 ${wide} ${tall}`, width: wide, height: tall, role: 'img', tabindex: 0, 'aria-label': 'Space in use over time. Left and right move through it, Enter lists the new files.' });

  // ---- space in use ----
  const lines = list.map((d) => {
    const pts = d.used.filter((u, i) => u[0] >= start || d.used[i + 1]?.[0] >= start).map(([t, v]) => [Math.max(t, start), v]);
    const zero = several ? pts[0]?.[1] || 0 : 0;
    return { d, k: app.driveColour(d.root), pts: pts.map(([t, v]) => [t, v - zero]) };
  }).filter((l) => l.pts.length);
  // Carry each line on to this moment.
  for (const l of lines) if (l.pts.at(-1)[0] < end) l.pts.push([end, l.pts.at(-1)[1]]);
  const values = lines.flatMap((l) => l.pts.map((p) => p[1]));
  let [low, high] = [Math.min(...values), Math.max(...values)];
  if (high - low < 2 ** 30) { const m = (high + low) / 2; [low, high] = [m - 2 ** 29, m + 2 ** 29]; }
  const room = (high - low) * 0.12;
  const y = (v) => 6 + (LINE - 6) * (1 - (v - low + room) / (high - low + room * 2));
  const began = Math.min(...list.map((d) => d.began || Infinity));
  if (lines.length) {
    for (const v of ticks(low, high, 2)) svg.append(s('line', { class: 'grid', x1: LEFT, x2: wide - right, y1: y(v), y2: y(v) }), s('text', { class: 'tick', x: LEFT - 8, y: y(v) + 4, 'text-anchor': 'end' }, round(several && Math.abs(v) >= 1 ? signed(v) : v ? size(v) : '0')));
    for (const l of lines) {
      // A note comes every hour while the app is open, so a longer wait means
      // it was closed and nobody saw what happened in between.
      const solid = [], guess = [];
      l.pts.slice(1).forEach((p, i) => {
        const a = l.pts[i];
        const age = now() - a[0];
        const quiet = p[0] - a[0] > (age > 60 * 24 * HOUR ? 50 : 2.6) * HOUR;
        (quiet ? guess : solid).push(`M${x(a[0]).toFixed(1)} ${y(a[1]).toFixed(1)}L${x(p[0]).toFixed(1)} ${y(p[1]).toFixed(1)}`);
      });
      if (!several && solid.length) svg.append(s('path', { class: `area k${l.k}`, d: solid.map((d) => { const [, a, b] = d.match(/M(.*)L(.*)/); return `${d}L${b.split(' ')[0]} ${LINE + 4}L${a.split(' ')[0]} ${LINE + 4}Z`; }).join('') }));
      if (guess.length) svg.append(s('path', { class: `line guess k${l.k}`, d: guess.join('') }));
      if (solid.length) svg.append(s('path', { class: `line k${l.k}`, d: solid.join('') }));
      const last = l.pts.at(-1);
      svg.append(s('circle', { class: `dot k${l.k}`, cx: x(last[0]), cy: y(last[1]), r: 4 }));
    }
    if (several) {
      // Names at the line ends, pushed apart where they would overlap.
      const ends = lines.map((l) => ({ l, y: y(l.pts.at(-1)[1]) })).sort((a, b) => a.y - b.y);
      ends.forEach((e, i) => { if (i) e.y = Math.max(e.y, ends[i - 1].y + 13); });
      const over = ends.at(-1).y - LINE - 4;
      if (over > 0) { ends.forEach((e) => { e.y -= over; }); ends.forEach((e, i) => { if (i) e.y = Math.max(e.y, ends[i - 1].y + 13); }); }
      for (const e of ends) { const v = e.l.pts.at(-1)[1]; svg.append(s('circle', { class: `k${e.l.k} chip-dot`, cx: wide - right + 13, cy: e.y, r: 3.5 }), s('text', { class: 'end', x: wide - right + 21, y: e.y + 4 }, `${e.l.d.root[0]}: ${Math.abs(v) < 5e6 ? '0' : signed(v)}`)); }
    }
  }
  const from = x(Math.max(start, began));
  if (Number.isFinite(began) && from - LEFT > 260) {
    const day = new Date(began * 1000).toLocaleDateString([], { day: 'numeric', month: 'long' });
    svg.append(s('text', { class: 'note', x: LEFT + (from - LEFT) / 2, y: LINE / 2 + 2, 'text-anchor': 'middle' }, `Tracking began on ${day}`));
  }

  // ---- what each stretch did ----
  const top = LINE + GAP;
  const value = (b) => b.net ?? b.added;
  const [down, up] = [Math.min(0, ...all.map(value)), Math.max(2 ** 20, ...all.map(value))];
  const by = (v) => top + BARS * (1 - (v - down) / (up - down));
  for (const v of ticks(down, up, 2)) svg.append(s('line', { class: v ? 'grid' : 'zero', x1: LEFT, x2: wide - right, y1: by(v), y2: by(v) }), s('text', { class: 'tick', x: LEFT - 8, y: by(v) + 4, 'text-anchor': 'end' }, round(v ? `${v < 0 ? '−' : ''}${size(Math.abs(v))}` : '0')));
  const thick = Math.max(2, Math.min(26, each - 3));
  const mid = (i) => LEFT + (i + 0.5) * each;
  const pin = s('line', { class: 'pin', y1: 0, y2: top + BARS, visibility: 'hidden' });
  svg.append(pin);
  all.forEach((b, i) => {
    const v = value(b);
    const h = Math.abs(by(v) - by(0));
    if (v) svg.append(s('path', { class: `bar k${b.net == null ? 3 : v > 0 ? 2 : 5}${chosen >= 0 && chosen !== i ? ' dim' : ''}`, d: column(mid(i) - thick / 2, by(0), thick, Math.max(1.5, h), v > 0) }));
  });
  const every = Math.ceil(54 / each);
  all.forEach((b, i) => { if ((all.length - 1 - i) % every === 0) svg.append(s('text', { class: 'tick', x: mid(i), y: tall - 3, 'text-anchor': 'middle' }, label(b.from))); });

  // ---- pointing and picking ----
  const point = (i, e) => {
    at = i;
    pin.setAttribute('visibility', i < 0 ? 'hidden' : 'visible');
    if (i < 0) return hideTip();
    pin.setAttribute('x1', mid(i));
    pin.setAttribute('x2', mid(i));
    if (e) tip(e, ...story(all[i], list, several));
  };
  const pick = (i) => {
    chosen = chosen === i ? -1 : i;
    app.pick(chosen < 0 ? null : { from: all[i].from, to: all[i].to, text: label(all[i].from, true) });
    draw();
  };
  const find = (e) => { const r = svg.getBoundingClientRect(); return Math.min(all.length - 1, Math.max(0, Math.floor((e.clientX - r.left - LEFT) / each))); };
  svg.addEventListener('mousemove', (e) => point(find(e), e));
  svg.addEventListener('mouseleave', () => point(-1));
  svg.addEventListener('click', (e) => { hideTip(); pick(find(e)); });
  svg.addEventListener('keydown', (e) => {
    const move = { ArrowLeft: -1, ArrowRight: 1 }[e.key];
    if (move) {
      const i = at < 0 ? all.length - 1 : Math.min(all.length - 1, Math.max(0, at + move));
      const r = svg.getBoundingClientRect();
      point(i, { clientX: r.left + mid(i), clientY: r.top + LINE });
    } else if (e.key === 'Enter' && at >= 0) pick(at);
    else return;
    e.preventDefault();
  });
  svg.addEventListener('blur', () => point(-1));

  const nets = all.some((b) => b.net != null);
  const dated = all.some((b) => b.net == null && b.added);
  const what = RANGES.find((r) => r.id === range).what;
  // The graph itself only when it was reached with the keyboard: a frame around
  // it after every click says nothing.
  const at0 = document.activeElement?.closest('#graph') ? document.activeElement : null;
  const had = at0?.dataset.key || (at0?.matches(':focus-visible') ? 'svg' : '');
  box.replaceChildren(
    el('header', {},
      el('h2', {}, several ? 'How much each drive moved' : `Space in use${root ? ` on ${root.slice(0, 2)}` : ''}`),
      el('div', { className: 'key' },
        nets ? el('span', { className: 'k2' }, el('i', {}), 'Uses more') : null,
        nets ? el('span', { className: 'k5' }, el('i', {}), 'Uses less') : null,
        dated ? el('span', { className: 'k3', title: `DiskLens Tool wasn't keeping track then. These are files that appeared that ${what} and are still here.` }, el('i', {}), nets ? 'New files, before DiskLens Tool kept track' : `New files each ${what}`) : null),
      el('div', { className: 'kinds', role: 'group', ariaLabel: 'How far back' }, ...RANGES.map((r) => {
        const b = key(el('button', { onclick: () => { if (range === r.id) return; range = r.id; localStorage.setItem('graph range', r.id); chosen = -1; app.pick(null); for (const p of b.parentElement.children) p.setAttribute('aria-pressed', String(p === b)); load(); } }, r.text), `range ${r.id}`);
        b.setAttribute('aria-pressed', String(r.id === range));
        return b;
      }))),
    svg, asTable(all));
  if (had) (had === 'svg' ? svg : box.querySelector(`[data-key="${CSS.escape(had)}"]`))?.focus({ preventScroll: true });
}

/// A bar with rounded corners at the end away from zero.
function column(x, zero, w, h, up) {
  const r = Math.min(4, w / 2, h);
  const [end, turn] = up ? [zero - h, r] : [zero + h, -r];
  return `M${x} ${zero}V${end + turn}Q${x} ${end} ${x + r} ${end}H${x + w - r}Q${x + w} ${end} ${x + w} ${end + turn}V${zero}Z`;
}

function story(b, list, several) {
  const out = [el('b', {}, label(b.from, true))];
  if (b.net != null) {
    out.push(el('span', {}, `${Math.abs(b.net) < 1e6 ? 'No change' : `${signed(b.net)} in all`}`));
    if (several) for (const m of b.moved.filter((m) => Math.abs(m.n.by) >= 1e7)) out.push(el('span', { className: `k${app.driveColour(m.d.root)} sub` }, el('i', {}), `${m.d.root.slice(0, 2)} ${signed(m.n.by)}`));
    if (b.from - b.since > 3 * HOUR) out.push(el('span', {}, `since ${new Date(b.since * 1000).toLocaleDateString([], { day: 'numeric', month: 'long' })}, when DiskLens Tool was last open`));
  }
  const ends = several ? [] : list.map((d) => usedAt(d, b.to)).filter((u) => u && u[0] >= b.from);
  for (const u of ends) out.push(el('span', {}, `${size(u[1])} in use at the end`));
  if (b.added) {
    out.push(el('p', {}, `${size(b.added)} of new files`));
    for (const [name, bytes] of b.top) if (bytes > b.added / 50) out.push(el('span', {}, `${name}, ${size(bytes)}`));
  } else if (b.net == null) out.push(el('span', {}, 'No new files from then'));
  return out;
}

/// The same numbers for screen readers.
function asTable(all) {
  return el('table', { className: 'unseen' }, el('caption', {}, 'Change per stretch of time'),
    ...all.map((b) => el('tr', {}, el('th', {}, label(b.from, true)), el('td', {}, b.net != null ? signed(b.net) : ''), el('td', {}, `${size(b.added)} of new files${b.top.length ? `, mostly ${words(b.top.map((t) => t[0]))}` : ''}`))));
}
