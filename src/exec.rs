//! Runs plans. Rows move through a pipeline in batches, so one clock read covers up to 1,024
//! rows and per-operator timing stays on for every query.
use crate::graph::{self, Cat, Counts, Dir, Kind, Writer};
use crate::kv::{self, Kv};
use crate::parse::{Bin, Ex};
use crate::plan::*;
use crate::search::{self, Vecs};
use crate::value::*;
use crate::{algo, Error, Res};
use serde_json::{json, Value as J};
use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering as At};
use std::sync::Arc;
use std::time::Instant;

pub const MAX_BATCH: usize = 1024;
const WALK_CAP: usize = 300;

#[derive(Default, Clone, Debug)]
pub struct OpStat {
    pub rows_in: Cell<u64>,
    pub rows_out: Cell<u64>,
    pub nanos: Cell<u64>,
    pub gets: Cell<u64>,
    pub seeks: Cell<u64>,
    pub rows: Cell<u64>,
    /// most edges read from a single node: (count, node)
    pub hub: Cell<(u64, u64)>,
    pub note: RefCell<String>,
    pub levels: RefCell<Vec<Level>>,
}
/// One depth of a breadth-first walk.
#[derive(Clone, Debug, Default)]
pub struct Level {
    pub depth: u32,
    pub frontier: u64,
    pub edges: u64,
    pub nanos: u64,
}

pub struct Stats {
    pub ops: Vec<OpStat>,
    cur: Cell<usize>,
    mark: Cell<Instant>,
    last: Cell<(u64, u64, u64)>,
    /// edges in the order they were walked: (operator, from, edge, to, type)
    pub walk: RefCell<Vec<(usize, u64, u64, u64, u32)>>,
    pub walked: Cell<u64>,
    held: Held,
    spun: Cell<usize>,
}
impl Stats {
    pub fn new(n: usize, kv: &Kv) -> Self {
        Stats {
            ops: (0..n).map(|_| OpStat::default()).collect(),
            cur: Cell::new(0),
            mark: Cell::new(Instant::now()),
            last: Cell::new((kv.reads.gets.get(), kv.reads.seeks.get(), kv.reads.rows.get())),
            walk: RefCell::new(vec![]),
            walked: Cell::new(0),
            held: Held(Cell::new(0)),
            spun: Cell::new(0),
        }
    }
    /// Charge time and reads since the last switch to the running operator, then change operator.
    fn switch(&self, kv: &Kv, to: usize) -> usize {
        let now = Instant::now();
        let o = &self.ops[self.cur.get()];
        let r = (kv.reads.gets.get(), kv.reads.seeks.get(), kv.reads.rows.get());
        let l = self.last.replace(r);
        add(&o.nanos, (now - self.mark.replace(now)).as_nanos() as u64);
        add(&o.gets, r.0 - l.0);
        add(&o.seeks, r.1 - l.1);
        add(&o.rows, r.2 - l.2);
        self.cur.replace(to)
    }
}
/// What one query holds in memory. Counted for all queries together too, and given back when it ends.
struct Held(Cell<usize>);
static ALL_HELD: AtomicUsize = AtomicUsize::new(0);
const MOST_HELD: usize = 20_000_000;
impl Drop for Held {
    fn drop(&mut self) {
        ALL_HELD.fetch_sub(self.0.get(), At::Relaxed);
    }
}
fn add(c: &Cell<u64>, n: u64) {
    c.set(c.get() + n)
}

pub struct Limits {
    pub deadline: Instant,
    /// rows an operator may hold in memory (sort, group, collect)
    pub held: usize,
    /// set when nobody is waiting for the answer any more
    pub cancel: Option<Arc<AtomicBool>>,
}

pub struct Ctx<'a, 't> {
    pub kv: &'a Kv<'t>,
    pub cat: &'a Cat,
    pub params: &'a BTreeMap<String, Value>,
    pub st: &'a Stats,
    pub lim: &'a Limits,
    pub vecs: &'a Vecs,
}

/// Rows stored back to back, so a batch is one allocation.
#[derive(Clone, Debug)]
pub struct Batch {
    pub w: usize,
    pub d: Vec<Value>,
    pub n: usize,
}
impl Batch {
    pub fn new(w: usize) -> Self {
        Batch { w, d: vec![], n: 0 }
    }
    pub fn row(&self, i: usize) -> &[Value] {
        &self.d[i * self.w..(i + 1) * self.w]
    }
    pub fn extend(&mut self, o: &Batch) {
        for i in 0..o.n {
            self.push(o.row(i));
        }
    }
    pub fn push(&mut self, r: &[Value]) -> &mut [Value] {
        let at = self.d.len();
        self.d.extend_from_slice(&r[..r.len().min(self.w)]);
        self.d.resize(at + self.w, Value::Null);
        self.n += 1;
        &mut self.d[at..]
    }
}

/// Index keys from the first up to, but not including, the second.
type Span = (Vec<u8>, Option<Vec<u8>>);
type Sink<'s> = &'s mut dyn FnMut(Batch) -> Res<bool>;

/// Buffers an operator's output and hands full batches downstream. The first batches are small,
/// so `LIMIT 1` doesn't pay for 1,024 rows.
struct Out<'s> {
    b: Batch,
    cap: usize,
    n: u64,
    down: Sink<'s>,
}
impl Out<'_> {
    fn row(&mut self, r: &[Value], set: impl FnOnce(&mut [Value])) -> Res<bool> {
        set(self.b.push(r));
        if self.b.n >= self.cap {
            self.cap = (self.cap * 2).min(MAX_BATCH);
            return self.flush();
        }
        Ok(true)
    }
    fn flush(&mut self) -> Res<bool> {
        if self.b.n == 0 {
            return Ok(true);
        }
        self.n += self.b.n as u64;
        let w = self.b.w;
        (self.down)(std::mem::replace(&mut self.b, Batch::new(w)))
    }
}

pub fn row_key(r: &[Value]) -> Vec<u8> {
    let mut k = vec![];
    r.iter().for_each(|v| v.key(&mut k));
    k
}

#[derive(Default)]
pub struct Fx(u64);
impl std::hash::Hasher for Fx {
    fn finish(&self) -> u64 {
        self.0 ^ (self.0 >> 29)
    }
    fn write(&mut self, b: &[u8]) {
        b.iter().for_each(|x| self.write_u64(*x as u64))
    }
    fn write_u64(&mut self, x: u64) {
        self.0 = (self.0.rotate_left(5) ^ x).wrapping_mul(0x9E37_79B9_7F4A_7C15)
    }
}
pub type FxB = std::hash::BuildHasherDefault<Fx>;

impl<'a, 't> Ctx<'a, 't> {
    pub fn tick(&self) -> Res<()> {
        if Instant::now() > self.lim.deadline {
            return Err(Error::new("timeout", "the query ran past its time limit".into()));
        }
        if self.lim.cancel.as_ref().is_some_and(|c| c.load(At::Relaxed)) {
            return Err(Error::new("cancelled", "the client went away".into()));
        }
        Ok(())
    }
    /// Count small steps, looking at the clock now and then.
    fn spin(&self, n: usize) -> Res<()> {
        let n = self.st.spun.get() + n;
        self.st.spun.set(if n < 1024 { n } else { 0 });
        if n < 1024 {
            Ok(())
        } else {
            self.tick()
        }
    }
    /// Charge for a new string or list before making it. Small ones are left to whoever keeps them.
    fn room(&self, bytes: usize, items: usize) -> Res<()> {
        if bytes > 64 << 20 {
            return Err(Error::new("too_large", "the query makes a string over 64 MiB".into()));
        }
        if bytes >= 65536 || items >= 1024 {
            self.hold(bytes / 16 + items)
        } else {
            Ok(())
        }
    }
    pub fn hold(&self, n: usize) -> Res<()> {
        let held = &self.st.held.0;
        held.set(held.get() + n);
        // small queries carry on, whatever the big ones are doing
        if ALL_HELD.fetch_add(n, At::Relaxed) + n > MOST_HELD && held.get() > 500_000 {
            return Err(Error::new(
                "too_large",
                "the running queries hold too much in memory together: try again, add a LIMIT or aggregate earlier"
                    .into(),
            ));
        }
        if held.get() > self.lim.held {
            return Err(Error::new(
                "too_large",
                format!(
                    "the query needs to hold more than {} values in memory: add a LIMIT or aggregate earlier",
                    self.lim.held
                ),
            ));
        }
        Ok(())
    }

    pub fn run(&self, ops: &[Op], b: Batch, sink: Sink) -> Res<bool> {
        if b.n == 0 {
            return Ok(true);
        }
        let Some(op) = ops.first() else { return sink(b) };
        self.tick()?;
        let st = &self.st.ops[op.id];
        add(&st.rows_in, b.n as u64);
        let prev = self.st.switch(self.kv, op.id);
        let w = b.w;
        let mut down = |b: Batch| {
            let me = self.st.switch(self.kv, op.id);
            let r = self.run(&ops[1..], b, sink);
            self.st.switch(self.kv, me);
            r
        };
        let mut o = Out { b: Batch::new(w), cap: (b.n * 2).clamp(16, MAX_BATCH), n: 0, down: &mut down };
        let r = self.step(op, st, b, &mut o).and_then(|go| if go { o.flush() } else { Ok(false) });
        add(&st.rows_out, o.n);
        self.st.switch(self.kv, prev);
        r
    }

