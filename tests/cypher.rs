mod common;
use common::*;
use hopdb::Opts;
use serde_json::json;
use std::time::Duration;

fn people() -> hopdb::Db {
    let db = mem();
    q(&db, "CREATE (a:Person {name:'Ada', age:36}), (b:Person {name:'Bob', age:41}), (c:Person {name:'Cy', age:29}), (d:Person:Admin {name:'Di'}),
        (a)-[:KNOWS {since:2001}]->(b), (b)-[:KNOWS {since:2010}]->(c), (a)-[:KNOWS]->(c), (c)-[:LIKES]->(a), (d)-[:KNOWS]->(d)");
    db
}

#[test]
fn reads() {
    let db = people();
    let t = |s: &str, want: serde_json::Value| assert_eq!(json!(q(&db, s)), want, "{s}");
    t("MATCH (n:Person) WHERE n.age > 30 RETURN n.name ORDER BY n.age DESC", json!([["Bob"], ["Ada"]]));
    t(
        "MATCH (a {name:'Ada'})-[r:KNOWS]->(b) RETURN b.name AS n, r.since ORDER BY n",
        json!([["Bob", 2001], ["Cy", null]]),
    );
    t(
        "MATCH (a:Person)<-[:KNOWS]-(b) RETURN a.name, count(*) AS n ORDER BY n DESC, a.name",
        json!([["Cy", 2], ["Bob", 1], ["Di", 1]]),
    );
    t("MATCH (a {name:'Ada'})-[:KNOWS*1..2]->(b) RETURN DISTINCT b.name ORDER BY b.name", json!([["Bob"], ["Cy"]]));
    t("MATCH p = shortestPath((a {name:'Bob'})-[:KNOWS|LIKES*..5]->(b {name:'Ada'})) RETURN [n IN nodes(p) | n.name], length(p)", json!([[["Bob", "Cy", "Ada"], 2]]));
    t(
        "MATCH (a:Person) OPTIONAL MATCH (a)-[:LIKES]->(b) RETURN a.name, b.name ORDER BY a.name",
        json!([["Ada", null], ["Bob", null], ["Cy", "Ada"], ["Di", null]]),
    );
    t(
        "MATCH (a:Person) WHERE NOT (a)-[:LIKES]->() AND a.age IS NOT NULL RETURN a.name ORDER BY a.name",
        json!([["Ada"], ["Bob"]]),
    );
    t(
        "MATCH (a:Person) WHERE EXISTS { (a)-[:KNOWS]->(b) WHERE b.age < 30 } RETURN a.name ORDER BY a.name",
        json!([["Ada"], ["Bob"]]),
    );
    t(
        "MATCH (a:Person)-[:KNOWS]->(b) WITH a, collect(b.name) AS f, count(b) AS n WHERE n > 1 RETURN a.name, size(f)",
        json!([["Ada", 2]]),
    );
    t("MATCH (n:Admin:Person) RETURN n.name, labels(n)", json!([["Di", ["Person", "Admin"]]]));
    t("MATCH (n:Nope) RETURN n", json!([]));
    t("MATCH (n)-[:NOPE]->() RETURN n", json!([]));
    t(
        "MATCH (n) RETURN count(n), avg(n.age), min(n.name), max(n.age), sum(n.age)",
        json!([[4, 35.333333333333336, "Ada", 41, 106]]),
    );
    t("MATCH (n:Nope) RETURN count(*), sum(n.x), collect(n)", json!([[0, 0, []]]));
    t("MATCH (n:Nope) RETURN n.x, count(*)", json!([]));
    t("UNWIND [3,1,2,3] AS x RETURN DISTINCT x ORDER BY x SKIP 1 LIMIT 1", json!([[2]]));
    t("UNWIND range(1,5) AS x WITH x WHERE x % 2 = 1 RETURN collect(x * 10) AS l", json!([[[10, 30, 50]]]));
    t("RETURN 1 AS a UNION RETURN 1 AS a UNION RETURN 2 AS a", json!([[1], [2]]));
    t("RETURN 1 AS a UNION ALL RETURN 1 AS a", json!([[1], [1]]));
    t("MATCH (d {name:'Di'})-[r]-(x) RETURN count(r)", json!([[1]])); // a self-loop matches once
    t("MATCH (a:Person)-[:KNOWS]->(b)-[:KNOWS]->(c) RETURN a.name, b.name, c.name", json!([["Ada", "Bob", "Cy"]])); // no edge twice
    t("MATCH (a:Person), (b:Person) WHERE a.age < b.age RETURN count(*)", json!([[3]]));
    t("MATCH (a {name:'Ada'})-[:KNOWS]->(b), (b)-[:KNOWS]->(c) RETURN c.name", json!([["Cy"]]));
    t("MATCH (a {name:'Ada'}) MATCH (a)-[:KNOWS]->(b) RETURN count(b) * 2 + 1 AS n", json!([[5]]));
    t("MATCH (a)-[r]->(b) WHERE type(r) = 'LIKES' RETURN startNode(r).name, endNode(r).name", json!([["Cy", "Ada"]]));
    t("MATCH (a:Person) RETURN a.name AS n ORDER BY a.age LIMIT 2", json!([["Cy"], ["Ada"]])); // nulls last
    t("MATCH (a {name:'Ada'})-[*0..1]->(b) RETURN b.name ORDER BY b.name", json!([["Ada"], ["Bob"], ["Cy"]]));
    t("MATCH (a)-[r:KNOWS {since:2010}]->(b) RETURN a.name", json!([["Bob"]]));
    t("MATCH (n:Person) WHERE id(n) = 1 RETURN n.name", json!([["Bob"]]));
    t("MATCH (a:Person) WITH a ORDER BY a.name LIMIT 2 MATCH (a)-[:KNOWS]->(b) RETURN count(*)", json!([[3]]));
}

#[test]
fn expressions() {
    let db = mem();
    for (e, want) in [
        ("1 + 2 * 3 - 4 / 2", json!(5)),
        ("7 / 2", json!(3)),
        ("7 / 2.0", json!(3.5)),
        ("2 ^ 3", json!(8.0)),
        ("-2 + 1", json!(-1)),
        ("NOT false AND true", json!(true)),
        ("null = null", json!(null)),
        ("null OR true", json!(true)),
        ("null AND false", json!(false)),
        ("1 < 2 < 3", json!(true)),
        ("3 > 2 > 2", json!(false)),
        ("1 = 1.0", json!(true)),
        ("9007199254740993 = 9007199254740992.0", json!(false)),
        ("'a' + 'b'", json!("ab")),
        ("[1,2] + 3", json!([1, 2, 3])),
        ("[1,2,3][-1]", json!(3)),
        ("[1,2,3,4][1..3]", json!([2, 3])),
        ("2 IN [1,2]", json!(true)),
        ("3 IN [1,null]", json!(null)),
        ("[x IN [1,2,3] WHERE x > 1 | x * x]", json!([4, 9])),
        ("[1 IN [1], 2]", json!([true, 2])),
        ("any(x IN [1,2] WHERE x = 2)", json!(true)),
        ("all(x IN [] WHERE x = 2)", json!(true)),
        ("CASE WHEN 1 > 2 THEN 'a' ELSE 'b' END", json!("b")),
        ("CASE 3 WHEN 3 THEN 'x' END", json!("x")),
        ("{a: {b: 2}}.a.b", json!(2)),
        ("'It''s'", json!(null)),
        ("\"it's\\n\"", json!("it's\n")),
        ("toInteger('12')", json!(12)),
        ("toString(1.0)", json!("1.0")),
        ("size('héé')", json!(3)),
        ("substring('hello', 1, 3)", json!("ell")),
        ("split('a,b', ',')", json!(["a", "b"])),
        ("coalesce(null, 2)", json!(2)),
        ("range(5, 1, -2)", json!([5, 3, 1])),
        ("range(1, 0)", json!([])),
        ("'abc' STARTS WITH 'ab' AND 'abc' ENDS WITH 'c' AND 'abc' CONTAINS 'b'", json!(true)),
        ("round(2.5)", json!(3.0)),
        ("similarity([1,0],[1,0])", json!(1.0)),
        ("1 XOR 1", json!(null)),
    ] {
        if want.is_null() && (e.contains("''") || e.contains("XOR")) {
            err(&db, &format!("RETURN {e} AS x"));
            continue;
        }
        assert_eq!(one(&db, &format!("RETURN {e} AS x")), want, "{e}");
    }
}

#[test]
fn writes() {
    let db = people();
    // MERGE matches, then creates
    q(&db, "MERGE (a:Person {name:'Ada'}) ON MATCH SET a.seen = 1 ON CREATE SET a.seen = 0");
    q(&db, "MERGE (a:Person {name:'Eve'}) ON MATCH SET a.seen = 1 ON CREATE SET a.seen = 0");
    assert_eq!(
        json!(q(&db, "MATCH (n) WHERE n.seen IS NOT NULL RETURN n.name, n.seen ORDER BY n.name")),
        json!([["Ada", 1], ["Eve", 0]])
    );
    q(&db, "MATCH (a {name:'Ada'}), (e {name:'Eve'}) MERGE (a)-[r:KNOWS]->(e) SET r.w = 5");
    q(&db, "MATCH (a {name:'Ada'}), (e {name:'Eve'}) MERGE (a)-[r:KNOWS]->(e) SET r.w = r.w + 1");
    assert_eq!(json!(q(&db, "MATCH (:Person {name:'Ada'})-[r]->({name:'Eve'}) RETURN r.w")), json!([[6]]));
    // MERGE sees rows made earlier in the same statement
    q(&db, "UNWIND [1,1,2] AS i MERGE (:Num {i: i})");
    assert_eq!(one(&db, "MATCH (n:Num) RETURN count(*)"), json!(2));
    // CREATE from its own MATCH doesn't loop
    q(&db, "MATCH (n:Num) CREATE (:Num {i: n.i + 10})");
    assert_eq!(one(&db, "MATCH (n:Num) RETURN count(*)"), json!(4));
    q(&db, "MATCH (n:Num {i:1}) SET n += {j: 2}, n:Big REMOVE n.i");
    assert_eq!(json!(q(&db, "MATCH (n:Big) RETURN properties(n)")), json!([[{"j": 2}]]));
    q(&db, "MATCH (n:Big) SET n = {k: [1, 'x', {y: null}]} REMOVE n:Num");
    assert_eq!(json!(q(&db, "MATCH (n:Big) RETURN n.k, labels(n)")), json!([[[1, "x", {"y": null}], ["Big"]]]));
    let e = err(&db, "MATCH (a {name:'Ada'}) DELETE a");
    assert_eq!(e.code, "conflict");
    assert_eq!(one(&db, "MATCH (a {name:'Ada'}) RETURN count(*)"), json!(1));
    let r = db.query("MATCH (a {name:'Ada'}) DETACH DELETE a", json!({})).unwrap();
    assert_eq!((r.counts.nodes_deleted, r.counts.edges_deleted), (1, 4));
    q(&db, "MATCH (d {name:'Di'})-[r]->() DELETE r, d");
    sound(&db);
    // a failing statement leaves nothing behind
    err(&db, "CREATE (n:Junk) SET n.x = 1/0");
    assert_eq!(one(&db, "MATCH (n:Junk) RETURN count(*)"), json!(0));
    sound(&db);
    let r = q(&db, "CREATE p = (a:X {v:1})-[:R]->(b:X {v:2}) RETURN a.v + b.v, length(p)");
    assert_eq!(json!(r), json!([[3, 1]]));
}

#[test]
fn transactions_are_all_or_nothing() {
    let db = mem();
    let s = |q: &str| (q.to_string(), Default::default());
    let e = db.transaction(vec![s("CREATE (:A)"), s("CREATE (:B {x: 1/0})")], &Opts::default());
    assert!(e.is_err());
    assert_eq!(one(&db, "MATCH (n) RETURN count(*)"), json!(0));
    let r = db.transaction(vec![s("CREATE (:A {x:1})"), s("MATCH (a:A) RETURN a.x")], &Opts::default()).unwrap();
    assert_eq!(r[1].rows[0][0], json!(1));
    let ro = Opts { read_only: true, ..Default::default() };
    assert_eq!(db.transaction(vec![s("CREATE (:A)")], &ro).unwrap_err().code, "read_only");
    assert_eq!(db.run("CREATE INDEX FOR (n:A) ON (n.x)", Default::default(), &ro).unwrap_err().code, "read_only");
}

#[test]
fn unique_index() {
    let db = mem();
    q(&db, "CREATE UNIQUE INDEX FOR (u:User) ON (u.id)");
    q(&db, "CREATE (:User {id: 1}), (:User {id: '1'}), (:User)");
    assert_eq!(err(&db, "CREATE (:User {id: 1.0})").code, "conflict");
    assert_eq!(err(&db, "UNWIND [5,5] AS i CREATE (:User {id: i})").code, "conflict");
    assert_eq!(one(&db, "MATCH (n:User) RETURN count(*)"), json!(3));
    q(&db, "MATCH (u:User {id: 1}) SET u.id = 1.0"); // itself, not a duplicate
    q(&db, "MATCH (u:User {id: 1}) SET u.id = 7");
    q(&db, "CREATE (:User {id: 1})");
    err(&db, "CREATE UNIQUE INDEX FOR (u:User) ON (u.id)");
    q(&db, "CREATE UNIQUE INDEX IF NOT EXISTS FOR (u:User) ON (u.id)");
    sound(&db);
    q(&db, "DROP INDEX FOR (u:User) ON (u.id)");
    q(&db, "CREATE (:User {id: 1})");
    err(&db, "CREATE UNIQUE INDEX FOR (u:User) ON (u.id)"); // existing duplicates
    sound(&db);
}

#[test]
fn search_and_graph_in_one_query() {
    let db = mem();
    q(&db, "CREATE VECTOR INDEX FOR (p:Passage) ON (p.emb) DIM 3");
    q(&db, "CREATE TEXT INDEX FOR (p:Passage) ON (p.body)");
    q(&db, "CREATE (d:Doc {title:'Storage'}), (:Passage {body:'fsync makes writes durable', emb:[1,0,0]})-[:IN]->(d), (:Passage {body:'crash recovery replays the log', emb:[0.9,0.1,0]})-[:IN]->(d),
        (:Passage {body:'bread needs flour', emb:[0,0,1]})");
    assert_eq!(
        json!(q(&db, "CALL text.search('Passage','body','crashes', 5) YIELD node, score RETURN node.body")),
        json!([["crash recovery replays the log"]])
    );
    let r = qp(&db, "CALL vector.search('Passage','emb', $v, 2) YIELD node, score MATCH (node)-[:IN]->(d) RETURN d.title, collect(node.body), count(*)", json!({"v": [1, 0, 0]}));
    assert_eq!((r[0][0].clone(), r[0][2].clone()), (json!("Storage"), json!(2)));
    let r = qp(
        &db,
        "CALL hybrid.search('Passage', {text:'log', vector:$v, k:3}) YIELD node, score RETURN node.body LIMIT 1",
        json!({"v": [1, 0, 0]}),
    );
    assert_eq!(r[0][0], json!("crash recovery replays the log"));
    err(&db, "CREATE (:Passage {emb:[1,2]})");
    q(&db, "MATCH (p:Passage {body:'bread needs flour'}) SET p.body = 'nothing', p.emb = null");
    assert_eq!(q(&db, "CALL text.search('Passage','body','flour', 5)").len(), 0);
    assert_eq!(qp(&db, "CALL vector.search('Passage','emb', $v, 9)", json!({"v": [0, 0, 1]})).len(), 2);
    sound(&db);
}

#[test]
fn algorithms() {
    let db = mem();
    q(&db, "CREATE (a:P {n:'a'}), (b:P {n:'b'}), (c:P {n:'c'}), (d:P {n:'d'}), (e:P {n:'e'}), (a)-[:L]->(c), (b)-[:L]->(c), (c)-[:L]->(a), (d)-[:L]->(e)");
    let r = q(&db, "CALL algo.pagerank({type:'L'}) YIELD node, score RETURN node.n, score");
    assert_eq!(r[0][0], json!("c"));
    let total: f64 = r.iter().map(|x| x[1].as_f64().unwrap()).sum();
    assert!((total - 1.0).abs() < 1e-6);
    assert_eq!(
        json!(q(&db, "CALL algo.components() YIELD node, component RETURN component, count(*) AS n ORDER BY n DESC")),
        json!([[0, 3], [3, 2]])
    );
}

#[test]
fn trace_tells_the_truth() {
    let db = mem();
    q(&db, "UNWIND range(0, 1999) AS i CREATE (:U {id: i})");
    q(&db, "MATCH (a:U), (b:U {id: 5}) WHERE a.id < 50 CREATE (b)-[:F]->(a)");
    let r = db.query("MATCH (a:U {id: 5})-[:F]->(b) RETURN count(b) AS n", json!({})).unwrap();
    assert_eq!(r.rows[0][0], json!(50));
    let t = &r.trace;
    let find = |t: &hopdb::db::Trace, n: &str| {
        t.ops.iter().find(|o| o.0.name == n).unwrap_or_else(|| panic!("no {n} in\n{}", t.text())).1.clone()
    };
    assert_eq!(find(t, "LabelScan").rows_out, 2000);
    assert_eq!(find(t, "Expand").rows, 50);
    assert_eq!((t.walked, t.walk.len()), (50, 50));
    let parts: f64 = t.ops.iter().map(|o| o.1.nanos as f64 / 1000.0).sum();
    assert!(parts <= t.total_us && parts > t.exec_us * 0.5, "operators add up to {parts} of {}", t.exec_us);
    assert_eq!(t.advice[0].fix.as_deref(), Some("CREATE INDEX FOR (n:U) ON (n.id)"));
    // the tuner builds that index, measures, and keeps it because it helped
    let r = db.tune(&Opts::default()).unwrap();
    assert_eq!(r[0]["kept"], json!(true), "{r:?}");
    let r = db.query("MATCH (a:U {id: 5})-[:F]->(b) RETURN count(b) AS n", json!({})).unwrap();
    assert_eq!((r.rows[0][0].clone(), find(&r.trace, "IndexSeek").rows_out, r.trace.advice.len()), (json!(50), 1, 0));
    // LIMIT stops the scan early
    let r = db.query("MATCH (a:U) RETURN a LIMIT 1", json!({})).unwrap();
    assert!(find(&r.trace, "LabelScan").rows < 100, "{}", r.trace.text());
    let r = db.query("EXPLAIN MATCH (a:U) DETACH DELETE a", json!({})).unwrap();
    assert!(r.rows.is_empty() && !r.trace.ops.is_empty());
    assert_eq!(one(&db, "MATCH (a:U) RETURN count(*)"), json!(2000));
}

#[test]
fn hostile_input() {
    let db = people();
    for s in [
        "",
        "MATCH",
        "MATCH (n",
        "RETURN",
        "RETURN 1 +",
        "MATCH (n) RETURN m",
        "MATCH (n) WHERE count(n) > 1 RETURN n",
        "RETURN 'a",
        "RETURN $",
        "RETURN foo(1)",
        "MATCH (n) RETURN n.name, n.name",
        "RETURN 9223372036854775807 + 1",
        "RETURN 99999999999999999999",
        "CREATE (n)-[:A|B]->(m)",
        "CREATE (n)-[]->(m)",
        "MATCH (n) RETURN n LIMIT -1",
        "MATCH (n) SET n.x = n",
        "CALL nope()",
        "RETURN range(1, 9223372036854775807)",
        "MATCH ()-[r]->() MATCH ()-[r]->() RETURN r",
        "\u{0}",
        "RETURN 1 LIMIT 1 LIMIT 1",
        "RETURN [1,2",
        "MATCH (n) RETURN DISTINCT n.name ORDER BY n.age",
    ] {
        err(&db, s);
    }
    for s in ["(", "[", "NOT ", "-", "{a:", "CASE WHEN ", "[x IN [", "(a {b:", "size("] {
        err(&db, &format!("RETURN {}1", s.repeat(50_000)));
    }
    err(&db, &format!("RETURN 1{}", " + 1".repeat(100_000)));
    err(&db, &format!("RETURN a{}", ".b".repeat(100_000)));
    // a query that would never finish hits its time limit
    q(&db, "UNWIND range(1, 60) AS i CREATE (:K)");
    q(&db, "MATCH (a:K), (b:K) WHERE id(a) < id(b) CREATE (a)-[:E]->(b)");
    let o = Opts { timeout: Duration::from_millis(200), ..Default::default() };
    let t = std::time::Instant::now();
    let e = db.run("MATCH (a:K)-[r:E*]-(b) RETURN count(r)", Default::default(), &o).unwrap_err();
    assert_eq!(e.code, "timeout");
    assert!(t.elapsed() < Duration::from_secs(3));
    let e = db
        .run("MATCH (a),(b),(c),(d),(e) RETURN collect(a), collect(b)", Default::default(), &Opts::default())
        .unwrap_err();
    assert!(e.code == "too_large" || e.code == "timeout", "{e}");
}

#[test]
fn snapshots_do_not_move() {
    // writers keep a constant total; every reader must see exactly that total
    let db = std::sync::Arc::new(mem());
    q(&db, "UNWIND range(0, 9) AS i CREATE (:Acc {id: i, v: 100})");
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let hs: Vec<_> = (0..4u64)
        .map(|t| {
            let (db, stop) = (db.clone(), stop.clone());
            std::thread::spawn(move || {
                let mut r = Rng(t + 1);
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    if t < 2 {
                        let (a, b) = (r.n(10), r.n(10));
                        if a != b {
                            qp(
                                &db,
                                "MATCH (a:Acc {id:$a}), (b:Acc {id:$b}) SET a.v = a.v - 1, b.v = b.v + 1",
                                json!({"a": a, "b": b}),
                            );
                        }
                    } else {
                        assert_eq!(one(&db, "MATCH (a:Acc) RETURN sum(a.v)"), json!(1000));
                    }
                }
            })
        })
        .collect();
    std::thread::sleep(Duration::from_millis(700));
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    hs.into_iter().for_each(|h| h.join().unwrap());
    sound(&db);
}
