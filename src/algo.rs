//! Whole-graph algorithms over a compact in-memory copy of one snapshot.
use crate::exec::{Ctx, FxB};
use crate::graph::be64;
use crate::{kv, Error, Res};
use std::collections::HashMap;

pub struct Csr {
    pub ids: Vec<u64>,
    /// dst[off[i]..off[i + 1]] are the targets of node i
    pub off: Vec<usize>,
    pub dst: Vec<u32>,
}

pub fn load(c: &Ctx, label: Option<u32>, typ: Option<u32>) -> Res<Csr> {
    let mut ids = vec![];
    let (t, p) = label.map_or((kv::NODES, vec![]), |l| (kv::LABEL, l.to_be_bytes().to_vec()));
    c.kv.prefix(t, &p, &mut |k, _| {
        ids.push(crate::graph::tail(k));
        Ok(true)
    })?;
    if ids.len() > 50_000_000 {
        return Err(Error::new("too_large", "graph algorithms are limited to 50 million nodes".into()));
    }
    let at: HashMap<u64, u32, FxB> = ids.iter().enumerate().map(|(i, n)| (*n, i as u32)).collect();
    // OUT rows are sorted by source, which is already CSR order
    let (mut off, mut dst) = (vec![0; ids.len() + 1], vec![]);
    let mut n = 0u64;
    c.kv.prefix(kv::OUT, &[], &mut |k, _| {
        n += 1;
        if n % 65536 == 0 {
            c.tick()?;
        }
        if typ.is_some_and(|t| k[8..12] != t.to_be_bytes()) {
            return Ok(true);
        }
        if let (Some(a), Some(b)) = (at.get(&be64(&k[..8])), at.get(&be64(&k[12..20]))) {
            off[*a as usize + 1] += 1;
            dst.push(*b);
        }
        Ok(true)
    })?;
    for i in 1..off.len() {
        off[i] += off[i - 1];
    }
    Ok(Csr { ids, off, dst })
}

pub fn pagerank(c: &Ctx, g: &Csr, d: f64, iters: i64) -> Res<Vec<(u64, f64)>> {
    if !(0.0..1.0).contains(&d) {
        return Err("damping must be at least 0 and below 1".into());
    }
    let n = g.ids.len();
    let mut r = vec![1.0 / n.max(1) as f64; n];
    for _ in 0..iters {
        c.tick()?;
        let mut next = vec![0.0; n];
        let mut lost = 0.0;
        for i in 0..n {
            let out = &g.dst[g.off[i]..g.off[i + 1]];
            if out.is_empty() {
                lost += r[i];
            }
            let share = r[i] / out.len().max(1) as f64;
            out.iter().for_each(|t| next[*t as usize] += share);
        }
        let base = (1.0 - d + d * lost) / n.max(1) as f64;
        let mut moved = 0.0;
        for i in 0..n {
            next[i] = base + d * next[i];
            moved += (next[i] - r[i]).abs();
        }
        r = next;
        if moved < 1e-9 {
            break;
        }
    }
    let mut v: Vec<_> = g.ids.iter().copied().zip(r).collect();
    v.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    Ok(v)
}

/// Weakly connected components. Each is named by its smallest node id.
pub fn components(g: &Csr) -> Vec<(u64, u64)> {
    let mut p: Vec<u32> = (0..g.ids.len() as u32).collect();
    fn root(p: &mut [u32], mut i: u32) -> u32 {
        while p[i as usize] != i {
            p[i as usize] = p[p[i as usize] as usize];
            i = p[i as usize];
        }
        i
    }
    for i in 0..g.ids.len() {
        for t in &g.dst[g.off[i]..g.off[i + 1]] {
            let (a, b) = (root(&mut p, i as u32), root(&mut p, *t));
            // ids are sorted, so the smaller slot is the smaller id
            p[a.max(b) as usize] = a.min(b);
        }
    }
    (0..g.ids.len()).map(|i| (g.ids[i], g.ids[root(&mut p, i as u32) as usize])).collect()
}
