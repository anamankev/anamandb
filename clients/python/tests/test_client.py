import json
import os
import pathlib
import subprocess
import sys
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor

here = pathlib.Path(__file__).parent
sys.path.insert(0, str(here.parent))
import hopdb  # noqa: E402

BIN = os.environ.get("HOPDB_BIN", str(here / "../../../target/release/hopdb"))


class Server:
    def __init__(self, **env):
        self.env, self.dir = env, tempfile.TemporaryDirectory()
        self.start("127.0.0.1:0")

    def start(self, listen):
        self.p = subprocess.Popen([BIN, "serve", "--db", self.dir.name + "/t.hop", "--listen", listen], stdout=subprocess.PIPE, text=True, env={**os.environ, **self.env})
        self.url = self.p.stdout.readline().split("API on ")[1].split()[0]

    def stop(self):
        self.p.kill()
        self.p.wait()
        self.p.stdout.close()

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.stop()
        self.dir.cleanup()


class ClientTest(unittest.TestCase):
    def fails(self, code, f, *a, **k):
        with self.assertRaises(hopdb.HopdbError) as e:
            f(*a, **k)
        self.assertEqual(code, e.exception.code)

    def test_conformance(self):
        with Server() as s, hopdb.connect(s.url) as base:
            for c in json.loads((here / "../../conformance.json").read_text()):
                with self.subTest(c["name"]):
                    db = base.options(max_rows=c["max_rows"]) if "max_rows" in c else base
                    if "transaction" in c:
                        steps = [(x["query"], x.get("params", {})) for x in c["transaction"]]
                        if "error" in c:
                            self.fails(c["error"], db.transaction, steps)
                        else:
                            self.assertEqual(c["results"], [r.values for r in db.transaction(steps)])
                        continue
                    if "error" in c:
                        self.fails(c["error"], db.query, c["query"], c.get("params"))
                        continue
                    r = db.query(c["query"], c.get("params"))
                    self.assertEqual(c["rows"], r.values)
                    self.assertEqual(c.get("columns", r.columns), r.columns)
                    self.assertEqual(c.get("truncated", False), r.truncated)
                    for k, v in c.get("counts", {}).items():
                        self.assertEqual(v, r.counts[k])
                    if "edges_walked" in c:
                        self.assertEqual(c["edges_walked"], r.trace["edges_walked"])
                        self.assertIn("Expand", str(r.trace))
                    if db is not base:
                        db.close()

    def test_tokens_and_failures(self):
        with Server(HOPDB_TOKEN="w", HOPDB_READ_TOKEN="r") as s:
            db = hopdb.connect(s.url)
            self.fails("unauthorized", db.query, "RETURN 1")
            self.fails("read_only", db.options(token="r").query, "CREATE (:X)")
            w = db.options(token="w")
            self.assertEqual({"twice": 8}, w.query("RETURN $n * 2 AS twice", n=4).single())
            self.assertIsNone(w.options(traces=False).query("RETURN 1").trace)
            self.assertNotIn("'w'", repr(w))
            with self.assertRaises(ValueError):
                w.query("RETURN $x", x=float("nan"))
            s.stop()
            self.fails("connection", w.query, "RETURN 1")
            s.start(s.url.removeprefix("http://"))
            self.assertEqual({"x": 1}, w.query("RETURN 1 AS x").single())  # reconnects by itself
            for d in (db, w):
                d.close()

    def test_threads(self):
        with Server() as s, hopdb.connect(s.url) as db:
            db.query("CREATE (:Counter {n: 0})")
            with ThreadPoolExecutor(16) as pool:
                list(pool.map(lambda _: db.query("MATCH (c:Counter) SET c.n = c.n + 1"), range(300)))
            self.assertEqual({"n": 300}, db.query("MATCH (c:Counter) RETURN c.n AS n").single())


if __name__ == "__main__":
    unittest.main()
