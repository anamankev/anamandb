/*layout*/
// walk: [step, from, link, to, type]. found: ids in the answer. path: ids of a returned path, in order.
function layout(walk, found, path) {
  const near = new Map(), side = (a, b) => near.has(a) ? near.get(a).push(b) : near.set(a, [b]);
  for (const [, a, , b] of walk) { side(a, b); side(b, a); }
  const from = s => { const d = new Map([[s, 0]]), q = [s]; for (const x of q) for (const y of near.get(x) || []) if (!d.has(y)) { d.set(y, d.get(x) + 1); q.push(y); } return d; };
  const at = new Map();
  if (path.length) { const a = from(path[0]), b = from(path.at(-1)), L = path.length - 1; for (const id of near.keys()) { const x = a.get(id) ?? 99, y = b.get(id) ?? 99; at.set(id, x <= y ? Math.min(x, L) : Math.max(0, L - y)); } path.forEach((id, i) => at.set(id, i)); }
  else for (const [, a, , b] of walk) { if (!at.has(a)) at.set(a, 0); if (!at.has(b)) at.set(b, at.get(a) + 1); }
  const cols = []; for (const [id, d] of at) (cols[Math.min(d, 6)] ||= []).push(id);
  const key = new Set([...found, ...path]);
  return { cols: cols.filter(Boolean).map(c => ({ n: c.length, ids: [...c.filter(i => key.has(i)), ...c.filter(i => !key.has(i))].slice(0, 26) })), links: walk, key, path };
}
function drawGraph(g, W, H, lay, name, C, k, font) { // k: how many hops to show, counting up
  const { cols, links, key, path } = lay, pos = new Map(), px = font / 12, x0 = 26 * px, top = 44 * px, bottom = 18 * px, tail = 120 * px;
  const step = cols.length > 1 ? (W - x0 - tail) / (cols.length - 1) : 0;
  g.font = `500 ${font}px 'IBM Plex Sans', sans-serif`; g.textBaseline = 'middle'; g.lineWidth = px;
  cols.forEach((c, i) => {
    const x = x0 + i * step, ids = [...c.ids]; if (c.ids.length > 6) { const s = ids.filter(d => key.has(d)), r = ids.filter(d => !key.has(d)); ids.length = 0; const every = Math.max(1, Math.floor(c.ids.length / Math.max(1, s.length))); for (let j = 0; s.length || r.length; j++) ids.push((j % every === Math.floor(every / 2) && s.length ? s : r.length ? r : s).shift()); }
    ids.forEach((id, j) => pos.set(id, [x, top + (H - top - bottom) * (j + .5) / ids.length, i]));
    if (k < i) return; g.fillStyle = C.soft; g.fillText(i ? `${path.length ? 'step' : 'hop'} ${i}` : 'start', x - 6 * px, 16 * px); g.fillText(c.n.toLocaleString('en-US') + (c.n > c.ids.length ? `, ${c.ids.length} drawn` : ''), x - 6 * px, 31 * px);
  });
  const on = new Set(); path.forEach((id, i) => i && on.add(path[i - 1] + '-' + id) && on.add(id + '-' + path[i - 1]));
  for (const hot of [false, true]) for (const [, a, , b] of links) {
    const p = pos.get(a), q = pos.get(b); if (!p || !q) continue; const h = path.length ? on.has(a + '-' + b) : key.has(b) || key.has(a); if (h !== hot) continue;
    const d = Math.max(p[2], q[2]), f = Math.max(0, Math.min(1, k - d + 1)); if (!f) continue;
    const [l, r] = p[2] <= q[2] ? [p, q] : [q, p]; g.strokeStyle = hot ? C.acc : C.line; g.beginPath(); g.moveTo(l[0], l[1]); g.lineTo(l[0] + (r[0] - l[0]) * f, l[1] + (r[1] - l[1]) * f); g.stroke();
  }
  const used = {};
  for (const [id, [x, y, i]] of pos) {
    if (k < i) continue; const h = key.has(id) || !i, s = (h ? 4 : 2.5) * px; g.fillStyle = h ? C.acc : C.soft; g.fillRect(x - s, y - s, s * 2, s * 2);
    const few = cols[i].ids.length <= 12; if (!(h || few) || (used[i] ||= []).some(v => Math.abs(v - y) < font * 1.25)) continue; used[i].push(y);
    const t = name(id), w = g.measureText(t).width; g.fillStyle = C.bg; g.globalAlpha = .82; g.fillRect(x + 8 * px, y - font * .62, w + 6 * px, font * 1.24); g.globalAlpha = 1; g.fillStyle = h ? C.ink : C.soft; g.fillText(t, x + 11 * px, y + px * .5);
  }
  return pos;
}
/*end layout*/
