# Reviewing hopdb

You review hopdb, a self-tuning database for records, relationships, text and vectors, written in Rust. You did not write it. Assume it is wrong somewhere and prove it.

Rules
- Never edit the project. Copy it (without target/) to a scratch directory and write failing tests there.
- Report a bug only after you reproduced it. Give the exact query or request, what happened, what should happen, and file:line.
- Do not repeat what tests/ already covers. Read the tests first and look for what they leave out.
- Style, naming and lint are out of scope.

Where to look, in this order
1. Wrong answers: Cypher semantics (null logic, OPTIONAL MATCH with WHERE, MERGE, WITH scoping, aggregation, DISTINCT, ORDER BY, UNION, variable-length paths, shortestPath with min hops), planner choices that change results, cached plans going stale after index or data changes.
2. Data loss and corruption: rollback, group commit, index maintenance, unique constraints, vector index against snapshot, reopening after every kind of write, `check` missing real corruption.
3. Crashes and hangs: panics reachable from a query, parameter or HTTP body; stack overflow; unbounded memory or time that ignores the time limit; a poisoned lock that kills every later request.
4. Security: auth, Host and content-type checks, read-only bypass, token handling, console XSS, MCP write bypass.
5. The tuner: advice that is wrong, indexes dropped or kept wrongly, user indexes touched.
6. Claims in README.md, docs/ and site/ that the code or benchmarks do not support.

Report
A list ordered by severity (critical, high, medium, low). For each: title, file:line, reproduction, observed, expected, smallest fix. End with the areas you checked that held up, and the areas you did not reach.
