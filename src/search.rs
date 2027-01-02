//! Keyword search (BM25 over a transactional inverted index) and vector search (an HNSW graph
//! in memory, with the stored vectors as the source of truth).
use crate::graph::{k2, tail};
use crate::kv::{self, Kv};
use crate::Res;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::sync::{Arc, RwLock};

// ---- text ----

/// Cut a word to a form its plural and past tense share. The result need not be a word.
fn stem(w: &str) -> &str {
    if !w.is_ascii() || w.len() < 4 {
        return w;
    }
    let vowel = |s: &str| s.contains(['a', 'e', 'i', 'o', 'u', 'y']);
    let mut r = w;
    if let Some(x) =
        w.strip_suffix("ing").or(w.strip_suffix("ed")).filter(|x| x.len() >= 3 && vowel(x) && !w.ends_with("eed"))
    {
        r = x;
        // stopped, running, but not called or passed
        let b = r.as_bytes();
        if b[b.len() - 1] == b[b.len() - 2] && !r.ends_with(['l', 's', 'z']) {
            r = &r[..r.len() - 1];
        }
    } else if let Some(x) = w
        .strip_suffix("es")
        .filter(|r| r.ends_with(['x', 'z']) || r.ends_with("sh") || r.ends_with("ch") || r.ends_with("ss"))
    {
        r = x;
    } else if let Some(x) = w.strip_suffix('s').filter(|r| !r.ends_with(['s', 'u', 'i'])) {
        r = x;
    }
    r.strip_suffix('e').filter(|x| x.len() >= 3).unwrap_or(r)
}

/// Term frequencies and the number of words.
pub fn terms(s: &str) -> (HashMap<String, u32>, u32) {
    let (mut m, mut n) = (HashMap::new(), 0);
    let low = s.to_lowercase();
    for w in low.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty() && w.len() <= 64) {
        *m.entry(stem(w).to_string()).or_insert(0) += 1;
        n += 1;
    }
    (m, n)
}

pub fn posting(ix: u32, term: &str, node: u64) -> Vec<u8> {
    [&ix.to_be_bytes()[..], term.as_bytes(), &[0], &node.to_be_bytes()].concat()
}

/// (documents, words) in a text index
pub fn totals(kv: &Kv, ix: u32) -> Res<(u64, u64)> {
    Ok(kv.get(kv::META, format!("ft{ix}").as_bytes())?.map_or((0, 0), |g| {
        let b = g.value();
        (u64::from_le_bytes(b[..8].try_into().unwrap()), u64::from_le_bytes(b[8..].try_into().unwrap()))
    }))
}

pub fn text(kv: &Kv, ix: u32, q: &str, k: usize, tick: &dyn Fn() -> Res<()>) -> Res<Vec<(u64, f64)>> {
    let (docs, words) = totals(kv, ix)?;
    let avg = words as f64 / docs.max(1) as f64;
    let mut lens: HashMap<u64, f64> = HashMap::new();
    let mut score: HashMap<u64, f64> = HashMap::new();
    for t in terms(q).0.keys() {
        tick()?;
        let mut hits = vec![];
        let mut p = posting(ix, t, 0);
        p.truncate(p.len() - 8);
        kv.prefix(kv::FT, &p, &mut |k, v| {
            hits.push((tail(k), u32::from_le_bytes(v.try_into().unwrap()) as f64));
            Ok(true)
        })?;
        let idf = (1.0 + (docs as f64 - hits.len() as f64 + 0.5) / (hits.len() as f64 + 0.5)).ln();
        for (i, (n, tf)) in hits.into_iter().enumerate() {
            if i % 4096 == 4095 {
                tick()?;
            }
            let len = match lens.get(&n) {
                Some(l) => *l,
                None => {
                    let l =
                        kv.get(kv::FTDOC, &k2(ix, n))?.map_or(0, |g| u32::from_le_bytes(g.value().try_into().unwrap()))
                            as f64;
                    lens.insert(n, l);
                    l
                }
            };
            *score.entry(n).or_default() += idf * tf * 2.2 / (tf + 1.2 * (0.25 + 0.75 * len / avg));
        }
    }
    let mut v: Vec<_> = score.into_iter().collect();
    v.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    v.truncate(k);
    Ok(v)
}

