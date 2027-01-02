//! One test per reproduced finding. Each asserts the correct behaviour, so each fails today.
mod common;
use common::*;
use hopdb::Opts;
use serde_json::{json, Value as J};
use std::time::{Duration, Instant};

fn s(q: &str) -> (String, hopdb::db::Params) {
    (q.to_string(), Default::default())
}

#[test]
fn f01_rolled_back_label_leaves_no_plan() {
    let db = mem();
    assert!(db
        .transaction(
            vec![s("CREATE (:Secret {v:1})"), s("MATCH (n:Secret) RETURN n.v"), s("RETURN 1/0")],
            &Opts::default()
        )
        .is_err());
    q(&db, "CREATE (:Public {v:2})");
    assert_eq!(json!(q(&db, "MATCH (n:Secret) RETURN n.v")), json!([]));
}
#[test]
fn f01_rolled_back_index_leaves_no_plan() {
    let db = mem();
    q(&db, "UNWIND range(1,5) AS i CREATE (:A {x:i, y:100+i})");
    assert!(db
        .transaction(
            vec![s("CREATE INDEX FOR (n:A) ON (n.x)"), s("MATCH (n:A {x:3}) RETURN n.y"), s("RETURN 1/0")],
            &Opts::default()
        )
        .is_err());
    q(&db, "CREATE INDEX FOR (n:A) ON (n.y)");
    assert_eq!(json!(q(&db, "MATCH (n:A {x:3}) RETURN n.y")), json!([[103]]));
}
#[test]
fn f02_variable_length_order_does_not_depend_on_the_planner() {
    let db = mem();
    q(&db, "UNWIND range(1,50) AS i CREATE (:Z {k:i})");
    q(&db, "CREATE (:S {n:1})-[:R {w:1}]->(:S {n:2})-[:R {w:2}]->(:S {n:3})-[:R {w:3}]->(:T {n:4})");
    assert_eq!(
        json!(q(&db, "MATCH p = (a:S {n:1})-[r:R*1..3]->(b:T) RETURN [x IN nodes(p) | x.n], [x IN r | x.w]")),
        json!([[[1, 2, 3, 4], [1, 2, 3]]])
    );
}
#[test]
fn f03_drop_index_only_drops_the_kind_named() {
    let db = mem();
    q(&db, "CREATE UNIQUE INDEX FOR (u:U) ON (u.id)");
    let _ = db.query("DROP VECTOR INDEX FOR (u:U) ON (u.id)", J::Null);
    assert_eq!(json!(q(&db, "SHOW INDEXES")), json!([["U", "id", "unique"]]));
}
#[test]
fn f03_tuner_leaves_the_users_text_index_alone() {
    let db = mem();
    q(&db, "CREATE TEXT INDEX FOR (p:P) ON (p.body)");
    q(&db, "UNWIND range(1,500) AS i CREATE (:P {body: 'word' + toString(i)})");
    q(&db, "MATCH (p:P) WHERE p.body = 'word7' UNWIND range(1,300000) AS i WITH p, sum(i) AS s RETURN p.body, s");
    assert_eq!(db.tune(&Opts::default()).unwrap()[0]["kept"], json!(false));
    assert_eq!(json!(q(&db, "SHOW INDEXES")), json!([["P", "body", "text"]]));
}
#[test]
fn f04_vector_search_after_deletes() {
    let db = mem();
    q(&db, "CREATE VECTOR INDEX FOR (p:P) ON (p.e) DIM 4");
    q(&db, "UNWIND range(1,130) AS i CREATE (:P {g:'near', e:[1.0, i*0.001, 0.0, 0.0]})");
    q(&db, "UNWIND range(1,1500) AS i CREATE (:P {g:'far', e:[0.3, 0.1, 1.0, i*0.001]})");
    q(&db, "MATCH (p:P {g:'near'}) DELETE p");
    assert_eq!(q(&db, "CALL vector.search('P','e',[1,0,0,0],5)").len(), 5);
}
#[test]
fn f04_vector_search_with_identical_vectors() {
    let db = mem();
    q(&db, "CREATE VECTOR INDEX FOR (p:P) ON (p.e) DIM 4");
    q(&db, "UNWIND range(1,2000) AS i CREATE (:P {g:'same', e:[1.0,0.0,0.0,0.0]})");
    q(&db, "UNWIND range(1,50) AS i CREATE (:P {g:'other', e:[0.0,1.0,0.0,i*0.01]})");
    let r = q(&db, "CALL vector.search('P','e',[0,1,0,0],10) YIELD node, score RETURN DISTINCT node.g");
    assert_eq!(json!(r), json!([["other"]]));
}
#[test]
fn f04_vector_search_with_identical_vectors_returns_k() {
    let db = mem();
    q(&db, "CREATE VECTOR INDEX FOR (p:P) ON (p.e) DIM 4");
    q(&db, "UNWIND range(1,2000) AS i CREATE (:P {g:'same', e:[1.0,0.0,0.0,0.0]})");
    assert_eq!(q(&db, "CALL vector.search('P','e',[1,0,0,0],100)").len(), 100);
}
#[test]
fn f05_parenthesised_comparisons() {
    let db = mem();
    assert_eq!(one(&db, "RETURN (1 < 2) = true AS x"), json!(true));
    assert_eq!(one(&db, "RETURN (1 = 1) = (2 = 2) AS x"), json!(true));
}
#[test]
fn f05_long_comparison_chain() {
    assert_eq!(one(&mem(), "RETURN 1 < 2 < 3 < 4 AS x"), json!(true));
}
#[test]
fn f08_list_functions_respect_the_time_limit() {
    let o = Opts { timeout: Duration::from_millis(200), read_only: true, ..Default::default() };
    let t = Instant::now();
    let e = mem()
        .run("WITH range(1,8000) AS l RETURN size([x IN l WHERE any(y IN l WHERE y < 0)])", Default::default(), &o)
        .unwrap_err();
    assert!(e.code == "timeout" && t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
}
#[test]
fn f08_one_slow_write_expression_blocks_every_writer() {
    let db = std::sync::Arc::new(mem());
    let d = db.clone();
    let o = Opts { timeout: Duration::from_millis(200), ..Default::default() };
    let h = std::thread::spawn(move || {
        d.run(
            "WITH range(1,8000) AS l CREATE (:X {v: size([x IN l WHERE any(y IN l WHERE y < 0)])})",
            Default::default(),
            &o,
        )
        .is_err()
    });
    std::thread::sleep(Duration::from_millis(50));
    let t = Instant::now();
    q(&db, "CREATE (:Y)");
    let waited = t.elapsed();
    h.join().unwrap();
    assert!(waited < Duration::from_secs(1), "{waited:?}");
}
#[test]
fn f09_parsing_is_not_exponential() {
    let db = mem();
    let e = (0..19).fold("1".to_string(), |x, _| format!("(a)-[{{k:{x}}}]"));
    let t = Instant::now();
    let _ = db.query(&format!("WITH 1 AS a RETURN {e}"), J::Null);
    assert!(t.elapsed() < Duration::from_millis(100), "{:?}", t.elapsed());
}
#[test]
fn f10_aggregate_over_a_list_variable_is_an_error() {
    let db = mem();
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        db.query("RETURN [x IN [1,2] | count(x)] AS y", J::Null).is_err()
    }));
    assert_eq!(r.ok(), Some(true));
}
#[test]
fn f11_unique_if_not_exists_over_a_plain_index() {
    let db = mem();
    q(&db, "CREATE INDEX FOR (u:U) ON (u.id)");
    if db.query("CREATE UNIQUE INDEX IF NOT EXISTS FOR (u:U) ON (u.id)", J::Null).is_ok() {
        assert!(db.query("UNWIND [1,1] AS i CREATE (:U {id:i})", J::Null).is_err());
    }
}
#[test]
fn f12_list_ranges_with_an_index() {
    let db = mem();
    q(&db, "CREATE (:V {x:[1,2]}), (:V {x:[3]}), (:V {x:5})");
    let before = q(&db, "MATCH (n:V) WHERE n.x >= [1] RETURN n.x");
    q(&db, "CREATE INDEX FOR (n:V) ON (n.x)");
    assert_eq!(q(&db, "MATCH (n:V) WHERE n.x >= [1] RETURN n.x"), before);
}
#[test]
fn f13_shortest_path_minimum() {
    let db = mem();
    q(&db, "CREATE (a:S {n:1})-[:R]->(b:S {n:2}), (a)-[:R]->(:S {n:3})-[:R]->(b)");
    // refusing a minimum above 1 is fine too
    if let Ok(r) =
        db.query("MATCH (a:S {n:1}), (b:S {n:2}) MATCH p = shortestPath((a)-[:R*2..5]->(b)) RETURN length(p)", J::Null)
    {
        assert_eq!(json!(r.rows), json!([[2]]));
    }
}
#[test]
fn f14_one_broken_tip_does_not_stop_the_tuner() {
    let db = mem();
    q(&db, "UNWIND range(1,2000) AS i CREATE (:A {x:i, y:1}), (:B {x:i})");
    q(&db, "MATCH (n:A) WHERE n.x = 5 RETURN 10 / n.y");
    q(&db, "MATCH (n:B) WHERE n.x = 5 RETURN n.x");
    q(&db, "MATCH (n:A {x:5}) SET n.y = 0");
    assert!(db.tune(&Opts::default()).is_ok());
}
#[test]
fn f15_merge_on_null() {
    let db = mem();
    let _ = db.query("MERGE (n:M {id:null})", J::Null);
    let _ = db.query("MERGE (n:M {id:null})", J::Null);
    assert!(one(&db, "MATCH (n:M) RETURN count(*)").as_u64().unwrap() < 2);
}
#[test]
fn f16_union_reads_are_charged_once() {
    let db = mem();
    q(&db, "UNWIND range(1,1000) AS i CREATE (:A {i:i})");
    let r =
        db.query("MATCH (n:A) RETURN count(*) AS c UNION ALL MATCH (n:Nope) RETURN count(*) AS c", J::Null).unwrap();
    let t = r.trace.ops.iter().find(|o| o.0.detail == "n:Nope").unwrap();
    assert_eq!(t.1.rows, 0);
}
#[test]
fn f18_large_unsigned_parameters_stay_distinct() {
    let r = mem().query("RETURN $a = $b AS x", json!({"a": 18446744073709551615u64, "b": 18446744073709551614u64}));
    assert!(r.is_err() || r.unwrap().rows[0][0] == json!(false));
}
#[test]
fn f04_deep_values_are_refused_not_stored() {
    let db = mem();
    let nest = |n: usize| (0..n).fold(json!(1), |a, _| json!([a]));
    assert!(db.query("CREATE (:D {v:$v})", json!({"v": nest(120)})).is_err());
    assert!(db.query("CREATE (:D)-[:R {v:$v}]->(:D)", json!({"v": nest(120)})).is_err());
    assert_eq!(json!(q(&db, "MATCH (n:D) RETURN count(*)")), json!([[0]]));
    db.query("CREATE (:D {v:$v})", json!({"v": nest(99)})).unwrap();
    assert_eq!(q(&db, "MATCH (n:D) RETURN n.v")[0][0], nest(99));
    sound(&db);
}
/// Each of these used to kill the process or fill its memory. Run on a thread as small as the server's.
#[test]
fn f05_hostile_reads_get_an_error() {
    std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(|| {
            let db = mem();
            q(&db, "UNWIND range(1,3) AS i CREATE (:A {i:i})");
            let mut hostile = vec![
                format!("MATCH (a:A) {} RETURN 1", "WITH a MATCH (a) ".repeat(20000)),
                format!("{} RETURN 1", "UNWIND [1] AS x WITH 1 AS y ".repeat(20000)),
                format!("WITH [1] AS x {} RETURN x", "WITH [x] AS x ".repeat(5000)),
                format!("WITH [1] AS x {} RETURN size(x)", "WITH collect(x) AS x ".repeat(5000)),
                format!("WITH 'aaaaaaaaaaaaaaaa' AS x {} RETURN size(x)", "WITH x + x AS x ".repeat(60)),
                format!("WITH range(1,1000) AS x {} RETURN size(x)", "WITH x + x AS x ".repeat(60)),
            ];
            let big = "a".repeat(1 << 16);
            hostile.push(format!("RETURN size(replace('{big}', 'a', '{big}'))"));
            hostile.push(format!("RETURN size(replace('{big}', '', '{big}'))"));
            hostile.push(format!("UNWIND range(1,100000) AS i RETURN '{big}' + toString(i) AS s ORDER BY s"));
            hostile.push(format!("UNWIND range(1,100000) AS i RETURN size(collect('{big}' + toString(i)))"));
            hostile.push("RETURN size([a IN range(1,100000) | [b IN range(1,100000) | b]])".into());
            for h in hostile {
                let t = Instant::now();
                let r = db.query(&h, J::Null);
                assert!(r.is_err(), "{} should be refused", &h[..80.min(h.len())]);
                assert!(t.elapsed() < Duration::from_secs(8), "{} took {:?}", &h[..80.min(h.len())], t.elapsed());
            }
            // ordinary long queries still work
            assert_eq!(
                json!(q(&db, &format!("WITH 0 AS x {} RETURN x", "WITH x + 1 AS x ".repeat(300)))),
                json!([[300]])
            );
            assert_eq!(q(&db, &format!("MATCH (a:A {{i:1}}) {} RETURN a.i", "MATCH (a) ".repeat(400))).len(), 1);
        })
        .unwrap()
        .join()
        .unwrap();
}
#[test]
fn f12_whole_number_float_finds_a_node_by_id() {
    let db = mem();
    q(&db, "CREATE (:A {x:1})");
    let id = one(&db, "MATCH (a:A) RETURN id(a)").as_u64().unwrap();
    assert_eq!(q(&db, &format!("MATCH (a) WHERE id(a) = {id}.0 RETURN a.x")).len(), 1);
}
#[test]
fn f19_check_notices_wrong_values() {
    let db = |f: &dyn Fn(&redb::Database)| -> Vec<String> {
        let p = std::env::temp_dir().join(format!("hopdb-check-{}.hop", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let path = p.to_str().unwrap();
        {
            let d = hopdb::Db::open(path).unwrap();
            q(&d, "CREATE TEXT INDEX FOR (a:A) ON (a.t)");
            q(&d, "CREATE VECTOR INDEX FOR (a:A) ON (a.v) DIM 2");
            q(&d, "CREATE (:A {t:'red red fish', v:[1,0]})-[:R]->(:A {t:'blue fish', v:[0,1]})");
            sound(&d);
        }
        f(&redb::Database::create(&p).unwrap());
        let bad = hopdb::Db::open(path).unwrap().check().unwrap();
        std::fs::remove_file(&p).unwrap();
        bad
    };
    let flip = |table: &str| {
        let t: redb::TableDefinition<&[u8], &[u8]> = redb::TableDefinition::new(table);
        db(&|d| {
            let w = d.begin_write().unwrap();
            {
                let mut t = w.open_table(t).unwrap();
                let (k, mut v) = {
                    use redb::ReadableTable;
                    let (k, v) = t.first().unwrap().unwrap();
                    (k.value().to_vec(), v.value().to_vec())
                };
                v[0] ^= 1;
                t.insert(&k[..], &v[..]).unwrap();
            }
            w.commit().unwrap();
        })
    };
    for t in ["ft", "ftdoc", "vec"] {
        assert!(!flip(t).is_empty(), "a wrong value in {t} went unnoticed");
    }
}
#[test]
fn f20_failed_queries_leave_a_trace() {
    let db = mem();
    err(&db, "RETURN 1/0");
    err(&db, "CREATE (:A {x:1/0})");
    let slow = db.run(
        "UNWIND range(1,100000) AS i UNWIND range(1,100000) AS j RETURN count(j)",
        Default::default(),
        &Opts { timeout: Duration::from_millis(50), ..Default::default() },
    );
    assert_eq!(slow.unwrap_err().code, "timeout");
    let errors: Vec<String> = db.traces().iter().filter_map(|t| t.error.clone()).collect();
    assert!(errors.len() == 3 && errors[0].contains("time limit"), "{errors:?}");
}
#[test]
fn f21_plurals_and_past_tenses_match() {
    let db = mem();
    q(&db, "CREATE TEXT INDEX FOR (d:D) ON (d.t)");
    q(&db, "CREATE (:D {t:'the cache stored it'}), (:D {t:'caches store things'}), (:D {t:'nothing here'})");
    assert_eq!(q(&db, "CALL text.search('D','t','cached storing',10)").len(), 2);
}

#[test]
fn auto_tune_waits_for_a_second_scan_and_does_not_retry_what_did_not_help() {
    let db = mem();
    q(&db, "UNWIND range(1,500) AS i CREATE (:P {body: 'word' + toString(i)})");
    // the scan is a tiny part of this, so an index can't make it 1.5 times faster
    let slow = "MATCH (p:P) WHERE p.body = 'word7' UNWIND range(1,200000) AS i WITH p, sum(i) AS s RETURN p.body, s";
    q(&db, slow);
    assert!(db.auto_tune(&Opts::default()).unwrap().is_empty());
    q(&db, slow);
    assert_eq!(db.auto_tune(&Opts::default()).unwrap()[0]["kept"], json!(false));
    q(&db, slow);
    q(&db, slow);
    assert!(db.auto_tune(&Opts::default()).unwrap().is_empty());
    assert_eq!(db.tuned().len(), 1);
}

#[test]
fn a_new_index_does_not_mislead_another_query() {
    let db = mem();
    q(&db, "UNWIND range(0, 19999) AS i CREATE (:Job {ts: i, status: CASE WHEN i % 400 = 0 THEN 'failed' ELSE 'active' END})");
    q(&db, "CREATE INDEX FOR (j:Job) ON (j.ts)");
    let ask = "MATCH (j:Job) WHERE j.status = 'active' AND j.ts >= 19990 RETURN count(j) AS n";
    let reads = || {
        let r = db.query(ask, J::Null).unwrap();
        assert_eq!(r.rows, [[json!(10)]]);
        r.trace.ops.iter().map(|o| o.1.rows + o.1.gets + o.1.seeks).sum::<u64>()
    };
    let before = reads();
    q(&db, "CREATE INDEX FOR (j:Job) ON (j.status)");
    let after = reads();
    assert!(after < before * 4 + 100, "{before} reads became {after}");
    // the other way round the status is what narrows it down
    let r = db.query("MATCH (j:Job) WHERE j.status = 'failed' AND j.ts >= 0 RETURN count(j)", J::Null).unwrap();
    assert_eq!(r.rows, [[json!(50)]]);
    assert!(r.trace.ops[0].1.note.contains("used status"), "{}", r.trace.text());
    // and between two nodes, it starts at the one with few
    q(&db, "CREATE (:Box {id: 1})");
    q(&db, "MATCH (j:Job {ts: 7}), (b:Box) CREATE (j)-[:IN]->(b)");
    let r = db.query("MATCH (j:Job {status: 'active'})-[:IN]->(b:Box) RETURN j.ts", J::Null).unwrap();
    assert_eq!(r.rows, [[json!(7)]]);
    assert!(r.trace.ops.iter().map(|o| o.1.rows).sum::<u64>() < 50, "{}", r.trace.text());
}

#[test]
fn indexes_the_tuner_made_give_way_to_the_users() {
    let db = mem();
    q(&db, "UNWIND range(0, 4999) AS i CREATE (:P {id: i, age: i % 1000})");
    let ask = "MATCH (p:P) WHERE p.age = 7 RETURN count(p)";
    let kinds = || db.query("SHOW INDEXES", J::Null).unwrap().rows;
    for _ in 0..3 {
        q(&db, ask);
    }
    assert_eq!(db.tune(&Opts::default()).unwrap()[0]["kept"], json!(true));
    q(&db, "CREATE INDEX FOR (p:P) ON (p.age)"); // not a conflict: it becomes theirs
    assert!(db.query("CREATE INDEX FOR (p:P) ON (p.age)", J::Null).is_err());
    let tuner = Opts { tuner: true, ..Default::default() };
    db.run("DROP INDEX FOR (p:P) ON (p.age)", Default::default(), &tuner).unwrap();
    assert_eq!(kinds(), [[json!("P"), json!("age"), json!("range")]]);
    // a unique index takes the place of a plain one, and then does its job
    q(&db, "CREATE INDEX FOR (p:P) ON (p.id)");
    q(&db, "CREATE UNIQUE INDEX FOR (p:P) ON (p.id)");
    q(&db, "CREATE INDEX IF NOT EXISTS FOR (p:P) ON (p.id)");
    assert_eq!(kinds().len(), 2);
    assert!(db.query("CREATE (:P {id: 1})", J::Null).is_err());
    assert!(db.query("CREATE UNIQUE INDEX FOR (p:P) ON (p.age)", J::Null).is_err()); // not unique, so nothing changes
    assert_eq!(kinds().len(), 2);
    assert!(db.check().unwrap().is_empty());
}

#[test]
fn readers_can_not_make_the_tuner_change_the_database() {
    let db = mem();
    q(&db, "UNWIND range(0, 4999) AS i CREATE (:P {age: i % 1000})");
    let ask = |read_only| {
        for _ in 0..3 {
            db.run(
                "MATCH (p:P) WHERE p.age = 7 RETURN count(p)",
                Default::default(),
                &Opts { read_only, ..Default::default() },
            )
            .unwrap();
        }
    };
    ask(true);
    assert!(db.auto_tune(&Opts::default()).unwrap().is_empty());
    assert_eq!(db.advice().len(), 1); // but the advice is there for whoever may act on it
    ask(false);
    assert_eq!(db.auto_tune(&Opts::default()).unwrap()[0]["kept"], json!(true));
}

#[test]
fn averages_of_big_numbers_and_lists_with_gaps() {
    let db = mem();
    let one = |q: &str| db.query(q, J::Null).unwrap().rows[0][0].clone();
    assert_eq!(one("UNWIND [9000000000000000000, 9000000000000000000] AS x RETURN avg(x)"), json!(9e18));
    assert!(db.query("UNWIND [9000000000000000000, 9000000000000000000] AS x RETURN sum(x)", J::Null).is_err());
    assert_eq!(
        one("UNWIND [9000000000000000000, 9000000000000000000, -9000000000000000000] AS x RETURN sum(x)"),
        json!(9000000000000000000i64)
    );
    assert_eq!(
        (one("RETURN [1, null] = [1, null]"), one("RETURN [1, null] = [2, null]"), one("RETURN [1, 2] = [1, 2.0]")),
        (J::Null, json!(false), json!(true))
    );
}

#[test]
fn a_write_that_waited_too_long_is_not_carried_out() {
    let db = std::sync::Arc::new(mem());
    let d = db.clone();
    let hog = std::thread::spawn(move || {
        d.run(
            "UNWIND range(1, 100000) AS i CREATE (:X {i: i})",
            Default::default(),
            &Opts { timeout: std::time::Duration::from_secs(20), ..Default::default() },
        )
    });
    std::thread::sleep(std::time::Duration::from_millis(30));
    let e = db.run(
        "CREATE (:Late)",
        Default::default(),
        &Opts { timeout: std::time::Duration::from_millis(1), ..Default::default() },
    );
    hog.join().unwrap().unwrap();
    assert_eq!(e.unwrap_err().code, "timeout");
    assert_eq!(q(&db, "MATCH (l:Late) RETURN count(l)")[0][0], json!(0));
}

#[test]
fn a_read_stops_when_its_client_is_gone() {
    let db = mem();
    q(&db, "UNWIND range(0, 2999) AS i CREATE (:P {age: i})");
    let gone = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let opts = Opts { cancel: Some(gone.clone()), ..Default::default() };
    let t = std::time::Instant::now();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(100));
        gone.store(true, std::sync::atomic::Ordering::Relaxed);
    });
    let e = db.run("MATCH (a:P), (b:P), (c:P) RETURN count(*)", Default::default(), &opts).unwrap_err();
    assert_eq!(e.code, "cancelled");
    assert!(t.elapsed().as_secs() < 5);
}
