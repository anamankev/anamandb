//! Simulated power loss: a disk that keeps only a random subset of the writes made since the last
//! sync. Everything acknowledged must come back, and nothing half done.
mod common;
use common::*;
use hopdb::fault::{Disk, Faulty as Fake};
use serde_json::json;
use std::sync::{Arc, Mutex};

#[test]
fn acknowledged_writes_survive_power_loss() {
    let mut r = Rng(5);
    let mut cuts = 0;
    for _ in 0..12 {
        let disk = Arc::new(Mutex::new(Disk::new(vec![], 1 + r.n(1 << 40))));
        let open = |d: &Arc<Mutex<Disk>>| {
            hopdb::Db::with(
                redb::Database::builder().set_cache_size(4 << 20).create_with_backend(Fake(d.clone())).unwrap(),
            )
            .unwrap()
        };
        let db = Arc::new(open(&disk));
        q(&db, "CREATE UNIQUE INDEX FOR (n:N) ON (n.i)");
        q(&db, "CREATE (:N {i: 0})");
        // a photographer copies the disk at random moments, noting first what was acknowledged
        let acked = Arc::new(Mutex::new(0u64));
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let w = {
            let (db, acked, stop) = (db.clone(), acked.clone(), stop.clone());
            std::thread::spawn(move || {
                let mut i = 0;
                while !stop.load(std::sync::atomic::Ordering::Relaxed) && i < 400 {
                    i += 1;
                    qp(&db, "MATCH (a:N {i: $p}) CREATE (a)-[:NEXT]->(:N {i: $i})", json!({"p": i - 1, "i": i}));
                    *acked.lock().unwrap() = i;
                }
            })
        };
        let mut shots = vec![];
        for _ in 0..12 {
            std::thread::sleep(std::time::Duration::from_micros(200 + r.n(4000)));
            let known = *acked.lock().unwrap();
            shots.push((known, disk.lock().unwrap().cut()));
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        w.join().unwrap();
        for (known, image) in shots {
            let d = Arc::new(Mutex::new(Disk::new(image, 1)));
            let db = open(&d);
            let n = one(&db, "MATCH (n:N) RETURN max(n.i)").as_u64().unwrap();
            assert!(n >= known, "write {known} was acknowledged, only {n} came back");
            assert_eq!(one(&db, "MATCH (:N)-[r:NEXT]->(:N) RETURN count(r)"), json!(n));
            sound(&db);
            cuts += 1;
        }
    }
    assert_eq!(cuts, 144);
}

#[test]
fn plug_pulled_inside_a_commit() {
    let mut early = 0;
    for seed in 1..=200 {
        let (acked, back, bad) = hopdb::fault::pull_the_plug(seed).unwrap();
        assert!(back >= acked && back <= acked + 1, "seed {seed}: {acked} acknowledged, {back} came back");
        assert!(bad.is_empty(), "seed {seed}: {bad:?}");
        early += (back == acked) as u32;
    }
    assert!(early > 20 && early < 200, "cuts should land on both sides of the commit point: {early}");
}
