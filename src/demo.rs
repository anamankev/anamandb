//! A small made-up data set for trying things out.
use crate::db::params;
use crate::{Db, Opts, Res};
use serde_json::{json, Value as J};

/// Words hashed into 64 dimensions: enough to show vector search without a model.
pub fn toy_embedding(s: &str) -> Vec<f64> {
    let mut v = vec![0.0; 64];
    for w in s.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() > 2) {
        for g in w.as_bytes().windows(3) {
            let h = g.iter().fold(17u64, |h, b| h.wrapping_mul(1099511628211) ^ *b as u64);
            v[(h % 64) as usize] += if h >> 40 & 1 == 0 { 1.0 } else { -1.0 };
        }
    }
    v
}

pub fn load(db: &Db) -> Res<()> {
    if db.query("MATCH (n) RETURN count(*)", J::Null)?.rows[0][0] != 0 {
        return Err("this file already has data in it".into());
    }
    let mut s = 11u64;
    let mut r = |n: u64| {
        s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (s >> 33) % n
    };
    let first = [
        "Ada", "Alan", "Grace", "Edsger", "Barbara", "Donald", "Leslie", "Radia", "Ken", "Dennis", "Margaret", "Tony",
        "Frances", "John", "Niklaus", "Shafi",
    ];
    let team = ["Storage", "Query", "Search", "Networking", "Console"];
    let people: Vec<J> = (0..2000).map(|i| json!({"id": i, "name": format!("{} {}", first[r(16) as usize], i), "team": team[r(5) as usize], "age": 20 + r(45)})).collect();
    let follows: Vec<J> =
        (0..16000).map(|_| json!([r(2000), (r(2000) * r(2000)) / 2000])).filter(|e| e[0] != e[1]).collect();
    let notes = [
        ("Durability", "Every commit is synced to disk before the client hears OK"),
        ("Durability", "After a crash the last committed snapshot is what opens"),
        ("Durability", "Simulated power loss drops random unsynced writes and reopens"),
        ("Queries", "The planner starts at the cheapest node and expands along rare relationships"),
        ("Queries", "Rows flow in batches so timing every operator costs almost nothing"),
        ("Queries", "Shortest path grows a search from both ends at once"),
        ("Search", "Vector search finds passages that point in a similar direction"),
        ("Search", "Keyword ranking rewards rare words in short passages"),
        ("Search", "Rank fusion merges keyword and vector results without comparing scores"),
        ("Tuning", "An index is kept only when it makes the slow query faster"),
        ("Tuning", "Scans that read many nodes to keep a few are the first thing to fix"),
        ("Snapshots", "Readers never block the writer and always see one moment in time"),
    ];
    let notes: Vec<J> =
        notes.iter().map(|(t, b)| json!({"topic": t, "body": b, "emb": toy_embedding(b), "by": r(2000)})).collect();
    for (q, p) in [
        ("CREATE TEXT INDEX FOR (p:Passage) ON (p.body)", J::Null),
        ("CREATE VECTOR INDEX FOR (p:Passage) ON (p.emb) DIM 64", J::Null),
        ("UNWIND $rows AS r CREATE (p:Person) SET p = r", json!({ "rows": people })),
        ("CREATE UNIQUE INDEX FOR (p:Person) ON (p.id)", J::Null),
        ("UNWIND $rows AS r MATCH (a:Person {id: r[0]}), (b:Person {id: r[1]}) CREATE (a)-[:FOLLOWS]->(b)", json!({ "rows": follows })),
        ("UNWIND $rows AS r MATCH (a:Person {id: r.by}) MERGE (t:Topic {name: r.topic}) CREATE (a)-[:WROTE]->(p:Passage {body: r.body, emb: r.emb})-[:ABOUT]->(t)", json!({ "rows": notes })),
    ] {
        db.run(q, params(&p)?, &Opts { quiet: true, ..Default::default() })?;
    }
    Ok(())
}
