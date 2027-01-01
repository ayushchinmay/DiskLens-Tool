// Squarified treemap: areas match sizes, and tiles stay close to square.
export function treemap(items, x, y, w, h) {
  const sizes = items.filter((i) => i.bytes > 0);
  const total = sizes.reduce((n, i) => n + i.bytes, 0);
  const out = [];
  if (!total || w <= 0 || h <= 0) return out;
  const scale = (w * h) / total;
  let at = 0;
  while (at < sizes.length && w > 0.5 && h > 0.5) {
    const side = Math.min(w, h);
    let sum = 0, big = 0, best = Infinity, to = at;
    for (; to < sizes.length; to++) {
      const a = sizes[to].bytes * scale;
      const s = sum + a;
      const top = Math.max(big, a);
      // Sizes arrive biggest first, so `a` is the smallest in this row.
      const worst = Math.max((side * side * top) / (s * s), (s * s) / (side * side * a));
      if (worst > best) break;
      best = worst; sum = s; big = top;
    }
    const thick = Math.min(sum / side, Math.max(w, h));
    let along = 0;
    for (let i = at; i < to; i++) {
      const len = (sizes[i].bytes * scale) / thick;
      out.push(w >= h
        ? { item: sizes[i], x, y: y + along, w: thick, h: len }
        : { item: sizes[i], x: x + along, y, w: len, h: thick });
      along += len;
    }
    if (w >= h) { x += thick; w -= thick; } else { y += thick; h -= thick; }
    at = to;
  }
  return out;
}
