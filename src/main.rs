#![cfg(not(target_family = "wasm"))]
use hopdb::{db::params, mcp, server, Db, Opts};
use serde_json::{json, Value as J};
use std::collections::BTreeMap;
use std::io::BufRead;
use std::sync::Arc;

const HELP: &str = "hopdb: a database that speeds itself up. Records, relationships, text and vectors in one file.

  hopdb                                                start with sample data and open the console
  hopdb serve  [--db FILE] [--listen 127.0.0.1:7979] [--auto-tune]
                                                       console, HTTP API and MCP
  hopdb query  [--db FILE] QUERY [PARAMS_JSON]         rows as JSON lines, trace on stderr
  hopdb shell  [--db FILE]                             one query per line
  hopdb mcp    [--db FILE] [--allow-writes]            MCP over stdio, read-only by default
  hopdb import [--db FILE] FILE.jsonl                  bulk load nodes and edges
  hopdb backup [--db FILE] COPY.hop                    copy the database (while serving: GET /v1/backup)
  hopdb check  [--db FILE]                             verify every table against the others
  hopdb demo   [--db FILE]                             load some sample data

  FILE defaults to data.hop. Plain hopdb keeps its file in the hopdb folder of your home folder;
  hopdb start --no-browser does the same without opening a window. serve reads HOPDB_TOKEN and HOPDB_READ_TOKEN.";

type Any = Box<dyn std::error::Error>;

fn main() {
    if let Err(e) = run() {
        eprintln!("hopdb: {e}");
        if std::env::args().len() < 2 && cfg!(windows) {
            // opened with a double click: the window would close before anyone could read this
            eprintln!("Press Enter to close.");
            let _ = std::io::stdin().read_line(&mut String::new());
        }
        std::process::exit(1);
    }
}

fn run() -> Result<(), Any> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut flag = |n: &str, d: &str| -> Result<String, Any> {
        Ok(match args.iter().position(|a| a == n) {
            Some(i) if i + 1 < args.len() => {
                args.remove(i);
                args.remove(i)
            }
            Some(_) => return Err(format!("{n} needs a value").into()),
            None => d.into(),
        })
    };
    let (path, listen) = (flag("--db", "data.hop")?, flag("--listen", "127.0.0.1:7979")?);
    let writes = args.iter().position(|a| a == "--allow-writes").map(|i| args.remove(i)).is_some();
    let auto_tune = args.iter().position(|a| a == "--auto-tune").map(|i| args.remove(i)).is_some();
    let arg = |i: usize| args.get(i).ok_or("missing argument: see hopdb --help");
    let open = || Db::open(&path).map_err(|e| format!("can't open {path}: {}", e.msg));
    match args.first().map(String::as_str) {
        None => start(listen, true),
        Some("start") => start(listen, !args.iter().any(|a| a == "--no-browser")),
        Some("serve") => {
            let env = |k| std::env::var(k).ok().filter(|t: &String| !t.is_empty());
            server::serve(Arc::new(open()?), server::Config { listen, token: env("HOPDB_TOKEN"), read_token: env("HOPDB_READ_TOKEN"), auto_tune, dir: std::path::Path::new(&path).parent().map(Into::into).unwrap_or_default() })
        }
        Some("query") => {
            let p: J = args.get(2).map_or(Ok(J::Null), |p| serde_json::from_str(p))?;
            show(&open()?, arg(1)?, p)
        }
        Some("shell") => {
            let db = open()?;
            for l in std::io::stdin().lock().lines() {
                let l = l?;
                if l.trim().is_empty() {
                    continue;
                }
                if let Err(e) = show(&db, &l, J::Null) {
                    eprintln!("{e}");
                }
            }
            Ok(())
        }
        Some("mcp") => Ok(mcp::stdio(&open()?, writes)?),
        Some("import") => import(&open()?, arg(1)?),
        Some("check") => {
            let bad = open()?.check()?;
            bad.iter().for_each(|b| println!("{b}"));
            if bad.is_empty() { println!("ok"); Ok(()) } else { Err(format!("{} problems", bad.len()).into()) }
        }
        Some("backup") => {
            let to = std::path::Path::new(arg(1)?);
            let rows = open()?.backup(to)?;
            println!("copied {rows} rows, {} KB", std::fs::metadata(to)?.len() / 1000);
            Ok(())
        }
        Some("demo") => {
            let db = open()?;
            hopdb::demo::load(&db)?;
            println!("{}", db.schema()?);
            Ok(())
        }
        _ => {
            println!("{HELP}");
            Ok(())
        }
    }
}

