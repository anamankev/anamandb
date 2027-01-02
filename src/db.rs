//! The database handle. Reads run on the caller's thread against an MVCC snapshot. Writes go to
//! one writer thread, which runs everything that queued up during the last fsync under the next one.
use crate::exec::{Batch, Ctx, Job, Level, Limits, OpStat, Stats};
use crate::graph::{self, Cat, Counts, Kind, VecChange, Writer};
use crate::kv::{self, Kv};
use crate::parse::{self, Clause, Parsed, SetItem, Stmt};
use crate::plan::{self, Desc, Plan};
use crate::search::{Hnsw, Vecs};
use crate::value::{from_json, Value};
use crate::{Error, Res};
use redb::Database;
use serde_json::{json, Value as J};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering as At};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

pub type Params = BTreeMap<String, Value>;

#[derive(Clone, Debug)]
pub struct Opts {
    pub timeout: Duration,
    /// rows returned at most; the reply says when it was cut
    pub max_rows: usize,
    /// refuse anything that writes
    pub read_only: bool,
    /// leave this query out of the trace history and the advice
    pub quiet: bool,
    /// set it to stop a read whose answer nobody wants any more
    pub cancel: Option<Arc<AtomicBool>>,
    /// the tuner at work: it may only remove indexes it made itself
    pub tuner: bool,
}
impl Default for Opts {
    fn default() -> Self {
        Opts {
            timeout: Duration::from_secs(30),
            max_rows: 100_000,
            read_only: false,
            quiet: false,
            cancel: None,
            tuner: false,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Reply {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<J>>,
    pub truncated: bool,
    pub counts: Counts,
    pub trace: Arc<Trace>,
}
impl Reply {
    pub fn json(&self, trace: bool) -> J {
        let c = &self.counts;
        let mut j = json!({"columns": self.columns, "rows": self.rows, "truncated": self.truncated,
            "counts": {"nodes_created": c.nodes_created, "nodes_deleted": c.nodes_deleted, "edges_created": c.edges_created, "edges_deleted": c.edges_deleted, "props_set": c.props_set}});
        if trace {
            j["trace"] = self.trace.json();
        }
        j
    }
}

#[derive(Clone, Debug, Default)]
pub struct Trace {
    pub id: u64,
    pub query: String,
    pub at_ms: u64,
    pub total_us: f64,
    pub plan_us: f64,
    pub cached: bool,
    pub exec_us: f64,
    pub queue_us: f64,
    pub commit_us: f64,
    pub shared: usize,
    pub snapshot: u64,
    pub ops: Vec<(Desc, OpTrace)>,
    pub walk: Vec<(usize, u64, u64, u64, String)>,
    pub walked: u64,
    pub advice: Vec<Advice>,
    pub error: Option<String>,
}
/// The finished numbers of one operator.
#[derive(Clone, Debug, Default)]
pub struct OpTrace {
    pub rows_in: u64,
    pub rows_out: u64,
    pub nanos: u64,
    pub gets: u64,
    pub seeks: u64,
    pub rows: u64,
    pub hub: (u64, u64),
    pub note: String,
    pub levels: Vec<Level>,
}
impl From<OpStat> for OpTrace {
    fn from(s: OpStat) -> Self {
        OpTrace {
            rows_in: s.rows_in.get(),
            rows_out: s.rows_out.get(),
            nanos: s.nanos.get(),
            gets: s.gets.get(),
            seeks: s.seeks.get(),
            rows: s.rows.get(),
            hub: s.hub.get(),
            note: s.note.into_inner(),
            levels: s.levels.into_inner(),
        }
    }
}
#[derive(Clone, Debug)]
pub struct Advice {
    pub kind: &'static str,
    pub why: String,
    pub fix: Option<String>,
    pub wasted: u64,
}
impl Advice {
    fn json(&self) -> J {
        json!({"kind": self.kind, "why": self.why, "fix": self.fix, "wasted_reads": self.wasted})
    }
}
fn us(n: u64) -> f64 {
    (n as f64 / 10.0).round() / 100.0
}
fn micros(d: Duration) -> f64 {
    us(d.as_nanos() as u64)
}

impl Trace {
    pub fn json(&self) -> J {
        let ops: Vec<J> = self.ops.iter().map(|(d, s)| {
            let mut j = json!({"op": d.name, "detail": d.detail, "depth": d.depth, "estimated_rows": d.est.round(), "rows_in": s.rows_in, "rows_out": s.rows_out,
                "us": us(s.nanos), "reads": {"gets": s.gets, "seeks": s.seeks, "rows": s.rows}});
            let lv: Vec<J> = s.levels.iter().map(|l: &Level| json!({"depth": l.depth, "frontier": l.frontier, "edges": l.edges, "us": us(l.nanos)})).collect();
            if !lv.is_empty() {
                j["hops"] = J::Array(lv);
            }
            if s.hub.0 > 0 {
                j["widest_node"] = json!({"node": s.hub.1, "edges": s.hub.0});
            }
            if !s.note.is_empty() {
                j["note"] = json!(s.note);
            }
            j
        }).collect();
        json!({"id": self.id, "query": self.query, "at_ms": self.at_ms, "total_us": self.total_us, "plan_us": self.plan_us, "plan_cached": self.cached,
            "exec_us": self.exec_us, "queue_us": self.queue_us, "commit_us": self.commit_us, "commit_shared_by": self.shared, "snapshot": self.snapshot,
            "ops": ops, "walk": self.walk.iter().map(|(o, a, e, b, t)| json!([o, a, e, b, t])).collect::<Vec<_>>(), "edges_walked": self.walked,
            "advice": self.advice.iter().map(Advice::json).collect::<Vec<_>>(), "error": self.error})
    }
    /// The trace as text, for terminals and agents.
    pub fn text(&self) -> String {
        let mut s = format!(
            "{:.1} us total (plan {:.1}{}, run {:.1}",
            self.total_us,
            self.plan_us,
            if self.cached { " cached" } else { "" },
            self.exec_us
        );
        if self.commit_us > 0.0 {
            s += &format!(", queue {:.1}, commit {:.1} shared by {}", self.queue_us, self.commit_us, self.shared);
        }
        s += &format!("), snapshot {}\n", self.snapshot);
        for (d, o) in &self.ops {
            s += &format!(
                "  {:>10.1} us {:>9} rows  {:>9} reads  {}{} {}",
                us(o.nanos),
                o.rows_out,
                o.gets + o.seeks + o.rows,
                "  ".repeat(d.depth),
                d.name,
                d.detail
            );
            if !o.note.is_empty() {
                s += &format!(" [{}]", o.note);
            }
            s += "\n";
            for l in o.levels.iter() {
                s += &format!(
                    "  {:>10.1} us              hop {}: {} nodes, {} edges\n",
                    us(l.nanos),
                    l.depth,
                    l.frontier,
                    l.edges
                );
            }
        }
        for a in &self.advice {
            s += &format!("  advice: {}{}\n", a.why, a.fix.as_ref().map_or(String::new(), |f| format!(". Fix: {f}")));
        }
        s
    }
}

type Statement = (String, Arc<Parsed>, Params);
struct Request {
    stmts: Vec<Statement>,
    opts: Opts,
    sent: Instant,
    reply: Sender<Res<Vec<Reply>>>,
}

struct Tip {
    advice: Advice,
    seen: u64,
    /// how often by someone who may write: others can't make the tuner change the database
    asked: u64,
    sample: Option<(String, Params, u64)>,
}

struct Core {
    db: Database,
    cat: RwLock<Arc<Cat>>,
    plans: Mutex<HashMap<String, (u64, Arc<Plan>)>>,
    parsed: Mutex<HashMap<String, Arc<Parsed>>>,
    vecs: Vecs,
    traces: Mutex<VecDeque<Arc<Trace>>>,
    tips: Mutex<BTreeMap<String, Tip>>,
    /// what the tuner did, newest first, and when it last undid each fix
    tuned: Mutex<VecDeque<J>>,
    undone: Mutex<HashMap<String, Instant>>,
    next: AtomicU64,
    /// recent reads, for the tuner to check that it slows none of them: parameters, time and trace
    recent: Mutex<HashMap<String, (Params, f64, u64)>>,
    /// rows per value of each index, and the state of the catalog they were counted in
    per_key: Mutex<HashMap<u32, (u64, f64)>>,
}

pub struct Db {
    core: Arc<Core>,
    tx: Mutex<Option<Sender<Request>>>,
    writer: Mutex<Option<std::thread::JoinHandle<()>>>,
}

const KEEP_TRACES: usize = 200;

/// Plans depend on indexes and, loosely, on how big things are.
fn epoch(c: &Cat) -> u64 {
    let mut h = c.schema.wrapping_mul(1_000_003) ^ (c.labels.len() as u64) << 32 ^ (c.types.len() as u64) << 48;
    for n in c.label_n.iter().chain(&c.type_n).chain([&c.nodes, &c.edges]) {
        h = h.rotate_left(7).wrapping_mul(31) ^ (64 - n.leading_zeros()) as u64;
    }
    h
}

impl Core {
    fn parse(&self, q: &str) -> Res<Arc<Parsed>> {
        if let Some(p) = self.parsed.lock().unwrap().get(q) {
            return Ok(p.clone());
        }
        let p = Arc::new(parse::parse(q)?);
        let mut m = self.parsed.lock().unwrap();
        if m.len() >= 512 {
            m.clear();
        }
        if q.len() < 16384 {
            m.insert(q.into(), p.clone());
        }
        Ok(p)
    }
    fn plan(&self, key: &str, branch: usize, cl: &[Clause], cat: &Cat, kv: &Kv) -> Res<(Arc<Plan>, bool)> {
        let (key, ep) = (format!("{branch}:{key}"), epoch(cat));
        if let Some((e, p)) = self.plans.lock().unwrap().get(&key) {
            if *e == ep {
                return Ok((p.clone(), true));
            }
        }
        let p = Arc::new(plan::plan(cl, cat, &|ix| {
            if let Some((_, n)) = self.per_key.lock().unwrap().get(&ix.id).filter(|x| x.0 == ep) {
                return *n;
            }
            let rows = cat.label_n[ix.label as usize];
            let n = graph::per_key(kv, ix.id, rows).unwrap_or((rows as f64).sqrt());
            self.per_key.lock().unwrap().insert(ix.id, (ep, n));
            n
        })?);
        let mut m = self.plans.lock().unwrap();
        if m.len() >= 512 {
            m.clear();
        }
        if key.len() < 16384 {
            m.insert(key, (ep, p.clone()));
        }
        Ok((p, false))
    }

    /// A snapshot and the catalog that belongs to it.
    fn snapshot(&self) -> Res<(Kv<'static>, Arc<Cat>)> {
        let kv = kv::read(&self.db)?;
        let ver = kv.get(kv::META, b"ver")?.map_or(0, |g| u64::from_le_bytes(g.value().try_into().unwrap()));
        let c = self.cat.read().unwrap().clone();
        if c.version == ver {
            return Ok((kv, c));
        }
        let c = Arc::new(Cat::load(&kv)?);
        let mut w = self.cat.write().unwrap();
        if w.version < c.version {
            *w = c.clone();
        }
        drop(w);
        Ok((kv, c))
    }

    fn keep(&self, t: Trace, sample: Option<(&str, &Params)>, asked: bool) -> Arc<Trace> {
        let t = Arc::new(t);
        if let Some((q, p)) = sample.filter(|s| s.0.len() < 16384) {
            let mut m = self.recent.lock().unwrap();
            // a busy query needs no fresh note every time
            if m.get(q).is_none_or(|r| t.id > r.2 + 64) {
                if m.len() >= 64 && !m.contains_key(q) {
                    let oldest = m.iter().min_by_key(|x| x.1 .2).map(|x| x.0.clone());
                    oldest.and_then(|k| m.remove(&k));
                }
                m.insert(q.into(), (p.clone(), t.total_us, t.id));
            }
        }
        if !t.advice.is_empty() {
            let mut m = self.tips.lock().unwrap();
            for a in &t.advice {
                let key = a.fix.clone().unwrap_or_else(|| a.why.clone());
                if m.len() >= 200 && !m.contains_key(&key) {
                    continue;
                }
                let e = m.entry(key).or_insert(Tip {
                    advice: Advice { wasted: 0, ..a.clone() },
                    seen: 0,
                    asked: 0,
                    sample: None,
                });
                e.seen += 1;
                e.asked += asked as u64;
                // the worst read seen so far is what the tuner re-runs; writes are never replayed
                if let Some((q, p)) = sample.filter(|_| e.sample.as_ref().is_none_or(|s| a.wasted > s.2)) {
                    e.sample = Some((q.to_string(), p.clone(), a.wasted));
                }
                e.advice = Advice { wasted: e.advice.wasted + a.wasted, ..a.clone() };
            }
        }
        let mut q = self.traces.lock().unwrap();
        if q.len() >= KEEP_TRACES {
            q.pop_front();
        }
        q.push_back(t.clone());
        t
    }

    /// Run one statement against a snapshot or an open write transaction.
    #[allow(clippy::too_many_arguments)]
    fn exec(
        &self,
        s: &Statement,
        opts: &Opts,
        kv: &mut Kv,
        cat: &mut Arc<Cat>,
        changes: &mut Vec<VecChange>,
        t: &mut Trace,
    ) -> Res<Reply> {
        let (text, parsed, params) = s;
        let start = Instant::now();
        *t = Trace {
            id: self.next.fetch_add(1, At::Relaxed),
            query: text.clone(),
            at_ms: crate::now_ms(),
            snapshot: cat.version,
            ..Default::default()
        };
        let mut out = Reply::default();
        let lim = Limits { deadline: start + opts.timeout, held: 10_000_000, cancel: opts.cancel.clone() };
        match &parsed.stmt {
            Stmt::ShowIndexes => {
                out.columns = ["label", "property", "kind"].map(String::from).to_vec();
                out.rows = cat
                    .indexes
                    .iter()
                    .map(|i| {
                        vec![
                            json!(cat.labels[i.label as usize]),
                            json!(i.prop),
                            json!(match &i.kind {
                                Kind::Range { unique: true } => "unique".into(),
                                Kind::Range { .. } => "range".into(),
                                Kind::Text => "text".into(),
                                Kind::Vector { dim } => format!("vector({dim})"),
                            }),
                        ]
                    })
                    .collect();
            }
            Stmt::CreateIndex { .. } | Stmt::DropIndex { .. } if parsed.explain => {}
            Stmt::CreateIndex { label, prop, kind, lax } => {
                let mut w = Writer { kv, cat: Arc::make_mut(cat), vecs: changes, n: Counts::default() };
                match w.create_index(label, prop, kind.clone(), opts.tuner) {
                    // IF NOT EXISTS: an index that does the same is fine, and a unique one does all a plain one does
                    Err(e)
                        if *lax
                            && e.code == "conflict"
                            && w.cat.indexes.iter().any(|i| {
                                w.cat.label(label) == Some(i.label)
                                    && i.prop == *prop
                                    && (i.kind == *kind
                                        || (&i.kind, kind)
                                            == (&Kind::Range { unique: true }, &Kind::Range { unique: false }))
                            }) => {}
                    r => r?,
                }
            }
            Stmt::DropIndex { label, prop, kind }
                if opts.tuner
                    && !cat.indexes.iter().any(|i| {
                        i.auto
                            && cat.label(label) == Some(i.label)
                            && i.prop == *prop
                            && std::mem::discriminant(&i.kind) == std::mem::discriminant(kind)
                    }) => {}
            Stmt::DropIndex { label, prop, kind } => {
                let n = Writer { kv, cat: Arc::make_mut(cat), vecs: changes, n: Counts::default() }
                    .drop_index(label, prop, kind)?;
                if n == 0 {
                    return Err(format!("there is no index on {label}.{prop}").into());
                }
            }
            Stmt::Query(branches, all) => {
                if kv.writable() {
                    intern(branches, Arc::make_mut(cat));
                }
                let mut seen = std::collections::HashSet::new();
                for (i, b) in branches.iter().enumerate() {
                    let p0 = Instant::now();
                    let (plan, cached) = self.plan(text, i, b, cat, kv)?;
                    t.plan_us += micros(p0.elapsed());
                    t.cached = cached;
                    if i > 0 && plan.columns != out.columns {
                        return Err("every part of a UNION must return the same columns".into());
                    }
                    out.columns = plan.columns.clone();
                    let st = Stats::new(plan.descs.len(), kv);
                    if parsed.explain {
                        t.ops.extend(
                            plan::reading_order(&plan.descs)
                                .into_iter()
                                .map(|i| (plan.descs[i].clone(), OpTrace::default())),
                        );
                        continue;
                    }
                    let mut job = Job {
                        kv,
                        cat,
                        params,
                        st: &st,
                        lim: &lim,
                        vecs: &self.vecs,
                        changes,
                        counts: Counts::default(),
                    };
                    // a query that fails or runs out of time is traced up to where it got
                    let done = job.run(&plan);
                    let n = job.counts;
                    out.counts.nodes_created += n.nodes_created;
                    out.counts.nodes_deleted += n.nodes_deleted;
                    out.counts.edges_created += n.edges_created;
                    out.counts.edges_deleted += n.edges_deleted;
                    out.counts.props_set += n.props_set;
                    let done = if let (Ok(rows), false) = (&done, plan.columns.is_empty()) {
                        let c = Ctx { kv: &*kv, cat, params, st: &st, lim: &lim, vecs: &self.vecs };
                        let shown = self.render(&c, rows, *all, &mut seen, opts, &mut out);
                        done.as_ref().map(|_| ()).map_err(Error::clone).and(shown)
                    } else {
                        done.as_ref().map(|_| ()).map_err(Error::clone)
                    };
                    let base = t.ops.len();
                    let order = plan::reading_order(&plan.descs);
                    let at = |o: usize| base + order.iter().position(|x| *x == o).unwrap_or(0);
                    t.walk.extend(
                        st.walk
                            .borrow()
                            .iter()
                            .map(|(o, a, e, b, ty)| (at(*o), *a, *e, *b, cat.types[*ty as usize].clone())),
                    );
                    t.walked += st.walked.get();
                    advise(&plan, &st, &mut t.advice);
                    let mut ops: Vec<Option<OpTrace>> = st.ops.into_iter().map(|o| Some(o.into())).collect();
                    t.ops.extend(order.iter().map(|i| (plan.descs[*i].clone(), ops[*i].take().unwrap())));
                    if let Err(e) = done {
                        t.exec_us = micros(start.elapsed()) - t.plan_us;
                        return Err(e);
                    }
                }
            }
        }
        t.exec_us = micros(start.elapsed()) - t.plan_us;
        t.total_us = micros(start.elapsed());
        Ok(out)
    }

    fn render(
        &self,
        c: &Ctx,
        rows: &Batch,
        all: bool,
        seen: &mut std::collections::HashSet<Vec<u8>>,
        opts: &Opts,
        out: &mut Reply,
    ) -> Res<()> {
        for i in 0..rows.n {
            if !all && !seen.insert(crate::exec::row_key(rows.row(i))) {
                continue;
            }
            if out.rows.len() >= opts.max_rows {
                out.truncated = true;
                break;
            }
            if i % 1024 == 0 {
                c.tick()?;
            }
            let row = rows.row(i).iter().map(|v| c.json(v)).collect::<Res<Vec<_>>>()?;
            // one long text can be cheap to hold many times and still be huge to send
            c.hold(row.iter().map(weight).sum())?;
            out.rows.push(row);
        }
        Ok(())
    }

    // ---- writer thread ----

    fn write_loop(&self, rx: Receiver<Request>) {
        while let Ok(first) = rx.recv() {
            let mut batch = vec![first];
            while batch.len() < 1024 {
                match rx.try_recv() {
                    Ok(r) => batch.push(r),
                    Err(_) => break,
                }
            }
            let go = |b: &[Request]| std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.write_batch(b)));
            let results = match go(&batch) {
                Ok(Ok(r)) => r,
                Ok(Err(e)) => batch.iter().map(|_| Err(e.clone())).collect(),
                // someone else's request may be the one at fault, so give each its own try
                Err(_) => batch
                    .iter()
                    .map(|r| match go(std::slice::from_ref(r)) {
                        Ok(Ok(mut v)) => v.pop().unwrap(),
                        Ok(Err(e)) => Err(e),
                        Err(_) => {
                            Err(Error::storage("the write failed inside the database and was rolled back".into()))
                        }
                    })
                    .collect(),
            };
            for (r, res) in batch.into_iter().zip(results) {
                let _ = r.reply.send(res);
            }
        }
    }

    fn write_batch(&self, batch: &[Request]) -> Res<Vec<Res<Vec<Reply>>>> {
        let began = Instant::now();
        let mut forget = Forget(self, true);
        let txn = self.db.begin_write()?;
        let mut kv = kv::write(&txn)?;
        let mut cat = Arc::new(Cat::load(&kv)?);
        Arc::make_mut(&mut cat).version += 1;
        let mut changes = vec![];
        let mut results: Vec<Res<Vec<(Reply, Trace)>>> = vec![];
        let mut failed = false;
        for r in batch {
            let (saved, mark) = (cat.clone(), changes.len());
            let mut t = Trace::default();
            let late = r.sent.elapsed() > r.opts.timeout;
            let mut one = || {
                r.stmts
                    .iter()
                    .map(|s| {
                        if late {
                            return Err(Error::new(
                                "timeout",
                                "other writes took so long that this one never started".into(),
                            ));
                        }
                        let out = self.exec(s, &r.opts, &mut kv, &mut cat, &mut changes, &mut t)?;
                        Ok((out, std::mem::take(&mut t)))
                    })
                    .collect::<Res<Vec<_>>>()
            };
            let res = one();
            match &res {
                Ok(_) => kv.keep(),
                Err(e) if e.code == "storage" => return Err(e.clone()),
                Err(e) => {
                    failed = true;
                    t.error = Some(e.to_string());
                    t.total_us = micros(r.sent.elapsed());
                    self.keep(t, None, true);
                    kv.rollback()?;
                    cat = saved;
                    changes.truncate(mark);
                }
            }
            results.push(res);
        }
        let any = results.iter().any(Res::is_ok);
        let c0 = Instant::now();
        if any {
            cat.save(&mut kv)?;
            drop(kv);
            txn.commit()?;
            self.index_vectors(&cat, changes);
            *self.cat.write().unwrap() = cat;
        } else {
            drop(kv);
            txn.abort()?;
        }
        forget.1 = failed;
        drop(forget);
        let commit = micros(c0.elapsed());
        Ok(results
            .into_iter()
            .zip(batch)
            .map(|(res, r)| {
                Ok(res?
                    .into_iter()
                    .map(|(mut reply, mut t)| {
                        t.queue_us = micros(began.saturating_duration_since(r.sent));
                        t.commit_us = commit;
                        t.shared = batch.len();
                        t.total_us = micros(r.sent.elapsed());
                        reply.trace = self.keep(t, None, true);
                        reply
                    })
                    .collect())
            })
            .collect())
    }

    fn index_vectors(&self, cat: &Cat, changes: Vec<VecChange>) {
        let mut m = self.vecs.write().unwrap();
        m.retain(|k, _| cat.indexes.iter().any(|i| i.id == *k));
        for i in &cat.indexes {
            if let Kind::Vector { dim } = i.kind {
                m.entry(i.id).or_insert_with(|| Arc::new(RwLock::new(Hnsw::new(dim, true))));
            }
        }
        let m2 = m.clone();
        drop(m);
        for (ix, id, v) in changes {
            if let Some(h) = m2.get(&ix) {
                h.write().unwrap().apply(id, v.as_deref());
            }
        }
    }
}

/// Size of an answer, in units of 16 bytes.
fn weight(j: &J) -> usize {
    match j {
        J::String(s) => s.len() / 16,
        J::Array(a) => a.len() + a.iter().map(weight).sum::<usize>(),
        J::Object(o) => o.values().map(weight).sum(),
        _ => 0,
    }
}

/// Plans made during a write can name labels and indexes that only exist if it commits, and their
/// ids are handed out again if it doesn't. Forget them unless everything went well.
struct Forget<'a>(&'a Core, bool);
impl Drop for Forget<'_> {
    fn drop(&mut self) {
        if self.1 {
            self.0.plans.lock().unwrap_or_else(|e| e.into_inner()).clear();
            self.0.per_key.lock().unwrap_or_else(|e| e.into_inner()).clear();
        }
    }
}