// ---- vectors ----

fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut s = [0f32; 16];
    let (x, y) = (a.chunks_exact(16), b.chunks_exact(16));
    let rest: f32 = x.remainder().iter().zip(y.remainder()).map(|(a, b)| a * b).sum();
    for (p, q) in x.zip(y) {
        for i in 0..16 {
            s[i] += p[i] * q[i];
        }
    }
    s.iter().sum::<f32>() + rest
}
fn unit(v: &[f32]) -> Vec<f32> {
    let n = dot(v, v).sqrt();
    if n > 0.0 {
        v.iter().map(|x| x / n).collect()
    } else {
        v.to_vec()
    }
}
pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let n = (dot(a, a) * dot(b, b)).sqrt();
    if n > 0.0 {
        dot(a, b) / n
    } else {
        0.0
    }
}

#[derive(PartialEq, Clone, Copy)]
struct Near(f32, u32); // similarity, slot
impl Eq for Near {}
impl PartialOrd for Near {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Near {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&o.0).then(o.1.cmp(&self.1))
    }
}

const M: usize = 16;
const EF_BUILD: usize = 120;

/// Hierarchical navigable small world graph (Malkov and Yashunin) over unit vectors.
/// A point is one distinct direction and can stand for any number of nodes.
#[derive(Default)]
pub struct Hnsw {
    dim: usize,
    data: Vec<f32>,
    /// links[point][level]
    links: Vec<Vec<Vec<u32>>>,
    /// nodes at each point: none once all are deleted. Such points still route searches.
    ids: Vec<Vec<u64>>,
    gone: usize,
    /// the nearest point when each was added. Links to parents are never cut, so every point stays reachable.
    parent: Vec<u32>,
    at: HashMap<u64, u32>,
    same: HashMap<u64, u32, crate::exec::FxB>,
    entry: Option<u32>,
    rng: u64,
    /// false while a background thread is still loading stored vectors
    pub ready: bool,
    /// nodes written since loading began: the loader must not bring back older versions
    touched: HashSet<u64>,
}

impl Hnsw {
    pub fn new(dim: usize, ready: bool) -> Self {
        Hnsw { dim, ready, rng: 0x9E37_79B9_7F4A_7C15, ..Default::default() }
    }
    pub fn len(&self) -> usize {
        self.at.len()
    }
    pub fn is_empty(&self) -> bool {
        self.at.is_empty()
    }
    fn v(&self, i: u32) -> &[f32] {
        &self.data[i as usize * self.dim..(i as usize + 1) * self.dim]
    }

    /// The `ef` best points of a level. `live`: route through empty points but don't return them,
    /// and cross ground where everything is equally far away.
    fn layer(&self, q: &[f32], from: &[Near], ef: usize, l: usize, live: bool) -> Vec<Near> {
        use std::cmp::Reverse;
        let mut seen: HashSet<u32, crate::exec::FxB> = from.iter().map(|n| n.1).collect();
        let mut todo: BinaryHeap<Near> = from.iter().copied().collect();
        let empty = |n: u32| live && self.ids[n as usize].is_empty();
        let mut best: BinaryHeap<Reverse<Near>> = from.iter().filter(|n| !empty(n.1)).map(|n| Reverse(*n)).collect();
        while let Some(c) = todo.pop() {
            let worst =
                |b: &BinaryHeap<Reverse<Near>>| if b.len() < ef { f32::NEG_INFINITY } else { b.peek().unwrap().0 .0 };
            if c.0 < worst(&best) {
                break;
            }
            for &n in &self.links[c.1 as usize][l] {
                if !seen.insert(n) {
                    continue;
                }
                let (d, w) = (dot(q, self.v(n)), worst(&best));
                if d > w || live && d == w {
                    todo.push(Near(d, n));
                }
                if d > w && !empty(n) {
                    best.push(Reverse(Near(d, n)));
                    if best.len() > ef {
                        best.pop();
                    }
                }
            }
        }
        let mut v: Vec<_> = best.into_iter().map(|r| r.0).collect();
        v.sort_by(|a, b| b.cmp(a));
        v
    }

