//! Fast paths against slow, obvious ones on random graphs.
mod common;
use common::*;
use serde_json::{json, Value as J};
use std::collections::{BTreeSet, HashMap};

fn random(r: &mut Rng, n: u64, m: u64) -> (hopdb::Db, Vec<(u64, u64, u64)>) {
    let db = mem();
    qp(&db, "UNWIND range(0, $n - 1) AS i CREATE (:N {k: i, a: i % 7, s: 's' + toString(i % 5)})", json!({"n": n}));
    let es: Vec<_> = (0..m).map(|_| (r.n(n), r.n(n), r.n(2))).collect();
    for t in 0..2 {
        let l: Vec<_> = es.iter().filter(|e| e.2 == t).map(|e| json!([e.0, e.1])).collect();
        qp(
            &db,
            &format!("UNWIND $l AS e MATCH (a:N {{k: e[0]}}), (b:N {{k: e[1]}}) CREATE (a)-[:T{t}]->(b)"),
            json!({"l": l}),
        );
    }
    (db, es)
}
fn set(v: Vec<Vec<J>>) -> BTreeSet<String> {
    v.into_iter().map(|r| json!(r).to_string()).collect()
}

/// All trails by brute force: (start, end, length) -> count
fn trails(es: &[(u64, u64, u64)], n: u64, dir: u8, typ: Option<u64>, max: usize) -> HashMap<(u64, u64, usize), u64> {
    fn go(
        es: &[(u64, u64, u64)],
        dir: u8,
        typ: Option<u64>,
        s: u64,
        at: u64,
        used: &mut Vec<usize>,
        max: usize,
        out: &mut HashMap<(u64, u64, usize), u64>,
    ) {
        if used.len() == max {
            return;
        }
        for (i, e) in es.iter().enumerate() {
            if used.contains(&i) || typ.is_some_and(|t| t != e.2) {
                continue;
            }
            let mut to = vec![];
            if dir != 1 && e.0 == at {
                to.push(e.1)
            }
            if dir != 0 && e.1 == at && !(dir == 2 && e.0 == e.1) {
                to.push(e.0)
            }
            for t in to {
                used.push(i);
                *out.entry((s, t, used.len())).or_default() += 1;
                go(es, dir, typ, s, t, used, max, out);
                used.pop();
            }
        }
    }
    let mut out = HashMap::new();
    (0..n).for_each(|s| go(es, dir, typ, s, s, &mut vec![], max, &mut out));
    out
}

#[test]
fn walks_match_brute_force() {
    let mut r = Rng(42);
    for round in 0..60 {
        let n = 2 + r.n(7);
        let m = r.n(13);
        let (db, es) = random(&mut r, n, m);
        for (dir, l, rr) in [(0u8, "-", "->"), (1, "<-", "-"), (2, "-", "-")] {
            for (typ, name) in [(None, ""), (Some(0), ":T0")] {
                let max = 1 + r.n(4) as usize;
                let want = trails(&es, n, dir, typ, max);
                let ctx = format!("round {round} n {n} {l}[{name}*1..{max}]{rr} {es:?}");
                // every trail, counted
                let mut by: HashMap<(u64, u64), u64> = HashMap::new();
                want.iter().for_each(|(k, c)| *by.entry((k.0, k.1)).or_default() += c);
                let got = q(&db, &format!("MATCH (a:N){l}[{name}*1..{max}]{rr}(b) RETURN a.k, b.k, count(*)"));
                assert_eq!(
                    set(got),
                    by.iter().map(|(k, c)| json!([k.0, k.1, c]).to_string()).collect(),
                    "trails {ctx}"
                );
                // the breadth-first shortcut finds exactly the same ends
                let got = db
                    .query(&format!("MATCH (a:N){l}[{name}*1..{max}]{rr}(b) RETURN DISTINCT a.k, b.k"), json!({}))
                    .unwrap();
                assert!(got.trace.ops.iter().any(|o| o.0.name == "ReachExpand"));
                assert_eq!(set(got.rows), by.keys().map(|k| json!([k.0, k.1]).to_string()).collect(), "reach {ctx}");
                // fixed length
                let got = q(&db, &format!("MATCH (a:N){l}[{name}]{rr}(){l}[{name}]{rr}(b) RETURN a.k, b.k, count(*)"));
                let two = trails(&es, n, dir, typ, 2);
                assert_eq!(
                    set(got),
                    two.iter().filter(|x| x.0 .2 == 2).map(|(k, c)| json!([k.0, k.1, c]).to_string()).collect(),
                    "two {ctx}"
                );
                // shortest paths
                let got = q(&db, &format!("MATCH (a:N), (b:N) WHERE a.k <> b.k MATCH p = shortestPath((a){l}[{name}*..{max}]{rr}(b)) RETURN a.k, b.k, length(p)"));
                let mut best: HashMap<(u64, u64), usize> = HashMap::new();
                want.keys().filter(|k| k.0 != k.1).for_each(|k| {
                    let e = best.entry((k.0, k.1)).or_insert(k.2);
                    *e = (*e).min(k.2);
                });
                assert_eq!(
                    set(got),
                    best.iter().map(|(k, c)| json!([k.0, k.1, c]).to_string()).collect(),
                    "shortest {ctx}"
                );
            }
        }
    }
}

