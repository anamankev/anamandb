import { Hopdb } from "hopdb";

interface Suggestion { name: string; shared: number }

const db = new Hopdb("http://127.0.0.1:7979");
const r = await db.query<Suggestion>(`
  MATCH (a:Person {id: $id})-[:FOLLOWS]->(b)-[:FOLLOWS]->(c)
  WHERE NOT (a)-[:FOLLOWS]->(c) AND c <> a
  RETURN c.name AS name, count(b) AS shared
  ORDER BY shared DESC, name LIMIT 3`, { id: 7 });

for (const { name, shared } of r) console.log(name, shared);
for (const s of r.trace!.ops) console.log(s.op, s.detail, `${s.us} µs`);