    /// The stretches of an index that hold what this step looks for. None when the index can't hold the
    /// value asked for: then the whole label is read and the filter decides.
    fn spans(&self, k: &OpKind, r: &[Value]) -> Res<Option<Vec<Span>>> {
        match k {
            OpKind::IndexSeek { index, key, many, .. } => {
                let mut vals = match self.eval(key, r)? {
                    Value::List(l) if *many => l.to_vec(),
                    Value::Null => return Ok(Some(vec![])),
                    _ if *many => return Err("IN needs a list on its right side".into()),
                    v => vec![v],
                };
                vals.retain(|v| !v.is_null());
                vals.sort_by(Value::order);
                vals.dedup_by(|a, b| a.order(b) == Ordering::Equal);
                Ok(vals
                    .iter()
                    .map(|v| {
                        let k = [&index.to_be_bytes()[..], &index_key(v)?].concat();
                        let end = kv::after(&k);
                        Some((k, end))
                    })
                    .collect())
            }
            OpKind::IndexRange { index, lo, hi, prefix, .. } => {
                let id = index.to_be_bytes();
                let mut kind = None;
                let mut unheld = false;
                let mut bound = |e: &Ex| -> Res<Option<Vec<u8>>> {
                    let v = self.eval(e, r)?;
                    let Some(k) = index_key(&v) else {
                        unheld |= !v.is_null(); // lists have an order, but this index doesn't hold them
                        return Ok(None);
                    };
                    let same = *kind.get_or_insert(k[0]) == k[0];
                    Ok(same.then(|| [&id[..], &k].concat()))
                };
                let (mut a, mut z) = (None, None);
                let mut never = false;
                if let Some((e, incl)) = lo {
                    match bound(e)? {
                        Some(k) => a = if *incl { Some(k) } else { kv::after(&k) },
                        None => never = true,
                    }
                }
                if let Some((e, incl)) = hi {
                    match bound(e)? {
                        Some(k) => z = if *incl { kv::after(&k) } else { Some(k) },
                        None => never = true,
                    }
                }
                if let Some(e) = prefix {
                    match bound(e)? {
                        Some(mut k) if k[4] == index_key(&Value::str("")).unwrap()[0] => {
                            k.truncate(k.len() - 2);
                            z = z.min(kv::after(&k)).or_else(|| kv::after(&k));
                            a = a.max(Some(k));
                        }
                        _ => never = true,
                    }
                }
                if unheld {
                    return Ok(None);
                }
                let Some(kind) = kind.filter(|_| !never) else { return Ok(Some(vec![])) };
                let base = [&id[..], &[kind]].concat();
                let end = z.or_else(|| kv::after(&base));
                Ok(Some(vec![(a.unwrap_or(base), end)]))
            }
            _ => Ok(None),
        }
    }

    /// How many entries these stretches hold, looking no further than `cap`. Each stretch costs a seek, so it counts as one.
    fn entries(&self, s: &[Span], cap: u64) -> Res<u64> {
        let mut n = 0;
        for (a, z) in s {
            n += 1;
            if n < cap {
                self.kv.range(kv::IDX, a, z.as_deref(), &mut |_, _| {
                    n += 1;
                    Ok(n < cap)
                })?;
            }
            if n >= cap {
                return Ok(cap);
            }
        }
        Ok(n)
    }

    fn read_index(&self, spans: Option<Vec<Span>>, label: u32, r: &[Value], slot: usize, o: &mut Out) -> Res<bool> {
        let Some(spans) = spans else { return self.scan_label(label, r, slot, o) };
        let mut go = true;
        for (a, z) in spans {
            self.kv.range(kv::IDX, &a, z.as_deref(), &mut |k, _| {
                go = o.row(r, |x| x[slot] = Value::Node(graph::tail(k)))?;
                Ok(go)
            })?;
            if !go {
                break;
            }
        }
        Ok(go)
    }

    fn step(&self, op: &Op, st: &OpStat, b: Batch, o: &mut Out) -> Res<bool> {
        let mut go = true;
        match &op.kind {
            OpKind::AllNodes { slot } => {
                for i in 0..b.n {
                    let r = b.row(i);
                    self.kv.prefix(kv::NODES, &[], &mut |k, _| {
                        go = o.row(r, |x| x[*slot] = Value::Node(graph::be64(k)))?;
                        Ok(go)
                    })?;
                    if !go {
                        return Ok(false);
                    }
                }
            }
            OpKind::LabelScan { slot, label } => {
                let Some(l) = label else { return Ok(true) };
                for i in 0..b.n {
                    if !self.scan_label(*l, b.row(i), *slot, o)? {
                        return Ok(false);
                    }
                }
            }
            OpKind::NodeById { slot, id } => {
                for i in 0..b.n {
                    let n = match self.eval(id, b.row(i))? {
                        Value::Float(f) if f.fract() == 0.0 && f.abs() < 9e15 => Value::Int(f as i64),
                        v => v,
                    };
                    if let Value::Int(n) = n {
                        if n >= 0
                            && self.kv.has(kv::NODES, &(n as u64).to_be_bytes())?
                            && !o.row(b.row(i), |x| x[*slot] = Value::Node(n as u64))?
                        {
                            return Ok(false);
                        }
                    }
                }
            }
            OpKind::IndexSeek { slot, label, .. } | OpKind::IndexRange { slot, label, .. } => {
                for i in 0..b.n {
                    let r = b.row(i);
                    let spans = self.spans(&op.kind, r)?;
                    if !self.read_index(spans, *label, r, *slot, o)? {
                        return Ok(false);
                    }
                }
            }
            OpKind::IndexPick { slot, label, from } => {
                let mut used = vec![0u64; from.len()];
                for i in 0..b.n {
                    let r = b.row(i);
                    let mut all = from.iter().map(|k| self.spans(k, r)).collect::<Res<Vec<_>>>()?;
                    // Count entries in every index, a few at first and then more, until one runs out: that one is the smallest.
                    let (mut cap, mut pick) = (32, None);
                    while pick.is_none() && all.iter().any(Option::is_some) {
                        self.tick()?;
                        let mut best = cap;
                        for (j, s) in all.iter().enumerate() {
                            let Some(s) = s else { continue };
                            let n = self.entries(s, best)?;
                            if n < best {
                                (best, pick) = (n, Some(j));
                            }
                        }
                        cap *= 4;
                    }
                    let spans = pick.and_then(|j| {
                        used[j] += 1;
                        all[j].take()
                    });
                    if !self.read_index(spans, *label, r, *slot, o)? {
                        return Ok(false);
                    }
                }
                if let Some(j) = (0..from.len()).max_by_key(|j| used[*j]).filter(|j| used[*j] > 0) {
                    if let OpKind::IndexSeek { index, .. } | OpKind::IndexRange { index, .. } = &from[j] {
                        let name = self.cat.indexes.iter().find(|x| x.id == *index).map_or("", |x| &x.prop);
                        *st.note.borrow_mut() = format!("used {name}, the fewest matches");
                    }
                }
            }
            OpKind::Expand { from, rel, to, into, dir, types } => {
                let Some(types) = types else { return Ok(true) };
                for i in 0..b.n {
                    let r = b.row(i);
                    let Value::Node(n) = r[*from] else { continue };
                    let target = if *into {
                        let Value::Node(t) = r[*to] else { continue };
                        Some(t)
                    } else {
                        None
                    };
                    let mut deg = 0;
                    graph::neighbours(self.kv, n, *dir, types, target, &mut |m, e, t| {
                        deg += 1;
                        if deg % 4096 == 0 {
                            self.tick()?;
                        }
                        self.walked(op.id, n, e, m, t);
                        go = o.row(r, |x| {
                            x[*rel] = Value::Edge(e);
                            x[*to] = Value::Node(m)
                        })?;
                        Ok(go)
                    })?;
                    if deg > st.hub.get().0 {
                        st.hub.set((deg, n));
                    }
                    if !go {
                        return Ok(false);
                    }
                }
            }
            OpKind::VarExpand { rev, from, rel, to, into, dir, types, min, max, props, prune } => {
                for i in 0..b.n {
                    let r = b.row(i);
                    let Value::Node(n) = r[*from] else { continue };
                    let target = if *into {
                        let Value::Node(t) = r[*to] else { continue };
                        Some(t)
                    } else {
                        None
                    };
                    let none = vec![];
                    let (types, max) = types.as_ref().map_or((&none, 0), |t| (t, *max));
                    let want = props.as_ref().map(|p| self.eval(p, r)).transpose()?;
                    let mut emit = |m: u64, es: &[u64]| {
                        if target.is_some_and(|t| t != m) {
                            return Ok(true);
                        }
                        go = o.row(r, |x| {
                            x[*rel] = if *prune {
                                Value::Null
                            } else {
                                let mut l: Vec<_> = es.iter().map(|e| Value::Edge(*e)).collect();
                                if *rev {
                                    l.reverse() // walked from the far end, but reported as written
                                }
                                Value::list(l)
                            };
                            x[*to] = Value::Node(m)
                        })?;
                        Ok(go)
                    };
                    let go = if *prune {
                        self.reach(op.id, st, n, *dir, types, max, &want, &mut emit)?
                    } else {
                        self.trails(op.id, n, *dir, types, *min, max, &want, &mut emit)?
                    };
                    if !go {
                        return Ok(false);
                    }
                }
            }
            OpKind::Shortest { from, rel, to, dir, types, min, max, props } => {
                let Some(types) = types else { return Ok(true) };
                for i in 0..b.n {
                    let r = b.row(i);
                    let (Value::Node(s), Value::Node(t)) = (&r[*from], &r[*to]) else { continue };
                    let want = props.as_ref().map(|p| self.eval(p, r)).transpose()?;
                    if let Some(es) = self.shortest(op.id, st, *s, *t, *dir, types, *max, &want)? {
                        if es.len() >= *min as usize
                            && !o.row(r, |x| x[*rel] = Value::list(es.into_iter().map(Value::Edge).collect()))?
                        {
                            return Ok(false);
                        }
                    }
                }
            }
            OpKind::Path { slot, start, rels } => {
                for i in 0..b.n {
                    let p = self.path(b.row(i), *start, rels)?;
                    if !o.row(b.row(i), |x| x[*slot] = p)? {
                        return Ok(false);
                    }
                }
            }
            OpKind::Filter(e) => {
                for i in 0..b.n {
                    if self.test(e, b.row(i))? && !o.row(b.row(i), |_| {})? {
                        return Ok(false);
                    }
                }
            }
            OpKind::Unwind { ex, slot } => {
                for i in 0..b.n {
                    let l = match self.eval(ex, b.row(i))? {
                        Value::List(l) => l,
                        Value::Null => continue,
                        v => Arc::new(vec![v]),
                    };
                    for v in l.iter() {
                        if !o.row(b.row(i), |x| x[*slot] = v.clone())? {
                            return Ok(false);
                        }
                    }
                }
            }
            OpKind::Call { name, args, outs } => {
                for i in 0..b.n {
                    let a = args.iter().map(|e| self.eval(e, b.row(i))).collect::<Res<Vec<_>>>()?;
                    for r in self.call(name, &a, st)? {
                        if !o.row(b.row(i), |x| outs.iter().for_each(|(f, s)| x[*s] = r[*f].clone()))? {
                            return Ok(false);
                        }
                    }
                }
            }
            OpKind::Optional(sub) => {
                for i in 0..b.n {
                    let mut one = Batch::new(b.w);
                    one.push(b.row(i));
                    let mut any = false;
                    self.run(sub, one, &mut |x: Batch| {
                        any = true;
                        for j in 0..x.n {
                            go = o.row(x.row(j), |_| {})?;
                            if !go {
                                break;
                            }
                        }
                        Ok(go)
                    })?;
                    if go && !any {
                        go = o.row(b.row(i), |_| {})?;
                    }
                    if !go {
                        return Ok(false);
                    }
                }
            }
            _ => return Err("internal: not a pipeline operator".into()),
        }
        Ok(true)
    }