#[test]
fn indexes_never_change_answers() {
    let mut r = Rng(9);
    let (a, b) = (mem(), mem());
    q(&b, "CREATE INDEX FOR (n:V) ON (n.x)");
    let vals = [
        "1",
        "1.0",
        "2",
        "-3",
        "0.5",
        "-0.0",
        "0",
        "'a'",
        "'ab'",
        "'b'",
        "''",
        "true",
        "false",
        "null",
        "[1]",
        "9007199254740993",
        "9007199254740992.0",
        "-1.5",
        "1e300",
    ];
    for i in 0..300 {
        let v = vals[r.n(vals.len() as u64) as usize];
        for db in [&a, &b] {
            q(db, &format!("CREATE (:V {{x: {v}, i: {i}}})"));
        }
    }
    for _ in 0..600 {
        let mut p = || {
            let v = vals[r.n(vals.len() as u64) as usize];
            match r.n(8) {
                0 => format!("n.x = {v}"),
                1 => format!("n.x < {v}"),
                2 => format!("n.x >= {v}"),
                3 => format!("{v} < n.x"),
                4 => format!("n.x <= {v}"),
                5 => format!("n.x IN [{v}, {}]", vals[r.n(vals.len() as u64) as usize]),
                6 => format!("n.x STARTS WITH {}", ["'a'", "''", "'ab'"][r.n(3) as usize]),
                _ => format!("n.x > {v}"),
            }
        };
        let s = format!("MATCH (n:V) WHERE {} AND {} RETURN n.i ORDER BY n.i", p(), p());
        assert_eq!(q(&a, &s), q(&b, &s), "{s}");
    }
}

#[test]
fn random_writes_keep_every_table_in_step() {
    let mut r = Rng(77);
    let db = mem();
    for s in [
        "CREATE INDEX FOR (n:A) ON (n.x)",
        "CREATE UNIQUE INDEX FOR (n:B) ON (n.u)",
        "CREATE TEXT INDEX FOR (n:A) ON (n.t)",
        "CREATE VECTOR INDEX FOR (n:B) ON (n.v) DIM 2",
    ] {
        q(&db, s);
    }
    let words = ["red apple", "green apples", "blue", "", "red red wine"];
    let mut failed = 0;
    for i in 0..1500 {
        let (x, y) = (r.n(40), r.n(40));
        let w = words[r.n(5) as usize];
        let s = match r.n(12) {
            0..=2 => format!("CREATE (:A {{x: {x}, t: '{w}'}})"),
            3 => format!("CREATE (:B {{u: {x}, v: [{x}, {y}]}})"),
            4 => format!("MATCH (a:A {{x: {x}}}) SET a.x = {y}, a.t = '{w}'"),
            5 => format!("MATCH (a:A {{x: {x}}}) SET a:B, a.u = {y}"),
            6 => format!("MATCH (a:B {{u: {x}}}) REMOVE a:B SET a.v = null"),
            7 | 8 => format!("MATCH (a {{x: {x}}}), (b {{x: {y}}}) WITH a, b LIMIT 3 CREATE (a)-[:R {{i: {i}}}]->(b)"),
            9 => format!("MATCH (a:A {{x: {x}}})-[r]->() DELETE r"),
            10 => format!("MATCH (a {{x: {x}}}) DETACH DELETE a"),
            _ => format!("MATCH (a:A {{x: {x}}}) SET a.t = 'changed' WITH a SET a.z = 1 / (a.x - {y})"),
        };
        failed += db.query(&s, json!({})).is_err() as u32;
        if i % 100 == 0 {
            sound(&db);
        }
    }
    sound(&db);
    assert!(failed > 20, "only {failed} statements rolled back");
}

/// With several indexes to choose from, the choice is made while the query runs. It must never change the answer.
#[test]
fn choosing_between_indexes_never_changes_answers() {
    let mut r = Rng(31);
    let (a, b) = (mem(), mem());
    for p in ["x", "y", "z"] {
        q(&b, &format!("CREATE INDEX FOR (n:V) ON (n.{p})"));
    }
    q(&b, "CREATE INDEX FOR (n:W) ON (n.y)");
    let vals = ["1", "1.0", "2", "3", "-3", "0.5", "'a'", "'ab'", "true", "null", "[1]", "[1, null]"];
    for i in 0..400 {
        let mut v = |skew: u64| vals[(r.n(vals.len() as u64) * r.n(2).max(skew)) as usize];
        let row = format!(
            "CREATE (:V{} {{x: {}, y: {}, z: {}, i: {i}}})",
            if i % 3 == 0 { ":W" } else { "" },
            v(0),
            v(1),
            v(1)
        );
        q(&a, &row);
        q(&b, &row);
    }
    let mut picks = 0;
    for _ in 0..1500 {
        let mut p = || {
            let (v, w) = (vals[r.n(vals.len() as u64) as usize], vals[r.n(vals.len() as u64) as usize]);
            let k = ["x", "y", "z"][r.n(3) as usize];
            match r.n(7) {
                0 | 1 => format!("n.{k} = {v}"),
                2 => format!("n.{k} < {v}"),
                3 => format!("n.{k} >= {v}"),
                4 => format!("n.{k} IN [{v}, {w}]"),
                5 => format!("n.{k} = u"),
                _ => format!("n.{k} STARTS WITH 'a'"),
            }
        };
        let (one, two, three) = (p(), p(), p());
        let s = format!("UNWIND [1, 'ab', null, [1], 3] AS u MATCH (n:{}) WHERE {} AND {} AND {} RETURN u, n.i ORDER BY n.i, toString(size(labels(n))), u", ["V", "V:W"][r.n(2) as usize], one, two, three);
        let (x, y) = (a.query(&s, J::Null).unwrap(), b.query(&s, J::Null).unwrap());
        assert_eq!(x.rows, y.rows, "{s}");
        picks += y.trace.ops.iter().any(|o| o.0.name == "IndexPick") as u32;
    }
    assert!(picks > 1000, "{picks}");
}
