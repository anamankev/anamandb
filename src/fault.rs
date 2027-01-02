//! A disk that loses power. It keeps what was synced and a random, sometimes torn, subset of what
//! was not. The tests use it, and so does the demonstration on the website.
use redb::{BackendError, StorageBackend};
use std::sync::{Arc, Mutex};

#[derive(Default, Debug)]
pub struct Disk {
    now: Vec<u8>,
    synced: Vec<u8>,
    since: Vec<(u64, Vec<u8>)>,
    rng: u64,
    /// disk operations left until the plug is pulled
    fuse: Option<u64>,
    /// what survived
    pub image: Option<Vec<u8>>,
}

impl Disk {
    pub fn new(image: Vec<u8>, seed: u64) -> Self {
        Disk { now: image.clone(), synced: image, rng: seed | 1, ..Default::default() }
    }
    fn rand(&mut self, n: u64) -> u64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng >> 11) % n
    }
    pub fn cut_after(&mut self, ops: u64) {
        self.fuse = Some(ops);
    }
    /// What a restart would find if the power went now.
    pub fn cut(&mut self) -> Vec<u8> {
        let mut v = self.synced.clone();
        v.resize(v.len().max(self.now.len()), 0);
        let all = self.rand(4) == 0; // often enough the disk did get everything down in time
        for (o, b) in std::mem::take(&mut self.since) {
            let keep = match self.rand(3) {
                _ if all => b.len(),
                0 => 0,
                1 => b.len(),
                _ => ((self.rand(b.len() as u64 / 512 + 1) * 512) as usize).min(b.len()),
            };
            v[o as usize..o as usize + keep].copy_from_slice(&b[..keep]);
            self.since.push((o, b));
        }
        v
    }
    fn tick(&mut self) {
        match self.fuse {
            Some(0) => {
                self.fuse = None;
                self.image = Some(self.cut());
            }
            Some(n) => self.fuse = Some(n - 1),
            None => {}
        }
    }
}

#[derive(Clone, Debug)]
pub struct Faulty(pub Arc<Mutex<Disk>>);
impl StorageBackend for Faulty {
    fn len(&self) -> Result<u64, BackendError> {
        Ok(self.0.lock().unwrap().now.len() as u64)
    }
    fn read(&self, o: u64, out: &mut [u8]) -> Result<(), BackendError> {
        out.copy_from_slice(&self.0.lock().unwrap().now[o as usize..o as usize + out.len()]);
        Ok(())
    }
    fn set_len(&self, n: u64) -> Result<(), BackendError> {
        self.0.lock().unwrap().now.resize(n as usize, 0);
        Ok(())
    }
    fn sync_data(&self) -> Result<(), BackendError> {
        let mut d = self.0.lock().unwrap();
        d.tick();
        d.synced = d.now.clone();
        d.since.clear();
        Ok(())
    }
    fn write(&self, o: u64, b: &[u8]) -> Result<(), BackendError> {
        let mut d = self.0.lock().unwrap();
        d.now[o as usize..o as usize + b.len()].copy_from_slice(b);
        d.since.push((o, b.to_vec()));
        d.tick();
        Ok(())
    }
}

/// One experiment: write rows until the plug is pulled at a random disk operation, then reopen
/// what survived. Returns (acknowledged, recovered, problems found).
pub fn pull_the_plug(seed: u64) -> crate::Res<(u64, u64, Vec<String>)> {
    use serde_json::{json, Value as J};
    let open = |d: &Arc<Mutex<Disk>>| -> crate::Res<crate::Db> {
        let raw = redb::Database::builder().set_cache_size(2 << 20).create_with_backend(Faulty(d.clone()))?;
        crate::Db::with(raw)
    };
    let disk = Arc::new(Mutex::new(Disk::new(vec![], seed.wrapping_mul(0x9E37_79B9_7F4A_7C15))));
    let db = open(&disk)?;
    db.query("CREATE UNIQUE INDEX FOR (n:N) ON (n.i)", J::Null)?;
    db.query("CREATE (:N {i: 0})", J::Null)?;
    let fuse = {
        let mut d = disk.lock().unwrap();
        let n = d.rand(600);
        d.cut_after(n);
        n
    };
    let mut acked = 0;
    for i in 1..=fuse + 2 {
        db.query("MATCH (a:N {i: $p}) CREATE (a)-[:NEXT]->(:N {i: $i})", json!({"p": i - 1, "i": i}))?;
        if disk.lock().unwrap().image.is_some() {
            break; // the power went during this write, so its OK never got out
        }
        acked = i;
    }
    let image = disk.lock().unwrap().image.take().ok_or("the plug was never pulled")?;
    let back = open(&Arc::new(Mutex::new(Disk::new(image, 1))))?;
    let r = back.query("MATCH (n:N) RETURN max(n.i), count(n)", J::Null)?;
    let got = r.rows[0][0].as_u64().unwrap_or(0);
    let mut bad = back.check()?;
    if r.rows[0][1].as_u64() != Some(got + 1) {
        bad.push("a write in the middle is missing".into());
    }
    Ok((acked, got, bad))
}