/// Give new labels and types their ids before planning, so later clauses of the same query
/// (and later rows of a MERGE) can find what earlier ones created.
fn intern(branches: &[Vec<Clause>], cat: &mut Cat) {
    let mut add = |names: &[String], types: bool| {
        for n in names {
            let (list, counts) =
                if types { (&mut cat.types, &mut cat.type_n) } else { (&mut cat.labels, &mut cat.label_n) };
            if list.len() < 10_000 && !list.contains(n) {
                list.push(n.clone());
                counts.push(0);
            }
        }
    };
    let set = |s: &[SetItem], add: &mut dyn FnMut(&[String], bool)| {
        s.iter().for_each(|s| {
            if let SetItem::Labels(_, l) = s {
                add(l, false)
            }
        })
    };
    for c in branches.iter().flatten() {
        let pats = match c {
            Clause::Create(p) => &p[..],
            Clause::Merge(p, a, b) => {
                set(a, &mut add);
                set(b, &mut add);
                std::slice::from_ref(p)
            }
            Clause::Set(s) => {
                set(s, &mut add);
                &[]
            }
            _ => &[],
        };
        for p in pats {
            p.nodes.iter().for_each(|n| add(&n.labels, false));
            p.rels.iter().for_each(|r| add(&r.types, true));
        }
    }
}

