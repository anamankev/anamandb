//! The real binary: kill -9 in a loop, the HTTP rules, and MCP over stdio.
mod common;
use common::*;
use serde_json::{json, Value as J};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_hopdb");
struct Tmp(String);
impl Tmp {
    fn new(n: &str) -> Self {
        let p = std::env::temp_dir().join(format!("hopdb-{n}-{}.hop", std::process::id()));
        let _ = std::fs::remove_file(&p);
        Tmp(p.to_str().unwrap().into())
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[test]
fn kill_9_loses_nothing_acknowledged() {
    let (t, mut r) = (Tmp::new("kill"), Rng(3));
    hopdb::Db::open(&t.0).unwrap().query("CREATE UNIQUE INDEX FOR (n:N) ON (n.i)", J::Null).unwrap();
    let (mut next, mut acked) = (0u64, vec![]);
    for _ in 0..30 {
        let mut c = Command::new(BIN)
            .args(["shell", "--db", &t.0])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut sin = c.stdin.take().unwrap();
        let from = next;
        next += 100_000;
        let w = std::thread::spawn(move || {
            for i in from..from + 100_000 {
                if writeln!(sin, "CREATE (a:N {{i: {i}, t: 'x{i}'}})-[:SELF]->(a) RETURN a.i AS i").is_err() {
                    break;
                }
            }
        });
        let out = BufReader::new(c.stdout.take().unwrap());
        let stop_after = 5 + r.n(60);
        let mut n = 0;
        for l in out.lines() {
            // a line cut off by the kill was never fully acknowledged
            let Ok(j) = serde_json::from_str::<J>(&l.unwrap()) else { break };
            acked.push(j["i"].as_u64().unwrap());
            n += 1;
            if n == stop_after {
                c.kill().unwrap(); // SIGKILL; lines already in the pipe were acknowledged too
            }
        }
        c.wait().unwrap();
        w.join().unwrap();
        let db = hopdb::Db::open(&t.0).unwrap();
        sound(&db);
        let have: std::collections::HashSet<u64> =
            q(&db, "MATCH (n:N)-[:SELF]->(n) RETURN n.i").iter().map(|r| r[0].as_u64().unwrap()).collect();
        assert!(acked.iter().all(|i| have.contains(i)), "lost an acknowledged write");
    }
    println!("{} acknowledged writes, 30 kills, 0 lost", acked.len());
    assert!(acked.len() > 300);
}

struct Server(Child, String);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn serve(db: &str, env: &[(&str, &str)]) -> Server {
    serve_with(db, env, &[])
}
fn serve_with(db: &str, env: &[(&str, &str)], flags: &[&str]) -> Server {
    let mut c = Command::new(BIN)
        .args(["serve", "--db", db, "--listen", "127.0.0.1:0"])
        .args(flags)
        .envs(env.iter().copied())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut l = String::new();
    BufReader::new(c.stdout.take().unwrap()).read_line(&mut l).unwrap();
    let at = l.split("http://").nth(1).unwrap().split_whitespace().next().unwrap().to_string();
    Server(c, at)
}
impl Server {
    fn http(&self, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> (u16, J) {
        let mut s = TcpStream::connect(&self.1).unwrap();
        let mut h = format!("{method} {path} HTTP/1.1\r\nConnection: close\r\nContent-Length: {}\r\n", body.len());
        if !headers.iter().any(|x| x.0 == "Host") {
            h += &format!("Host: {}\r\n", self.1);
        }
        headers.iter().for_each(|(k, v)| h += &format!("{k}: {v}\r\n"));
        s.write_all(format!("{h}\r\n{body}").as_bytes()).unwrap();
        let mut r = String::new();
        s.read_to_string(&mut r).unwrap();
        let (head, body) = r.split_once("\r\n\r\n").unwrap();
        (head[9..12].parse().unwrap(), serde_json::from_str(body).unwrap_or(J::Null))
    }
}
const JS: (&str, &str) = ("Content-Type", "application/json");

#[test]
fn http_rules() {
    let t = Tmp::new("http");
    {
        let s = serve(&t.0, &[]);
        let (c, j) =
            s.http("POST", "/v1/query", &[JS], r#"{"query":"CREATE (a:A {x:$x}) RETURN a.x","params":{"x":5}}"#);
        assert_eq!((c, &j["rows"]), (200, &json!([[5]])));
        assert!(j["trace"]["commit_us"].as_f64().unwrap() > 0.0);
        let (c, j) = s.http("GET", &format!("/v1/traces/{}", j["trace"]["id"]), &[], "");
        assert_eq!((c, j["query"].as_str().unwrap().starts_with("CREATE")), (200, true));
        // a hostile page: another Host (DNS rebinding), or a form post
        assert_eq!(s.http("GET", "/v1/schema", &[("Host", "evil.example")], "").0, 401);
        assert_eq!(s.http("GET", "/v1/backup", &[("Sec-Fetch-Site", "cross-site")], "").0, 401);
        assert_eq!(
            s.http("POST", "/v1/query", &[("Content-Type", "text/plain")], r#"{"query":"MATCH (n) DETACH DELETE n"}"#)
                .0,
            415
        );
        assert_eq!(s.http("POST", "/v1/query", &[JS], "{nope").0, 400);
        assert_eq!(s.http("POST", "/v1/query", &[JS], r#"{"query":"MATCH (n"}"#).0, 400);
        assert_eq!(s.http("GET", "/v1/nope", &[], "").0, 404);
        let (c, j) = s.http(
            "POST",
            "/v1/transaction",
            &[JS],
            r#"{"statements":[{"query":"CREATE (:B)"},{"query":"RETURN 1/0"}]}"#,
        );
        assert_eq!((c, j["error"]["code"].as_str()), (400, Some("query")));
        let (_, j) = s.http("POST", "/v1/query", &[JS], r#"{"query":"MATCH (n) RETURN count(*)"}"#);
        assert_eq!(j["rows"], json!([[1]]));
        let (_, j) = s.http("POST", "/mcp", &[JS], r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"query","arguments":{"query":"MATCH (n:A) RETURN n.x"}}}"#);
        assert!(j["result"]["content"][0]["text"].as_str().unwrap().contains("[5]"));
    }
    let s = serve(&t.0, &[("HOPDB_TOKEN", "rw"), ("HOPDB_READ_TOKEN", "ro")]);
    let read = r#"{"query":"MATCH (n) RETURN count(*)"}"#;
    let write = r#"{"query":"CREATE (:Z)"}"#;
    for (tok, body, want) in [
        ("", read, 401),
        ("Bearer no", read, 401),
        ("Bearer ro", read, 200),
        ("Bearer ro", write, 403),
        ("Bearer rw", write, 200),
    ] {
        assert_eq!(s.http("POST", "/v1/query", &[JS, ("Authorization", tok)], body).0, want, "{tok} {body}");
    }
    assert_eq!(s.http("POST", "/v1/tune", &[JS, ("Authorization", "Bearer ro")], "{}").0, 403);
    assert_eq!(s.http("GET", "/v1/backup", &[("Authorization", "Bearer ro")], "").0, 403);
    let out = Command::new(BIN)
        .args(["serve", "--db", &Tmp::new("open").0, "--listen", "0.0.0.0:0"])
        .env_remove("HOPDB_TOKEN")
        .output()
        .unwrap();
    assert!(!out.status.success(), "must not listen publicly without a token");
}

#[test]
fn mcp_stdio() {
    let t = Tmp::new("mcp");
    hopdb::Db::open(&t.0).unwrap().query("CREATE (:A {x: 1})", J::Null).unwrap();
    let ask = |flags: &[&str]| -> Vec<J> {
        let mut c = Command::new(BIN)
            .args(["mcp", "--db", &t.0])
            .args(flags)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut i = c.stdin.take().unwrap();
        for m in [
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"query","arguments":{"query":"MATCH (a:A) RETURN a.x"}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"query","arguments":{"query":"CREATE (:A)"}}}),
        ] {
            writeln!(i, "{m}").unwrap();
        }
        drop(i);
        String::from_utf8(c.wait_with_output().unwrap().stdout)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    };
    let r = ask(&[]);
    assert_eq!(r.len(), 4, "a notification gets no answer");
    assert_eq!(r[1]["result"]["tools"].as_array().unwrap().len(), 3);
    assert!(r[2]["result"]["content"][0]["text"].as_str().unwrap().contains("LabelScan"));
    assert_eq!(r[3]["result"]["isError"], json!(true));
    assert_eq!(ask(&["--allow-writes"])[3]["result"]["isError"], json!(false));
}

/// One request must not take the server down, and a stranger must not make it hold what they send.
#[test]
fn hostile_requests_leave_the_server_standing() {
    let t = Tmp::new("hostile");
    let s = serve(&t.0, &[("HOPDB_TOKEN", "sesame")]);
    let auth = [("Authorization", "Bearer sesame"), ("Content-Type", "application/json")];
    let ask = |q: &str| s.http("POST", "/v1/query", &auth, &json!({"query": q}).to_string());
    assert_eq!(ask("CREATE (:A {i:1})").0, 200);
    for q in [
        format!("MATCH (a:A) {} RETURN 1", "WITH a MATCH (a) ".repeat(20000)),
        format!("WITH [1] AS x {} RETURN x", "WITH [x] AS x ".repeat(5000)),
        format!("RETURN {}1{}", "(".repeat(90), ")".repeat(90)),
        format!("RETURN {}1{}", "(".repeat(5000), ")".repeat(5000)),
        "MATCH (a:A) RETURN [x IN [1] | count(x)]".into(),
    ] {
        let t = std::time::Instant::now();
        let (code, _) = ask(&q);
        assert!(code == 200 || (400..500).contains(&code), "{code}");
        assert!(t.elapsed().as_secs() < 8);
    }
    assert_eq!(ask("MATCH (a:A) RETURN a.i").0, 200);
    // no token: answered from the headers, without waiting for the 60 MB that were announced
    let mut c = TcpStream::connect(&s.1).unwrap();
    c.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
    write!(c, "POST /v1/query HTTP/1.1\r\nHost: {}\r\nContent-Length: 60000000\r\n\r\n{{", s.1).unwrap();
    let mut b = [0; 12];
    c.read_exact(&mut b).unwrap();
    assert_eq!(&b[9..], b"401");
}

/// Nobody asks for it: the server notices a repeated slow scan, adds the index and keeps it.
#[test]
fn auto_tune_speeds_up_a_running_server() {
    let t = Tmp::new("auto");
    let s = serve_with(&t.0, &[], &["--auto-tune"]);
    let ask = |q: &str| s.http("POST", "/v1/query", &[JS], &json!({"query": q}).to_string()).1;
    ask("UNWIND range(1,30000) AS i CREATE (:P {age: i % 900, i: i})");
    let slow = "MATCH (p:P) WHERE p.age = 33 RETURN count(p)";
    let first = ask(slow);
    ask(slow);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(40);
    while ask("SHOW INDEXES")["rows"] != json!([["P", "age", "range"]])
        || s.http("GET", "/v1/tuned", &[], "").1["changes"][0]["kept"] != true
    {
        assert!(std::time::Instant::now() < until, "no index after 40 seconds");
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    let now = ask(slow);
    assert_eq!(now["rows"], first["rows"]);
    assert!(now["trace"]["ops"][0]["op"] == "IndexSeek", "{}", now["trace"]);
}

/// Copies taken while money moves must each be a sound database with the total unchanged.
#[test]
fn backups_of_a_busy_server_are_whole() {
    let (t, copy) = (Tmp::new("live"), Tmp::new("copy"));
    let s = serve(&t.0, &[]);
    let ask = |q: &str| s.http("POST", "/v1/query", &[JS], &json!({"query": q}).to_string()).0;
    assert_eq!(ask("CREATE UNIQUE INDEX FOR (a:Acc) ON (a.i)"), 200);
    assert_eq!(ask("UNWIND range(0,999) AS i CREATE (:Acc {i: i, bal: 100})"), 200);
    let stop = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|sc| {
        let w = sc.spawn(|| {
            let mut n = 0;
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                n += 1;
                assert_eq!(ask(&format!("MATCH (a:Acc {{i: {}}}), (b:Acc {{i: {}}}) SET a.bal = a.bal - 1, b.bal = b.bal + 1 CREATE (a)-[:PAID]->(b)", n % 1000, (n * 7 + 1) % 1000)), 200);
            }
            n
        });
        let mut seen = vec![];
        for _ in 0..6 {
            let mut c = TcpStream::connect(&s.1).unwrap();
            write!(c, "GET /v1/backup HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n", s.1).unwrap();
            let mut b = vec![];
            c.read_to_end(&mut b).unwrap();
            let at = b.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
            assert!(b.starts_with(b"HTTP/1.1 200"));
            std::fs::write(&copy.0, &b[at..]).unwrap();
            let db = hopdb::Db::open(&copy.0).unwrap();
            sound(&db);
            assert_eq!(json!(q(&db, "MATCH (a:Acc) RETURN count(a), sum(a.bal)")), json!([[1000, 100000]]));
            seen.push(q(&db, "MATCH ()-[p:PAID]->() RETURN count(p)")[0][0].as_u64().unwrap());
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(w.join().unwrap() > 20);
        assert!(seen.windows(2).all(|w| w[0] <= w[1]) && seen[0] < seen[5], "{seen:?}");
    });
    // from the command line, and never over an existing file
    drop(s);
    let run = || Command::new(BIN).args(["backup", "--db", &t.0, &copy.0]).output().unwrap().status.success();
    assert!(!run());
    std::fs::remove_file(&copy.0).unwrap();
    assert!(run());
    sound(&hopdb::Db::open(&copy.0).unwrap());
    let left = std::fs::read_dir(std::env::temp_dir())
        .unwrap()
        .filter(|f| f.as_ref().unwrap().file_name().to_string_lossy().starts_with(".hopdb-backup"))
        .count();
    assert_eq!(left, 0);
}

/// What a double click on the download does, twice.
#[test]
fn plain_start_loads_samples_once_and_finds_the_running_one() {
    let home = std::env::temp_dir().join(format!("hopdb-home-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    let at = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().to_string()
    };
    let start = || {
        Command::new(BIN)
            .args(["start", "--no-browser", "--listen", &at])
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap()
    };
    for _ in 0..2 {
        let mut c = start();
        let mut out = BufReader::new(c.stdout.take().unwrap()).lines();
        assert!(out.next().unwrap().unwrap().contains("data.hop"));
        assert!(out.next().unwrap().unwrap().contains("console and API"));
        let s = Server(c, at.clone());
        assert_eq!(
            s.http("POST", "/v1/query", &[JS], r#"{"query":"MATCH (p:Person) RETURN count(p)"}"#).1["rows"],
            json!([[2000]])
        );
        let again = start().wait_with_output().unwrap();
        assert!(again.status.success() && String::from_utf8_lossy(&again.stdout).contains("already running"));
    }
    std::fs::remove_dir_all(&home).unwrap();
}

/// Agents may only read over /mcp unless the server was told otherwise, and `hopdb mcp --server` passes them on.
#[test]
fn agents_read_only_unless_allowed() {
    let t = Tmp::new("agents");
    let call = |q: &str| {
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"query","arguments":{"query": q}}})
            .to_string()
    };
    {
        let s = serve(&t.0, &[]);
        assert_eq!(s.http("POST", "/mcp", &[JS], &call("CREATE (:A {x: 5})")).1["result"]["isError"], json!(true));
    }
    let s = serve_with(&t.0, &[], &["--allow-writes"]);
    assert_eq!(s.http("POST", "/mcp", &[JS], &call("CREATE (:A {x: 5})")).1["result"]["isError"], json!(false));
    let mut c =
        Command::new(BIN).args(["mcp", "--server", &s.1]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut i = c.stdin.take().unwrap();
    writeln!(
        i,
        "{}\n{}",
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        call("MATCH (a:A) RETURN a.x")
    )
    .unwrap();
    drop(i);
    let out = String::from_utf8(c.wait_with_output().unwrap().stdout).unwrap();
    assert!(out.lines().count() == 1 && out.contains("[5]"), "{out}");
}

#[test]
fn import_is_checked_first_and_can_run_again() {
    let t = Tmp::new("import");
    let file = format!("{}.jsonl", t.0);
    let hop = |args: &[&str]| {
        let o = Command::new(BIN).args(args).args(["--db", &t.0]).output().unwrap();
        (o.status.success(), String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr))
    };
    let rows = "{\"label\":\"P\",\"props\":{\"id\":1}}\n{\"label\":\"P\",\"props\":{\"id\":2}}\n{\"type\":\"F\",\"from\":[\"P\",\"id\",1],\"to\":[\"P\",\"id\",2]}\n";
    std::fs::write(&file, format!("{rows}{{\"label\":\"P\",\"prosp\":{{\"id\":3}}}}\n")).unwrap();
    let (ok, said) = hop(&["import", &file]);
    assert!(!ok && said.contains("line 4") && said.contains("prosp"), "{said}");
    assert!(!std::path::Path::new(&t.0).exists(), "nothing was loaded");
    std::fs::write(&file, rows).unwrap();
    // a unique index made first used to stop the import halfway
    assert!(hop(&["query", "CREATE UNIQUE INDEX FOR (p:P) ON (p.id)"]).0);
    let (ok, said) = hop(&["import", &file]);
    assert!(ok && said.contains("2 nodes and 1 edges"), "{said}");
    assert!(!hop(&["import", &file]).0, "a second time clashes");
    let (ok, said) = hop(&["import", "--update", &file]);
    assert!(ok && said.contains("0 nodes and 0 edges") && said.contains("3 there already"), "{said}");
    assert!(hop(&["query", "MATCH (:P)-[f:F]->(:P) RETURN count(f) AS n"]).1.contains("{\"n\":1}"));
    let _ = std::fs::remove_file(file);
}

#[test]
fn command_line_mistakes_are_caught() {
    let t = Tmp::new("cli");
    let hop = |args: &[&str]| {
        let o = Command::new(BIN).args(args).output().unwrap();
        (o.status.success(), String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr))
    };
    assert_eq!(hop(&["--version"]), (true, format!("hopdb {}\n", env!("CARGO_PKG_VERSION"))));
    assert!(hop(&["start", "--help"]).1.contains("--no-browser"));
    for args in [&["check"][..], &["mcp"], &["query", "MATCH (n) RETURN n"]] {
        let (ok, said) = hop(&[args, &["--db", &t.0]].concat());
        assert!(!ok && said.contains("there is no database at"), "{said}");
    }
    assert!(!std::path::Path::new(&t.0).exists());
    assert!(hop(&["serve", "--auto-tun", "--db", &t.0]).1.contains("unknown option --auto-tun"));
    assert!(hop(&["sevre"]).1.contains("unknown command sevre"));
    let s = serve(&t.0, &[]);
    let (_, said) = hop(&["serve", "--db", &Tmp::new("cli2").0, "--listen", &s.1]);
    assert!(said.contains("already in use") && said.contains("--listen 127.0.0.1:"), "{said}");
    assert!(hop(&["check", "--db", &t.0]).1.contains("open in another hopdb"));
}

/// Queries whose clients hung up must not keep the server busy.
#[test]
fn abandoned_queries_stop() {
    let t = Tmp::new("gone");
    let s = serve(&t.0, &[]);
    let ask = |q: &str| s.http("POST", "/v1/query", &[JS], &json!({"query": q}).to_string());
    ask("UNWIND range(1,3000) AS i CREATE (:P {i: i})");
    let body = json!({"query": "MATCH (a:P), (b:P), (c:P) RETURN count(*)"}).to_string();
    let open: Vec<_> = (0..40).map(|_| {
        let mut c = TcpStream::connect(&s.1).unwrap();
        write!(c, "POST /v1/query HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", s.1, body.len()).unwrap();
        c
    }).collect();
    std::thread::sleep(std::time::Duration::from_millis(500));
    drop(open);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let stopped = || {
        s.http("GET", "/v1/traces", &[], "").1["traces"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| t["query"].as_str().unwrap().contains("(c:P)"))
            .count()
    };
    while stopped() < 40 {
        assert!(std::time::Instant::now() < until, "{} of 40 stopped", stopped());
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}
