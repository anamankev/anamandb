//! Model Context Protocol. One handler serves both stdio (`hopdb mcp`) and HTTP (`POST /mcp`).
use crate::db::params;
use crate::{Db, Opts};
use serde_json::{json, Value as J};

const VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
const CAP: usize = 64 * 1024;

fn tools(write: bool) -> J {
    let none = json!({"type": "object", "properties": {}});
    let mut t = vec![
        json!({"name": "query", "annotations": {"readOnlyHint": !write},
            "description": "Run a Cypher query and get its rows and execution trace (time, rows and reads per operator, plus advice). Pass values as params, never by pasting them into the text. Search with CALL vector.search('Label','prop',$vector,k), CALL text.search('Label','prop','words',k) or CALL hybrid.search('Label',{text:..,vector:..,k:..}), each YIELD node, score, and keep matching from node in the same query.",
            "inputSchema": {"type": "object", "properties": {"query": {"type": "string"}, "params": {"type": "object"}, "limit": {"type": "integer", "description": "rows to return at most, 100 by default"}}, "required": ["query"]}}),
        json!({"name": "schema", "description": "Labels, relationship types, counts and indexes. Call this first.", "annotations": {"readOnlyHint": true}, "inputSchema": none}),
        json!({"name": "advice", "description": "What recent traces say is slow and the statement that fixes it.", "annotations": {"readOnlyHint": true}, "inputSchema": none}),
    ];
    if write {
        t.push(json!({"name": "tune", "description": "Build the suggested indexes, re-run the queries that prompted them, and keep only the ones that made things at least 1.5 times faster. Returns before and after times.", "inputSchema": none}));
    }
    json!(t)
}

type Stop<'a> = Option<&'a std::sync::Arc<std::sync::atomic::AtomicBool>>;

fn call(db: &Db, name: &str, a: &J, write: bool, stop: Stop) -> Result<String, String> {
    let opts = Opts {
        read_only: !write,
        cancel: stop.cloned(),
        max_rows: a["limit"].as_u64().unwrap_or(100).clamp(1, 10_000) as usize,
        ..Default::default()
    };
    let e = |e: crate::Error| e.to_string();
    Ok(match name {
        "query" => {
            let r = db
                .run(a["query"].as_str().ok_or("query must be a string")?, params(&a["params"]).map_err(e)?, &opts)
                .map_err(e)?;
            let mut s = json!(r.columns).to_string() + "\n";
            let mut shown = 0;
            for row in &r.rows {
                let l = json!(row).to_string();
                if s.len() + l.len() > CAP {
                    break;
                }
                s += &l;
                s.push('\n');
                shown += 1;
            }
            if shown < r.rows.len() || r.truncated {
                s += &format!("(cut after {shown} rows: add a LIMIT or aggregate)\n");
            }
            s + "\ntrace: " + &r.trace.text()
        }
        "schema" => db.schema().map_err(e)?.to_string(),
        "advice" => json!(db.advice()).to_string(),
        "tune" if write => json!(db.tune(&opts).map_err(e)?).to_string(),
        _ => return Err(format!("unknown tool {name}")),
    })
}

/// Answer one JSON-RPC message. Notifications get no answer.
pub fn handle(db: &Db, m: &J, write: bool, stop: Stop) -> Option<J> {
    let id = m.get("id").filter(|i| !i.is_null())?.clone();
    let ok = |r: J| Some(json!({"jsonrpc": "2.0", "id": id, "result": r}));
    let fail = |c: i32, t: String| Some(json!({"jsonrpc": "2.0", "id": id, "error": {"code": c, "message": t}}));
    let p = &m["params"];
    match m["method"].as_str() {
        Some("initialize") => {
            let v = p["protocolVersion"].as_str().filter(|v| VERSIONS.contains(v)).unwrap_or(VERSIONS[0]);
            ok(
                json!({"protocolVersion": v, "capabilities": {"tools": {}}, "serverInfo": {"name": "hopdb", "version": env!("CARGO_PKG_VERSION")},
                "instructions": "A database of records and the relationships between them, with vector and keyword search, queried in Cypher. Call schema first, then query. Every answer includes a trace: if it carries advice, act on it."}),
            )
        }
        Some("ping") => ok(json!({})),
        Some("tools/list") => ok(json!({"tools": tools(write)})),
        Some("tools/call") => {
            let (text, bad) = match call(db, p["name"].as_str().unwrap_or(""), &p["arguments"], write, stop) {
                Ok(t) => (t, false),
                Err(t) => (t, true),
            };
            ok(json!({"content": [{"type": "text", "text": text}], "isError": bad}))
        }
        Some(x) => fail(-32601, format!("unknown method {x}")),
        None => fail(-32600, "not a request".into()),
    }
}

pub fn stdio(db: &Db, write: bool) -> std::io::Result<()> {
    use std::io::{BufRead, Write};
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let r = match serde_json::from_str::<J>(&line) {
            Ok(m) => handle(db, &m, write, None),
            Err(e) => Some(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": e.to_string()}})),
        };
        if let Some(r) = r {
            writeln!(out, "{r}")?;
            out.flush()?;
        }
    }
    Ok(())
}

/// Passes messages on to a server that has the database open already, since only one program can.
pub fn relay(server: &str, token: Option<&str>) -> std::io::Result<()> {
    use std::io::{BufRead, Error, Read, Write};
    let server = server.trim_start_matches("http://").trim_end_matches('/');
    let ask = |line: &str| -> std::io::Result<String> {
        let mut s = std::net::TcpStream::connect(server)?;
        let auth = token.map_or(String::new(), |t| format!("Authorization: Bearer {t}\r\n"));
        write!(s, "POST /mcp HTTP/1.0\r\nHost: {server}\r\n{auth}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{line}", line.len())?;
        let mut r = String::new();
        s.read_to_string(&mut r)?;
        let (head, body) = r.split_once("\r\n\r\n").ok_or_else(|| Error::other("the server sent no answer"))?;
        match head.split(' ').nth(1) {
            Some("200" | "202") => Ok(body.into()),
            _ => Err(Error::other(format!("the server said: {body}"))),
        }
    };
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let answer = ask(&line).unwrap_or_else(|e| {
            let id = serde_json::from_str::<J>(&line).map_or(J::Null, |m| m["id"].clone());
            if id.is_null() { String::new() } else { json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": format!("hopdb at {server}: {e}")}}).to_string() }
        });
        if !answer.is_empty() {
            writeln!(out, "{answer}")?;
            out.flush()?;
        }
    }
    Ok(())
}
