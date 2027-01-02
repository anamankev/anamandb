# Clients

Small libraries over hopdb's HTTP API, with no runtime dependencies. All four run the 13 shared cases in `conformance.json` against the real server, plus tests of their own.

| Language | Folder | Needs | Test |
|---|---|---|---|
| Java | `java` | 21 | `mvn test` |
| TypeScript | `typescript` | Node 22 | `npx -p typescript tsc && node --test test.mjs` |
| Python | `python` | 3.10 | `python3 -m unittest discover -s tests` |
| Go | `go` | 1.25 | `go test -race ./...` |

Build the engine first with `cargo build --release`. Set `HOPDB_BIN` to test another binary.

`examples/` has the same program in each language. `examples/run.sh` runs them all. None of the clients are on Maven Central, npm or PyPI yet, so install them from these folders: `mvn install`, `npm install ./clients/typescript` after building it, `pip install ./clients/python`, or a `replace` line in `go.mod`.

## Breaking the server from Java

`hopdb.client.Torture` moves money between accounts from many clients at once and kills the server process in the middle. After every restart it checks that no confirmed transfer is missing or doubled, and that the total is unchanged.

```
cd clients/java && mvn -q test-compile
java -cp target/classes:target/test-classes hopdb.client.Torture 15 64 2500   # rounds, clients, milliseconds
```

Last run: 15 kills, 24,404 transfers confirmed, 2,976 balance checks, 0 problems. Breaking the transfer on purpose, so that it is no longer one transaction, makes it report hundreds.
