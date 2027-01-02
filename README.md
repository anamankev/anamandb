<h1 align="center">hopdb</h1>
<p align="center"><b>The database that speeds itself up.</b><br>Records, relationships, text and AI vectors in one file.</p>
<p align="center">
<a href="https://github.com/anamankev/anamandb/actions/workflows/test.yml"><img alt="Tests" src="https://github.com/anamankev/anamandb/actions/workflows/test.yml/badge.svg"></a>
<a href="LICENSE"><img alt="MIT licence" src="https://img.shields.io/badge/licence-MIT-1259d3"></a>
<img alt="Mac, Windows and Linux" src="https://img.shields.io/badge/runs%20on-Mac%20%7C%20Windows%20%7C%20Linux-1259d3">
</p>
<p align="center">
<a href="https://anamankev.github.io/anamandb/"><b>Try it in your browser</b></a> &nbsp;·&nbsp;
<a href="https://anamankev.github.io/anamandb/#download">Download</a> &nbsp;·&nbsp;
<a href="docs/QUERY.md">Query guide</a> &nbsp;·&nbsp;
<a href="docs/ARCHITECTURE.md">How it works</a> &nbsp;·&nbsp;
<a href="CHANGELOG.md">Changes</a>
</p>

![A slow query takes 1.3 ms. hopdb adds the missing index, times it again, and the same query takes 150 µs](docs/demo.gif)

hopdb watches your queries. When one keeps scanning, it builds the missing index, times the query again, and keeps the index only if it helped. Every answer comes with a trace that shows where the time went.

## Start

[Download it](https://anamankev.github.io/anamandb/#download), unpack it and open `hopdb`. The console opens in your browser with sample data. Or build it with [Rust](https://rustup.rs):

```sh
git clone https://github.com/anamankev/anamandb && cd anamandb
cargo build --release
./target/release/hopdb
```

Ask who Edsger should follow:

```cypher
MATCH (a:Person {id: 7})-[:FOLLOWS]->(b)-[:FOLLOWS]->(c)
WHERE NOT (a)-[:FOLLOWS]->(c) AND c <> a
RETURN c.name, count(b) AS shared
ORDER BY shared DESC LIMIT 8
```

Or search by words and meaning, then follow relationships, in one query:

```cypher
CALL hybrid.search('Passage', {text: 'crash recovery', vector: $v, k: 10}) YIELD node, score
MATCH (node)-[:ABOUT]->(t:Topic)<-[:ABOUT]-(other)
RETURN t.name, collect(DISTINCT other.body), max(score) AS best ORDER BY best DESC
```

## What you get

| Feature | What it means |
|---|---|
| **Tuning that measures** | An index stays only if the query got at least 1.5 times faster and no other recent query slowed down. |
| **A trace with every answer** | Time, rows and reads for each step, and the links it followed. |
| **Search built in** | Keywords (BM25), vectors (HNSW), and both merged by rank. |
| **Safe writes** | All or nothing, synced to disk before they are confirmed. Readers never block the writer. |
| **Made for agents** | An MCP server that can only read unless you allow writes. |
| **One program, one file** | Backups while it runs, `hopdb check` to verify a file, and nothing else to install. |

## Use it from your code

Clients for [Java, TypeScript, Python and Go](clients/README.md), with no dependencies.

```python
db = hopdb.connect("http://127.0.0.1:7979")
for p in db.query("MATCH (p:Person) WHERE p.age > $age RETURN p.name AS name", age=30):
    print(p["name"])
```

```java
try (var db = Hopdb.connect("http://127.0.0.1:7979")) {
    var people = db.query(question, Map.of("id", 7)).as(Suggestion.class);
    people.forEach(System.out::println);
}
```

Anything else can use the [HTTP API](docs/HTTP.md). To connect an AI agent:

```json
{"mcpServers": {"hopdb": {"command": "/path/to/hopdb", "args": ["mcp", "--db", "/path/to/data.hop"]}}}
```

## When to pick something else

hopdb is young, and runs on one machine with one writer. SQLite is [faster and smaller](docs/BENCHMARKS.md) for plain tables. Pick hopdb when your data is about connections, when you want search in the same query, or when you don't want to tune indexes yourself. The [known limits](docs/ARCHITECTURE.md#limits) are written down.

## Tested to break

30 rounds of `kill -9`, 344 simulated power cuts with torn writes, and thousands of random queries compared with and without indexes. The suite runs on Linux, Mac and Windows after every push. [What the tests cover](docs/TESTING.md).

## More

[Query guide](docs/QUERY.md) · [HTTP API](docs/HTTP.md) · [How it works](docs/ARCHITECTURE.md) · [Benchmarks](docs/BENCHMARKS.md) · [Testing](docs/TESTING.md) · [Contributing](CONTRIBUTING.md) · [Security](SECURITY.md)

Made by [Kelvin Godwin Anaman](https://github.com/anamankev). [MIT licence](LICENSE).
