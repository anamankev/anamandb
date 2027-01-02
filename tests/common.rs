#![allow(dead_code)]
use hopdb::*;
use serde_json::{json, Value as J};

pub fn mem() -> Db {
    Db::with(redb::Database::builder().create_with_backend(redb::backends::InMemoryBackend::new()).unwrap()).unwrap()
}
pub fn q(db: &Db, s: &str) -> Vec<Vec<J>> {
    qp(db, s, json!({}))
}
pub fn qp(db: &Db, s: &str, p: J) -> Vec<Vec<J>> {
    db.query(s, p).unwrap_or_else(|e| panic!("{s}\n  {e}")).rows
}
pub fn one(db: &Db, s: &str) -> J {
    let r = q(db, s);
    assert_eq!(r.len(), 1, "{s}: {r:?}");
    r[0][0].clone()
}
pub fn err(db: &Db, s: &str) -> Error {
    match db.query(s, json!({})) {
        Err(e) => e,
        Ok(r) => panic!("{s} should fail, returned {:?}", r.rows),
    }
}
pub fn sound(db: &Db) {
    let bad = db.check().unwrap();
    assert!(bad.is_empty(), "{bad:?}");
}
pub struct Rng(pub u64);
impl Rng {
    pub fn n(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) % n
    }
}
