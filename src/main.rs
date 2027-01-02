#![cfg(not(target_family = "wasm"))]
use hopdb::{db::params, mcp, server, Db, Opts};
use serde_json::{json, Value as J};
use std::collections::BTreeMap;
use std::io::BufRead;
use std::sync::Arc;

const HELP: &str = "hopdb: a database that speeds itself up. Records, relationships, text and vectors in one file.

  hopdb                                                start with sample data and open the console
  hopdb serve  [--db FILE] [--listen 127.0.0.1:7979] [--auto-tune] [--allow-writes]
                                                       console, HTTP API and MCP (agents may only read
                                                       unless writes are allowed)
  hopdb query  [--db FILE] QUERY [PARAMS_JSON]         rows as JSON lines, trace on stderr
  hopdb shell  [--db FILE]                             one query per line
  hopdb mcp    [--db FILE] [--allow-writes]            MCP over stdio, read-only by default
  hopdb mcp    --server 127.0.0.1:7979                 the same, through a server that is running
  hopdb import [--db FILE] [--update] FILE.jsonl       bulk load nodes and edges. --update changes what is
                                                       there already instead of adding it again
  hopdb backup [--db FILE] COPY.hop                    copy the database (while serving: GET /v1/backup)
  hopdb check  [--db FILE]                             verify every table against the others
  hopdb demo   [--db FILE]                             load some sample data
  hopdb --version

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
    let (path, listen, server) =
        (flag("--db", "data.hop")?, flag("--listen", "127.0.0.1:7979")?, flag("--server", "")?);
    let writes = args.iter().position(|a| a == "--allow-writes").map(|i| args.remove(i)).is_some();
    let auto_tune = args.iter().position(|a| a == "--auto-tune").map(|i| args.remove(i)).is_some();
    let update = args.iter().position(|a| a == "--update").map(|i| args.remove(i)).is_some();
    let quiet = args.iter().position(|a| a == "--no-browser").map(|i| args.remove(i)).is_some();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{HELP}");
        return Ok(());
    }
    if let Some(a) = args.iter().skip(1).find(|a| a.starts_with("--")) {
        return Err(format!("unknown option {a}: see hopdb --help").into());
    }
    let arg = |i: usize| args.get(i).ok_or("missing argument: see hopdb --help");
    let env = |k| std::env::var(k).ok().filter(|t: &String| !t.is_empty());
    let open = || {
        Db::open(&path).map_err(|e| match e.msg.to_lowercase().contains("already open") {
        true => format!("{path} is open in another hopdb. Stop that one, or use it: its console and API are usually on http://127.0.0.1:7979, and hopdb mcp --server 127.0.0.1:7979 connects an agent"),
        false => format!("can't open {path}: {}", e.msg),
    })
    };
    // a mistyped name should not quietly give an empty database
    let there = || match std::path::Path::new(&path).exists() {
        true => open(),
        false => Err(format!("there is no database at {path}")),
    };
    match args.first().map(String::as_str) {
        None => start(listen, !quiet),
        Some("start") => start(listen, !quiet),
        Some("serve") => server::serve(
            Arc::new(open()?),
            server::Config {
                listen,
                token: env("HOPDB_TOKEN"),
                read_token: env("HOPDB_READ_TOKEN"),
                auto_tune,
                agent_writes: writes,
                file: path.clone().into(),
            },
        ),
        Some("query") => {
            let p: J = args.get(2).map_or(Ok(J::Null), |p| serde_json::from_str(p))?;
            let q = arg(1)?;
            let db = if hopdb::parse::parse(q)?.writes() { open()? } else { there()? };
            show(&db, q, p)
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
        Some("mcp") if !server.is_empty() => {
            Ok(mcp::relay(&server, env("HOPDB_TOKEN").or(env("HOPDB_READ_TOKEN")).as_deref())?)
        }
        Some("mcp") => Ok(mcp::stdio(&if writes { open()? } else { there()? }, writes)?),
        Some("import") => import(open, arg(1)?, update),
        Some("check") => {
            let bad = there()?.check()?;
            bad.iter().for_each(|b| println!("{b}"));
            if bad.is_empty() {
                println!("ok");
                Ok(())
            } else {
                Err(format!("{} problems", bad.len()).into())
            }
        }
        Some("backup") => {
            let to = std::path::Path::new(arg(1)?);
            let rows = there()?.backup(to)?;
            println!("copied {rows} rows, {} KB", std::fs::metadata(to)?.len() / 1000);
            Ok(())
        }
        Some("demo") => {
            let db = open()?;
            hopdb::demo::load(&db)?;
            println!("{}", db.schema()?);
            Ok(())
        }
        Some("help") => {
            println!("{HELP}");
            Ok(())
        }
        Some("--version" | "-V" | "version") => {
            println!("hopdb {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some(x) => Err(format!("unknown command {x}: see hopdb --help").into()),
    }
}

/// What a double click does: one database in the home folder, sample data the first time, console in the browser.
fn start(listen: String, browser: bool) -> Result<(), Any> {
    use std::io::{Read, Write};
    let url = format!("http://{listen}");
    let show = move |url: &str| {
        let (cmd, args): (&str, &[&str]) = if cfg!(windows) {
            ("rundll32", &["url.dll,FileProtocolHandler"])
        } else if cfg!(target_os = "macos") {
            ("open", &[])
        } else {
            ("xdg-open", &[])
        };
        let quiet = std::process::Stdio::null;
        if browser
            && std::process::Command::new(cmd).args(args).arg(url).stdout(quiet()).stderr(quiet()).spawn().is_err()
        {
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
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .ok_or("can't find your home folder: use hopdb serve --db FILE")?;
    let dir = std::path::Path::new(&home).join("hopdb");
    std::fs::create_dir_all(&dir)?;
    let file = dir.join("data.hop");
    let fresh = !file.exists();
    let db = Db::open(file.to_str().ok_or("the home folder's name isn't valid text")?)
        .map_err(|e| format!("can't open {}: {}", file.display(), e.msg))?;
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
    server::serve(
        Arc::new(db),
        server::Config { listen, token: None, read_token: None, auto_tune: true, agent_writes: false, file },
    )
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

/// One line of an import file.
enum Row {
    Node { label: String, props: J },
    Edge { typ: String, from: End, to: End, props: J },
}
type End = (String, String, J);

/// Lines are {"label": "User", "props": {..}} or
/// {"type": "FOLLOWS", "from": ["User", "id", 1], "to": ["User", "id", 2], "props": {..}}.
/// Nodes must come before the edges that use them.
fn row(l: &str) -> Result<Row, String> {
    let j: J = serde_json::from_str(l).map_err(|e| e.to_string())?;
    let m = j.as_object().ok_or("expected a JSON object")?;
    let node = m.contains_key("label");
    let known: &[&str] = if node { &["label", "props"] } else { &["type", "from", "to", "props"] };
    if let Some(k) = m.keys().find(|k| !known.contains(&k.as_str())) {
        return Err(format!(
            "\"{k}\" isn't a key here: {} has {}",
            if node { "a node" } else { "an edge" },
            known.join(", ")
        ));
    }
    let props = match &j["props"] {
        J::Null => json!({}),
        p if p.is_object() => p.clone(),
        _ => return Err("props must be an object".into()),
    };
    let end = |k: &str| -> Result<End, String> {
        match (j[k][0].as_str(), j[k][1].as_str(), j[k].get(2)) {
            (Some(l), Some(p), Some(v)) if !v.is_null() => Ok((tick(l), tick(p), v.clone())),
            _ => Err(format!("{k} must be a label, a property and its value, such as [\"Person\", \"id\", 1]")),
        }
    };
    Ok(if node {
        Row::Node { label: j["label"].as_str().ok_or("label must be a string")?.into(), props }
    } else {
        Row::Edge {
            typ: tick(j["type"].as_str().ok_or("expected a node with a label, or an edge with type, from and to")?),
            from: end("from")?,
            to: end("to")?,
            props,
        }
    })
}

fn import(open: impl Fn() -> Result<Db, String>, file: &str, update: bool) -> Result<(), Any> {
    let t = std::time::Instant::now();
    let read = || -> Result<_, Any> {
        let f = std::fs::File::open(file).map_err(|e| format!("can't read {file}: {e}"))?;
        Ok(std::io::BufReader::new(f)
            .lines()
            .zip(1u64..)
            .filter(|(l, _)| !l.as_ref().is_ok_and(|l| l.trim().is_empty()))
            .map(|(l, n)| -> Result<Row, Any> { Ok(row(&l?).map_err(|e| format!("line {n}: {e}"))?) }))
    };
    // read all of it first, so a mistake on the last line doesn't leave half a file in the database
    read()?.try_for_each(|r| r.map(drop))?;
    let db = open()?;
    let schema = db.schema()?;
    // the property that tells one node of a label from another
    let key = |label: &str| {
        schema["indexes"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|i| i["label"] == label && i["kind"] == "unique")
            .and_then(|i| i["property"].as_str())
    };
    let mut groups: BTreeMap<String, Vec<J>> = BTreeMap::new();
    let (mut nodes, mut edges, mut sent, mut lost) = (0, 0, 0, 0);
    let mut flush = |g: &mut BTreeMap<String, Vec<J>>, edge: bool| -> Result<(), Any> {
        for (q, rows) in std::mem::take(g) {
            let want = rows.len() as u64;
            sent += want;
            let r = db.run(&q, params(&json!({ "rows": rows }))?, &Opts { timeout: std::time::Duration::from_secs(600), ..Default::default() })
                .map_err(|e| if nodes + edges == 0 { e.to_string() } else { format!("{e}. Before that, {nodes} nodes and {edges} edges were loaded. Fix the file and run it again with --update") })?;
            nodes += r.counts.nodes_created;
            edges += r.counts.edges_created;
            if edge {
                lost += want.saturating_sub(r.rows[0][0].as_u64().unwrap_or(0));
            }
        }
        Ok(())
    };
    let mut keys = std::collections::HashSet::new();
    let mut was_edge = false;
    for r in read()? {
        let r = r?;
        let edge = matches!(r, Row::Edge { .. });
        if edge != was_edge {
            flush(&mut groups, was_edge)?;
            was_edge = edge;
        }
        let (q, row) = match r {
            Row::Node { label, props } => match key(&label).filter(|_| update) {
                Some(k) if !props[k].is_null() => (format!("UNWIND $rows AS r MERGE (n:{} {{{}: r.k}}) SET n += r.p", tick(&label), tick(k)), json!({"k": props[k], "p": props})),
                Some(k) => return Err(format!("a {label} has no {k}, so --update can't tell which one it is").into()),
                None if update => return Err(format!("--update needs to know what tells one {label} from another. First run: CREATE UNIQUE INDEX FOR (n:{0}) ON (n.id)", tick(&label)).into()),
                None => (format!("UNWIND $rows AS r CREATE (n:{}) SET n = r", tick(&label)), props),
            },
            Row::Edge { typ, from: a, to: b, props } => {
                for (l, k, _) in [&a, &b] {
                    if keys.insert((l.clone(), k.clone())) {
                        db.query(&format!("CREATE INDEX IF NOT EXISTS FOR (n:{l}) ON (n.{k})"), J::Null)?;
                    }
                }
                let make = if update { "MERGE" } else { "CREATE" };
                (format!("UNWIND $rows AS r MATCH (a:{} {{{}: r.a}}), (b:{} {{{}: r.b}}) {make} (a)-[e:{typ}]->(b) SET e {} r.p RETURN count(*)", a.0, a.1, b.0, b.1, if update { "+=" } else { "=" }),
                 json!({"a": a.2, "b": b.2, "p": props}))
            }
        };
        let g = groups.entry(q).or_default();
        g.push(row);
        if g.len() >= 20_000 {
            flush(&mut groups, was_edge)?;
        }
    }
    flush(&mut groups, was_edge)?;
    if lost > 0 {
        eprintln!("warning: {lost} edges skipped because an end wasn't found");
    }
    let same =
        if update { format!(", {} there already", (sent - lost).saturating_sub(nodes + edges)) } else { String::new() };
    println!("{nodes} nodes and {edges} edges in {:.1} s{same}", t.elapsed().as_secs_f64());
    Ok(())
}