/// Advice comes only from what the query just did.
fn advise(plan: &Plan, st: &Stats, out: &mut Vec<Advice>) {
    for (i, d) in plan.descs.iter().enumerate() {
        let s = &st.ops[i];
        let read = s.rows_out.get();
        if let Some((l, p)) = &d.wants {
            // the filters right after the scan show how much of it was needed
            let kept = plan
                .descs
                .iter()
                .zip(&st.ops)
                .skip(i + 1)
                .take_while(|(d, _)| d.name == "Filter")
                .last()
                .map_or(read, |x| x.1.rows_out.get());
            if read >= 100 && kept * 5 <= read {
                out.push(Advice {
                    kind: "index",
                    why: format!("scanned {read} {l} nodes to keep {kept}"),
                    wasted: read - kept,
                    fix: Some(format!("CREATE INDEX FOR (n:{}) ON (n.{})", quote(l), quote(p))),
                });
            }
        } else if d.name == "AllNodesScan" && read >= 1000 {
            out.push(Advice {
                kind: "label",
                why: format!("`{}` has no label, so all {read} nodes were read", d.detail),
                fix: None,
                wasted: read,
            });
        }
        let (deg, n) = s.hub.get();
        if deg >= 10_000 && deg * 2 > s.rows.get() {
            out.push(Advice {
                kind: "hub",
                why: format!(
                    "node {n} alone supplied {deg} edges to {}: name a relationship type or filter before this hop",
                    d.name
                ),
                fix: None,
                wasted: 0,
            });
        }
    }
}
fn quote(n: &str) -> String {
    if n.chars().all(|c| c.is_alphanumeric() || c == '_') && !n.starts_with(|c: char| c.is_numeric()) {
        n.into()
    } else {
        format!("`{n}`")
    }
}

