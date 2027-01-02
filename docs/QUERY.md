# Query language

A subset of Cypher. Pass values as `$params`.

**Read:** `MATCH`, `OPTIONAL MATCH`, `WHERE`, `WITH`, `UNWIND`, `RETURN`, `DISTINCT`, `ORDER BY`, `SKIP`, `LIMIT`, `UNION`, `UNION ALL`, `EXPLAIN`
**Write:** `CREATE`, `MERGE` with `ON CREATE SET` and `ON MATCH SET`, `SET`, `REMOVE`, `DELETE`, `DETACH DELETE`

## Patterns

```cypher
(a:Person {id: 7})-[r:FOLLOWS|KNOWS]->(b)       // also <-[..]- and -[..]- for either way
(a)-[:FOLLOWS*1..3]->(b)         // 1 to 3 hops, no edge used twice
p = shortestPath((a)-[:FOLLOWS*..8]->(b))       // a and b must be found by an earlier pattern; the minimum is 0 or 1
WHERE NOT (a)-[:FOLLOWS]->(c)
WHERE EXISTS { (a)-[:FOLLOWS]->(x) WHERE x.age > 30 }
```

When only distinct ends matter (`RETURN DISTINCT b` or `count(DISTINCT b)`), variable-length patterns run breadth first and show as `ReachExpand` in the trace.

## Indexes

```cypher
CREATE INDEX FOR (n:Person) ON (n.age)           // =, IN, <, >, STARTS WITH
CREATE UNIQUE INDEX FOR (n:Person) ON (n.id)
CREATE TEXT INDEX FOR (n:Passage) ON (n.body)
CREATE VECTOR INDEX FOR (n:Passage) ON (n.emb) DIM 384
DROP INDEX FOR (n:Person) ON (n.age)             // also DROP TEXT INDEX and DROP VECTOR INDEX
SHOW INDEXES
```

`IF NOT EXISTS` after `INDEX` makes it fine to run twice. A unique index takes the place of a plain one on the same property. When several indexes could answer a query, each run reads the one with the fewest matches, shown as `IndexPick` in the trace. Indexes speed up filters joined by `AND`. Sorting, `OR` and `max()` still read every row that matches.

## Procedures

| Call | Yields |
|---|---|
| `vector.search('Label', 'prop', $vector, k)` | node, score (cosine) |
| `text.search('Label', 'prop', 'words', k)` | node, score (BM25) |
| `hybrid.search('Label', {text, vector, k})` | node, score, vector_rank, text_rank |
| `algo.pagerank({label, type, damping, iterations})` | node, score |
| `algo.components({label, type})` | node, component |
| `db.labels()` | label, count |
| `db.types()` | type, count |

## Expressions

Operators: `+ - * / % ^`, comparisons, `AND OR XOR NOT`, `IN`, `STARTS WITH`, `ENDS WITH`, `CONTAINS`, `IS NULL`, `CASE`, `[x IN list WHERE .. | ..]`, `any all none single`, `list[0]`, `list[1..3]`.

Aggregates: `count sum avg min max collect stdev`, each with `DISTINCT`.

Functions: `id labels type startNode endNode properties keys degree size length nodes relationships head last tail reverse range toInteger toFloat toBoolean toString toLower toUpper trim split replace substring abs ceil floor round sqrt log exp sign timestamp similarity coalesce`.

## Not supported

`FOREACH`, `LOAD CSV`, `CALL { .. }` subqueries, `COUNT { .. }`, pattern comprehensions, `reduce`, map projections, regular expressions (`=~`), dates and points, several databases, and users or roles. Store times as numbers, such as `timestamp()`. Each of these gives an error, never a wrong answer.

## Import

`hopdb import FILE.jsonl` reads one object per line, nodes before the edges that use them:

```json
{"label": "Person", "props": {"id": 1, "name": "Ada"}}
{"type": "FOLLOWS", "from": ["Person", "id", 1], "to": ["Person", "id", 2], "props": {"since": 2020}}
```

All of the file is checked before anything is loaded. `--update` changes nodes and links that are there already instead of adding them again. It needs a unique index on each label, so it can tell which node is which.