/// What a double click does: one database in the home folder, sample data the first time, console in the browser.
fn start(listen: String, browser: bool) -> Result<(), Any> {
    use std::io::{Read, Write};
    let url = format!("http://{listen}");
    let show = move |url: &str| {
        let (cmd, args): (&str, &[&str]) = if cfg!(windows) { ("rundll32", &["url.dll,FileProtocolHandler"]) } else if cfg!(target_os = "macos") { ("open", &[]) } else { ("xdg-open", &[]) };
        let quiet = std::process::Stdio::null;
        if browser && std::process::Command::new(cmd).args(args).arg(url).stdout(quiet()).stderr(quiet()).spawn().is_err() {
            println!("hopdb: open {url} in your browser");
        }
    };
    // opened a second time: show the one that is running
    let running = || -> std::io::Result<bool> {
        let mut s = std::net::TcpStream::connect(&listen)?;
        s.set_read_timeout(Some(std::time::Duration::from_secs(2)))?;
        write!(s, "GET /v1/health HTTP/1.1\r\nHost: {listen}\r\nConnection: close\r\n\r\n")?;
        let mut r = String::new();
        s.read_to_string(&mut r)?;
        Ok(r.contains("\"ok\":true") && r.contains("\"version\""))
    };
    if running().unwrap_or(false) {
        println!("hopdb: already running on {url}");
        show(&url);
        return Ok(());
    }
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).ok_or("can't find your home folder: use hopdb serve --db FILE")?;
    let dir = std::path::Path::new(&home).join("hopdb");
    std::fs::create_dir_all(&dir)?;
    let file = dir.join("data.hop");
    let fresh = !file.exists();
    let db = Db::open(file.to_str().ok_or("the home folder's name isn't valid text")?).map_err(|e| format!("can't open {}: {}", file.display(), e.msg))?;
    if fresh {
        hopdb::demo::load(&db)?;
    }
    println!("hopdb: your data is in {}. Close this window or press Ctrl C to stop.", file.display());
    std::thread::spawn(move || {
        for _ in 0..50 {
            std::thread::sleep(std::time::Duration::from_millis(100));
            if std::net::TcpStream::connect(url.trim_start_matches("http://")).is_ok() {
                return show(&url);
            }
        }
    });
    server::serve(Arc::new(db), server::Config { listen, token: None, read_token: None, auto_tune: true, dir })
}

fn show(db: &Db, q: &str, p: J) -> Result<(), Any> {
    let r = db.query(q, p)?;
    for row in &r.rows {
        let m: serde_json::Map<String, J> = r.columns.iter().cloned().zip(row.iter().cloned()).collect();
        println!("{}", J::Object(m));
    }
    eprint!("{}", r.trace.text());
    Ok(())
}

fn tick(s: &str) -> String {
    format!("`{}`", s.replace('`', ""))
}

/// Lines are {"label": "User", "props": {..}} or
/// {"type": "FOLLOWS", "from": ["User", "id", 1], "to": ["User", "id", 2], "props": {..}}.
/// Nodes must come before the edges that use them.
fn import(db: &Db, file: &str) -> Result<(), Any> {
    let t = std::time::Instant::now();
    let mut groups: BTreeMap<String, Vec<J>> = BTreeMap::new();
    let (mut nodes, mut edges, mut lines) = (0, 0, 0u64);
    let mut flush = |g: &mut BTreeMap<String, Vec<J>>| -> Result<(), Any> {
        for (q, rows) in std::mem::take(g) {
            let want = rows.len() as u64;
            let r = db.run(&q, params(&json!({ "rows": rows }))?, &Opts { timeout: std::time::Duration::from_secs(600), ..Default::default() })?;
            nodes += r.counts.nodes_created;
            edges += r.counts.edges_created;
            if r.counts.nodes_created + r.counts.edges_created < want {
                eprintln!("warning: {} edges skipped because an end wasn't found", want - r.counts.edges_created);
            }
        }
        Ok(())
    };
    let mut keys = std::collections::HashSet::new();
    let mut was_edge = false;
    for l in std::io::BufReader::new(std::fs::File::open(file)?).lines() {
        let l = l?;
        lines += 1;
        if l.trim().is_empty() {
            continue;
        }
        let j: J = serde_json::from_str(&l).map_err(|e| format!("line {lines}: {e}"))?;
        let bad = || format!("line {lines}: expected a node with a label, or an edge with type, from and to");
        let props = if j["props"].is_object() { j["props"].clone() } else { json!({}) };
        let edge = j["type"].is_string();
        if edge != was_edge {
            flush(&mut groups)?;
            was_edge = edge;
        }
        let (q, row) = if edge {
            let end = |k: &str| -> Option<(String, String, J)> { Some((tick(j[k][0].as_str()?), tick(j[k][1].as_str()?), j[k][2].clone())) };
            let (Some(a), Some(b)) = (end("from"), end("to")) else { return Err(bad().into()) };
            for (l, k, _) in [&a, &b] {
                if keys.insert((l.clone(), k.clone())) {
                    db.query(&format!("CREATE INDEX IF NOT EXISTS FOR (n:{l}) ON (n.{k})"), J::Null)?;
                }
            }
            (format!("UNWIND $rows AS r MATCH (a:{} {{{}: r.a}}), (b:{} {{{}: r.b}}) CREATE (a)-[e:{}]->(b) SET e = r.p", a.0, a.1, b.0, b.1, tick(j["type"].as_str().unwrap())),
             json!({"a": a.2, "b": b.2, "p": props}))
        } else {
            (format!("UNWIND $rows AS r CREATE (n:{}) SET n = r", tick(j["label"].as_str().ok_or_else(bad)?)), props)
        };
        let g = groups.entry(q).or_default();
        g.push(row);
        if g.len() >= 20_000 {
            flush(&mut groups)?;
        }
    }
    flush(&mut groups)?;
    println!("{nodes} nodes and {edges} edges in {:.1} s", t.elapsed().as_secs_f64());
    Ok(())
}