pub fn params(j: &J) -> Res<Params> {
    match j {
        J::Null => Ok(Params::new()),
        J::Object(m) => m.iter().map(|(k, v)| Ok((k.clone(), from_json(v)?))).collect(),
        _ => Err("params must be a JSON object".into()),
    }
}

impl Db {
    /// Open or create a database file. Only one process can have it open.
    pub fn open(path: &str) -> Res<Db> {
        Self::with(Database::builder().set_cache_size(512 << 20).create(path)?)
    }
    /// Open on a custom storage backend. The power-loss tests use this.
    pub fn with(db: Database) -> Res<Db> {
        if kv::read(&db)?.get(kv::META, b"ver").is_err() {
            kv::init(&db)?;
        }
        let kv = kv::read(&db)?;
        let cat = Cat::load(&kv)?;
        let mut vecs = HashMap::new();
        for i in &cat.indexes {
            if let Kind::Vector { dim } = i.kind {
                vecs.insert(i.id, Arc::new(RwLock::new(Hnsw::new(dim, false))));
            }
        }
        // Load vectors in the background. Until then searches scan, which is slower but exact.
        for (ix, h) in vecs.clone().into_iter().filter(|_| !cfg!(target_family = "wasm")) {
            let kv = kv::read(&db)?;
            std::thread::spawn(move || {
                let r = kv.prefix(kv::VEC, &ix.to_be_bytes(), &mut |k, b| {
                    h.write().unwrap().load(graph::tail(k), &crate::search::floats(b));
                    // the last handle means the database was closed
                    Ok(Arc::strong_count(&h) > 1)
                });
                if r.is_ok() {
                    h.write().unwrap().finish();
                }
            });
        }
        let core = Arc::new(Core {
            db,
            cat: RwLock::new(Arc::new(cat)),
            plans: Default::default(),
            parsed: Default::default(),
            vecs: RwLock::new(vecs),
            traces: Default::default(),
            tips: Default::default(),
            tuned: Default::default(),
            undone: Default::default(),
            recent: Default::default(),
            per_key: Default::default(),
            next: AtomicU64::new(1),
        });
        if cfg!(target_family = "wasm") {
            // no threads: writes run on the caller, still one batch and one commit each
            return Ok(Db { core, tx: Mutex::new(None), writer: Mutex::new(None) });
        }
        let (tx, rx) = channel();
        let c = core.clone();
        let writer = std::thread::Builder::new()
            .name("hopdb-writer".into())
            .stack_size(16 << 20)
            .spawn(move || c.write_loop(rx))?;
        Ok(Db { core, tx: Mutex::new(Some(tx)), writer: Mutex::new(Some(writer)) })
    }

