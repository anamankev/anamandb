// Renders the film: node video/make.cjs [out.mp4]. Needs a built site/, Playwright's Chromium and ffmpeg.
// `still DIR 5.5 12 ...` instead writes single frames, and `card site/card.png` the picture shown when the site is shared. Everything shown comes from the engine itself, run once in the page's worker.
const { chromium } = require('playwright'), { spawn, execFileSync } = require('child_process'), fs = require('fs'), path = require('path'), http = require('http'), os = require('os');
const root = path.join(__dirname, '..'), FPS = 30, JOBS = 4, args = process.argv.slice(2), read = f => fs.readFileSync(path.join(root, f), 'utf8');
const server = http.createServer((q, r) => { const f = path.join(root, 'site', path.basename(q.url)); fs.readFile(f, (e, b) => e ? r.writeHead(404).end() : r.writeHead(200, { 'content-type': f.endsWith('js') ? 'text/javascript' : f.endsWith('wasm') ? 'application/wasm' : 'text/html' }).end(b)); });
async function capture(b, base) {
  const p = await b.newPage(); await p.goto(base + '/worker.js'); await p.setContent('<body>');
  return p.evaluate(async base => {
    const w = new Worker(base + '/worker.js'), wait = new Map(); let n = 0; w.onmessage = e => wait.get(e.data.id)?.(e.data.reply);
    const ask = r => new Promise((ok, no) => { const id = ++n; wait.set(id, x => x.error ? no(new Error(JSON.stringify(x.error))) : ok(x)); w.postMessage({ id, ...r }); }), q = (query, more) => ask({ op: 'query', query, quiet: true, ...more });
    const query = `MATCH (a:Person {id: 7})-[:FOLLOWS]->(b)-[:FOLLOWS]->(c)\nWHERE NOT (a)-[:FOLLOWS]->(c) AND c <> a\nRETURN c.name, count(b) AS shared\nORDER BY shared DESC, c.name LIMIT 8`;
    const slow = "MATCH (p:Person) WHERE p.age = 33 AND p.team = 'Search'\nRETURN p.name ORDER BY p.name LIMIT 5";
    const all = (await q('MATCH (p:Person) RETURN id(p), p.id, p.name')).rows, by = new Map(all.map(r => [r[2], r[0]]));
    await q(query, { average: true }); const r = await q(query, { quiet: false, average: true });
    await q(slow, { average: true }); const before = (await q(slow, { average: true })).trace.total_us; await q(slow, { quiet: false }); const tune = await ask({ op: 'tune' }), after = (await q(slow, { average: true })).trace.total_us;
    const cuts = []; for (let i = 1; i <= 100; i++) { const c = await ask({ op: 'plug', seed: 7000 + i }); if (c.acked > c.back || c.problems.length) throw new Error('a power cut did damage'); cuts.push(c.acked); }
    const kept = tune.changes.filter(c => c.kept); if (kept.length !== 1) throw new Error('expected one index');
    return { query, names: all.map(r => [r[0], r[2]]), walk: r.trace.walk, found: r.rows.map(x => by.get(x[0])), ops: r.trace.ops.map(o => ({ op: o.op, detail: o.detail, us: o.us })), total: r.trace.total_us, before, after, slow, change: kept[0].change, cuts };
  }, base);
}
(async () => {
  await new Promise(r => server.listen(0, '127.0.0.1', r)); const base = 'http://127.0.0.1:' + server.address().port, b = await chromium.launch();
  const D = await capture(b, base);
  D.code = JSON.parse(read('video/snippets/output.json')); // made by snippets/run.py
  const html = read('video/film.html').replace('/*DRAW*/', () => read('video/graph.js')), dir = fs.mkdtempSync(path.join(os.tmpdir(), 'film-'));
  const open = async (viewport = { width: 1080, height: 1350 }) => { const p = await b.newPage({ viewport }); p.on('pageerror', e => { throw e; }); await p.addInitScript(d => { window.DATA = d; }, D); await p.route('**/film', r => r.fulfill({ contentType: 'text/html', body: html })); await p.goto(base + '/film'); await p.evaluate(async () => { render(0); for (const f of ["400 80px Geist", "500 30px Geist", "600 30px Geist", "400 30px 'Geist Mono'", "500 30px 'Geist Mono'"]) await document.fonts.load(f); await document.fonts.ready; }); return p; };
  if (args[0] === 'card') { const p = await open({ width: 1200, height: 630 }); await p.evaluate(() => document.body.className = 'card'); await p.screenshot({ path: args[1] }); }
  else if (args[0] === 'still') { const p = await open(); for (const t of args.slice(2)) { await p.evaluate(t => render(+t), t); await p.screenshot({ path: `${args[1]}/f${t}.png` }); } }
  else {
    const total = Math.round(await (await open()).evaluate(() => LENGTH) * FPS); let next = 0;
    await Promise.all(Array.from({ length: JOBS }, async () => { const p = await open(); while (next < total) { const i = next++; await p.evaluate(t => render(t), i / FPS); await p.screenshot({ path: `${dir}/${String(i).padStart(5, '0')}.jpg`, type: 'jpeg', quality: 96 }); } }));
    execFileSync('ffmpeg', ['-y', '-loglevel', 'error', '-framerate', FPS, '-i', dir + '/%05d.jpg', '-c:v', 'libx264', '-preset', 'medium', '-crf', '17', '-pix_fmt', 'yuv420p', '-vf', 'scale=out_color_matrix=bt709:out_range=tv', '-colorspace', 'bt709', '-color_primaries', 'bt709', '-color_trc', 'bt709', '-movflags', '+faststart', args[0] || path.join(__dirname, 'hopdb.mp4')]);
  }
  fs.rmSync(dir, { recursive: true }); await b.close(); server.close(); console.log({ total: D.total, before: D.before, after: D.after, writes: D.cuts.reduce((a, c) => a + c, 0) });
})().catch(e => { console.error(e); process.exit(1); });
