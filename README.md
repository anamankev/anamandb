# hopdb

[![test](https://github.com/anamankev/anamandb/actions/workflows/test.yml/badge.svg)](https://github.com/anamankev/anamandb/actions/workflows/test.yml)

**[Try it in your browser](https://anamankev.github.io/anamandb/)**. The page runs the whole engine.

The database that speeds itself up. It notices slow queries, builds the missing index, and keeps it only if the query got faster. Records, relationships, text and AI vectors live in one file, behind one binary.

Every query returns its rows and a real execution trace: time, rows and reads per operator, and the edges it walked.

![Console](docs/console.png)

## Try it

The downloads for Mac, Windows and Linux need nothing else: open `hopdb` and the console appears in your browser with sample data. `python3 dist/build.py` makes them, and the website offers them. Or build from source:

```
cargo build --release
./target/release/hopdb demo          # sample data in data.hop
./target/release/hopdb serve --auto-tune   # console on http://127.0.0.1:7979
```

```cypher
CALL hybrid.search('Passage', {text: 'crash recovery', vector: $v, k: 10}) YIELD node, score
MATCH (node)-[:ABOUT]->(t:Topic)<-[:ABOUT]-(other)
RETURN t.name, collect(DISTINCT other.body), max(score) AS best ORDER BY best DESC
```

## What it does

- **Cypher queries** with a planner that starts at the cheapest node. The supported subset is in [docs/QUERY.md](docs/QUERY.md).
- **Traces on every query**, failed and timed-out ones included, kept for the last 200 and served at `/v1/traces/ID`.
- **A tuner that measures.** It takes slow scans from the traces, builds the index, re-runs the query, and drops the index again unless that query got at least 1.5 times faster and no other recent query slowed down. With `serve --auto-tune` it does this in the background, once a slow scan has shown up twice. Read-only users can't trigger it. `/v1/tuned` lists what it did.
- **Backups while it runs:** `curl http://127.0.0.1:7979/v1/backup -o copy.hop` is a complete database from one moment. `hopdb backup COPY.hop` does it when no server is running.
- **Transactions and snapshots.** Statements are all or nothing, readers never block the writer, and a query sees one moment in time.
- **Search in the same query as relationships:** BM25 keywords, HNSW vectors, and both merged by rank.
- **Network analysis:** shortest path, PageRank, connected components.
- **Agents:** MCP over stdio (`hopdb mcp`) and at `/mcp`, both read-only unless you add `--allow-writes`. If hopdb is already running, `hopdb mcp --server 127.0.0.1:7979` connects through it.
- **Import that checks first:** `hopdb import FILE.jsonl` reads the whole file for mistakes before it loads anything. Add `--update` to load a newer version of the same data.

```json
{"mcpServers": {"hopdb": {"command": "/path/to/hopdb", "args": ["mcp", "--db", "/path/to/data.hop"]}}}
```

## Clients

Typed clients for Java, TypeScript, Python and Go are in [clients](clients/README.md).

```java
try (var db = Hopdb.connect("http://127.0.0.1:7979")) {
    for (Suggestion s : db.query(question, Map.of("id", 7)).as(Suggestion.class)) System.out.println(s);
}
```

## HTTP API

Send JSON with `Content-Type: application/json`.

| Call | Body or result |
|---|---|
| `POST /v1/query` | `{"query", "params", "trace", "timeout_ms", "max_rows"}` |
| `POST /v1/transaction` | `{"statements": [{"query", "params"}]}`, all or nothing |
| `GET /v1/traces`, `/v1/traces/ID` | recent traces |
| `GET /v1/advice`, `POST /v1/tune` | what is slow, and fixing it |
| `GET /v1/tuned` | what the tuner changed, newest first |
| `GET /v1/backup` | the whole database as one file, needs the writing token |
| `GET /v1/schema`, `/v1/health` | counts and indexes, liveness |

Without a token the server only listens on this machine. Set `HOPDB_TOKEN` (and optionally `HOPDB_READ_TOKEN`) and send `Authorization: Bearer ...` to open it up. There is no TLS, so put a proxy in front.

## Measured

50,000 nodes and 500,000 edges on a 4-core cloud VM (Xeon 2.3 GHz), medians, tracing on. SQLite 3.55 ran the same questions on the same data and gave the same answers. It was called through Python.

| | hopdb | SQLite |
|---|---|---|
| Point read by id | 5.1 us | **1.9 us** |
| 1 hop with names | 16 us | **6.6 us** |
| 2 hops, count paths | 46 us | **10.8 us** |
| 3 hops, distinct people | 0.42 ms | **0.24 ms** |
| 4 hops, distinct people | 4.2 ms | **3.0 ms** |
| Shortest path | 0.33 ms | not run |
| Durable writes, 1 client | 2,400/s | **13,600/s** |
| Durable writes, 64 clients | 11,000/s | not run |
| Nearest 10 of 20,000 vectors | 0.49 ms, 100% recall | not run |
| File size | 143 MB | **16 MB** |

SQLite is faster and smaller here. hopdb trades that for short relationship queries, built-in search and a trace with every answer. These are calls inside one program. Over HTTP, a point read takes about 0.14 ms in total.

Reproduce with `cargo run --release --example bench -- DIR` and `python3 bench/sqlite.py DIR`. The vectors are synthetic and clustered. Expect lower recall on harder data.

## Tested

`cargo test --release` covers:

- **Traversals** against brute force on 60 random graphs, in every direction.
- **Indexes** against full scans on 600 random filters.
- **Rollback:** 1,500 random writes, with every table checked against the others.
- **Power loss:** 344 simulated cuts that keep random and torn subsets of unsynced writes. The website's crash test runs the same code.
- **Crashes:** 30 rounds of `kill -9`.
- **Choosing between indexes:** thousands of random queries give the same answer with and without indexes.
- **Java against the server:** 64 clients moving money through repeated `kill -9`, checking every balance. See [clients](clients/README.md).
- **Automatic tuning:** a running server speeds up a repeated scan by itself, undoes an index that slows another query, keeps the ones you made, and doesn't retry a fix that didn't help.
- **Backups:** copies taken while money moves between accounts each check out, with the total unchanged.
- **Hostile queries:** ones that try to exhaust memory, stack or time, each answered with an error.
- **HTTP and MCP** rules, including hostile Host headers and form posts.

These run on Linux, Mac and Windows after every push, along with the four clients. `hopdb check` runs the same table-against-table check on your own file.

## Website

`site/` is a static page that runs the whole engine in the browser as WebAssembly.

```
rustup target add wasm32-wasip1
python3 site/build.py                # compiles the engine, puts docs/QUERY.md and clients/examples into the page
python3 -m http.server -d site 8000
```

Host the folder anywhere. The download buttons show when `downloads/` is there. Set `SOURCE` in `app.js` to your repository to show the GitHub button.

The look is described in [site/DESIGN.md](site/DESIGN.md). `site/publish.sh` puts it on GitHub Pages. `python3 site/deploy.py NAME` puts it on Vercel with the token in `VERCEL_TOKEN`.

`video/make.cjs` renders the 30 second film from the same engine: `python3 video/snippets/run.py && node video/make.cjs out.mp4`. It needs Playwright and ffmpeg.

## Review

[docs/REVIEW.md](docs/REVIEW.md) is a brief for an adversarial review after a change, for a person or a coding agent.

## Limits

- One machine and one writer. There is no replication.
- Automatic tuning only adds indexes. Each one makes writes a little slower, and building one pauses writes, about half a second for 300,000 records.
- Indexes speed up filters, but not sorting, `OR` or `max()`.
- A backup needs as much free disk as the copy.
- Vector indexes live in memory and are rebuilt at startup. Until that finishes, searches scan, which is slower but exact.
- PageRank and components load every relationship into memory.
- Storage is [redb](https://github.com/cberner/redb), a copy-on-write B-tree, so small commits cost more than in an append-only log.

## Licence

MIT, see [LICENSE](LICENSE). Made by Kelvin Godwin Anaman.