    fn scan_label(&self, l: u32, r: &[Value], slot: usize, o: &mut Out) -> Res<bool> {
        let mut go = true;
        self.kv.prefix(kv::LABEL, &l.to_be_bytes(), &mut |k, _| {
            go = o.row(r, |x| x[slot] = Value::Node(graph::tail(k)))?;
            Ok(go)
        })?;
        Ok(go)
    }

    fn walked(&self, op: usize, a: u64, e: u64, b: u64, t: u32) {
        let n = self.st.walked.get();
        self.st.walked.set(n + 1);
        if n < WALK_CAP as u64 {
            self.st.walk.borrow_mut().push((op, a, e, b, t));
        }
    }

    fn edge_ok(&self, e: u64, want: &Option<Value>) -> Res<bool> {
        let Some(w) = want else { return Ok(true) };
        self.has_props(&Value::Edge(e), w)
    }

    fn adj(&self, op: usize, n: u64, dir: Dir, types: &[u32], want: &Option<Value>) -> Res<Vec<(u64, u64)>> {
        let mut v = vec![];
        graph::neighbours(self.kv, n, dir, types, None, &mut |m, e, t| {
            if self.edge_ok(e, want)? {
                self.walked(op, n, e, m, t);
                v.push((m, e));
            }
            Ok(true)
        })?;
        Ok(v)
    }

    /// Every trail (no edge twice) of `min..=max` steps. The stack is on the heap, so depth is safe.
    #[allow(clippy::too_many_arguments)]
    fn trails(
        &self,
        op: usize,
        start: u64,
        dir: Dir,
        types: &[u32],
        min: u32,
        max: u32,
        want: &Option<Value>,
        emit: &mut dyn FnMut(u64, &[u64]) -> Res<bool>,
    ) -> Res<bool> {
        if min == 0 && !emit(start, &[])? {
            return Ok(false);
        }
        if max == 0 {
            return Ok(true);
        }
        let mut path: Vec<u64> = vec![];
        let mut stack = vec![self.adj(op, start, dir, types, want)?.into_iter()];
        let mut n = 0u32;
        while let Some(top) = stack.last_mut() {
            let Some((m, e)) = top.next() else {
                stack.pop();
                path.pop();
                continue;
            };
            if path.contains(&e) {
                continue;
            }
            n += 1;
            if n % 1024 == 0 {
                self.tick()?;
            }
            path.push(e);
            if path.len() >= min as usize && !emit(m, &path)? {
                return Ok(false);
            }
            if path.len() < max as usize {
                stack.push(self.adj(op, m, dir, types, want)?.into_iter());
            } else {
                path.pop();
            }
        }
        Ok(true)
    }

    /// Each node some trail of 1..=max steps reaches, once: breadth first instead of path by path.
    #[allow(clippy::too_many_arguments)]
    fn reach(
        &self,
        op: usize,
        st: &OpStat,
        start: u64,
        dir: Dir,
        types: &[u32],
        max: u32,
        want: &Option<Value>,
        emit: &mut dyn FnMut(u64, &[u64]) -> Res<bool>,
    ) -> Res<bool> {
        // node -> (depth, first edge of the branch that found it)
        let mut seen: HashMap<u64, (u32, u64), FxB> = HashMap::default();
        seen.insert(start, (0, u64::MAX));
        let mut front = vec![start];
        let mut home = false;
        for d in 1..=max {
            if front.is_empty() {
                break;
            }
            let t = Instant::now();
            let (mut next, mut edges) = (vec![], 0u64);
            for &n in &front {
                let branch = seen[&n].1;
                let mut go = true;
                let mut deg = 0u64;
                graph::neighbours(self.kv, n, dir, types, None, &mut |m, e, ty| {
                    if want.is_some() && !self.edge_ok(e, want)? {
                        return Ok(true);
                    }
                    edges += 1;
                    deg += 1;
                    if edges % 8192 == 0 {
                        self.tick()?;
                    }
                    self.walked(op, n, e, m, ty);
                    let br = if d == 1 { e } else { branch };
                    if m == start {
                        // back to the start: directed walks just close the cycle; undirected ones
                        // must not come back over the edge they left by
                        if !home && (dir != Dir::Both || br != e || n == start) {
                            home = true;
                            go = emit(m, &[])?;
                        }
                        return Ok(go);
                    }
                    match seen.entry(m) {
                        std::collections::hash_map::Entry::Vacant(v) => {
                            v.insert((d, br));
                            next.push(m);
                            go = emit(m, &[])?;
                        }
                        std::collections::hash_map::Entry::Occupied(x) => {
                            // two branches meeting means an undirected cycle through the start
                            if dir == Dir::Both && !home && x.get().1 != br && d + x.get().0 <= max {
                                home = true;
                                go = emit(start, &[])?;
                            }
                        }
                    }
                    Ok(go)
                })?;
                if deg > st.hub.get().0 {
                    st.hub.set((deg, n));
                }
                if !go {
                    return Ok(false);
                }
            }
            let mut l = st.levels.borrow_mut();
            if l.len() < d as usize {
                l.push(Level { depth: d, ..Default::default() });
            }
            let x = &mut l[d as usize - 1];
            x.frontier += front.len() as u64;
            x.edges += edges;
            x.nanos += t.elapsed().as_nanos() as u64;
            front = next;
        }
        Ok(true)
    }

    /// Bidirectional breadth-first search, always growing the smaller side.
    #[allow(clippy::too_many_arguments)]
    fn shortest(
        &self,
        op: usize,
        st: &OpStat,
        s: u64,
        t: u64,
        dir: Dir,
        types: &[u32],
        max: u32,
        want: &Option<Value>,
    ) -> Res<Option<Vec<u64>>> {
        if s == t {
            return Ok(Some(vec![]));
        }
        type Side = HashMap<u64, (u64, u64, u32), FxB>;
        let mut seen: [Side; 2] = Default::default();
        seen[0].insert(s, (s, 0, 0));
        seen[1].insert(t, (t, 0, 0));
        let mut front = [vec![s], vec![t]];
        let mut depth = [0u32; 2];
        while !front[0].is_empty() && !front[1].is_empty() && depth[0] + depth[1] < max {
            let k = (front[1].len() < front[0].len()) as usize;
            let d = match (k, dir) {
                (1, Dir::Out) => Dir::In,
                (1, Dir::In) => Dir::Out,
                (_, d) => d,
            };
            let clock = Instant::now();
            depth[k] += 1;
            let (mut next, mut edges) = (vec![], 0);
            let mut meet: Option<(u32, u64)> = None;
            for &n in &front[k] {
                self.tick()?;
                for (m, e) in self.adj(op, n, d, types, want)? {
                    edges += 1;
                    if seen[k].contains_key(&m) {
                        continue;
                    }
                    seen[k].insert(m, (n, e, depth[k]));
                    next.push(m);
                    if let Some(x) = seen[1 - k].get(&m) {
                        if meet.is_none_or(|b| x.2 < b.0) {
                            meet = Some((x.2, m));
                        }
                    }
                }
            }
            st.levels.borrow_mut().push(Level {
                depth: depth[0] + depth[1],
                frontier: front[k].len() as u64,
                edges,
                nanos: clock.elapsed().as_nanos() as u64,
            });
            if let Some((_, m)) = meet {
                let half = |k: usize| {
                    let (mut at, mut v) = (m, vec![]);
                    while let Some(&(p, e, d)) = seen[k].get(&at) {
                        if d == 0 {
                            break;
                        }
                        v.push(e);
                        at = p;
                    }
                    v
                };
                let mut p = half(0);
                p.reverse();
                p.extend(half(1));
                return Ok((p.len() <= max as usize).then_some(p));
            }
            front[k] = next;
        }
        Ok(None)
    }