    pub fn query(&self, q: &str, p: J) -> Res<Reply> {
        self.run(q, params(&p)?, &Opts::default())
    }

    pub fn run(&self, q: &str, p: Params, opts: &Opts) -> Res<Reply> {
        let sent = Instant::now();
        let parsed = self.core.parse(q)?;
        if parsed.writes() && !parsed.explain {
            return Ok(self.submit(vec![(q.into(), parsed, p)], opts)?.pop().unwrap());
        }
        let (mut kv, mut cat) = self.core.snapshot()?;
        let s = (q.to_string(), parsed, p);
        let mut t = Trace::default();
        // a bug in one query must not take the process down with it
        let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.core.exec(&s, opts, &mut kv, &mut cat, &mut vec![], &mut t)
        }));
        let r = run.unwrap_or_else(|_| Err(Error::storage("the query failed inside the database".into())));
        t.total_us = micros(sent.elapsed());
        let mut r = match r {
            Ok(r) => r,
            Err(e) => {
                t.error = Some(e.to_string());
                if !opts.quiet {
                    self.core.keep(t, (e.code == "timeout").then_some((q, &s.2)), !opts.read_only);
                }
                return Err(e);
            }
        };
        r.trace = if opts.quiet { Arc::new(t) } else { self.core.keep(t, Some((q, &s.2)), !opts.read_only) };
        Ok(r)
    }

    /// Several statements, all or nothing.
    pub fn transaction(&self, stmts: Vec<(String, Params)>, opts: &Opts) -> Res<Vec<Reply>> {
        if stmts.is_empty() {
            return Ok(vec![]);
        }
        let s = stmts.into_iter().map(|(q, p)| Ok((q.clone(), self.core.parse(&q)?, p))).collect::<Res<Vec<_>>>()?;
        self.submit(s, opts)
    }

    fn submit(&self, stmts: Vec<Statement>, opts: &Opts) -> Res<Vec<Reply>> {
        let opts = &Opts { cancel: None, ..opts.clone() }; // a write that was sent is carried out
        if opts.read_only && stmts.iter().any(|s| s.1.writes()) {
            return Err(Error::new("read_only", "this connection can't write".into()));
        }
        let (reply, rx) = channel();
        if cfg!(target_family = "wasm") {
            let r = Request { stmts, opts: opts.clone(), sent: Instant::now(), reply };
            return self.core.write_batch(&[r])?.pop().unwrap();
        }
        let gone = || Error::storage("the database is closed".into());
        self.tx
            .lock()
            .unwrap()
            .as_ref()
            .ok_or_else(gone)?
            .send(Request { stmts, opts: opts.clone(), sent: Instant::now(), reply })
            .map_err(|_| gone())?;
        rx.recv().map_err(|_| gone())?
    }

    pub fn traces(&self) -> Vec<Arc<Trace>> {
        self.core.traces.lock().unwrap().iter().rev().cloned().collect()
    }
    pub fn trace(&self, id: u64) -> Option<Arc<Trace>> {
        self.core.traces.lock().unwrap().iter().find(|t| t.id == id).cloned()
    }

    pub fn schema(&self) -> Res<J> {
        let (_, c) = self.core.snapshot()?;
        let ix = self.run("SHOW INDEXES", Params::new(), &Opts { quiet: true, ..Default::default() })?;
        let count = |n: &[String], v: &[u64]| -> J {
            n.iter().cloned().zip(v.iter().map(|x| json!(x))).collect::<serde_json::Map<_, _>>().into()
        };
        Ok(
            json!({"nodes": c.nodes, "edges": c.edges, "labels": count(&c.labels, &c.label_n), "types": count(&c.types, &c.type_n),
            "indexes": ix.rows.iter().map(|r| json!({"label": r[0], "property": r[1], "kind": r[2]})).collect::<Vec<_>>()}),
        )
    }

    pub fn check(&self) -> Res<Vec<String>> {
        let (kv, c) = self.core.snapshot()?;
        graph::check(&kv, &c)
    }

    /// What the traces so far suggest, worst first.
    pub fn advice(&self) -> Vec<J> {
        let m = self.core.tips.lock().unwrap();
        let mut v: Vec<&Tip> = m.values().collect();
        v.sort_by_key(|t| std::cmp::Reverse(t.advice.wasted));
        v.iter()
            .map(|t| {
                let mut j = t.advice.json();
                j["seen"] = json!(t.seen);
                j["sample"] = json!(t.sample.as_ref().map(|s| &s.0));
                j
            })
            .collect()
    }

    /// Apply suggested indexes, re-run the query that prompted each, and keep only those that made
    /// it at least 1.5 times faster and slowed down none of the other recent queries.
    pub fn tune(&self, opts: &Opts) -> Res<Vec<J>> {
        self.tune_some(opts, |_, _| true)
    }

    /// The same without being asked: only for scans that someone who may write caused at least twice, not for a fix
    /// that was undone in the last hour, and never more than 32 indexes.
    pub fn auto_tune(&self, opts: &Opts) -> Res<Vec<J>> {
        self.undone().retain(|_, t| t.elapsed() < Duration::from_secs(3600));
        if self.core.snapshot()?.1.indexes.iter().filter(|i| i.auto).count() >= 32 {
            return Ok(vec![]);
        }
        self.tune_some(opts, |fix, asked| asked > 1 && !self.undone().contains_key(fix))
    }

    fn undone(&self) -> std::sync::MutexGuard<'_, HashMap<String, Instant>> {
        self.core.undone.lock().unwrap()
    }

    /// The last 100 changes the tuner tried, newest first.
    pub fn tuned(&self) -> Vec<J> {
        self.core.tuned.lock().unwrap().iter().cloned().collect()
    }

    /// Write a copy of the database as it is now to a new file. Reads and writes carry on meanwhile.
    #[cfg(not(target_family = "wasm"))]
    pub fn backup(&self, path: &std::path::Path) -> Res<u64> {
        // never write over anything
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|e| Error::storage(format!("can't create {}: {e}", path.display())))?;
        let go = || -> Res<u64> {
            let mut to = Database::create(path)?;
            let n = kv::copy(&self.core.db, &to)?;
            to.compact(redb::CompactionMode::Balanced).map_err(|e| Error::storage(e.to_string()))?;
            Ok(n)
        };
        go().inspect_err(|_| drop(std::fs::remove_file(path)))
    }

    fn tune_some(&self, opts: &Opts, want: impl Fn(&str, u64) -> bool) -> Res<Vec<J>> {
        let todo: Vec<(String, String, Params)> = self
            .core
            .tips
            .lock()
            .unwrap()
            .iter()
            .filter(|(k, t)| want(k, t.asked))
            .filter_map(|(k, t)| t.advice.fix.as_ref().and(t.sample.clone()).map(|(q, p, _)| (k.clone(), q, p)))
            .collect();
        // other work on the machine only ever adds time, so the fastest run is the fairest
        let time = |q: &str, p: &Params, runs: usize| -> Res<f64> {
            let mut best = f64::MAX;
            for _ in 0..runs {
                best = best.min(self.run(q, p.clone(), &Opts { quiet: true, ..opts.clone() })?.trace.exec_us);
                if best > 1e6 {
                    break; // over a second: once is enough
                }
            }
            Ok(best)
        };
        let own = Opts { tuner: true, quiet: true, ..opts.clone() };
        let mut out = vec![];
        for (fix, q, p) in todo {
            let forget = || drop(self.core.tips.lock().unwrap().remove(&fix));
            let before = match time(&q, &p, 5) {
                Ok(t) => t,
                Err(e) if e.code == "timeout" => micros(opts.timeout),
                Err(_) => {
                    forget(); // the data changed and this query no longer runs
                    continue;
                }
            };
            // other recent queries about the same label, which the new index could lead astray
            let label = match &self.core.parse(&fix)?.stmt {
                Stmt::CreateIndex { label, .. } => label.clone(),
                _ => continue,
            };
            let mut others: Vec<(String, Params, u64)> = self
                .core
                .recent
                .lock()
                .unwrap()
                .iter()
                .filter(|(t, r)| **t != q && t.contains(&label) && r.1 < 250_000.0)
                .map(|(t, r)| (t.clone(), r.0.clone(), r.2))
                .collect();
            others.sort_by_key(|o| std::cmp::Reverse(o.2));
            let others: Vec<(String, Params, f64)> =
                others.into_iter().take(20).filter_map(|(q, p, _)| time(&q, &p, 3).ok().map(|t| (q, p, t))).collect();
            if let Err(e) = self.run(&fix, Params::new(), &own) {
                if e.code == "storage" {
                    return Err(e);
                }
                forget();
                continue;
            }
            let after = time(&q, &p, 5).unwrap_or(f64::MAX);
            let undo = || self.run(&fix.replacen("CREATE", "DROP", 1), Params::new(), &own);
            let worse = |a: f64, b: f64| a > b * 1.5 && a - b > 100.0;
            let mut slowed = J::Null;
            let (mut before, mut kept) = (before, after * 1.5 <= before);
            if kept {
                for (q, p, was) in &others {
                    let now = time(q, p, 3).unwrap_or(f64::MAX);
                    if worse(now, *was) && worse(time(q, p, 7).unwrap_or(f64::MAX), *was) {
                        slowed = json!({"query": q, "before_us": was, "after_us": now});
                        kept = false;
                        break;
                    }
                }
            }
            if !kept {
                undo()?;
            } else if after * 4.0 > before {
                // The machine may just have become less busy in between. Time it without the index once more.
                undo()?;
                before = before.min(time(&q, &p, 5).unwrap_or(before));
                kept = after * 1.5 <= before;
                if kept {
                    // a conflict means someone made the index themselves just now
                    self.run(&fix, Params::new(), &own).map(drop).or_else(|e| {
                        if e.code == "conflict" {
                            Ok(())
                        } else {
                            Err(e)
                        }
                    })?;
                }
            }
            forget();
            if after == f64::MAX {
                continue;
            }
            let mut done = json!({"change": fix, "query": q, "before_us": before, "after_us": after, "kept": kept});
            if !slowed.is_null() {
                done["slowed"] = slowed;
            }
            let mut log = self.core.tuned.lock().unwrap();
            log.truncate(99);
            log.push_front(done.clone());
            if !kept {
                self.undone().insert(fix, Instant::now());
            }
            out.push(done);
        }
        Ok(out)
    }

    /// Wait until every vector index has finished loading.
    pub fn wait_vectors(&self) {
        while self.core.vecs.read().unwrap().values().any(|h| !h.read().unwrap().ready) {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Db {
    fn drop(&mut self) {
        self.tx.lock().unwrap().take();
        if let Some(h) = self.writer.lock().unwrap().take() {
            let _ = h.join();
        }
    }
}
