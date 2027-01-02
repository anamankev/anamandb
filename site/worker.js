// Runs the hopdb engine. Normally a Web Worker; if workers are blocked, the page loads it as a script.
{
let mod, x, first = true;
const post = m => typeof document === 'undefined' ? self.postMessage(m) : self.onEngine(m);
const view = () => new DataView(x.memory.buffer), bytes = (p, n) => new Uint8Array(x.memory.buffer, p, n);
const wasi = {
  clock_time_get: (id, _, out) => { view().setBigUint64(out, BigInt(Math.round((id ? performance.now() : Date.now()) * 1e6)), true); return 0; },
  random_get: (p, n) => { crypto.getRandomValues(bytes(p, n)); return 0; },
  environ_sizes_get: (a, b) => { view().setUint32(a, 0, true); view().setUint32(b, 0, true); return 0; },
  environ_get: () => 0,
  sched_yield: () => 0,
  fd_write: (_, iov, n, out) => {
    let t = 0, s = '';
    for (let i = 0; i < n; i++) { const p = view().getUint32(iov + i * 8, true), l = view().getUint32(iov + i * 8 + 4, true); s += new TextDecoder().decode(bytes(p, l)); t += l; }
    console.error(s); view().setUint32(out, t, true); return 0;
  },
  proc_exit: () => { throw new Error('the engine stopped'); },
};
async function boot() {
  x = (await WebAssembly.instantiate(mod, { wasi_snapshot_preview1: wasi })).exports;
  x._initialize?.();
  return call({ op: 'open' });
}
function call(r) {
  const b = new TextEncoder().encode(JSON.stringify(r)), p = x.alloc(b.length);
  bytes(p, b.length).set(b);
  const o = x.call(p, b.length);
  return JSON.parse(new TextDecoder().decode(bytes(o, x.reply_len())));
}
async function load() {
  const r = await fetch('hopdb.wasm');
  if (!r.ok) throw new Error('hopdb.wasm: ' + r.status);
  const rd = r.body.getReader(), parts = []; let n = 0;
  for (;;) { const { done, value } = await rd.read(); if (done) break; parts.push(value); post({ progress: n += value.length }); }
  mod = await WebAssembly.compile(await new Blob(parts).arrayBuffer());
  return boot();
}
const ready = load().then(s => post({ ready: s }), e => post({ failed: String(e.message || e) }));
// Browsers round their clock to as much as 0.1 ms, longer than most steps here. Averaging many runs gets the real time back.
function timed(r) {
  const a = call(r);
  if (a.error || !a.trace || !r.average) return a;
  const until = performance.now() + 60, t = a.trace, list = [];
  while (list.length < 400 && performance.now() < until) list.push(call({ ...r, quiet: true }).trace);
  if (list.length < 3) return a;
  const mean = f => list.reduce((s, t) => s + f(t), 0) / list.length;
  for (const k of ['total_us', 'plan_us', 'exec_us']) t[k] = mean(t => t[k]);
  t.ops.forEach((o, i) => { o.us = mean(t => t.ops[i].us); (o.hops || []).forEach((h, j) => h.us = mean(t => t.ops[i].hops[j].us)); });
  t.runs = list.length;
  return a;
}
// A small real workload for the console's charts: 24 lookups, 6 two-hop walks and 6 writes.
function workload() {
  const run = (query, more) => { const id = Math.floor(Math.random() * 2000); ids.push(id); const a = call({ op: 'query', query, params: { id, ...more }, quiet: true }); if (a.error) throw new Error(a.error.message || a.error); };
  const ids = [], walks = [], now = () => performance.now(), t0 = now();
  for (let i = 0; i < 24; i++) run('MATCH (p:Person {id: $id}) RETURN p.name');
  const t1 = now();
  for (let i = 0; i < 6; i++) { const t = now(); run('MATCH (a:Person {id: $id})-[:FOLLOWS]->(b)-[:FOLLOWS]->(c) RETURN count(DISTINCT c)'); walks.push((now() - t) * 1000); }
  const t2 = now();
  for (let i = 0; i < 6; i++) run('MATCH (p:Person {id: $id}) SET p.seen = $t', { t: Date.now() });
  const t3 = now();
  return { ids, walks, rate: 36 / (t3 - t0) * 1000, read: (t1 - t0) * 1000 / 24, write: (t3 - t2) * 1000 / 6 };
}
self.toEngine = async ({ id, ...r }) => {
  await ready;
  try { post({ id, reply: r.op === 'load' ? workload() : timed(r) }); }
  catch (e) { try { await boot(); } catch {} post({ id, reply: { error: `The engine stopped (${e.message}) and was restarted with fresh data.` } }); }
};
if (typeof document === 'undefined') self.onmessage = e => self.toEngine(e.data);
}