    fn path(&self, r: &[Value], start: usize, rels: &[usize]) -> Res<Value> {
        let Value::Node(mut at) = r[start] else { return Ok(Value::Null) };
        let (mut ns, mut es) = (vec![at], vec![]);
        for s in rels {
            let list = match &r[*s] {
                Value::Edge(e) => vec![*e],
                Value::List(l) => {
                    l.iter().filter_map(|e| if let Value::Edge(e) = e { Some(*e) } else { None }).collect()
                }
                _ => return Ok(Value::Null),
            };
            for e in list {
                let Some((a, b, _)) = graph::edge_ends(self.kv, e)? else { return Ok(Value::Null) };
                at = if a == at { b } else { a };
                es.push(e);
                ns.push(at);
            }
        }
        Ok(Value::Path(Arc::new((ns, es))))
    }

    // ---- procedures ----

    fn call(&self, name: &str, a: &[Value], st: &OpStat) -> Res<Vec<Vec<Value>>> {
        let text = |i: usize| a.get(i).and_then(Value::as_str);
        let opts = |i: usize| if let Some(Value::Map(m)) = a.get(i) { m.clone() } else { Default::default() };
        let int = |v: Option<&Value>, d: i64| match v {
            None | Some(Value::Null) => Ok(d),
            Some(Value::Int(i)) if (1..=10_000).contains(i) => Ok(*i),
            _ => Err(Error::from("k must be an integer from 1 to 10000")),
        };
        let index = |label: &str, prop: Option<&str>, f: fn(&Kind) -> bool, how: &str| {
            let l = self.cat.label(label);
            self.cat
                .indexes
                .iter()
                .find(|i| Some(i.label) == l && prop.is_none_or(|p| p == i.prop) && f(&i.kind))
                .ok_or_else(|| {
                    Error::from(format!(
                        "no {how} index on {label}{}. Create one with: CREATE {} INDEX FOR (n:{label}) ON (n.{}){}",
                        prop.map_or(String::new(), |p| format!(".{p}")),
                        how.to_uppercase(),
                        prop.unwrap_or("..."),
                        if how == "vector" { " DIM 384" } else { "" }
                    ))
                })
        };
        let is_vec: fn(&Kind) -> bool = |k| matches!(k, Kind::Vector { .. });
        let is_text: fn(&Kind) -> bool = |k| matches!(k, Kind::Text);
        let vector = |ix: &graph::Index, v: &Value, k: usize| -> Res<Vec<(u64, f64)>> {
            let Kind::Vector { dim } = ix.kind else { unreachable!() };
            let q = graph::as_vec(v)
                .filter(|q| q.len() == dim)
                .ok_or_else(|| Error::from(format!("the query vector must be a list of {dim} numbers")))?;
            let (hits, how) = search::vector(self.kv, self.vecs, ix.id, &q, k, &|| self.tick())?;
            st.note.replace(how);
            Ok(hits)
        };
        Ok(match name {
            "vector.search" => {
                let (Some(l), Some(p), Some(v)) = (text(0), text(1), a.get(2)) else {
                    return Err("usage: vector.search('Label', 'property', $vector, k)".into());
                };
                vector(index(l, Some(p), is_vec, "vector")?, v, int(a.get(3), 10)? as usize)?
                    .into_iter()
                    .map(|(n, s)| vec![Value::Node(n), Value::Float(s)])
                    .collect()
            }
            "text.search" => {
                let (Some(l), Some(p), Some(q)) = (text(0), text(1), text(2)) else {
                    return Err("usage: text.search('Label', 'property', 'words', k)".into());
                };
                let ix = index(l, Some(p), is_text, "text")?;
                search::text(self.kv, ix.id, q, int(a.get(3), 10)? as usize, &|| self.tick())?
                    .into_iter()
                    .map(|(n, s)| vec![Value::Node(n), Value::Float(s)])
                    .collect()
            }
            "hybrid.search" => {
                let o = opts(1);
                let (Some(l), Some(q), Some(v)) = (text(0), o.get("text").and_then(Value::as_str), o.get("vector"))
                else {
                    return Err("usage: hybrid.search('Label', {text: 'words', vector: $vector, k: 10})".into());
                };
                let k = int(o.get("k"), 10)? as usize;
                let deep = (k * 4).max(40);
                let t = search::text(self.kv, index(l, None, is_text, "text")?.id, q, deep, &|| self.tick())?;
                let v = vector(index(l, None, is_vec, "vector")?, v, deep)?;
                // reciprocal rank fusion: no need to put the two score scales on one axis
                let mut m: HashMap<u64, (f64, Value, Value)> = HashMap::new();
                for (list, vec) in [(v, true), (t, false)] {
                    for (r, (n, _)) in list.into_iter().enumerate() {
                        let e = m.entry(n).or_insert((0.0, Value::Null, Value::Null));
                        e.0 += 1.0 / (61.0 + r as f64);
                        *(if vec { &mut e.1 } else { &mut e.2 }) = Value::Int(r as i64 + 1);
                    }
                }
                let mut v: Vec<_> = m.into_iter().collect();
                v.sort_by(|a, b| b.1 .0.total_cmp(&a.1 .0).then(a.0.cmp(&b.0)));
                v.truncate(k);
                v.into_iter().map(|(n, (s, a, b))| vec![Value::Node(n), Value::Float(s), a, b]).collect()
            }
            "algo.pagerank" | "algo.components" => {
                let o = opts(0);
                let ids = |k: &str, f: &dyn Fn(&str) -> Option<u32>| -> Res<Option<u32>> {
                    match o.get(k).and_then(Value::as_str) {
                        None => Ok(None),
                        Some(n) => f(n).map(Some).ok_or_else(|| format!("there is no {k} `{n}`").into()),
                    }
                };
                let g = algo::load(self, ids("label", &|n| self.cat.label(n))?, ids("type", &|n| self.cat.typ(n))?)?;
                st.note.replace(format!("{} nodes, {} edges in memory", g.ids.len(), g.dst.len()));
                if name == "algo.pagerank" {
                    let damping = o.get("damping").and_then(Value::num).unwrap_or(0.85);
                    algo::pagerank(self, &g, damping, int(o.get("iterations"), 30)?)?
                        .into_iter()
                        .map(|(n, s)| vec![Value::Node(n), Value::Float(s)])
                        .collect()
                } else {
                    algo::components(&g).into_iter().map(|(n, c)| vec![Value::Node(n), Value::Int(c as i64)]).collect()
                }
            }
            "db.labels" => self
                .cat
                .labels
                .iter()
                .zip(&self.cat.label_n)
                .map(|(l, n)| vec![Value::str(l), Value::Int(*n as i64)])
                .collect(),
            "db.types" => self
                .cat
                .types
                .iter()
                .zip(&self.cat.type_n)
                .map(|(l, n)| vec![Value::str(l), Value::Int(*n as i64)])
                .collect(),
            _ => return Err("internal: unknown procedure".into()),
        })
    }

    // ---- expressions ----

    fn test(&self, e: &Ex, r: &[Value]) -> Res<bool> {
        match self.eval(e, r)? {
            Value::Bool(b) => Ok(b),
            Value::Null => Ok(false),
            v => Err(format!("a condition must be true or false, not a {}", v.kind()).into()),
        }
    }
    pub fn eval(&self, e: &Ex, r: &[Value]) -> Res<Value> {
        self.ev(e, r, &mut vec![], &[])
    }

    fn prop(&self, v: &Value, p: &str) -> Res<Value> {
        Ok(match v {
            Value::Node(n) => graph::node_prop(self.kv, *n, p)?,
            Value::Edge(e) => graph::edge_prop(self.kv, *e, p)?,
            Value::Map(m) => m.get(p).cloned().unwrap_or(Value::Null),
            Value::Null => Value::Null,
            v => return Err(format!("can't read .{p} on a {}", v.kind()).into()),
        })
    }