    /// Keep neighbours that are closer to the new point than to each other, so links spread out.
    fn choose(&self, c: &[Near], m: usize) -> Vec<u32> {
        let mut keep: Vec<Near> = vec![];
        for n in c {
            if keep.len() == m {
                break;
            }
            if keep.iter().all(|k| dot(self.v(n.1), self.v(k.1)) < n.0) {
                keep.push(*n);
            }
        }
        for n in c {
            if keep.len() == m {
                break;
            }
            if !keep.contains(n) {
                keep.push(*n);
            }
        }
        keep.into_iter().map(|n| n.1).collect()
    }

    fn insert(&mut self, id: u64, v: &[f32]) {
        self.remove(id);
        let q = unit(v);
        let hash = {
            use std::hash::Hasher;
            let mut h = crate::exec::Fx::default();
            q.iter().for_each(|x| h.write_u64(x.to_bits() as u64));
            h.finish()
        };
        if let Some(p) = self.same.get(&hash).copied().filter(|p| self.v(*p) == q) {
            self.gone -= self.ids[p as usize].is_empty() as usize;
            self.ids[p as usize].push(id);
            self.at.insert(id, p);
            return;
        }
        let me = self.ids.len() as u32;
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        let u = ((self.rng >> 11) as f64 + 1.0) / (1u64 << 53) as f64;
        let top = ((-u.ln() / (M as f64).ln()) as usize).min(12);
        self.data.extend(&q);
        self.ids.push(vec![id]);
        self.parent.push(me);
        self.links.push(vec![vec![]; top + 1]);
        self.at.insert(id, me);
        self.same.insert(hash, me);
        let Some(e) = self.entry else {
            self.entry = Some(me);
            return;
        };
        let high = self.links[e as usize].len() - 1;
        let mut from = vec![Near(dot(&q, self.v(e)), e)];
        for l in (top + 1..=high).rev() {
            from = self.layer(&q, &from, 1, l, false);
        }
        for l in (0..=top.min(high)).rev() {
            from = self.layer(&q, &from, EF_BUILD, l, false);
            let cap = if l == 0 { M * 2 } else { M };
            let ns = self.choose(&from, M);
            if l == 0 {
                self.parent[me as usize] = ns[0];
            }
            for &n in &ns {
                self.links[n as usize][l].push(me);
                if self.links[n as usize][l].len() > cap {
                    let mut c: Vec<Near> =
                        self.links[n as usize][l].iter().map(|x| Near(dot(self.v(n), self.v(*x)), *x)).collect();
                    c.sort_by(|a, b| b.cmp(a));
                    let mut keep = self.choose(&c, cap);
                    if l == 0 {
                        let kin = |x: u32| self.parent[x as usize] == n || self.parent[n as usize] == x;
                        let rest: Vec<u32> = c.iter().map(|x| x.1).filter(|x| kin(*x) && !keep.contains(x)).collect();
                        keep.extend(rest);
                    }
                    self.links[n as usize][l] = keep;
                }
            }
            self.links[me as usize][l] = ns;
        }
        if top > high {
            self.entry = Some(me);
        }
    }

    fn remove(&mut self, id: u64) {
        if let Some(p) = self.at.remove(&id) {
            let ids = &mut self.ids[p as usize];
            ids.retain(|i| *i != id);
            self.gone += ids.is_empty() as usize;
        }
    }

    /// Apply one committed change.
    pub fn apply(&mut self, id: u64, v: Option<&[f32]>) {
        if !self.ready {
            self.touched.insert(id);
        }
        match v {
            Some(v) => self.insert(id, v),
            None => self.remove(id),
        }
        // past half empty, start again without the empty points
        if self.gone > 1000 && self.gone * 2 > self.ids.len() {
            let mut n = Hnsw::new(self.dim, self.ready);
            n.touched = std::mem::take(&mut self.touched);
            for (p, ids) in self.ids.iter().enumerate() {
                ids.iter().for_each(|id| n.insert(*id, self.v(p as u32)));
            }
            *self = n;
        }
    }
    pub fn load(&mut self, id: u64, v: &[f32]) {
        if !self.touched.contains(&id) {
            self.insert(id, v);
        }
    }
    pub fn finish(&mut self) {
        self.ready = true;
        self.touched = HashSet::new();
    }

