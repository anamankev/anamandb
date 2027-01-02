//! cargo run --release --example bench -- DIR     (then: python3 bench/sqlite.py DIR)
//! 50,000 people, 500,000 random edges; every client commit is synced to disk.
use hopdb::{db::params, Db, Opts};
use serde_json::{json, Value as J};
use std::io::Write;
use std::sync::Arc;
use std::time::Instant;

const N: u64 = 50_000;
struct R(u64);
impl R {
    fn n(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) % n
    }
}
fn show(name: &str, mut v: Vec<f64>) {
    v.sort_by(f64::total_cmp);
    println!("{name:<44} p50 {:>9.1} us   p99 {:>9.1} us", v[v.len() / 2], v[v.len() * 99 / 100]);
}

fn main() {
    let dir = std::env::args().nth(1).expect("a directory for the data");
    let path = format!("{dir}/bench.hop");
    let _ = std::fs::remove_file(&path);
    let db = Arc::new(Db::open(&path).unwrap());
    let run = |q: &str, p: J| {
        db.run(q, params(&p).unwrap(), &Opts { timeout: std::time::Duration::from_secs(300), ..Default::default() })
            .unwrap()
    };
    let mut r = R(1);
    let t = Instant::now();
    run("UNWIND range(0, $n - 1) AS i CREATE (:P {id: i, name: 'person ' + toString(i)})", json!({"n": N}));
    run("CREATE UNIQUE INDEX FOR (p:P) ON (p.id)", J::Null);
    let mut f = std::io::BufWriter::new(std::fs::File::create(format!("{dir}/edges.csv")).unwrap());
    for _ in 0..10 {
        let es: Vec<J> = (0..50_000)
            .map(|_| {
                let (a, b) = (r.n(N), r.n(N));
                writeln!(f, "{a},{b}").unwrap();
                json!([a, b])
            })
            .collect();
        run("UNWIND $e AS e MATCH (a:P {id: e[0]}), (b:P {id: e[1]}) CREATE (a)-[:F]->(b)", json!({ "e": es }));
    }
    drop(f);
    let load = t.elapsed().as_secs_f64();
    println!("loaded {N} nodes and 500,000 edges in {load:.1} s ({:.0} edges/s)", 500_000.0 / load);

    let starts: Vec<u64> = (0..1000).map(|i| i * 47 % N).collect();
    for (name, q, k) in [
        ("point read by id", "MATCH (p:P {id: $i}) RETURN p.name", 1000),
        ("1 hop, neighbour names", "MATCH (:P {id: $i})-[:F]->(b) RETURN b.name", 1000),
        ("2 hops, count paths", "MATCH (:P {id: $i})-[:F]->()-[:F]->(c) RETURN count(c)", 1000),
        ("3 hops, distinct people reached", "MATCH (:P {id: $i})-[:F*1..3]->(b) RETURN count(DISTINCT b)", 300),
        ("4 hops, distinct people reached", "MATCH (:P {id: $i})-[:F*1..4]->(b) RETURN count(DISTINCT b)", 60),
    ] {
        let (mut v, mut sum) = (vec![], 0);
        for i in &starts[..k] {
            let t = Instant::now();
            let x = run(q, json!({ "i": i }));
            v.push(t.elapsed().as_nanos() as f64 / 1000.0);
            sum += x.rows.first().and_then(|r| r[0].as_i64()).unwrap_or(0);
        }
        show(name, v);
        if sum > 0 {
            println!("{:<44} checksum {sum}", "");
        }
    }
    let v = starts[..300]
        .iter()
        .map(|i| {
            let t = Instant::now();
            run(
                "MATCH (a:P {id: $a}), (b:P {id: $b}) MATCH p = shortestPath((a)-[:F*..10]->(b)) RETURN length(p)",
                json!({"a": i, "b": (i * 31 + 7) % N}),
            );
            t.elapsed().as_nanos() as f64 / 1000.0
        })
        .collect();
    show("shortest path between random people", v);

    for clients in [1u64, 64] {
        let per = if clients == 1 { 500 } else { 100 };
        let t = Instant::now();
        let hs: Vec<_> = (0..clients)
            .map(|c| {
                let db = db.clone();
                std::thread::spawn(move || {
                    let mut r = R(c + 99);
                    for _ in 0..per {
                        db.query(
                            "MATCH (a:P {id: $a}), (b:P {id: $b}) CREATE (a)-[:G]->(b)",
                            json!({"a": r.n(N), "b": r.n(N)}),
                        )
                        .unwrap();
                    }
                })
            })
            .collect();
        hs.into_iter().for_each(|h| h.join().unwrap());
        println!(
            "durable edge writes, {clients:>2} clients{:<17} {:>9.0} commits/s",
            "",
            (clients * per) as f64 / t.elapsed().as_secs_f64()
        );
    }

    // vectors with some structure: 200 clusters in 128 dimensions
    let dim = 128;
    let g = |r: &mut R| (r.n(20001) as f64 / 10000.0) - 1.0;
    let cs: Vec<Vec<f64>> = (0..200).map(|_| (0..dim).map(|_| g(&mut r)).collect()).collect();
    let one = |r: &mut R| -> Vec<f64> {
        let c = &cs[r.n(200) as usize];
        c.iter().map(|x| x + 0.6 * g(r)).collect()
    };
    run("CREATE VECTOR INDEX FOR (d:D) ON (d.v) DIM 128", J::Null);
    let t = Instant::now();
    for _ in 0..10 {
        let rows: Vec<J> = (0..2000).map(|_| json!(one(&mut r))).collect();
        run("UNWIND $r AS v CREATE (:D {v: v})", json!({ "r": rows }));
    }
    println!("indexed 20,000 vectors of 128 dimensions in {:.1} s", t.elapsed().as_secs_f64());
    let qs: Vec<Vec<f64>> = (0..200).map(|_| one(&mut r)).collect();
    let (mut v, mut hit) = (vec![], 0);
    for q in &qs {
        let t = Instant::now();
        let a = run("CALL vector.search('D', 'v', $q, 10) YIELD node RETURN id(node)", json!({ "q": q }));
        v.push(t.elapsed().as_nanos() as f64 / 1000.0);
        let b = run("MATCH (d:D) RETURN id(d) ORDER BY similarity(d.v, $q) DESC LIMIT 10", json!({ "q": q }));
        hit += b.rows.iter().filter(|x| a.rows.contains(x)).count();
    }
    show("nearest 10 of 20,000 vectors", v);
    println!("{:<44} recall {:.1}%", "", hit as f64 / 20.0);
}
