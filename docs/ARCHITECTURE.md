# How it works

```mermaid
flowchart TB
  Q[Query] --> P[parse.rs<br>Cypher]
  P --> L[plan.rs<br>start at the cheapest node]
  L --> X[exec.rs<br>run in batches, time each step]
  X --> R[Rows]
  X --> T[Trace]
  T --> A[Tuner in db.rs]
  A -->|adds or removes an index| G
  X <--> G[graph.rs<br>records, links, indexes]
  X <--> S[search.rs<br>keywords and vectors]
  G <--> K[kv.rs<br>ten ordered tables]
  S <--> K
  K <--> F[(one file, redb)]
```

## Reading

A query runs on the thread that asked for it and sees the database at one moment. It never waits for writes. The planner picks the start with the fewest expected rows. When several indexes could help, it counts the matches in each at run time and reads the smallest.

## Writing

All writes go through one thread. Everything that queued up during the last disk sync goes out together under the next one, so many clients share the cost of a sync. A statement that fails is rolled back without touching the others. A write is confirmed only after the sync.

## Tuning

1. Each trace says how many records a step read and how many it kept.
2. When the same wasteful scan shows up twice, hopdb times the query, builds the index, and times it again.
3. The index stays if that query got at least 1.5 times faster and none of up to 20 other recent queries slowed down. If not, it goes, and hopdb doesn't try it again.

It never touches indexes you made, stops at 32 of its own, and only follows queries from people who may write. `hopdb` tunes by itself, and `hopdb serve` does with `--auto-tune`. `/v1/tuned` lists every change with both times.

## The code

| File | What it does |
|---|---|
| `src/main.rs` | the command line |
| `src/server.rs`, `src/console.html` | HTTP API and console |
| `src/mcp.rs` | MCP for agents |
| `src/parse.rs`, `src/plan.rs`, `src/exec.rs` | from text to plan to rows |
| `src/db.rs` | transactions, the writer thread, traces and the tuner |
| `src/graph.rs`, `src/kv.rs` | records, links and indexes as rows in ten tables |
| `src/search.rs`, `src/algo.rs` | search, and PageRank, components and shortest paths |
| `src/fault.rs` | the disk that loses power, for tests and the website |
| `src/web.rs` | the engine as WebAssembly |

## Limits

- One machine and one writer. There is no replication.
- Automatic tuning only adds indexes. Each one makes writes a little slower, and building one pauses writes, about half a second for 300,000 records.
- Indexes speed up filters, but not sorting, `OR` or `max()`.
- A backup needs as much free disk as the copy.
- Vector indexes live in memory and are rebuilt at startup. Until that finishes, searches scan, which is slower but exact.
- PageRank and components load every relationship into memory.
- Storage is [redb](https://github.com/cberner/redb), a copy-on-write B-tree, so small commits cost more than in an append-only log.