    fn search(&self, q: &[f32], k: usize, ef: usize) -> Vec<u64> {
        let Some(e) = self.entry else { return vec![] };
        let q = unit(q);
        let mut from = vec![Near(dot(&q, self.v(e)), e)];
        for l in (1..self.links[e as usize].len()).rev() {
            from = self.layer(&q, &from, 1, l, false);
        }
        self.layer(&q, &from, ef, 0, true).into_iter().flat_map(|n| &self.ids[n.1 as usize]).take(k).copied().collect()
    }
}

/// One graph per vector index id.
pub type Vecs = RwLock<HashMap<u32, Arc<RwLock<Hnsw>>>>;

pub fn floats(b: &[u8]) -> Vec<f32> {
    b.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect()
}

/// Nearest nodes by cosine similarity, with a note on how they were found. Candidates from the
/// graph are re-scored from this snapshot's own rows, so a search never shows another transaction's data.
#[allow(clippy::type_complexity)]
pub fn vector(
    kv: &Kv,
    vecs: &Vecs,
    ix: u32,
    q: &[f32],
    k: usize,
    tick: &dyn Fn() -> Res<()>,
) -> Res<(Vec<(u64, f64)>, String)> {
    let g = vecs.read().unwrap().get(&ix).cloned();
    let mut found = None;
    if let Some(g) = g.filter(|_| !kv.writable()) {
        let g = g.read().unwrap();
        if g.ready && g.len() > 1000 && k * 4 < g.len() {
            let ef = (k * 4).max(120);
            found = Some((g.search(q, k + k / 2 + 8, ef), format!("HNSW over {} vectors, ef {ef}", g.len())));
        }
    }
    let mut v = vec![];
    let mut how = String::new();
    if let Some((ids, h)) = found {
        for id in ids {
            if let Some(b) = kv.get(kv::VEC, &k2(ix, id))? {
                v.push((id, cosine(q, &floats(b.value())) as f64));
            }
        }
        how = h;
    }
    // the graph is approximate, but there are always more than k vectors when it is used
    if v.len() < k {
        v.clear();
        let mut n = 0u64;
        kv.prefix(kv::VEC, &ix.to_be_bytes(), &mut |key, b| {
            n += 1;
            if n % 4096 == 0 {
                tick()?;
            }
            v.push((tail(key), cosine(q, &floats(b)) as f64));
            Ok(true)
        })?;
        how = format!("exact scan of {n} vectors");
    }
    v.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    v.truncate(k);
    Ok((v, how))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hnsw_recall_with_deletes() {
        let mut s = 7u64;
        let mut r = || {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (s >> 40) as f32 / 16777216.0 - 0.5
        };
        let dim = 32;
        let vs: Vec<Vec<f32>> = (0..5000).map(|_| (0..dim).map(|_| r()).collect()).collect();
        let mut h = Hnsw::new(dim, true);
        vs.iter().enumerate().for_each(|(i, v)| h.apply(i as u64, Some(v)));
        (0..5000).step_by(5).for_each(|i| h.apply(i, None));
        let (mut hit, mut all) = (0, 0);
        for _ in 0..100 {
            let q: Vec<f32> = (0..dim).map(|_| r()).collect();
            let mut want: Vec<_> =
                (0..5000u64).filter(|i| i % 5 != 0).map(|i| (cosine(&q, &vs[i as usize]), i)).collect();
            want.sort_by(|a, b| b.0.total_cmp(&a.0));
            let got = h.search(&q, 10, 120);
            assert!(got.iter().all(|i| i % 5 != 0), "returned a deleted vector");
            hit += want[..10].iter().filter(|w| got.contains(&w.1)).count();
            all += 10;
        }
        assert!(hit * 100 >= all * 90, "recall {hit}/{all}");
    }

    #[test]
    fn stems() {
        for g in [
            "crash crashes crashed crashing",
            "database databases",
            "box boxes",
            "node nodes",
            "cache caches cached caching",
            "store stores stored storing",
            "stop stopped stopping",
            "call called calls",
            "speed speeds",
        ] {
            let v: Vec<_> = g.split(' ').map(stem).collect();
            assert!(v.iter().all(|s| *s == v[0]), "{v:?}");
        }
        for w in ["status", "class", "string", "need", "bus"] {
            assert_eq!(stem(w), w);
        }
    }
}
