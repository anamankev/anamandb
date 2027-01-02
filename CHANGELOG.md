# Changes

## 0.2.0

**Fixed**
- A query could become far slower after automatic tuning added a second index. hopdb now counts the matches in each index and reads the smallest one.
- The tuner checks your other recent queries too, and undoes an index that slows one of them. It no longer removes or blocks an index you create yourself.
- Read-only users could make the tuner add indexes.
- `avg` and `sum` of large whole numbers.
- Many heavy queries at once could use up memory or hold up small ones.
- A write that had waited past its time limit was reported as failed but still carried out.

**New**
- A new console that works with any database.
- `hopdb mcp --server ADDRESS` connects an agent to a hopdb that is already running.
- `hopdb import --update`. Every import is checked completely before anything is loaded.
- `hopdb --version`, and clearer messages for mistyped commands, missing files, files in use and ports in use.

**Changed**
- Agents can only read over HTTP too, unless the server runs with `--allow-writes`.

## 0.1.0

First version.
