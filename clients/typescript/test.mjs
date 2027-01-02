import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { Hopdb, HopdbError } from "./dist/index.js";

const bin = process.env.HOPDB_BIN ?? "../../target/release/hopdb";
async function server(t, env = {}) {
  const dir = mkdtempSync(join(tmpdir(), "hopdb-"));
  const p = spawn(bin, ["serve", "--db", join(dir, "t.hop"), "--listen", "127.0.0.1:0"], { env: { ...process.env, ...env }, stdio: ["ignore", "pipe", "inherit"] });
  const stop = () => new Promise(done => { if (p.exitCode !== null || p.signalCode) return done(); p.once("exit", done); p.kill("SIGKILL"); });
  t.after(async () => { await stop(); rmSync(dir, { recursive: true }); });
  const line = await new Promise((ok, no) => { p.stdout.once("data", d => ok(String(d))); p.once("exit", () => no(new Error("the server did not start"))); });
  return { url: line.match(/http:\/\/\S+/)[0], stop };
}
const big = s => JSON.parse(s, (_, v, c) => typeof v === "number" && !Number.isSafeInteger(v) && /^-?\d+$/.test(c.source) ? BigInt(c.source) : v);

test("conformance", async t => {
  const db = new Hopdb((await server(t)).url);
  for (const c of big(readFileSync("../conformance.json", "utf8"))) await t.test(c.name, async () => {
    const d = c.max_rows ? db.with({ maxRows: c.max_rows }) : db;
    const go = () => c.transaction ? d.transaction(c.transaction) : d.query(c.query, c.params);
    if (c.error) return assert.rejects(go, e => e instanceof HopdbError && e.code === c.error);
    const r = await go();
    if (c.transaction) return assert.deepEqual(r.map(x => x.values), c.results);
    assert.deepEqual(r.values, c.rows);
    if (c.columns) assert.deepEqual(r.columns, c.columns);
    assert.equal(r.truncated, c.truncated ?? false);
    for (const [k, v] of Object.entries(c.counts ?? {})) assert.equal(r.counts[k], v);
    if (c.edges_walked) { assert.equal(r.trace.edges_walked, c.edges_walked); assert.ok(r.trace.ops.length); }
  });
});

test("rows, tokens and failures", async t => {
  const s = await server(t, { HOPDB_TOKEN: "w", HOPDB_READ_TOKEN: "r" });
  const db = new Hopdb(s.url + "/"), code = c => e => e instanceof HopdbError && e.code === c;
  await assert.rejects(db.query("RETURN 1"), code("unauthorized"));
  await assert.rejects(db.with({ token: "r" }).query("CREATE (:X)"), code("read_only"));
  const w = db.with({ token: "w" });
  assert.deepEqual([...await w.query("UNWIND [1, 2] AS n RETURN n, n * 2 AS twice")], [{ n: 1, twice: 2 }, { n: 2, twice: 4 }]);
  assert.deepEqual((await w.query("RETURN $v AS v", { v: new Float32Array([1, 0.5]) })).values, [[[1, 0.5]]]);
  await assert.rejects(w.query("RETURN $v", { v: NaN }), TypeError);
  assert.equal((await w.with({ trace: false }).query("RETURN 1")).trace, undefined);
  assert.equal((await w.schema()).nodes, 0);
  await s.stop();
  await assert.rejects(w.query("RETURN 1"), code("connection"));
});
