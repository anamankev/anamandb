{
const SOURCE = 'https://github.com/anamankev/anamandb'; // the repository's address, to show the GitHub button
const $ = i => document.getElementById(i), all = q => [...document.querySelectorAll(q)], still = matchMedia('(prefers-reduced-motion:reduce)').matches;
const el = (t, p = {}, ...c) => { const e = document.createElement(t); for (const k in p) k in e ? e[k] = p[k] : e.setAttribute(k, p[k]); e.append(...c); return e; };
const n = x => Number(x).toLocaleString('en-US'), many = (x, w) => `${n(x)} ${w}${x === 1 ? '' : 's'}`;
const time = u => u < 1000 ? u.toFixed(u < 10 ? 1 : 0) + ' µs' : (u / 1000).toFixed(u < 2e4 ? 1 : 0) + ' ms';
const css = k => { const e = el('i', { style: `color:var(${k})` }); $('con').append(e); const c = getComputedStyle(e).color; e.remove(); return c; };

/* code colours */
const WORDS = {
  cypher: 'MATCH OPTIONAL WHERE NOT AND OR XOR RETURN DISTINCT ORDER BY DESC ASC LIMIT SKIP WITH UNWIND CREATE MERGE SET REMOVE DELETE DETACH ON CALL YIELD AS IN IS NULL INDEX UNIQUE TEXT VECTOR FOR DIM DROP SHOW INDEXES EXISTS STARTS ENDS CONTAINS UNION ALL CASE WHEN THEN ELSE END',
  Java: 'import public class record static void try var new for return final', TypeScript: 'import from const await new for of interface type async function', Python: 'import from with as for in print def return', Go: 'package import func type struct var if err for range return nil defer', json: 'true false null', sh: 'cargo curl' };
function hl(text, kind) {
  const w = new Set((WORDS[kind] || '').split(' ')), safe = s => s.replace(/&/g, '&amp;').replace(/</g, '&lt;');
  return text.replace(/(\/\/[^\n]*|(?:^|\s)#[^\n]*)|("""[\s\S]*?"""|"(?:[^"\\]|\\.)*"|'(?:[^'\\\n]|\\.)*'|`[^`]*`)|(\$?[A-Za-z_][\w]*)|(\b\d[\d_.]*\b)|([\s\S])/g, (m, c, s, id, d) =>
    c && kind !== 'sh' ? `<span class="hc">${safe(m)}</span>` : s ? `<span class="hs">${safe(m)}</span>` : id ? (w.has(id) || id[0] === '$' && kind === 'cypher' ? `<span class="hk">${id}</span>` : id) : d ? `<span class="hn">${d}</span>` : safe(m));
}
all('pre[data-hl]').forEach(p => { if (p.dataset.hl) p.innerHTML = hl(p.textContent, p.dataset.hl); });
all('#docs pre').forEach(p => p.innerHTML = hl(p.textContent, p.textContent.startsWith('{') ? 'json' : 'cypher'));

/* fixed content */
$('sp').innerHTML = [['Look up one person', 5.3, 2.1], ['Who they follow', 18, 7.4], ['Two hops out', 68, 14], ['Three hops out', 567, 843], ['Four hops out', 4726, 11084], ['One write, synced to disk', 474, 87]].map(([t, a, b]) => {
  const c = v => `<td class="num${v === Math.min(a, b) ? ' win' : ''}"${v === Math.min(a, b) ? '' : ' style="color:var(--mute)"'}>${time(v)}</td>`, w = v => v / Math.max(a, b) * 100;
  return `<tr><td>${t}</td>${c(a)}${c(b)}<td class="bars"><div class="b h1" style="width:${w(a)}%"></div><div class="b" style="width:${w(b)}%"></div></td></tr>`; }).join('');
$('vs').innerHTML = [
  ['Query language', '<strong>Cypher subset with a query planner</strong>', 'SQL subset for documents, separate calls for following links'],
  ['Trace', '<strong>Every query:</strong> time, rows and reads per step, plus the links walked', 'When following links: time and row counts per hop'],
  ['Tuning', '<strong>Automatic: builds an index, times it, keeps it only if it helps</strong>', 'Described on the website, not in the code'],
  ['Vector and keyword search', '<strong>Both, in the same query as relationships</strong>', 'Not in the code'],
  ['Transactions', '<strong>Reads and writes together, all or nothing</strong>', 'All-or-nothing batches of writes'],
  ['Consistent reads', '<strong>Each query sees one moment in time</strong>', 'Writes can land halfway through a long read'],
  ['Backups', '<strong>One file, taken while it runs</strong>', 'Not in the code'],
  ['Console on the website', '<strong>Runs the engine</strong>', 'Scripted demo'],
  ['Agents over MCP', 'Yes', 'Yes'],
  ['SDKs', '<strong>Java, TypeScript, Python and Go</strong>', 'Python and TypeScript'],
  ['Downloads', 'Mac, Windows and Linux', 'Mac, Windows and Linux'],
  ['Desktop app', 'No, the console opens in your browser', '<strong>Yes</strong>'],
  ['Dependencies', 'Storage by redb, plus common Rust libraries', '<strong>None, storage engine written from scratch</strong>'],
  ['Several machines', 'No', 'Being built, not connected yet'],
].map(r => `<tr>${r.map(c => `<td><span>${c}</span></td>`).join('')}</tr>`).join('');
const langs = Object.keys(CODE);
langs.forEach((l, i) => $('tabs').append(el('button', { type: 'button', role: 'tab', id: 'lang' + i, 'aria-controls': 'panel', textContent: l, onclick: () => lang(i) })));
function lang(i) { const c = CODE[langs[i]]; $('code').innerHTML = hl(c.src, langs[i]); $('lrun').textContent = '$ ' + c.run; $('lout').textContent = c.out; $('panel').setAttribute('aria-labelledby', 'lang' + i); pressTab($('tabs'), i); }
function pressTab(list, i) { [...list.children].forEach((b, k) => { if (b.role !== 'tab') return; b.setAttribute('aria-selected', k === i); b.tabIndex = k === i ? 0 : -1; }); }
all('[role=tablist]').forEach(l => l.addEventListener('keydown', e => { const d = { ArrowRight: 1, ArrowLeft: -1 }[e.key]; if (!d) return; const t = [...l.querySelectorAll('[role=tab]')], k = (t.indexOf(document.activeElement) + d + t.length) % t.length; t[k].click(); t[k].focus(); }));
if (langs.length) lang(0);
const label = root => { for (const c of root.querySelectorAll('.stack td:not([data-l])')) c.dataset.l = c.closest('table').rows[0].cells[c.cellIndex]?.textContent || ''; };
label(document);
async function copy(text, b) { const was = b.textContent; try { await navigator.clipboard.writeText(text); b.textContent = 'Copied'; } catch { b.textContent = 'Could not copy'; } setTimeout(() => b.textContent = was, 1500); }
all('.copy').forEach(b => b.onclick = () => copy(b.closest('.box').querySelector('pre').textContent, b));
$('prompt').onclick = e => copy($('setup').textContent, e.currentTarget);
if (SOURCE) { $('src').href = SOURCE; $('src').hidden = false; }

/* theme */
const root = document.documentElement, dark = () => (root.dataset.theme || (matchMedia('(prefers-color-scheme:dark)').matches ? 'dark' : 'light')) === 'dark', nameTheme = () => $('theme').textContent = dark() ? 'Light' : 'Dark';
try { const t = localStorage.getItem('theme'); if (t && !root.dataset.theme) root.dataset.theme = t; } catch {}
$('theme').onclick = () => { root.dataset.theme = dark() ? 'light' : 'dark'; try { localStorage.setItem('theme', root.dataset.theme); } catch {} };
new MutationObserver(nameTheme).observe(root, { attributes: true, attributeFilter: ['data-theme'] }); matchMedia('(prefers-color-scheme:dark)').addEventListener('change', nameTheme); nameTheme();

/* downloads: shown only where the files are really there, and this visitor's system first */
{ const sys = /Win/.test(navigator.userAgent) ? 'Windows' : /Mac/.test(navigator.userAgent) ? 'Mac' : 'Linux', body = document.querySelector('.dl tbody');
  for (const r of all('.dl tr[data-sys]').reverse()) if (r.dataset.sys === sys) body.prepend(r);
  fetch('downloads/SHA256SUMS').then(async r => { if (!r.ok || !/^[0-9a-f]{64} /.test(await r.text())) throw 0; }).then(() => all('.dl a, .sums').forEach(a => a.hidden = false)).catch(() => { $('nodl').hidden = false; }); }

/* pages */
const PAGES = ['download', 'start', 'docs', 'sdks', 'agents'];
function go() {
  const h = location.hash.slice(1), p = PAGES.find(p => h === p || h.startsWith(p + '-')) || 'home';
  for (const x of ['home', ...PAGES]) $(x).hidden = x !== p;
  all('nav.top [data-p]').forEach(a => a.dataset.p === p ? a.setAttribute('aria-current', 'page') : a.removeAttribute('aria-current'));
  if (h && h !== p && h !== 'top') $(h)?.scrollIntoView(); else scrollTo(0, 0);
  if (p === 'home') size();
}
addEventListener('hashchange', go);
document.addEventListener('click', e => { const a = e.target.closest('a[href^="#"]'); if (a && a.hash === location.hash) { e.preventDefault(); go(); } });
addEventListener('scroll', () => { for (const s of all('main:not([hidden]) .side')) { const links = [...s.children]; let on = links[0]; for (const a of links) if ($(a.hash.slice(1)).getBoundingClientRect().top < 140) on = a; links.forEach(a => a.classList.toggle('on', a === on)); } }, { passive: true });

/* engine */
let worker, seq = 0, up, down; const waiting = new Map(), ready = new Promise((a, b) => { up = a; down = b; });
self.onEngine = m => {
  if (m.progress) $('answer').textContent = `Loading the engine, ${n(Math.round(m.progress / 1000))} KB`;
  else if (m.ready) up(m.ready); else if (m.failed) down(new Error(m.failed));
  else { waiting.get(m.id)?.(m.reply); waiting.delete(m.id); }
};
function inPage() { worker = null; const s = el('script', { src: 'worker.js' }); s.onerror = () => down(new Error('worker.js did not load')); document.body.append(s); }
try { worker = new Worker('worker.js'); worker.onmessage = e => self.onEngine(e.data); worker.onerror = inPage; } catch { inPage(); }
const ask = async r => { await ready; return new Promise(ok => { const id = ++seq; waiting.set(id, ok); worker ? worker.postMessage({ id, ...r }) : setTimeout(() => self.toEngine({ id, ...r })); }); };
const query = async (query, params, more) => { const r = await ask({ op: 'query', query, params, quiet: true, ...more }); if (r.error) throw new Error(r.error.message || r.error); return r; };

/* console: tabs, log */
const TABS = ['map', 'query', 'traces', 'tuning', 'crash'], LOW = ['log', 'rows', 'json'];
let tab = 'map', low = 'log';
function openTab(t) { tab = t; TABS.forEach(x => $('p-' + x).hidden = x !== t); pressTab($('ctabs'), TABS.indexOf(t)); all('.rail [data-tab]').forEach(b => b.setAttribute('aria-current', b.dataset.tab === t)); if (t === 'map') size(); }
function openLow(t) { low = t; LOW.forEach(x => $(x).hidden = x !== t); pressTab(document.querySelector('.low .hd'), LOW.indexOf(t)); const b = $(t).parentElement; b.scrollTop = t === 'log' ? b.scrollHeight : 0; }
all('[data-tab]').forEach(b => b.onclick = () => openTab(b.dataset.tab)); all('[data-low]').forEach(b => b.onclick = () => openLow(b.dataset.low));
function log(kind, text, c = '') { const l = $('log'), b = l.parentElement, end = b.scrollHeight - b.scrollTop - b.clientHeight < 30; l.append(el('div', {}, el('i', { textContent: new Date().toTimeString().slice(0, 8) }), el('b', { className: c, textContent: kind }), el('span', { textContent: text }))); while (l.children.length > 80) l.firstChild.remove(); if (end) b.scrollTop = b.scrollHeight; }
$('full').onclick = () => { $('con').classList.add('full'); document.body.style.overflow = 'hidden'; size(); };
const shrink = () => { if (!$('con').classList.contains('full')) return false; $('con').classList.remove('full'); document.body.style.overflow = ''; size(); return true; };
document.querySelector('.tbar > :last-child').replaceWith(el('span', {}, el('button', { type: 'button', textContent: 'demo.hop', title: 'Close full screen', onclick: shrink })));
const fullLabel = () => { document.querySelector('.tbar > :last-child button').textContent = $('con').classList.contains('full') ? 'Close (Esc)' : 'demo.hop'; }; new MutationObserver(fullLabel).observe($('con'), { attributes: true, attributeFilter: ['class'] });

/* the map: 2,000 people in 5 teams */
const cv = $('cv'), g = cv.getContext('2d'), P = new Map(), byName = new Map(), byNo = new Map(), HOP = ['#3fc47a', '#6ea8ff', '#f0b04a', '#e07ad0'], flash = new Map();
let links = [], teams = [], at = new Map(), base, hot, tags, W = 0, H = 0, D = 1, walk = null, t0 = 0, raf = 0, start = 7, C = {};
function place() {
  at = new Map(); const cols = W / H > 1.15 ? 3 : 2, rows = Math.ceil(teams.length / cols), gap = 14, bh = (H - gap * (rows + 1)) / rows;
  teams.forEach((t, i) => {
    const r = Math.floor(i / cols), inRow = Math.min(cols, teams.length - r * cols), bw = (W - gap * (inRow + 1)) / inRow, x = gap + (i % cols) * (bw + gap), y = gap + r * (bh + gap); t.box = [x, y, bw, bh];
    const rx = Math.min(bw / 2 - 12, bh * .95), ry = bh / 2 - 17; t.ids.forEach((id, k) => { const a = k * 2.39996, q = Math.sqrt((k + .5) / t.ids.length); at.set(id, [x + bw / 2 + Math.cos(a) * q * rx, y + bh / 2 + 6 + Math.sin(a) * q * ry]); });
  });
}
const layer = f => { const c = el('canvas', { width: W * D, height: H * D }), q = c.getContext('2d'); q.scale(D, D); f(q); return c; };
function size() {
  const b = $('map').getBoundingClientRect(); if (!b.width || !b.height || !teams.length) return; D = Math.min(devicePixelRatio || 1, 2); W = b.width; H = b.height; cv.width = W * D; cv.height = H * D;
  C = { bg: css('--bg'), ink: css('--ink'), soft: css('--soft'), mute: css('--mute'), line: css('--line') }; place();
  base = layer(q => {
    q.strokeStyle = 'rgba(150,165,190,.02)'; q.lineWidth = .6; q.beginPath(); for (const [a, b] of links) { const p = at.get(a), r = at.get(b); if (p && r) { q.moveTo(...p); q.lineTo(...r); } } q.stroke();
    q.fillStyle = '#5a6068'; for (const [id, p] of at) { const s = 1.1 + Math.min(2.2, Math.sqrt(P.get(id).f) * .24); q.fillRect(p[0] - s / 2, p[1] - s / 2, s, s); }
    q.setLineDash([3, 4]); q.strokeStyle = '#30343a'; q.lineWidth = 1; q.font = "12px 'Geist Mono', monospace"; for (const t of teams) { q.strokeRect(...t.box); q.fillStyle = C.soft; q.fillText(t.name, t.box[0] + 9, t.box[1] + 17); }
  });
  drawHot(9); frame();
}
function setWalk(trace, rows) {
  const flat = rows.slice(0, 12).flat().filter(v => byName.has(v)).map(v => byName.get(v)), chain = rows[0]?.find(v => Array.isArray(v) && v.length > 1 && v.every(x => byName.has(x)))?.map(x => byName.get(x)) || [];
  const d = new Map(), key = new Set([...flat, ...chain]), on = new Set(); chain.forEach((id, i) => i && on.add(chain[i - 1] + '-' + id) && on.add(id + '-' + chain[i - 1]));
  const edges = trace.walk.map(([, a, , b]) => { if (!d.has(a)) d.set(a, 0); if (!d.has(b)) d.set(b, d.get(a) + 1); const h = chain.length ? on.has(a + '-' + b) : key.has(b); return { a, b, d: chain.length && h ? Math.min(chain.indexOf(a), chain.indexOf(b)) : Math.min(d.get(a), 3), h, k: (a * 7 + b * 13) % 100 / 100 }; }).filter(e => at.has(e.a) && at.has(e.b));
  walk = { edges, key, first: chain[0] ?? trace.walk[0]?.[1], hops: Math.max(0, ...edges.map(e => e.d)) + 1, chain: chain.length > 0 }; t0 = performance.now(); if (still) drawHot(9); frame();
}
function drawHot(k) { // k: hops drawn so far
  if (!W) return; hot = layer(q => {
    if (!walk) return; const few = walk.edges.filter(e => e.h).length > 0;
    for (const h of [false, true]) for (const e of walk.edges) { const f = Math.max(0, Math.min(1, k - e.d)); if (e.h !== h || !f) continue; const a = at.get(e.a), b = at.get(e.b), c = HOP[walk.chain && h ? 1 : e.d % 4]; q.strokeStyle = c; q.globalAlpha = h ? .95 : few ? (e.d ? .2 : .75) : e.d ? .3 : .8; q.lineWidth = h ? 1.4 : .9; q.beginPath(); q.moveTo(...a); q.lineTo(a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f); q.stroke(); if (f === 1) { q.globalAlpha = h ? 1 : .7; q.fillStyle = c; const s = h ? 5 : 3; q.fillRect(b[0] - s / 2, b[1] - s / 2, s, s); } }
  });
  tags = k < walk?.hops && !still ? null : layer(q => { if (!walk) return; const used = [], tag = (id, main) => {
      const p = at.get(id); if (!p) return; q.font = `500 12px Geist, sans-serif`; const t = P.get(id).name, w = q.measureText(t).width + 12; let x = p[0] + 8, y = p[1] - 10; if (x + w > W - 6) x = p[0] - w - 8; y = Math.max(4, Math.min(H - 24, y));
      for (let i = 0; i < 9 && used.some(u => x < u[0] + u[2] + 3 && x + w + 3 > u[0] && Math.abs(y - u[1]) < 22); i++) y += (i % 2 ? -1 : 1) * 22 * (i + 1); if (y < 2 || y > H - 22) return; used.push([x, y, w]);
      q.fillStyle = main ? '#eceef0' : '#16181b'; q.strokeStyle = main ? '#eceef0' : HOP[1]; q.lineWidth = 1; q.fillRect(x, y, w, 20); q.strokeRect(x + .5, y + .5, w - 1, 19); q.fillStyle = main ? '#0b0c0d' : '#eceef0'; q.textBaseline = 'middle'; q.fillText(t, x + 6, y + 10.5); };
    for (const id of [walk.first, ...walk.key]) { const p = at.get(id); if (p) { q.fillStyle = id === walk.first ? '#eceef0' : HOP[1]; q.fillRect(p[0] - 3.5, p[1] - 3.5, 7, 7); } }
    tag(walk.first, true); for (const id of walk.key) if (id !== walk.first) tag(id);
  });
}
let seen = false, grown = -1;
function frame() {
  cancelAnimationFrame(raf); if (!W || !base || tab !== 'map') return; const now = performance.now(), k = still ? 9 : (now - t0) / 420, top = walk ? walk.hops : 0;
  if (walk && (k < top + .1 || grown !== walk)) { drawHot(k); grown = k > top ? walk : -1; }
  g.setTransform(1, 0, 0, 1, 0, 0); g.clearRect(0, 0, cv.width, cv.height); g.drawImage(base, 0, 0); g.setTransform(D, 0, 0, D, 0, 0);
  for (const [id, t] of flash) { const a = 1 - (now - t) / 900, p = at.get(id); if (a <= 0 || !p) { flash.delete(id); continue; } g.globalAlpha = a; g.fillStyle = '#eceef0'; g.fillRect(p[0] - 1.8, p[1] - 1.8, 3.6, 3.6); } g.globalAlpha = 1;
  if (hot) { g.setTransform(1, 0, 0, 1, 0, 0); g.drawImage(hot, 0, 0); g.setTransform(D, 0, 0, D, 0, 0); }
  if (walk && k > top) for (const e of walk.edges) { if (!e.h && !(e.d === 0)) continue; const f = (now / 1700 + e.k) % 1, a = at.get(e.a), b = at.get(e.b); g.fillStyle = HOP[walk.chain && e.h ? 1 : e.d % 4]; g.fillRect(a[0] + (b[0] - a[0]) * f - 2, a[1] + (b[1] - a[1]) * f - 2, 4, 4); }
  if (tags) { g.setTransform(1, 0, 0, 1, 0, 0); g.drawImage(tags, 0, 0); } if (seen && !still) raf = requestAnimationFrame(frame);
}
const nearest = e => { const b = cv.getBoundingClientRect(), x = e.clientX - b.left, y = e.clientY - b.top; let best, d = 150; for (const [id, p] of at) { const q = (p[0] - x) ** 2 + (p[1] - y) ** 2; if (q < d) { d = q; best = id; } } return best; };
cv.onpointermove = e => { const id = e.pointerType === 'touch' ? null : nearest(e), t = $('tip'), p = P.get(id); t.hidden = !p; cv.style.cursor = p ? 'pointer' : ''; if (p) { t.textContent = `${p.name}, ${many(p.f, 'follower')}`; t.style.left = Math.max(90, Math.min(W - 90, at.get(id)[0])) + 'px'; t.style.top = Math.max(38, at.get(id)[1]) + 'px'; } };
cv.onpointerleave = () => $('tip').hidden = true;
cv.onclick = e => { const p = P.get(nearest(e)); if (p) { start = p.no; pick(EX[cur]?.[2] ? cur : 0); } };

/* queries */
const EX = [
  ['who_to_follow', () => `MATCH (a:Person {id: ${start}})-[:FOLLOWS]->(b)-[:FOLLOWS]->(c)\nWHERE NOT (a)-[:FOLLOWS]->(c) AND c <> a\nRETURN c.name, count(b) AS shared\nORDER BY shared DESC, c.name LIMIT 8`, 1, 'Who to follow'],
  ['shortest_path', () => `MATCH (a:Person {id: ${start}}), (b:Person {id: ${start === 1045 ? 7 : 1045}})\nMATCH p = shortestPath((a)-[:FOLLOWS*..8]->(b))\nRETURN [x IN nodes(p) | x.name] AS people, length(p) AS hops`, 1, 'Shortest path'],
  ['three_hops', () => `MATCH (a:Person {id: ${start}})-[:FOLLOWS*1..3]->(b)\nRETURN count(DISTINCT b) AS reach`, 1, 'Three hops'],
  ['follow_backs', () => `MATCH (a:Person {id: ${start}})-[:FOLLOWS]->(b)-[:FOLLOWS*1..2]->(a)\nRETURN DISTINCT b.name, b.team\nORDER BY b.name LIMIT 8`, 1, 'Who leads back'],
  ['influence', () => `CALL algo.pagerank({label: 'Person', type: 'FOLLOWS'})\n  YIELD node, score\nRETURN node.name, node.team, score LIMIT 8`, 0, 'Most influential'],
  ['search_then_walk', () => `CALL text.search('Passage', 'body', 'crash synced', 3)\n  YIELD node, score\nMATCH (who)-[:WROTE]->(node)-[:ABOUT]->(t)\nRETURN node.body, t.name AS topic, who.name AS author`, 0, 'Search, then links'],
];
let cur = 0, running = 0; const past = [];
EX.forEach(([f, , , t], i) => { $('saved').append(el('button', { type: 'button', className: 'r', onclick: () => pick(i) }, el('span', { className: 'n', textContent: f + '.cypher' }))); if (i < 4) $('chips').append(el('button', { type: 'button', className: 'chip', textContent: t, onclick: () => pick(i), disabled: true })); });
$('chips').append(el('div', { className: 'key' }, ...['1 hop', '2', '3'].map((t, i) => el('span', { textContent: t, style: `--c:${HOP[i]}` }))));
const press = i => { cur = i; for (const l of [$('saved').children, $('chips').querySelectorAll('.chip')]) [...l].forEach((b, j) => b.setAttribute('aria-pressed', i === j)); $('ctabs').children[1].textContent = (EX[i]?.[0] || 'query') + '.cypher'; };
const paint = () => $('qhl').innerHTML = hl($('q').value, 'cypher') + '\n';
function pick(i) { $('q').value = EX[i][1](); $('q').dispatchEvent(new Event('input', { bubbles: true })); press(i); run(); }
const cell = v => v === null ? 'null' : typeof v === 'number' ? (Number.isInteger(v) ? n(v) : String(+v.toFixed(5))) : Array.isArray(v) && v.every(x => typeof x === 'string') ? v.join(' → ') : typeof v !== 'object' ? String(v) : v._node !== undefined ? `(${(v.labels || []).join(':')} ${JSON.stringify(v.props, (k, x) => Array.isArray(x) && x.length > 8 ? `${x.length} values` : x)})` : JSON.stringify(v);
const WRITES = /\b(create|merge|set|delete|remove|drop)\b/i;
const brief = r => { const t = r.trace, big = [...t.ops].sort((a, b) => b.us - a.us).slice(0, 3), ops = t.ops.filter(o => big.includes(o)); return `{\n  "columns": ${JSON.stringify(r.columns)},\n  "rows": [${r.rows.slice(0, 2).map(x => JSON.stringify(x)).join(', ')}${r.rows.length > 2 ? ', ...' : ''}],\n  "trace": {\n    "total_us": ${t.total_us.toFixed(1)},\n    "edges_walked": ${t.edges_walked},\n    "ops": [\n${ops.map(o => `      {"op": "${o.op}", "us": ${o.us.toFixed(1)},\n       "rows_in": ${o.rows_in}, "rows_out": ${o.rows_out}}`).join(',\n')}${t.ops.length > 3 ? ', ...' : ''}\n    ]\n  }\n}`; };
async function run(first) {
  const me = ++running, text = $('q').value; $('run').disabled = true;
  try {
    const r = await query(text, null, { quiet: false, average: !WRITES.test(text) }); if (me !== running) return; const t = r.trace;
    $('answer').textContent = `${many(r.rows.length, 'row')} in ${time(t.total_us)}, ${many(t.edges_walked, 'link')} followed`; $('answer').className = '';
    $('rows').replaceChildren(r.columns.length ? el('table', {}, el('thead', {}, el('tr', {}, ...r.columns.map(c => el('th', { textContent: c })))), el('tbody', {}, ...r.rows.slice(0, 100).map(x => el('tr', {}, ...x.map(v => el('td', { textContent: cell(v) })))))) : el('p', { textContent: 'Done. This statement returns no rows.', style: 'padding:12px 14px' }));
    const j = hl(brief(r), 'json'); $('json').innerHTML = j; if (first === true) $('resp').innerHTML = j;
    $('tsub').textContent = t.runs ? `mean of ${t.runs} runs` : '1 run'; $('lowsay').textContent = $('answer').textContent;
    const sum = t.ops.reduce((a, o) => a + o.us, 0) || 1; let left = 0;
    $('ops').replaceChildren(...t.ops.map(o => { const i = el('i'); i.style.cssText = `left:${Math.min(99, left / sum * 100)}%;width:${o.us / sum * 100}%`; left += o.us; return el('div', { className: 'op' }, el('p', {}, el('b', { textContent: o.op }), el('span', { className: 'num', textContent: time(o.us) })), el('code', { textContent: o.detail }), el('div', { className: 'bar' }, i), el('small', { textContent: `${many(o.rows_out, 'row')} out, ${many(o.reads.gets + o.reads.seeks + o.reads.rows, 'read')}` })); }));
    const cut = t.ops.filter(o => o.op === 'Filter').reduce((a, o) => a + o.rows_in - o.rows_out, 0);
    $('h0').textContent = `${time(t.plan_us)}, ${many(t.ops.length, 'step')}`; $('h1').textContent = many(t.edges_walked, 'link'); $('h2').textContent = `${many(Math.max(0, cut), 'row')} dropped`; $('h3').textContent = `${many(r.rows.length, 'row')}, ${time(t.total_us)}`;
    $('s3').textContent = `last query ${time(t.total_us)}`; setWalk(t, r.rows); log('QUERY', `${$('answer').textContent}: ${text.split('\n')[0]}`, 'ok');
    past.unshift({ text, t: t.total_us, l: t.edges_walked, r: r.rows.length, i: cur }); past.length = Math.min(past.length, 40);
    $('tl').replaceChildren(...past.map(p => { const open = () => { $('q').value = p.text; paint(); press(p.i); openTab('query'); run(); }; return el('tr', { tabIndex: 0, onclick: open, onkeydown: e => e.key === 'Enter' && open() }, el('td', { className: 'm', textContent: p.text.replace(/\s+/g, ' ').slice(0, 90) }), el('td', { className: 'num', textContent: time(p.t) }), el('td', { className: 'num', textContent: n(p.l) }), el('td', { className: 'num', textContent: n(p.r) })); }));
    if (first !== true) openLow('rows'); if (WRITES.test(text)) schema();
  } catch (e) { if (me === running) { $('answer').textContent = e.message; $('answer').className = 'bad'; $('lowsay').textContent = ''; log('ERROR', e.message, 'warn'); openLow('log'); openTab('query'); } }
  if (me === running) $('run').disabled = false;
}
$('run').onclick = run; $('q').oninput = e => { paint(); if (e.isTrusted) press(-1); };
$('q').onkeydown = e => { if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) { e.preventDefault(); run(); } }; paint();

/* schema */
let known = null;
async function schema() {
  const s = await ask({ op: 'schema' }), name = i => `${i.label}.${i.property}`, row = (a, b, c = '') => el('div', { className: 'r ' + c }, el('i', { className: 'sq' }), el('span', { className: 'n', textContent: a }), el('span', { textContent: b })), ix = s.indexes.map(i => name(i) + i.kind);
  $('types').replaceChildren(...Object.entries(s.types).map(([k, v]) => row(k, n(v)))); $('ixs').replaceChildren(...s.indexes.map((i, k) => row(name(i), i.kind.replace('(', ' ').replace(')', ''), known && !known.has(ix[k]) ? 'new' : ''))); known ||= new Set(ix);
  $('s1').textContent = `${n(s.nodes)} nodes   ${n(s.edges)} links`; $('s2').textContent = many(s.indexes.length, 'index').replace('indexs', 'indexes');
}

/* live charts, from a small real load */
const hist = [[], [], []], walks = []; let beat = 0;
function chart(i, color) {
  const c = $('ch' + i), b = c.getBoundingClientRect(); if (!b.width) return; const d = Math.min(devicePixelRatio || 1, 2), q = c.getContext('2d'), v = hist[i], m = Math.max(...v) * 1.25 || 1; c.width = b.width * d; c.height = b.height * d; q.scale(d, d);
  const x = k => b.width - (v.length - 1 - k) * b.width / 59, y = k => b.height - 1 - v[k] / m * (b.height - 4); q.beginPath(); v.forEach((_, k) => k ? q.lineTo(x(k), y(k)) : q.moveTo(x(0), y(0))); q.strokeStyle = color; q.lineWidth = 1.4; q.stroke(); q.lineTo(x(v.length - 1), b.height); q.lineTo(x(0), b.height); q.globalAlpha = .13; q.fillStyle = color; q.fill();
}
async function tick() {
  if (seen && !document.hidden) {
    const r = await ask({ op: 'load' });
    if (!r.error) {
      walks.push(...r.walks); while (walks.length > 240) walks.shift(); const p99 = [...walks].sort((a, b) => a - b)[Math.floor(walks.length * .99)];
      [r.rate, p99, r.write].forEach((v, i) => { hist[i].push(v); if (hist[i].length > 60) hist[i].shift(); $('m' + i).textContent = i ? time(v) : n(Math.round(v / 100) * 100); chart(i, [HOP[1], HOP[2], HOP[0]][i]); });
      const now = performance.now(); if (!still) r.ids.forEach(i => flash.set(byNo.get(i), now));
      const k = beat++ % 6; if (k === 0) log('READ', `24 people by id, ${time(r.read)} each`); if (k === 2) log('WALK', `6 two-hop walks, slowest ${time(Math.max(...r.walks))}`); if (k === 4) log('WRITE', `6 commits, ${time(r.write)} each`);
    }
  }
  setTimeout(tick, 420);
}
new IntersectionObserver(e => { seen = e.at(-1).isIntersecting; if (seen) frame(); }).observe($('map'));

/* tuner */
const SLOW = "MATCH (p:Person) WHERE p.age = 33 AND p.team = 'Search'\nRETURN p.name ORDER BY p.name LIMIT 5"; let slow = 0, tuned = null;
const speed = async () => (await query(SLOW, null, { average: true })).trace.total_us;
function showTune(c, why, a, b, st, k) { all('[data-tune]').forEach(x => { x.replaceChildren(el('tr', {}, el('td', {}, el('code', { textContent: c })), el('td', { textContent: why }), el('td', { className: 'num', textContent: a }), el('td', { className: 'num', textContent: b }), el('td', {}, el('span', { className: 'st' }, el('i', { className: 'sq', style: `background:var(--${k})` }), st)))); }); label(document); $('tdot').style.background = `var(--${k})`; }
const sayTune = t => all('[data-tunesay]').forEach(x => x.textContent = t), WHY = 'Reads all 2,000 people to return 5';
async function before() { slow = await speed(); showTune('Index on Person.age', WHY, time(slow), '...', 'Proposed', 'warn'); sayTune('One slow scan found. It reads all 2,000 people to return 5.'); }
const bT = all('[data-dotune]');
async function tune() {
  bT.forEach(b => b.disabled = true);
  try {
    if (tuned) { for (const p of tuned) await query(`DROP INDEX FOR (n:Person) ON (n.${p})`).catch(() => {}); tuned = null; await before(); bT.forEach(b => b.textContent = 'Tune'); log('TUNE', 'index dropped, the scan is slow again', 'warn'); }
    else {
      showTune('Index on Person.age', WHY, time(slow), '...', 'Measuring', 'acc'); await query(SLOW, null, { quiet: false }); const r = await ask({ op: 'tune' }); if (r.error) throw new Error(r.error.message || r.error);
      const kept = r.changes.filter(c => c.kept), now = await speed(); tuned = kept.map(c => c.change.match(/\(n\.(\w+)\)/)?.[1]).filter(Boolean); const what = r.changes.map(c => c.change).join('; ') || 'No change', x = (slow / now).toFixed(0);
      showTune(what, WHY, time(slow), time(now), kept.length ? 'Kept' : 'Removed', kept.length ? 'ok' : 'warn'); sayTune(kept.length ? `${x} times faster, so the index stays.` : 'It did not help enough, so it was removed.'); log('TUNE', `${what}: ${time(slow)} to ${time(now)}`, 'ok'); bT.forEach(b => b.textContent = 'Undo');
    }
    await schema();
  } catch (e) { sayTune(e.message); }
  bT.forEach(b => b.disabled = false);
}
bT.forEach(b => b.onclick = () => { touched = true; tune(); });
// what --auto-tune does on a server: once the slow scan has been seen, fix it without being asked
let touched = false;
async function auto() { for (let s = 5; s > 0; s--) { if (touched) return; sayTune(`Slow scan: reads all 2,000 people to return 5. Tuning itself in ${s}.`); await new Promise(r => setTimeout(r, 1000)); while (document.hidden) await new Promise(r => setTimeout(r, 1000)); } if (!touched) { touched = true; log('TUNE', 'slow scan seen, trying an index', 'warn'); await tune(); } }

/* crash test */
const total = [0, 0, 0, 0], bP = all('[data-plug]');
async function plug(times) {
  bP.forEach(b => b.disabled = true); let last;
  for (let i = 0; i < times; i++) {
    const r = await ask({ op: 'plug', seed: 1 + Math.floor(Math.random() * 2 ** 40) }), lost = r.error ? 0 : Math.max(0, r.acked - r.back), bad = !!r.error || r.problems.length > 0; last = r; total[0]++; total[1] += r.acked || 0; total[2] += lost; total[3] += bad;
    all('[data-runs]').forEach(x => { x.append(el('i', { className: lost || bad ? 'x' : '', style: `height:${Math.max(2, (r.acked || 0) * 2.2)}px` })); while (x.children.length > 120) x.firstChild.remove(); });
    if (i % 4 === 0 || i === times - 1) all('[data-c]').forEach(b => b.textContent = n(total[b.dataset.c]));
  }
  if (last && !last.error) { all('[data-cutsay]').forEach(x => x.textContent = `Last run: ${many(last.acked, 'write')} confirmed, ${last.back >= last.acked ? 'all' : last.back} recovered.`); log('CUT', `${many(times, 'power cut')}, ${n(total[2])} confirmed writes lost so far`, 'ok'); }
  bP.forEach(b => b.disabled = false);
}
bP.forEach(b => b.onclick = () => plug(+b.dataset.plug));

/* search */
let sq = 0;
async function search() {
  const me = ++sq, text = $('ask').value.trim(), put = (i, r, f, s) => { const m = Math.max(...r.map(s || (() => 1)), .001); $(i).replaceChildren(...(r.length ? r.map(x => { const b = el('i'); b.style.width = (s ? s(x) / m * 100 : 0) + '%'; return el('li', {}, ...(s ? [el('div', { className: 'bar' }, b)] : []), x[0], el('small', { textContent: f(x) })); }) : [el('li', { textContent: 'No matches.' })])); };
  if (!text) { ['l0', 'l1', 'l2'].forEach(i => put(i, [])); return; }
  try {
    const { vector } = await ask({ op: 'embed', text }), [a, b, c] = await Promise.all([
      query(`CALL text.search('Passage', 'body', $t, 4) YIELD node, score RETURN node.body, score`, { t: text }),
      query(`CALL hybrid.search('Passage', {text: $t, vector: $v, k: 4}) YIELD node, score, vector_rank, text_rank MATCH (who)-[:WROTE]->(node)-[:ABOUT]->(topic) RETURN node.body, who.name, topic.name, text_rank, vector_rank, score ORDER BY score DESC`, { t: text, v: vector }),
      query(`CALL vector.search('Passage', 'emb', $v, 4) YIELD node, score RETURN node.body, score`, { v: vector })]);
    if (me !== sq) return;
    put('l0', a.rows, x => 'score ' + x[1].toFixed(2), x => x[1]); put('l2', c.rows, x => 'similarity ' + x[1].toFixed(2), x => Math.max(0, x[1]));
    put('l1', b.rows, x => `by ${x[1]}, on ${x[2].toLowerCase()} (${[x[3] != null && `keyword #${x[3]}`, x[4] != null && `vector #${x[4]}`].filter(Boolean).join(', ')})`, x => x[5]);
  } catch (e) { put('l0', []); put('l2', []); $('l1').replaceChildren(el('li', { textContent: e.message })); }
}
$('ask').oninput = search;

/* search box */
const pal = $('pal'), THINGS = [...EX.map(([f, , , t], i) => [t, 'query', () => { location.hash = 'top'; openTab('map'); pick(i); }]), ...[['Overview', 'top'], ['Download', 'download'], ['Get started', 'start'], ['Docs: query language', 'docs'], ['Docs: indexes', 'docs-indexes'], ['Docs: procedures', 'docs-procedures'], ['SDKs: Java, TypeScript, Python, Go', 'sdks'], ['Agents and MCP', 'agents'], ['HTTP API', 'start-http'], ['Benchmarks', 'bench'], ['Compare with youdaheDB', 'compare']].map(([t, h]) => [t, 'page', () => { location.hash = h; }]), ['Tune the slow query', 'action', () => { location.hash = 'tune'; touched = true; tune(); }], ['Cut the power 100 times', 'action', () => { location.hash = 'crash'; plug(100); }]];
let hit = 0, hits = [];
function find() { const q = $('palq').value.toLowerCase(); hits = THINGS.filter(t => t[0].toLowerCase().includes(q)); hit = Math.min(hit, Math.max(0, hits.length - 1)); $('hits').replaceChildren(...(hits.length ? hits.map((t, i) => el('button', { type: 'button', className: i === hit ? 'on' : '', onclick: () => { pal.close(); t[2](); } }, t[0], el('span', { textContent: t[1] }))) : [el('p', { className: 'sub', style: 'padding:10px 18px', textContent: 'Nothing found.' })])); $('hits').children[hit]?.scrollIntoView({ block: 'nearest' }); }
const openPal = () => { if (pal.open) return; $('palq').value = ''; hit = 0; find(); pal.showModal(); };
$('palq').oninput = () => { hit = 0; find(); }; pal.onclick = e => { if (e.target === pal) pal.close(); };
$('palq').onkeydown = e => { if (e.key === 'ArrowDown' || e.key === 'ArrowUp') { e.preventDefault(); hit = (hit + (e.key === 'ArrowDown' ? 1 : -1) + hits.length) % (hits.length || 1); find(); } if (e.key === 'Enter') $('hits').children[hit]?.click?.(); };
all('[data-find]').forEach(b => b.onclick = openPal); if (/Mac|iPhone|iPad/.test(navigator.platform)) all('[data-find]').forEach(b => { const s = b.querySelector('span:last-child') || b; s.textContent = '⌘K'; });
addEventListener('keydown', e => { if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') { e.preventDefault(); openPal(); } if (e.key === 'Escape' && !pal.open) shrink(); });

/* start */
openTab('map'); openLow('log'); new ResizeObserver(size).observe($('map')); document.fonts?.ready.then(size); go(); press(0);
(async () => {
  try {
    await ready; $('led').className = 'sq on'; $('boot').textContent = 'Live console, running in this tab';
    const [who, follows, edges] = await Promise.all([query('MATCH (p:Person) RETURN id(p), p.id, p.name, p.team'), query('MATCH (p:Person)<-[:FOLLOWS]-() RETURN id(p), count(*)'), query('MATCH (a:Person)-[:FOLLOWS]->(b) RETURN id(a), id(b)')]), f = new Map(follows.rows), group = new Map();
    for (const [id, no, name, team] of who.rows) { P.set(id, { no, name, team, f: f.get(id) || 0 }); byName.set(name, id); byNo.set(no, id); (group.get(team) || group.set(team, []).get(team)).push(id); }
    teams = [...group].sort().map(([name, ids]) => ({ name, ids: ids.sort((a, b) => P.get(b).f - P.get(a).f) })); links = edges.rows; $('teams').replaceChildren(...teams.map(t => el('div', { className: 'r' }, el('i', { className: 'sq on' }), el('span', { className: 'n', textContent: t.name }), el('span', { textContent: n(t.ids.length) }))));
    log('OPEN', `demo.hop, ${n(who.rows.length)} people, ${n(links.length)} follows`, 'ok'); await schema(); size(); all('.chip').forEach(b => b.disabled = false);
    await run(true); tick(); await before(); bT.forEach(b => b.disabled = false); await search(); await plug(40); auto();
  } catch (e) { $('answer').textContent = $('boot').textContent = `The live engine could not start here (${e.message}). The rest of the site still works.`; }
})();
}
