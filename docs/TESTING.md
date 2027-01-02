# Testing

`cargo test --release` covers:

- **Traversals** against brute force on 60 random graphs, in every direction.
- **Indexes** against full scans on 600 random filters.
- **Rollback:** 1,500 random writes, with every table checked against the others.
- **Power loss:** 344 simulated cuts that keep random and torn subsets of unsynced writes. The website's crash test runs the same code.
- **Crashes:** 30 rounds of `kill -9`.
- **Choosing between indexes:** thousands of random queries give the same answer with and without indexes.
- **Java against the server:** 64 clients moving money through repeated `kill -9`, checking every balance. See [clients](../clients/README.md).
- **Automatic tuning:** a running server speeds up a repeated scan by itself, undoes an index that slows another query, keeps the ones you made, and doesn't retry a fix that didn't help.
- **Backups:** copies taken while money moves between accounts each check out, with the total unchanged.
- **Hostile queries:** ones that try to exhaust memory, stack or time, each answered with an error.
- **HTTP and MCP** rules, including hostile Host headers and form posts.

These run on Linux, Mac and Windows after every push, along with the four clients. `hopdb check` runs the same table-against-table check on your own file.