    fn has_props(&self, v: &Value, want: &Value) -> Res<bool> {
        let Value::Map(m) = want else { return Err("pattern properties must be a map".into()) };
        for (k, w) in m.iter() {
            if self.prop(v, k)?.equals(w) != Some(true) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn ev(&self, e: &Ex, r: &[Value], l: &mut Vec<Value>, aggs: &[Value]) -> Res<Value> {
        let tri = |v: Value| match v {
            Value::Bool(b) => Ok(Some(b)),
            Value::Null => Ok(None),
            v => Err(Error::from(format!("expected true or false, got a {}", v.kind()))),
        };
        let b3 = |v: Option<bool>| v.map_or(Value::Null, Value::Bool);
        Ok(match e {
            Ex::Lit(v) => v.clone(),
            Ex::Slot(i) => r[*i].clone(),
            Ex::Local(i) => l[*i].clone(),
            Ex::Agg(i) => aggs[*i].clone(),
            Ex::Param(p) => self.params.get(p).cloned().ok_or_else(|| format!("missing parameter ${p}"))?,
            Ex::Prop(a, p) => {
                // avoid cloning the holder for the common n.prop
                if let Ex::Slot(i) = **a {
                    self.prop(&r[i], p)?
                } else {
                    self.prop(&self.ev(a, r, l, aggs)?, p)?
                }
            }
            Ex::Not(a) => b3(tri(self.ev(a, r, l, aggs)?)?.map(|b| !b)),
            Ex::Neg(a) => match self.ev(a, r, l, aggs)? {
                Value::Int(i) => Value::Int(i.checked_neg().ok_or("integer overflow")?),
                Value::Float(f) => Value::Float(-f),
                Value::Null => Value::Null,
                v => return Err(format!("can't negate a {}", v.kind()).into()),
            },
            Ex::IsNull(a, y) => Value::Bool(self.ev(a, r, l, aggs)?.is_null() == *y),
            Ex::Bin(Bin::And, a, b) => match tri(self.ev(a, r, l, aggs)?)? {
                Some(false) => Value::Bool(false),
                x => match (x, tri(self.ev(b, r, l, aggs)?)?) {
                    (_, Some(false)) => Value::Bool(false),
                    (Some(true), Some(true)) => Value::Bool(true),
                    _ => Value::Null,
                },
            },
            Ex::Bin(Bin::Or, a, b) => match tri(self.ev(a, r, l, aggs)?)? {
                Some(true) => Value::Bool(true),
                x => match (x, tri(self.ev(b, r, l, aggs)?)?) {
                    (_, Some(true)) => Value::Bool(true),
                    (Some(false), Some(false)) => Value::Bool(false),
                    _ => Value::Null,
                },
            },
            Ex::Bin(o, a, b) => {
                let (a, b) = (self.ev(a, r, l, aggs)?, self.ev(b, r, l, aggs)?);
                match (o, &a, &b) {
                    (Bin::Add, Value::Str(x), y) => self.room(x.len() + y.as_str().map_or(0, str::len), 0)?,
                    (Bin::Add, Value::List(x), y) => {
                        self.room(0, x.len() + if let Value::List(y) = y { y.len() } else { 1 })?
                    }
                    (Bin::In, _, Value::List(x)) => self.spin(x.len() / 8)?,
                    _ => {}
                }
                binary(*o, a, b)?
            }
            Ex::List(v) => Value::list(v.iter().map(|x| self.ev(x, r, l, aggs)).collect::<Res<_>>()?),
            Ex::Map(v) => Value::Map(Arc::new(
                v.iter().map(|(k, x)| Ok((k.clone(), self.ev(x, r, l, aggs)?))).collect::<Res<_>>()?,
            )),
            Ex::Index(a, i) => match (self.ev(a, r, l, aggs)?, self.ev(i, r, l, aggs)?) {
                (Value::List(v), Value::Int(i)) => at(&v, i),
                (Value::Null, _) | (_, Value::Null) => Value::Null,
                (m, Value::Str(k)) => self.prop(&m, &k)?,
                (a, b) => return Err(format!("can't index a {} with a {}", a.kind(), b.kind()).into()),
            },
            Ex::Slice(a, x, y) => {
                let Value::List(v) = self.ev(a, r, l, aggs)? else { return Ok(Value::Null) };
                let n = v.len() as i64;
                let mut end = |e: &Option<Box<Ex>>, d: i64| -> Res<i64> {
                    Ok(match e {
                        None => d,
                        Some(e) => match self.ev(e, r, l, aggs)? {
                            Value::Int(i) => if i < 0 { n.saturating_add(i) } else { i }.clamp(0, n),
                            _ => return Err("slice bounds must be integers".into()),
                        },
                    })
                };
                let (x, y) = (end(x, 0)?, end(y, n)?);
                Value::list(if x < y { v[x as usize..y as usize].to_vec() } else { vec![] })
            }
            Ex::Case(s, w, d) => {
                let s = s.as_ref().map(|s| self.ev(s, r, l, aggs)).transpose()?;
                for (c, v) in w {
                    let c = self.ev(c, r, l, aggs)?;
                    if match &s {
                        Some(s) => s.equals(&c) == Some(true),
                        None => tri(c)? == Some(true),
                    } {
                        return self.ev(v, r, l, aggs);
                    }
                }
                return d.as_ref().map_or(Ok(Value::Null), |d| self.ev(d, r, l, aggs));
            }
            Ex::Comp(_, a, f, m) => {
                let v = match self.ev(a, r, l, aggs)? {
                    Value::List(v) => v,
                    Value::Null => return Ok(Value::Null),
                    v => return Err(format!("expected a list, got a {}", v.kind()).into()),
                };
                let mut out = vec![];
                for x in v.iter() {
                    self.spin(1)?;
                    l.push(x.clone());
                    let keep = f.as_ref().map_or(Ok(Some(true)), |f| tri(self.ev(f, r, l, aggs)?));
                    if keep? == Some(true) {
                        out.push(m.as_ref().map_or(Ok(x.clone()), |m| self.ev(m, r, l, aggs))?);
                    }
                    l.pop();
                }
                // inner lists pile up inside outer ones
                if l.is_empty() {
                    self.room(0, out.len())?
                } else {
                    self.hold(out.len())?
                }
                Value::list(out)
            }
            Ex::Quant(q, _, a, c) => {
                let v = match self.ev(a, r, l, aggs)? {
                    Value::List(v) => v,
                    Value::Null => return Ok(Value::Null),
                    v => return Err(format!("expected a list, got a {}", v.kind()).into()),
                };
                let (mut t, mut u) = (0, 0);
                for x in v.iter() {
                    self.spin(1)?;
                    l.push(x.clone());
                    match tri(self.ev(c, r, l, aggs)?)? {
                        Some(true) => t += 1,
                        None => u += 1,
                        _ => {}
                    }
                    l.pop();
                }
                b3(match q.as_str() {
                    "any" => {
                        if t > 0 {
                            Some(true)
                        } else if u > 0 {
                            None
                        } else {
                            Some(false)
                        }
                    }
                    "none" => {
                        if t > 0 {
                            Some(false)
                        } else if u > 0 {
                            None
                        } else {
                            Some(true)
                        }
                    }
                    "all" => {
                        if t + u < v.len() {
                            Some(false)
                        } else if u > 0 {
                            None
                        } else {
                            Some(true)
                        }
                    }
                    _ => {
                        if t > 1 {
                            Some(false)
                        } else if u > 0 {
                            None
                        } else {
                            Some(t == 1)
                        }
                    }
                })
            }
            Ex::LabelIds(a, ids) => match self.ev(a, r, l, aggs)? {
                Value::Node(n) => {
                    for i in ids {
                        match i {
                            Some(i) if self.kv.has(kv::LABEL, &graph::k2(*i, n))? => {}
                            _ => return Ok(Value::Bool(false)),
                        }
                    }
                    Value::Bool(true)
                }
                Value::Null => Value::Null,
                v => return Err(format!("a {} has no labels", v.kind()).into()),
            },
            Ex::Sub(ops) => {
                let w = ops.iter().map(width).max().unwrap_or(0).max(r.len());
                let mut b = Batch::new(w);
                b.push(r);
                let mut any = false;
                self.run(ops, b, &mut |_| {
                    any = true;
                    Ok(false)
                })?;
                Value::Bool(any)
            }
            Ex::Distinct(a, b) => {
                let has = |v: &Value, e: &Value| match v {
                    Value::List(l) => l.iter().any(|x| x.equals(e) == Some(true)),
                    v => v.equals(e) == Some(true),
                };
                Value::Bool(match &r[*a] {
                    Value::List(l) => !l.iter().any(|e| has(&r[*b], e)),
                    e => !has(&r[*b], e),
                })
            }
            Ex::Func(n, _, a) => {
                let a = a.iter().map(|x| self.ev(x, r, l, aggs)).collect::<Res<Vec<_>>>()?;
                self.func(n, a)?
            }
            Ex::Var(_) | Ex::CountStar | Ex::Labels(..) | Ex::Exists(..) => {
                return Err("internal: unresolved expression".into())
            }
        })
    }

    fn func(&self, n: &str, a: Vec<Value>) -> Res<Value> {
        use Value::*;
        let bad = || Err(Error::from(format!("{n}() can't take a {}", a[0].kind())));
        if n == "coalesce" {
            return Ok(a.into_iter().find(|v| !v.is_null()).unwrap_or(Null));
        }
        if n == "matches" {
            return Ok(Bool(self.has_props(&a[0], &a[1])?));
        }
        if a.iter().any(Value::is_null) {
            return Ok(Null);
        }
        let s = |i: usize| a[i].as_str().ok_or_else(|| Error::from(format!("{n}() needs a string")));
        let f = |g: fn(f64) -> f64| {
            a[0].num().map(|x| Float(g(x))).ok_or_else(|| Error::from(format!("{n}() needs a number")))
        };
        let int =
            |i: usize| if let Int(x) = a[i] { Ok(x) } else { Err(Error::from(format!("{n}() needs an integer"))) };
        Ok(match n {
            "id" => match a[0] {
                Node(i) | Edge(i) => Int(i as i64),
                _ => return bad(),
            },
            "labels" => {
                match a[0] {
                    Node(i) => Value::list(graph::node(self.kv, i)?.map_or(vec![], |x| {
                        x.labels.iter().map(|l| Value::str(&self.cat.labels[*l as usize])).collect()
                    })),
                    _ => return bad(),
                }
            }
            "type" => match a[0] {
                Edge(i) => graph::edge_ends(self.kv, i)?.map_or(Null, |e| Value::str(&self.cat.types[e.2 as usize])),
                _ => return bad(),
            },
            "startnode" | "endnode" => match a[0] {
                Edge(i) => {
                    graph::edge_ends(self.kv, i)?.map_or(Null, |e| Node(if n == "startnode" { e.0 } else { e.1 }))
                }
                _ => return bad(),
            },
            "properties" | "keys" => {
                let m = match &a[0] {
                    Node(i) => Arc::new(graph::node(self.kv, *i)?.map(|x| x.props).unwrap_or_default()),
                    Edge(i) => Arc::new(graph::edge(self.kv, *i)?.map(|x| x.props).unwrap_or_default()),
                    Map(m) => m.clone(),
                    _ => return bad(),
                };
                if n == "keys" {
                    Value::list(m.keys().map(|k| Value::str(k)).collect())
                } else {
                    Map(m)
                }
            }
            "degree" => match a[0] {
                Node(i) => {
                    let mut c = 0;
                    graph::neighbours(self.kv, i, Dir::Both, &[], None, &mut |_, _, _| {
                        c += 1;
                        Ok(true)
                    })?;
                    Int(c)
                }
                _ => return bad(),
            },
            "size" | "length" => Int(match &a[0] {
                List(l) => l.len(),
                Str(s) => s.chars().count(),
                Path(p) => p.1.len(),
                Map(m) => m.len(),
                _ => return bad(),
            } as i64),
            "nodes" => match &a[0] {
                Path(p) => Value::list(p.0.iter().map(|x| Node(*x)).collect()),
                _ => return bad(),
            },
            "relationships" => match &a[0] {
                Path(p) => Value::list(p.1.iter().map(|x| Edge(*x)).collect()),
                _ => return bad(),
            },
            "head" => match &a[0] {
                List(l) => at(l, 0),
                _ => return bad(),
            },
            "last" => match &a[0] {
                List(l) => at(l, -1),
                _ => return bad(),
            },
            "tail" => match &a[0] {
                List(l) => Value::list(l.iter().skip(1).cloned().collect()),
                _ => return bad(),
            },
            "reverse" => match &a[0] {
                List(l) => Value::list(l.iter().rev().cloned().collect()),
                Str(s) => Value::str(&s.chars().rev().collect::<String>()),
                _ => return bad(),
            },
            "range" => {
                let (x, y, z) = (int(0)?, int(1)?, if a.len() > 2 { int(2)? } else { 1 });
                if z == 0 {
                    return Err("range() needs a step other than 0".into());
                }
                let n = ((y as i128 - x as i128) / z as i128 + 1).max(0);
                if (y as i128 - x as i128) * (z.signum() as i128) < 0 {
                    return Ok(Value::list(vec![]));
                }
                if n > 10_000_000 {
                    return Err("range() is limited to 10,000,000 values".into());
                }
                self.hold(n as usize)?;
                Value::list((0..n as i64).map(|i| Int(x + i * z)).collect())
            }
            "tointeger" => match &a[0] {
                Int(i) => Int(*i),
                Float(f) => Int(*f as i64),
                Str(s) => s
                    .trim()
                    .parse()
                    .map(Int)
                    .or_else(|_| s.trim().parse::<f64>().map(|f| Int(f as i64)))
                    .unwrap_or(Null),
                Bool(b) => Int(*b as i64),
                _ => return bad(),
            },
            "tofloat" => match &a[0] {
                Str(s) => s.trim().parse().map(Float).unwrap_or(Null),
                v => v.num().map_or_else(bad, |x| Ok(Float(x)))?,
            },
            "toboolean" => match &a[0] {
                Bool(b) => Bool(*b),
                Str(s) => s.to_lowercase().parse().map(Bool).unwrap_or(Null),
                _ => return bad(),
            },
            "tostring" => match &a[0] {
                Str(_) => a[0].clone(),
                Int(_) | Float(_) | Bool(_) => Value::str(&show(&Ex::Lit(a[0].clone()), &|_| String::new())),
                _ => return bad(),
            },
            "tolower" | "lower" => Value::str(&s(0)?.to_lowercase()),
            "toupper" | "upper" => Value::str(&s(0)?.to_uppercase()),
            "trim" => Value::str(s(0)?.trim()),
            "split" => {
                self.room(0, s(0)?.matches(s(1)?).count() + 1)?;
                Value::list(s(0)?.split(s(1)?).map(Value::str).collect())
            }
            "replace" => {
                let (x, from, to) = (s(0)?, s(1)?, s(2)?);
                let n = x.matches(from).count();
                self.room((x.len() - n * from.len()).saturating_add(n.saturating_mul(to.len())), 0)?;
                Value::str(&x.replace(from, to))
            }
            "substring" => {
                let from = int(1)?.max(0) as usize;
                let len = if a.len() > 2 { int(2)?.max(0) as usize } else { usize::MAX };
                Value::str(&s(0)?.chars().skip(from).take(len).collect::<String>())
            }
            "abs" => match a[0] {
                Int(i) => Int(i.checked_abs().ok_or("integer overflow")?),
                _ => f(f64::abs)?,
            },
            "ceil" => f(f64::ceil)?,
            "floor" => f(f64::floor)?,
            "round" => f(f64::round)?,
            "sqrt" => f(f64::sqrt)?,
            "log" => f(f64::ln)?,
            "exp" => f(f64::exp)?,
            "sign" => f(|x| if x == 0.0 { 0.0 } else { x.signum() })?,
            "timestamp" => Int(crate::now_ms() as i64),
            "similarity" => {
                let (Some(x), Some(y)) = (graph::as_vec(&a[0]), graph::as_vec(&a[1])) else {
                    return Err("similarity() needs two lists of numbers".into());
                };
                if x.len() != y.len() {
                    return Err("similarity() needs two lists of the same length".into());
                }
                Float(search::cosine(&x, &y) as f64)
            }
            _ => return Err(format!("unknown function {n}()").into()),
        })
    }

    pub fn json(&self, v: &Value) -> Res<J> {
        let props = |m: &Props| -> Res<J> {
            Ok(J::Object(m.iter().map(|(k, v)| Ok((k.clone(), self.json(v)?))).collect::<Res<_>>()?))
        };
        Ok(match v {
            Value::Null => J::Null,
            Value::Bool(b) => json!(b),
            Value::Int(i) => json!(i),
            Value::Float(f) => json!(f),
            Value::Str(s) => json!(&**s),
            Value::List(l) => J::Array(l.iter().map(|x| self.json(x)).collect::<Res<_>>()?),
            Value::Map(m) => props(m)?,
            Value::Node(i) => match graph::node(self.kv, *i)? {
                Some(n) => {
                    json!({"_node": i, "labels": n.labels.iter().map(|l| &self.cat.labels[*l as usize]).collect::<Vec<_>>(), "props": props(&n.props)?})
                }
                None => json!({"_node": i, "deleted": true}),
            },
            Value::Edge(i) => match graph::edge(self.kv, *i)? {
                Some(e) => {
                    json!({"_edge": i, "type": self.cat.types[e.typ as usize], "src": e.src, "dst": e.dst, "props": props(&e.props)?})
                }
                None => json!({"_edge": i, "deleted": true}),
            },
            Value::Path(p) => json!({
                "nodes": p.0.iter().map(|n| self.json(&Value::Node(*n))).collect::<Res<Vec<_>>>()?,
                "edges": p.1.iter().map(|n| self.json(&Value::Edge(*n))).collect::<Res<Vec<_>>>()?,
            }),
        })
    }

    // ---- projection ----

    fn count(&self, e: &Option<Ex>, what: &str) -> Res<Option<usize>> {
        let Some(e) = e else { return Ok(None) };
        match self.eval(e, &[])? {
            Value::Int(n) if n >= 0 => Ok(Some(n as usize)),
            _ => Err(format!("{what} must be an integer of 0 or more").into()),
        }
    }

    fn project(&self, s: &Stage, p: &Project, input: Batch) -> Res<Batch> {
        let w = p.items.len();
        let skip = self.count(&p.skip, "SKIP")?.unwrap_or(0);
        let limit = self.count(&p.limit, "LIMIT")?;
        let want = limit.map(|l| l.saturating_add(skip));
        let sorted = !p.order.is_empty();
        // (sort keys, output row)
        let mut rows: Vec<(Vec<Value>, Vec<Value>)> = vec![];
        let sort = |rows: &mut Vec<(Vec<Value>, Vec<Value>)>| {
            rows.sort_by(|a, b| {
                p.order
                    .iter()
                    .zip(a.0.iter().zip(&b.0))
                    .map(|((_, d), (x, y))| if *d { y.order(x) } else { x.order(y) })
                    .find(|c| *c != Ordering::Equal)
                    .unwrap_or(Ordering::Equal)
            })
        };
        let mut seen: HashSet<Vec<u8>> = HashSet::new();
        let mut out = Batch::new(w);
        let id = s.sink.id;
        let st = &self.st.ops[id];
        let mut push = |r: Vec<Value>, inp: Option<&[Value]>| -> Res<bool> {
            if p.distinct && !seen.insert(row_key(&r)) {
                return Ok(true);
            }
            if sorted {
                let k = p
                    .order
                    .iter()
                    .map(|(e, _)| self.eval(e, if p.order_out { &r } else { inp.unwrap() }))
                    .collect::<Res<_>>()?;
                let heft = w + p.order.len() + heft(&r);
                rows.push((k, r));
                match want {
                    Some(n) if rows.len() >= n.saturating_mul(2).saturating_add(1024) => {
                        sort(&mut rows);
                        rows.truncate(n);
                    }
                    None => self.hold(heft)?,
                    _ => {}
                }
                return Ok(true);
            }
            self.hold(w + heft(&r))?;
            out.push(&r);
            Ok(want.is_none_or(|n| out.n < n))
        };
        if want != Some(0) || p.grouped {
            let mut groups: HashMap<Vec<u8>, usize> = HashMap::new();
            let mut state: Vec<(Vec<Value>, Vec<Acc>)> = vec![];
            if p.grouped && p.keys.is_empty() {
                state.push((vec![Value::Null; s.width], p.aggs.iter().map(Acc::new).collect()));
            }
            let mut sink = |b: Batch| -> Res<bool> {
                let prev = self.st.switch(self.kv, id);
                add(&st.rows_in, b.n as u64);
                let mut go = true;
                for i in 0..b.n {
                    let r = b.row(i);
                    if !p.grouped {
                        go = push(p.items.iter().map(|e| self.eval(e, r)).collect::<Res<_>>()?, Some(r))?;
                        if !go {
                            break;
                        }
                        continue;
                    }
                    let g = if p.keys.is_empty() {
                        0
                    } else {
                        let k = p.keys.iter().map(|k| self.eval(&p.items[*k], r)).collect::<Res<Vec<_>>>()?;
                        let k = row_key(&k);
                        match groups.get(&k) {
                            Some(g) => *g,
                            None => {
                                self.hold(r.len() + p.aggs.len())?;
                                state.push((r.to_vec(), p.aggs.iter().map(Acc::new).collect()));
                                groups.insert(k, state.len() - 1);
                                state.len() - 1
                            }
                        }
                    };
                    let (first, accs) = &mut state[g];
                    if p.keys.is_empty() && first.iter().all(Value::is_null) {
                        first.clone_from_slice(r);
                    }
                    for (a, acc) in p.aggs.iter().zip(accs) {
                        let v = match &a.arg {
                            None => Value::Bool(true),
                            Some(e) => self.eval(e, r)?,
                        };
                        self.hold(acc.add(v)?)?;
                    }
                }
                self.st.switch(self.kv, prev);
                Ok(go)
            };
            let mut inp = input;
            if inp.w != s.width {
                let mut b = Batch::new(s.width);
                b.extend(&inp);
                inp = b;
            }
            self.run(&s.ops, inp, &mut sink)?;
            self.st.switch(self.kv, id);
            for (first, accs) in state {
                let a = accs.into_iter().map(Acc::done).collect::<Res<Vec<_>>>()?;
                if !push(p.items.iter().map(|e| self.ev(e, &first, &mut vec![], &a)).collect::<Res<_>>()?, None)? {
                    break;
                }
            }
        }
        if sorted {
            sort(&mut rows);
            for (_, r) in rows.into_iter().skip(skip).take(limit.unwrap_or(usize::MAX)) {
                out.push(&r);
            }
        } else if skip > 0 {
            let n = skip.min(out.n);
            out.d.drain(..n * w);
            out.n -= n;
        }
        if let Some(l) = limit.filter(|l| *l < out.n) {
            out.d.truncate(l * w);
            out.n = l;
        }
        add(&st.rows_out, out.n as u64);
        Ok(out)
    }

    fn collect(&self, s: &Stage, input: Batch) -> Res<Batch> {
        let mut out = Batch::new(s.width);
        let mut b = Batch::new(s.width);
        b.extend(&input);
        self.run(&s.ops, b, &mut |x: Batch| {
            self.hold(x.d.len() + heft(&x.d))?;
            out.n += x.n;
            out.d.extend(x.d);
            Ok(true)
        })?;
        Ok(out)
    }
}

fn width(o: &Op) -> usize {
    match &o.kind {
        OpKind::AllNodes { slot }
        | OpKind::LabelScan { slot, .. }
        | OpKind::NodeById { slot, .. }
        | OpKind::IndexSeek { slot, .. }
        | OpKind::IndexRange { slot, .. }
        | OpKind::IndexPick { slot, .. }
        | OpKind::Path { slot, .. }
        | OpKind::Unwind { slot, .. } => slot + 1,
        OpKind::Expand { rel, to, .. } | OpKind::VarExpand { rel, to, .. } | OpKind::Shortest { rel, to, .. } => {
            rel.max(to) + 1
        }
        _ => 0,
    }
}

/// Memory that text of its own adds to these values, counted in units of one value.
fn heft(v: &[Value]) -> usize {
    v.iter()
        .map(|v| {
            if let Value::Str(s) = v {
                if Arc::strong_count(s) <= 2 {
                    s.len() / 16
                } else {
                    0
                }
            } else {
                0
            }
        })
        .sum()
}

fn at(l: &[Value], i: i64) -> Value {
    let i = if i < 0 { l.len() as i64 + i } else { i };
    usize::try_from(i).ok().and_then(|i| l.get(i)).cloned().unwrap_or(Value::Null)
}

fn binary(o: Bin, a: Value, b: Value) -> Res<Value> {
    use Value::*;
    let b3 = |v: Option<bool>| v.map_or(Null, Bool);
    Ok(match o {
        Bin::Eq => b3(a.equals(&b)),
        Bin::Ne => b3(a.equals(&b).map(|x| !x)),
        Bin::Lt => b3(a.compare(&b).map(Ordering::is_lt)),
        Bin::Le => b3(a.compare(&b).map(Ordering::is_le)),
        Bin::Gt => b3(a.compare(&b).map(Ordering::is_gt)),
        Bin::Ge => b3(a.compare(&b).map(Ordering::is_ge)),
        Bin::Xor => match (&a, &b) {
            (Bool(x), Bool(y)) => Bool(x != y),
            (Null, _) | (_, Null) => Null,
            _ => return Err("XOR needs true or false on both sides".into()),
        },
        Bin::In => match (&a, &b) {
            (_, Null) => Null,
            (a, List(l)) => {
                let mut unknown = false;
                for x in l.iter() {
                    match a.equals(x) {
                        Some(true) => return Ok(Bool(true)),
                        None => unknown = true,
                        _ => {}
                    }
                }
                if unknown {
                    Null
                } else {
                    Bool(false)
                }
            }
            _ => return Err("IN needs a list on its right side".into()),
        },
        Bin::Starts | Bin::Ends | Bin::Contains => match (a.as_str(), b.as_str()) {
            (Some(x), Some(y)) => Bool(match o {
                Bin::Starts => x.starts_with(y),
                Bin::Ends => x.ends_with(y),
                _ => x.contains(y),
            }),
            _ => Null,
        },
        _ => {
            if a.is_null() || b.is_null() {
                return Ok(Null);
            }
            let over = || Error::from("integer overflow");
            match (o, &a, &b) {
                (Bin::Add, Int(x), Int(y)) => Int(x.checked_add(*y).ok_or_else(over)?),
                (Bin::Sub, Int(x), Int(y)) => Int(x.checked_sub(*y).ok_or_else(over)?),
                (Bin::Mul, Int(x), Int(y)) => Int(x.checked_mul(*y).ok_or_else(over)?),
                (Bin::Div | Bin::Mod, Int(_), Int(0)) => return Err("division by zero".into()),
                (Bin::Div, Int(x), Int(y)) => Int(x.checked_div(*y).ok_or_else(over)?),
                (Bin::Mod, Int(x), Int(y)) => Int(x.checked_rem(*y).ok_or_else(over)?),
                (Bin::Add, List(x), List(y)) => Value::list(x.iter().chain(y.iter()).cloned().collect()),
                (Bin::Add, List(x), y) => Value::list(x.iter().cloned().chain([y.clone()]).collect()),
                (Bin::Add, Str(x), Str(y)) => Value::str(&format!("{x}{y}")),
                (Bin::Add, Str(x), y) if y.num().is_some() => {
                    Value::str(&format!("{x}{}", show(&Ex::Lit(y.clone()), &|_| String::new())))
                }
                _ => match (a.num(), b.num()) {
                    (Some(x), Some(y)) => Float(match o {
                        Bin::Add => x + y,
                        Bin::Sub => x - y,
                        Bin::Mul => x * y,
                        Bin::Div => x / y,
                        Bin::Mod => x % y,
                        _ => x.powf(y),
                    }),
                    _ => return Err(format!("can't do arithmetic on a {} and a {}", a.kind(), b.kind()).into()),
                },
            }
        }
    })
}

struct Acc {
    kind: u8,
    seen: Option<HashSet<Vec<u8>>>,
    n: u64,
    sum: f64,
    int: Option<i128>,
    sq: f64,
    best: Value,
    list: Vec<Value>,
}
impl Acc {
    fn new(a: &Agg) -> Self {
        let kind = match a.name.as_str() {
            "count" => 0,
            "sum" => 1,
            "avg" => 2,
            "min" => 3,
            "max" => 4,
            "collect" => 5,
            _ => 6,
        };
        Acc {
            kind,
            seen: a.distinct.then(HashSet::new),
            n: 0,
            sum: 0.0,
            int: Some(0),
            sq: 0.0,
            best: Value::Null,
            list: vec![],
        }
    }
    /// Returns how many values it now has to keep in memory for this one.
    fn add(&mut self, v: Value) -> Res<usize> {
        if v.is_null() {
            return Ok(0);
        }
        let mut held = 0;
        if let Some(s) = &mut self.seen {
            if !s.insert(row_key(std::slice::from_ref(&v))) {
                return Ok(0);
            }
            held = 1;
        }
        self.n += 1;
        match self.kind {
            0 => {}
            1 | 2 | 6 => {
                let x = v.num().ok_or_else(|| format!("can't add up a {}", v.kind()))?;
                self.int = match (self.int, &v) {
                    (Some(a), Value::Int(b)) => Some(a + *b as i128),
                    _ => None,
                };
                // Welford, so stdev stays accurate
                let d = x - self.sum / (self.n as f64 - 1.0).max(1.0);
                self.sum += x;
                self.sq += d * (x - self.sum / self.n as f64);
            }
            3 => {
                if self.best.is_null() || v.order(&self.best).is_lt() {
                    self.best = v
                }
            }
            4 => {
                if self.best.is_null() || v.order(&self.best).is_gt() {
                    self.best = v
                }
            }
            _ => {
                held += 1 + heft(std::slice::from_ref(&v));
                self.list.push(v);
            }
        }
        Ok(held)
    }
    fn done(self) -> Res<Value> {
        Ok(match self.kind {
            0 => Value::Int(self.n as i64),
            1 => match self.int {
                Some(i) => Value::Int(i64::try_from(i).map_err(|_| "integer overflow in sum()")?),
                None => Value::Float(self.sum),
            },
            2 => {
                if self.n == 0 {
                    Value::Null
                } else {
                    Value::Float(self.int.map_or(self.sum, |i| i as f64) / self.n as f64)
                }
            }
            3 | 4 => self.best,
            5 => Value::list(self.list),
            _ => Value::Float(if self.n < 2 { 0.0 } else { (self.sq / (self.n as f64 - 1.0)).sqrt() }),
        })
    }
}

/// (name, fewest arguments, most arguments)
pub const FUNCS: [(&str, usize, usize); 40] = [
    ("id", 1, 1),
    ("labels", 1, 1),
    ("type", 1, 1),
    ("startnode", 1, 1),
    ("endnode", 1, 1),
    ("properties", 1, 1),
    ("keys", 1, 1),
    ("degree", 1, 1),
    ("size", 1, 1),
    ("length", 1, 1),
    ("nodes", 1, 1),
    ("relationships", 1, 1),
    ("head", 1, 1),
    ("last", 1, 1),
    ("tail", 1, 1),
    ("reverse", 1, 1),
    ("range", 2, 3),
    ("tointeger", 1, 1),
    ("tofloat", 1, 1),
    ("toboolean", 1, 1),
    ("tostring", 1, 1),
    ("tolower", 1, 1),
    ("lower", 1, 1),
    ("toupper", 1, 1),
    ("upper", 1, 1),
    ("trim", 1, 1),
    ("split", 2, 2),
    ("replace", 3, 3),
    ("substring", 2, 3),
    ("abs", 1, 1),
    ("ceil", 1, 1),
    ("floor", 1, 1),
    ("round", 1, 1),
    ("sqrt", 1, 1),
    ("log", 1, 1),
    ("exp", 1, 1),
    ("sign", 1, 1),
    ("timestamp", 0, 0),
    ("similarity", 2, 2),
    ("coalesce", 1, 100),
];

/// Everything a running statement needs. Reads and writes share it.
pub struct Job<'a, 't> {
    pub kv: &'a mut Kv<'t>,
    /// copied on the first write, so reads share it
    pub cat: &'a mut Arc<Cat>,
    pub params: &'a BTreeMap<String, Value>,
    pub st: &'a Stats,
    pub lim: &'a Limits,
    pub vecs: &'a Vecs,
    pub changes: &'a mut Vec<graph::VecChange>,
    pub counts: Counts,
}

macro_rules! ctx {
    ($j:expr) => {
        Ctx { kv: &*$j.kv, cat: &**$j.cat, params: $j.params, st: $j.st, lim: $j.lim, vecs: $j.vecs }
    };
}

impl Job<'_, '_> {
    pub fn run(&mut self, plan: &Plan) -> Res<Batch> {
        let mut b = Batch::new(0);
        b.n = 1;
        for s in &plan.stages {
            self.st.switch(self.kv, s.sink.id);
            if let OpKind::Project(p) = &s.sink.kind {
                let c = ctx!(self);
                b = c.project(s, p, b)?;
                if let Some(f) = &s.filter {
                    let mut wide = Batch::new(s.filter_width);
                    wide.extend(&b);
                    let mut out = Batch::new(b.w);
                    c.run(std::slice::from_ref(f), wide, &mut |x: Batch| {
                        out.extend(&x);
                        Ok(true)
                    })?;
                    b = out;
                }
                continue;
            }
            // Writes see every matched row first, so a query never reads its own half-done work.
            b = ctx!(self).collect(s, b)?;
            self.st.switch(self.kv, s.sink.id);
            let st = &self.st.ops[s.sink.id];
            add(&st.rows_in, b.n as u64);
            self.write(&s.sink.kind, &mut b)?;
            add(&st.rows_out, b.n as u64);
        }
        self.st.switch(self.kv, 0);
        Ok(b)
    }

    fn w(&mut self, f: impl FnOnce(&mut Writer) -> Res<u64>) -> Res<u64> {
        let mut w = Writer {
            kv: self.kv,
            cat: Arc::make_mut(self.cat),
            vecs: self.changes,
            n: std::mem::take(&mut self.counts),
        };
        let r = f(&mut w);
        self.counts = w.n;
        r
    }

    fn props(&self, e: &Option<Ex>, r: &[Value]) -> Res<Props> {
        let Some(e) = e else { return Ok(Props::new()) };
        let c = ctx!(self);
        Ok(match c.eval(e, r)? {
            Value::Map(m) => (*m).clone(),
            v @ (Value::Node(_) | Value::Edge(_)) => match c.func("properties", vec![v])? {
                Value::Map(m) => (*m).clone(),
                _ => Props::new(),
            },
            v => return Err(format!("properties must be a map, not a {}", v.kind()).into()),
        })
    }

    fn make(&mut self, m: &Make, r: &mut [Value]) -> Res<()> {
        for (s, known, labels, props) in &m.nodes {
            if *known {
                if !matches!(r[*s], Value::Node(_)) {
                    return Err("can't create a relationship from a missing node".into());
                }
            } else if !matches!(r[*s], Value::Node(_)) {
                let p = self.props(props, r)?;
                r[*s] = Value::Node(self.w(|w| w.create_node(labels, p))?);
            }
        }
        for (s, a, b, t, props) in &m.rels {
            let (Value::Node(a), Value::Node(b)) = (&r[*a], &r[*b]) else {
                return Err("a relationship needs two nodes".into());
            };
            let (a, b) = (*a, *b);
            let p = self.props(props, r)?;
            r[*s] = Value::Edge(self.w(|w| w.create_edge(a, t, b, p))?);
        }
        if let Some((s, start, rels)) = &m.path {
            r[*s] = ctx!(self).path(r, *start, rels)?;
        }
        Ok(())
    }

    fn set(&mut self, ops: &[SetOp], r: &[Value]) -> Res<()> {
        for o in ops {
            let (target, change): (Value, Box<dyn FnOnce(&mut Props)>) = match o {
                SetOp::Prop(t, p, e) => {
                    let (t, v, p) = (ctx!(self).eval(t, r)?, ctx!(self).eval(e, r)?, p.clone());
                    (t, Box::new(move |m| drop(m.insert(p, v))))
                }
                SetOp::All(t, e, merge) => {
                    let m = self.props(&Some(e.clone()), r)?;
                    let merge = *merge;
                    (r[*t].clone(), Box::new(move |x| if merge { x.extend(m) } else { *x = m }))
                }
                SetOp::Labels(t, l, on) => {
                    match r[*t] {
                        Value::Node(n) => self.w(|w| {
                            w.update_node(n, |w, x| {
                                for l in l {
                                    if *on {
                                        x.labels.push(w.label(l)?)
                                    } else if let Some(i) = w.cat.label(l) {
                                        x.labels.retain(|y| *y != i)
                                    }
                                }
                                Ok(())
                            })
                            .map(|_| 0)
                        })?,
                        Value::Null => 0,
                        _ => return Err("only nodes have labels".into()),
                    };
                    continue;
                }
            };
            match target {
                Value::Node(n) => self.w(|w| {
                    w.update_node(n, |_, x| {
                        change(&mut x.props);
                        Ok(())
                    })
                    .map(|_| 0)
                })?,
                Value::Edge(n) => self.w(|w| w.update_edge(n, change).map(|_| 0))?,
                Value::Null => 0,
                v => return Err(format!("can't set properties on a {}", v.kind()).into()),
            };
        }
        Ok(())
    }

    fn write(&mut self, k: &OpKind, b: &mut Batch) -> Res<()> {
        if let OpKind::Merge { find, make, on_create, on_match } = k {
            let mut out = Batch::new(b.w);
            for i in 0..b.n {
                for p in make.nodes.iter().map(|n| &n.3).chain(make.rels.iter().map(|r| &r.4)) {
                    // null equals nothing, so this would never match and always create
                    if let Some((k, _)) = self.props(p, b.row(i))?.iter().find(|p| p.1.is_null()) {
                        return Err(format!("MERGE can't look for a missing value: {k} is null").into());
                    }
                }
                let mut one = Batch::new(b.w);
                one.push(b.row(i));
                let mut hits = Batch::new(b.w);
                ctx!(self).run(find, one, &mut |x: Batch| {
                    hits.extend(&x);
                    Ok(true)
                })?;
                if hits.n == 0 {
                    let mut r = b.row(i).to_vec();
                    self.make(make, &mut r)?;
                    self.set(on_create, &r)?;
                    out.push(&r);
                } else {
                    for j in 0..hits.n {
                        self.set(on_match, hits.row(j))?;
                        out.push(hits.row(j));
                    }
                }
            }
            *b = out;
            return Ok(());
        }
        let mut doomed = vec![];
        for i in 0..b.n {
            if i % 1024 == 0 {
                ctx!(self).tick()?;
            }
            let w = b.w;
            let r = &mut b.d[i * w..(i + 1) * w];
            match k {
                OpKind::Create(ms) => {
                    for m in ms {
                        self.make(m, r)?
                    }
                }
                OpKind::Set(s) => self.set(s, r)?,
                OpKind::Delete(_, es) => {
                    for e in es {
                        match ctx!(self).eval(e, r)? {
                            Value::Edge(e) => drop(self.w(|w| w.delete_edge(e).map(|_| 0))?),
                            Value::Node(n) => doomed.push(n),
                            Value::Path(p) => {
                                for e in &p.1 {
                                    self.w(|w| w.delete_edge(*e).map(|_| 0))?;
                                }
                                doomed.extend(&p.0)
                            }
                            Value::Null => {}
                            v => return Err(format!("can't delete a {}", v.kind()).into()),
                        }
                    }
                }
                _ => return Err("internal: not a write".into()),
            }
        }
        // nodes go last, so deleting a node together with its edges works in any order
        if let OpKind::Delete(detach, _) = k {
            for n in doomed {
                self.w(|w| w.delete_node(n, *detach).map(|_| 0))?;
            }
        }
        Ok(())
    }
}
