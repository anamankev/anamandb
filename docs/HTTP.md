# HTTP API

`hopdb serve` listens on `127.0.0.1:7979`. Send JSON with `Content-Type: application/json`.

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

```sh
curl -s http://127.0.0.1:7979/v1/query -H 'Content-Type: application/json' \
  -d '{"query": "MATCH (p:Person {id: $id}) RETURN p.name", "params": {"id": 7}}'
```

Errors come back as `{"error": {"code", "message"}}`. The codes are:

| Code | Status | Meaning |
|---|---|---|
| `query` | 400 | the query is wrong, or hopdb doesn't support it |
| `read_only` | 403 | a write with the reading token |
| `not_found` | 404 | no such trace |
| `timeout` | 408 | it ran past its time limit. A write that timed out was not carried out |
| `conflict` | 409 | it breaks a unique index, or deletes a node that still has links |
| `too_large` | 413 | too many rows or too much memory |
| `storage` | 500 | the disk or the file |
| `busy` | 503 | too many requests right now: try again |

## Agents

MCP is at `POST /mcp`. It can only read unless the server runs with `--allow-writes`. An agent that wants a command instead of an address can use `hopdb mcp --server 127.0.0.1:7979`.

## Backups

`curl http://127.0.0.1:7979/v1/backup -o copy.hop` copies a complete database from one moment while it runs. When no server is running, use `hopdb backup COPY.hop`.
