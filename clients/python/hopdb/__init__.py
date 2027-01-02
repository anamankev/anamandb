"""Client for hopdb. Needs only the standard library.

    import hopdb

    db = hopdb.connect("http://127.0.0.1:7979")
    friends = db.query("MATCH (a:Person {id: $id})-[:FOLLOWS]->(b) RETURN b.name AS name", id=7)
    for row in friends:
        print(row["name"])
    print(friends.trace)
"""

from __future__ import annotations

import http.client
import json
import threading
from dataclasses import dataclass, field, replace
from typing import Any, Iterator, Mapping, Sequence
from urllib.parse import urlsplit

__all__ = ["Database", "HopdbError", "Result", "Trace", "connect"]


class HopdbError(Exception):
    """`code` is query, conflict, timeout, too_large, read_only, storage, unauthorized or connection.

    After `connection` a write may or may not have happened.
    """

    def __init__(self, code: str, message: str):
        super().__init__(message)
        self.code = code


class Trace(dict):
    """What the database did. Print it for a summary, or read it as a dict."""

    def __str__(self) -> str:
        lines = [f"{self['total_us']:.1f} us, {self['edges_walked']} links walked"]
        for s in self["ops"]:
            lines.append(f"{s['us']:>10.1f} us {s['rows_out']:>8} rows {sum(s['reads'].values()):>8} reads  {'  ' * s['depth']}{s['op']} {s['detail']}")
        return "\n".join(lines)


@dataclass(frozen=True)
class Result:
    columns: list[str]
    values: list[list[Any]]
    truncated: bool
    counts: dict[str, int]
    trace: Trace | None = field(repr=False)

    @property
    def rows(self) -> list[dict[str, Any]]:
        return [dict(zip(self.columns, v)) for v in self.values]

    def __iter__(self) -> Iterator[dict[str, Any]]:
        return iter(self.rows)

    def __len__(self) -> int:
        return len(self.values)

    def single(self) -> dict[str, Any]:
        if len(self.values) != 1:
            raise ValueError(f"expected one row, got {len(self.values)}")
        return self.rows[0]


def _result(j: dict[str, Any]) -> Result:
    return Result(j["columns"], j["rows"], j["truncated"], j["counts"], Trace(j["trace"]) if "trace" in j else None)


def _plain(v: Any) -> Any:
    """NumPy arrays and numbers, without needing NumPy."""
    if hasattr(v, "tolist"):
        return v.tolist()
    raise TypeError(f"can't send a {type(v).__name__} as a parameter")


class _Local(threading.local):
    """One connection per thread."""

    c: http.client.HTTPConnection | None = None


class _Http(http.client.HTTPConnection):
    """Closes its socket when the thread that owned it ends."""

    def __del__(self) -> None:
        self.close()


class _Https(http.client.HTTPSConnection):
    def __del__(self) -> None:
        self.close()


@dataclass(frozen=True)
class Database:
    """Share one between threads: each keeps its own connection."""

    url: str
    token: str | None = field(default=None, repr=False)
    timeout: float = 30.0
    max_rows: int = 10_000
    traces: bool = True
    _local: _Local = field(default_factory=_Local, repr=False, compare=False)

    def options(self, **changes: Any) -> Database:
        """A copy with `token`, `timeout`, `max_rows` or `traces` changed."""
        return replace(self, _local=_Local(), **changes)

    def query(self, query: str, params: Mapping[str, Any] | None = None, /, **more: Any) -> Result:
        """Runs one statement. Parameters go in a dict, as keywords, or both."""
        return _result(self._send("/v1/query", {"query": query, "params": {**(params or {}), **more}}))

    def transaction(self, statements: Sequence[str | tuple[str, Mapping[str, Any]]]) -> list[Result]:
        """Runs all statements or none of them. Later statements see what earlier ones wrote."""
        s = [{"query": x, "params": {}} if isinstance(x, str) else {"query": x[0], "params": x[1]} for x in statements]
        return [_result(r) for r in self._send("/v1/transaction", {"statements": s})["results"]]

    def schema(self) -> dict[str, Any]:
        """Counts, labels, relationship types and indexes."""
        return self._send("/v1/schema", None)

    def tune(self) -> list[dict[str, Any]]:
        """Builds indexes for slow queries seen so far, keeping those that help."""
        return self._send("/v1/tune", {})["changes"]

    def close(self) -> None:
        """Closes this thread's connection."""
        if self._local.c is not None:
            self._local.c.close()
            self._local.c = None

    def __enter__(self) -> Database:
        return self

    def __exit__(self, *_: object) -> None:
        self.close()

    def _connection(self) -> http.client.HTTPConnection:
        c = self._local.c
        if c is not None:
            # A readable idle connection was closed by the server. Finding out before sending means
            # a write never has to be sent twice.
            if c.sock is not None and not _closed(c.sock):
                return c
            c.close()
        u = urlsplit(self.url)
        if u.scheme not in ("http", "https") or not u.hostname:
            raise ValueError(f"expected an http:// or https:// address, got {self.url!r}")
        kind = _Https if u.scheme == "https" else _Http
        self._local.c = kind(u.hostname, u.port, timeout=self.timeout + 10)
        return self._local.c

    def _send(self, path: str, body: dict[str, Any] | None) -> dict[str, Any]:
        headers = {"Authorization": f"Bearer {self.token}"} if self.token else {}
        data = None
        if body is not None:
            headers["Content-Type"] = "application/json"
            body = {"timeout_ms": int(self.timeout * 1000), "max_rows": self.max_rows, "trace": self.traces, **body}
            data = json.dumps(body, allow_nan=False, default=_plain).encode()
        c = self._connection()
        try:
            c.request("POST" if body is not None else "GET", urlsplit(self.url).path.rstrip("/") + path, data, headers)
            r = c.getresponse()
            status, text = r.status, r.read()
        except (OSError, http.client.HTTPException) as e:
            self.close()
            raise HopdbError("connection", f"no answer from {self.url}: {e!r}") from e
        try:
            j = json.loads(text)
        except ValueError as e:
            raise HopdbError("connection", f"{self.url} answered {status} without JSON: is this a hopdb server?") from e
        if status != 200:
            e = j.get("error", {}) if isinstance(j, dict) else {}
            raise HopdbError(e.get("code", "connection"), e.get("message", f"{self.url} answered {status}"))
        return j


def _closed(sock: Any) -> bool:
    import select

    return bool(select.select([sock], [], [], 0)[0])


def connect(url: str = "http://127.0.0.1:7979", token: str | None = None, *, timeout: float = 30.0, max_rows: int = 10_000) -> Database:
    """Opens no connection yet: the first query does."""
    return Database(url, token, timeout, max_rows)
