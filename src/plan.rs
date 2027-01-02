//! Turns clauses into stages. A stage is a pipeline of operators ending in a sink. MATCH picks
//! its starting point and expansion order from the counts in the catalog.
use crate::graph::{Cat, Dir, Index, Kind};
use crate::parse::*;
use crate::value::Value;
use crate::Res;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub enum OpKind {
    AllNodes {
        slot: usize,
    },
    LabelScan {
        slot: usize,
        label: Option<u32>,
    },
    NodeById {
        slot: usize,
        id: Ex,
    },
    /// `many`: the expression is a list of values. Falls back to a label scan for values an index can't hold.
    IndexSeek {
        slot: usize,
        index: u32,
        label: u32,
        key: Ex,
        many: bool,
    },
    IndexRange {
        slot: usize,
        index: u32,
        label: u32,
        lo: Option<(Ex, bool)>,
        hi: Option<(Ex, bool)>,
        prefix: Option<Ex>,
    },
    /// Several of the two above could do it. Each run reads the one with the fewest matches.
    IndexPick {
        slot: usize,
        label: u32,
        from: Vec<OpKind>,
    },
    Expand {
        from: usize,
        rel: usize,
        to: usize,
        into: bool,
        dir: Dir,
        types: Option<Vec<u32>>,
    },
    VarExpand {
        rev: bool,
        from: usize,
        rel: usize,
        to: usize,
        into: bool,
        dir: Dir,
        types: Option<Vec<u32>>,
        min: u32,
        max: u32,
        props: Option<Ex>,
        prune: bool,
    },
    Shortest {
        from: usize,
        rel: usize,
        to: usize,
        dir: Dir,
        types: Option<Vec<u32>>,
        min: u32,
        max: u32,
        props: Option<Ex>,
    },
    Path {
        slot: usize,
        start: usize,
        rels: Vec<usize>,
    },
    Filter(Ex),
    Unwind {
        ex: Ex,
        slot: usize,
    },
    Call {
        name: String,
        args: Vec<Ex>,
        outs: Vec<(usize, usize)>,
    },
    Optional(Vec<Op>),
    // sinks and writes
    Project(Project),
    Collect,
    Create(Vec<Make>),
    Merge {
        find: Vec<Op>,
        make: Make,
        on_create: Vec<SetOp>,
        on_match: Vec<SetOp>,
    },
    Set(Vec<SetOp>),
    Delete(bool, Vec<Ex>),
}

#[derive(Clone, Debug)]
pub struct Op {
    pub id: usize,
    pub kind: OpKind,
}

/// What a trace says about an operator.
#[derive(Clone, Debug)]
pub struct Desc {
    pub name: &'static str,
    pub detail: String,
    pub est: f64,
    pub depth: usize,
    /// (label, property) that an index would let this scan skip to
    pub wants: Option<(String, String)>,
    /// the operator that runs this one as a subquery
    pub under: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct Agg {
    pub name: String,
    pub distinct: bool,
    pub arg: Option<Ex>,
}
#[derive(Clone, Debug)]
pub struct Project {
    pub items: Vec<Ex>,
    pub aggs: Vec<Agg>,
    /// items holding no aggregate: the grouping key
    pub keys: Vec<usize>,
    pub grouped: bool,
    pub distinct: bool,
    pub order: Vec<(Ex, bool)>,
    /// order expressions read the output row, not the input row
    pub order_out: bool,
    pub skip: Option<Ex>,
    pub limit: Option<Ex>,
}
/// A pattern to create: nodes (slot, already bound, labels, props), relationships.
#[derive(Clone, Debug)]
pub struct Make {
    pub nodes: Vec<(usize, bool, Vec<String>, Option<Ex>)>,
    pub rels: Vec<(usize, usize, usize, String, Option<Ex>)>,
    pub path: Option<(usize, usize, Vec<usize>)>,
}
#[derive(Clone, Debug)]
pub enum SetOp {
    Prop(Ex, String, Ex),
    All(usize, Ex, bool),
    Labels(usize, Vec<String>, bool),
}

#[derive(Clone, Debug)]
pub struct Stage {
    pub width: usize,
    pub ops: Vec<Op>,
    pub sink: Op,
    /// WHERE after WITH runs on the projected rows
    pub filter: Option<Op>,
    pub filter_width: usize,
}
#[derive(Clone, Debug)]
pub struct Plan {
    pub stages: Vec<Stage>,
    pub columns: Vec<String>,
    pub descs: Vec<Desc>,
}

/// Operator ids in reading order: each subquery right after the operator that runs it.
pub fn reading_order(d: &[Desc]) -> Vec<usize> {
    fn add(d: &[Desc], under: Option<usize>, out: &mut Vec<usize>) {
        for i in (0..d.len()).filter(|i| d[*i].under == under) {
            out.push(i);
            add(d, Some(i), out);
        }
    }
    let mut out = vec![];
    add(d, None, &mut out);
    out
}

pub const PROCS: [(&str, &[&str]); 7] = [
    ("vector.search", &["node", "score"]),
    ("text.search", &["node", "score"]),
    ("hybrid.search", &["node", "score", "vector_rank", "text_rank"]),
    ("algo.pagerank", &["node", "score"]),
    ("algo.components", &["node", "component"]),
    ("db.labels", &["label", "count"]),
    ("db.types", &["type", "count"]),
];

struct C<'a> {
    /// list depth per slot, and the depths the projection being planned will leave behind
    nest: Vec<usize>,
    next_nest: Vec<usize>,
    cat: &'a Cat,
    /// rows an index holds per value, on average
    per_key: &'a dyn Fn(&Index) -> f64,
    scope: Vec<(String, usize)>,
    width: usize,
    locals: Vec<String>,
    descs: Vec<Desc>,
    depth: usize,
    rows: f64,
}

fn walk(e: &Ex, f: &mut dyn FnMut(&Ex)) {
    f(e);
    match e {
        Ex::Prop(a, _) | Ex::Not(a) | Ex::Neg(a) | Ex::IsNull(a, _) | Ex::Labels(a, _) | Ex::LabelIds(a, _) => {
            walk(a, f)
        }
        Ex::Bin(_, a, b) | Ex::Index(a, b) | Ex::Quant(_, _, a, b) => {
            walk(a, f);
            walk(b, f)
        }
        Ex::Func(_, _, v) | Ex::List(v) => v.iter().for_each(|x| walk(x, f)),
        Ex::Map(v) => v.iter().for_each(|x| walk(&x.1, f)),
        Ex::Slice(a, b, c) => {
            walk(a, f);
            b.iter().chain(c).for_each(|x| walk(x, f))
        }
        Ex::Comp(_, a, b, c) => {
            walk(a, f);
            b.iter().chain(c).for_each(|x| walk(x, f))
        }
        Ex::Case(a, w, c) => {
            a.iter().chain(c).for_each(|x| walk(x, f));
            w.iter().for_each(|(x, y)| {
                walk(x, f);
                walk(y, f)
            })
        }
        Ex::Sub(ops) => ops.iter().for_each(|o| walk_op(o, f)),
        _ => {}
    }
}
fn walk_op(o: &Op, f: &mut dyn FnMut(&Ex)) {
    walk_kind(&o.kind, f)
}
fn walk_kind(k: &OpKind, f: &mut dyn FnMut(&Ex)) {
    let mut slot = |s: usize| f(&Ex::Slot(s));
    match k {
        OpKind::IndexPick { from, .. } => from.iter().for_each(|k| walk_kind(k, f)),
        OpKind::Expand { from, to, into, .. } => {
            slot(*from);
            if *into {
                slot(*to)
            }
        }
        OpKind::VarExpand { from, to, into, props, .. } => {
            slot(*from);
            if *into {
                slot(*to)
            }
            props.iter().for_each(|e| walk(e, f))
        }
        OpKind::Shortest { from, to, props, .. } => {
            slot(*from);
            slot(*to);
            props.iter().for_each(|e| walk(e, f))
        }
        OpKind::IndexSeek { key, .. } => walk(key, f),
        OpKind::IndexRange { lo, hi, prefix, .. } => {
            lo.iter().chain(hi).map(|x| &x.0).chain(prefix).for_each(|e| walk(e, f))
        }
        OpKind::NodeById { id, .. } => walk(id, f),
        OpKind::Filter(e) => walk(e, f),
        _ => {}
    }
}

fn is_agg(n: &str) -> bool {
    matches!(n, "count" | "sum" | "avg" | "min" | "max" | "collect" | "stdev")
}
fn has_agg(e: &Ex) -> bool {
    let mut y = false;
    walk(e, &mut |x| y |= matches!(x, Ex::CountStar | Ex::Agg(_)) || matches!(x, Ex::Func(n, ..) if is_agg(n)));
    y
}
/// Slots an expression reads from the row, leaving out those a subquery binds for itself.
fn slots(e: &Ex) -> Vec<usize> {
    let (mut v, mut own) = (vec![], vec![]);
    walk(e, &mut |x| match x {
        Ex::Slot(s) => v.push(*s),
        Ex::Distinct(a, b) => v.extend([*a, *b]),
        Ex::Sub(ops) => ops.iter().for_each(|o| match &o.kind {
            OpKind::AllNodes { slot }
            | OpKind::LabelScan { slot, .. }
            | OpKind::NodeById { slot, .. }
            | OpKind::IndexSeek { slot, .. }
            | OpKind::IndexRange { slot, .. }
            | OpKind::IndexPick { slot, .. }
            | OpKind::Path { slot, .. } => own.push(*slot),
            OpKind::Expand { rel, to, into, .. } | OpKind::VarExpand { rel, to, into, .. } => {
                own.push(*rel);
                if !into {
                    own.push(*to)
                }
            }
            OpKind::Shortest { rel, .. } => own.push(*rel),
            _ => {}
        }),
        _ => {}
    });
    v.retain(|s| !own.contains(s));
    v
}
fn conjuncts(e: Ex, out: &mut Vec<Ex>) {
    match e {
        Ex::Bin(Bin::And, a, b) => {
            conjuncts(*a, out);
            conjuncts(*b, out)
        }
        e => out.push(e),
    }
}

pub fn show(e: &Ex, n: &dyn Fn(usize) -> String) -> String {
    let s = |e: &Ex| show(e, n);
    let list = |v: &[Ex]| v.iter().map(s).collect::<Vec<_>>().join(", ");
    match e {
        Ex::Lit(Value::Str(x)) => format!("'{}'", x.chars().take(40).collect::<String>()),
        Ex::Lit(Value::Int(i)) => i.to_string(),
        Ex::Lit(Value::Float(i)) => format!("{i:?}"),
        Ex::Lit(Value::Bool(i)) => i.to_string(),
        Ex::Lit(_) => "null".into(),
        Ex::Param(p) => format!("${p}"),
        Ex::Var(v) => v.clone(),
        Ex::Slot(i) => n(*i),
        Ex::Local(i) => format!("item{i}"),
        Ex::Agg(i) => format!("agg{i}"),
        Ex::Prop(a, p) => format!("{}.{p}", s(a)),
        Ex::Not(a) => format!("NOT {}", s(a)),
        Ex::Neg(a) => format!("-{}", s(a)),
        Ex::IsNull(a, y) => format!("{} IS {}NULL", s(a), if *y { "" } else { "NOT " }),
        Ex::Bin(o, a, b) => {
            use Bin::*;
            let o = match o {
                Or => "OR",
                Xor => "XOR",
                And => "AND",
                Eq => "=",
                Ne => "<>",
                Lt => "<",
                Le => "<=",
                Gt => ">",
                Ge => ">=",
                In => "IN",
                Starts => "STARTS WITH",
                Ends => "ENDS WITH",
                Contains => "CONTAINS",
                Add => "+",
                Sub => "-",
                Mul => "*",
                Div => "/",
                Mod => "%",
                Pow => "^",
            };
            format!("{} {o} {}", s(a), s(b))
        }
        Ex::Func(f, d, a) => format!("{f}({}{})", if *d { "DISTINCT " } else { "" }, list(a)),
        Ex::CountStar => "count(*)".into(),
        Ex::List(v) => format!("[{}]", list(v)),
        Ex::Map(_) => "{..}".into(),
        Ex::Index(a, b) => format!("{}[{}]", s(a), s(b)),
        Ex::Slice(a, ..) => format!("{}[..]", s(a)),
        Ex::Case(..) => "CASE".into(),
        Ex::Comp(_, l, ..) => format!("[item IN {} ..]", s(l)),
        Ex::Quant(q, _, l, _) => format!("{q}(item IN {} ..)", s(l)),
        Ex::Labels(a, l) => format!("{}:{}", s(a), l.join(":")),
        Ex::LabelIds(a, _) => format!("{} has label", s(a)),
        Ex::Exists(..) | Ex::Sub(_) => "EXISTS {..}".into(),
        Ex::Distinct(..) => "relationships differ".into(),
    }
}

impl C<'_> {
    fn get(&self, n: &str) -> Option<usize> {
        self.scope.iter().rev().find(|s| s.0 == n).map(|s| s.1)
    }
    fn fresh(&mut self, name: Option<&str>) -> usize {
        let s = self.width;
        self.width += 1;
        if let Some(n) = name {
            self.scope.push((n.into(), s));
        }
        s
    }
    fn set_nest(&mut self, slot: usize, n: usize) {
        if self.nest.len() <= slot {
            self.nest.resize(slot + 1, 0);
        }
        self.nest[slot] = n;
    }
    fn slot_name(&self, s: usize) -> String {
        self.scope.iter().find(|x| x.1 == s).map_or_else(|| format!("_{s}"), |x| x.0.clone())
    }
    fn text(&self, e: &Ex) -> String {
        show(e, &|s| self.slot_name(s))
    }
    fn op(&mut self, name: &'static str, detail: String, kind: OpKind) -> Op {
        let id = self.descs.len();
        self.descs.push(Desc { name, detail, est: self.rows, depth: self.depth, wants: None, under: None });
        let mut inner: Vec<usize> = vec![];
        let mut subs = |e: &Ex| {
            walk(e, &mut |x| {
                if let Ex::Sub(o) = x {
                    inner.extend(o.iter().map(|o| o.id))
                }
            })
        };
        match &kind {
            OpKind::Filter(e) => subs(e),
            OpKind::Project(p) => p
                .items
                .iter()
                .chain(p.order.iter().map(|o| &o.0))
                .chain(p.aggs.iter().filter_map(|a| a.arg.as_ref()))
                .for_each(subs),
            _ => {}
        }
        if let OpKind::Optional(o) | OpKind::Merge { find: o, .. } = &kind {
            inner.extend(o.iter().map(|o| o.id));
        }
        for i in inner {
            self.descs[i].under.get_or_insert(id);
        }
        Op { id, kind }
    }

    /// How many lists deep a value can be at most. Grown one WITH at a time, a value could
    /// otherwise get deep enough to overflow the stack.
    fn deep(&self, e: &Ex) -> usize {
        let mut n = 0;
        let mut most = 0;
        walk(e, &mut |x| match x {
            Ex::List(_) | Ex::Map(_) | Ex::Comp(..) => n += 1,
            Ex::Slot(s) => most = most.max(self.nest.get(*s).copied().unwrap_or(0)),
            _ => {}
        });
        most + n.min(100)
    }

    /// Resolve names to slots, labels to ids, and subqueries to operators.
    fn ex(&mut self, e: &Ex) -> Res<Ex> {
        let b = |c: &mut Self, e: &Ex| c.ex(e).map(Box::new);
        let ob = |c: &mut Self, e: &Option<Box<Ex>>| e.as_ref().map(|e| c.ex(e).map(Box::new)).transpose();
        Ok(match e {
            Ex::Var(n) => match self.locals.iter().rposition(|l| l == n) {
                Some(i) => Ex::Local(i),
                None => Ex::Slot(self.get(n).ok_or_else(|| format!("`{n}` is not defined"))?),
            },
            Ex::Prop(a, p) => Ex::Prop(b(self, a)?, p.clone()),
            Ex::Not(a) => Ex::Not(b(self, a)?),
            Ex::Neg(a) => Ex::Neg(b(self, a)?),
            Ex::IsNull(a, y) => Ex::IsNull(b(self, a)?, *y),
            Ex::Bin(o, x, y) => Ex::Bin(*o, b(self, x)?, b(self, y)?),
            Ex::Index(x, y) => Ex::Index(b(self, x)?, b(self, y)?),
            Ex::Slice(x, y, z) => Ex::Slice(b(self, x)?, ob(self, y)?, ob(self, z)?),
            Ex::Func(n, d, v) => {
                if !is_agg(n) && !crate::exec::FUNCS.iter().any(|(f, lo, hi)| f == n && (*lo..=*hi).contains(&v.len()))
                {
                    let known = crate::exec::FUNCS.iter().any(|f| f.0 == n);
                    return Err(if known {
                        format!("wrong number of arguments for {n}()")
                    } else {
                        format!("unknown function {n}()")
                    }
                    .into());
                }
                if is_agg(n) && !self.locals.is_empty() {
                    return Err("an aggregate can't be used inside a list expression".into());
                }
                if is_agg(n) && v.len() != 1 {
                    return Err(format!("{n}() takes one argument").into());
                }
                Ex::Func(n.clone(), *d, v.iter().map(|x| self.ex(x)).collect::<Res<_>>()?)
            }
            Ex::List(v) => Ex::List(v.iter().map(|x| self.ex(x)).collect::<Res<_>>()?),
            Ex::Map(v) => Ex::Map(v.iter().map(|(k, x)| Ok((k.clone(), self.ex(x)?))).collect::<Res<_>>()?),
            Ex::Case(s, w, e) => Ex::Case(
                ob(self, s)?,
                w.iter().map(|(x, y)| Ok((self.ex(x)?, self.ex(y)?))).collect::<Res<_>>()?,
                ob(self, e)?,
            ),
            Ex::Comp(v, l, f, m) => {
                let l = b(self, l)?;
                self.locals.push(v.clone());
                let r = (ob(self, f), ob(self, m));
                self.locals.pop();
                Ex::Comp(v.clone(), l, r.0?, r.1?)
            }
            Ex::Quant(q, v, l, c) => {
                let l = b(self, l)?;
                self.locals.push(v.clone());
                let c = b(self, c);
                self.locals.pop();
                Ex::Quant(q.clone(), v.clone(), l, c?)
            }
            Ex::Labels(a, l) => Ex::LabelIds(b(self, a)?, l.iter().map(|l| self.cat.label(l)).collect()),
            Ex::Exists(p, f) => {
                if !self.locals.is_empty() {
                    return Err("a pattern can't be used inside a list expression".into());
                }
                let (n, rows, d) = (self.scope.len(), self.rows, self.depth);
                self.depth += 1;
                self.rows = 1.0;
                let ops = self.matching(p, f.as_deref(), false);
                self.scope.truncate(n);
                self.rows = rows;
                self.depth = d;
                Ex::Sub(Arc::new(ops?))
            }
            e => e.clone(),
        })
    }

    fn plain(&mut self, e: &Ex, what: &str) -> Res<Ex> {
        if has_agg(e) {
            return Err(format!("aggregates such as count() aren't allowed in {what}").into());
        }
        self.ex(e)
    }

    fn types(&self, t: &[String]) -> Option<Vec<u32>> {
        // None: only types that don't exist were named, so nothing can match
        let v: Vec<u32> = t.iter().filter_map(|t| self.cat.typ(t)).collect();
        (t.is_empty() || !v.is_empty()).then_some(v)
    }

    fn fan(&self, types: &Option<Vec<u32>>, dir: Dir, range: Option<(u32, u32)>, label: Option<u32>) -> f64 {
        let e: u64 = match types {
            None => 0,
            Some(t) if t.is_empty() => self.cat.edges,
            Some(t) => t.iter().map(|t| self.cat.type_n[*t as usize]).sum(),
        };
        let n = label.map_or(self.cat.nodes, |l| self.cat.label_n[l as usize]).max(1);
        let f = e as f64 / n as f64 * if dir == Dir::Both { 2.0 } else { 1.0 };
        match range {
            None => f,
            Some((_, m)) => (1..=m.min(6)).map(|i| f.powi(i as i32)).sum::<f64>().min(self.cat.nodes as f64 * 4.0),
        }
    }

    /// Plan the patterns of one MATCH.
    fn matching(&mut self, pats: &[Pattern], filter: Option<&Ex>, prune: bool) -> Res<Vec<Op>> {
        struct N {
            slot: usize,
            labels: Vec<String>,
        }
        struct R<'a> {
            a: usize,
            b: usize,
            slot: usize,
            p: &'a RelPat,
            types: Option<Vec<u32>>,
            shortest: bool,
            named: bool,
            done: bool,
        }
        let before = self.width;
        let (mut nodes, mut rels, mut preds, mut paths): (Vec<N>, Vec<R>, Vec<Ex>, Vec<_>) =
            (vec![], vec![], vec![], vec![]);
        let mut raw = vec![];
        for p in pats {
            let mut ix = vec![];
            for n in &p.nodes {
                let slot = match n.var.as_ref().and_then(|v| self.get(v)) {
                    Some(s) => s,
                    None => self.fresh(n.var.as_deref()),
                };
                let i = nodes.iter().position(|x: &N| x.slot == slot).unwrap_or_else(|| {
                    nodes.push(N { slot, labels: vec![] });
                    nodes.len() - 1
                });
                nodes[i].labels.extend(n.labels.iter().cloned());
                if let Some(p) = &n.props {
                    raw.push((slot, p));
                }
                ix.push(i);
            }
            let first = rels.len();
            for (i, r) in p.rels.iter().enumerate() {
                if r.var.as_ref().is_some_and(|v| self.get(v).is_some()) {
                    return Err(format!("relationship `{}` is already defined", r.var.as_ref().unwrap()).into());
                }
                let slot = self.fresh(r.var.as_deref());
                if let (Some(p), None) = (&r.props, &r.range) {
                    raw.push((slot, p));
                }
                rels.push(R {
                    a: ix[i],
                    b: ix[i + 1],
                    slot,
                    p: r,
                    types: self.types(&r.types),
                    shortest: p.shortest,
                    named: r.var.is_some() || p.var.is_some(),
                    done: false,
                });
            }
            if let Some(v) = &p.var {
                if self.get(v).is_some() {
                    return Err(format!("path `{v}` is already defined").into());
                }
                let s = self.fresh(Some(v));
                paths.push((s, nodes[ix[0]].slot, (first..rels.len()).map(|i| rels[i].slot).collect::<Vec<_>>()));
            }
        }
        for (slot, p) in raw {
            match p {
                Ex::Map(m) => {
                    for (k, v) in m {
                        let v = self.plain(v, "a pattern")?;
                        preds.push(Ex::Bin(
                            Bin::Eq,
                            Box::new(Ex::Prop(Box::new(Ex::Slot(slot)), k.clone())),
                            Box::new(v),
                        ));
                    }
                }
                p => preds.push(Ex::Func("matches".into(), false, vec![Ex::Slot(slot), p.clone()])),
            }
        }
        if let Some(f) = filter {
            let mut v = vec![];
            conjuncts(self.plain(f, "WHERE")?, &mut v);
            preds.extend(v);
        }
        for i in 0..rels.len() {
            for j in 0..i {
                let (a, b) = (&rels[i], &rels[j]);
                let overlap = match (&a.types, &b.types) {
                    (Some(x), Some(y)) => x.is_empty() || y.is_empty() || x.iter().any(|t| y.contains(t)),
                    _ => false,
                };
                if overlap && !a.shortest && !b.shortest {
                    preds.push(Ex::Distinct(a.slot, b.slot));
                }
            }
        }

        let mut ops = vec![];
        let mut bound: Vec<bool> = (0..self.width).map(|s| s < before && !paths.iter().any(|p| p.0 == s)).collect();
        // labels on nodes that were bound earlier still have to be checked
        for n in &nodes {
            if bound[n.slot] && !n.labels.is_empty() {
                preds.push(Ex::LabelIds(
                    Box::new(Ex::Slot(n.slot)),
                    n.labels.iter().map(|l| self.cat.label(l)).collect(),
                ));
            }
        }
        loop {
            // path values, then every predicate whose inputs are ready
            for (s, start, rs) in &paths {
                if !bound[*s] && bound[*start] && rs.iter().all(|r| bound[*r]) {
                    let o = self.op(
                        "BuildPath",
                        self.slot_name(*s),
                        OpKind::Path { slot: *s, start: *start, rels: rs.clone() },
                    );
                    ops.push(o);
                    bound[*s] = true;
                }
            }
            let (ready, later): (Vec<_>, Vec<_>) =
                preds.into_iter().partition(|p| slots(p).iter().all(|s| *s >= bound.len() || bound[*s]));
            preds = later;
            for p in ready {
                self.rows = (self.rows * if matches!(p, Ex::Distinct(..)) { 1.0 } else { 0.3 }).max(1.0);
                let d = match &p {
                    Ex::LabelIds(e, ids) => {
                        let l: Vec<_> =
                            ids.iter().map(|i| i.map_or("(unknown label)", |i| &self.cat.labels[i as usize])).collect();
                        format!("{}:{}", self.text(e), l.join(":"))
                    }
                    p => self.text(p),
                };
                let o = self.op("Filter", d, OpKind::Filter(p));
                ops.push(o);
            }
            // cheapest relationship that touches something bound
            let mut best: Option<(f64, usize, bool)> = None;
            for (i, r) in rels.iter().enumerate().filter(|r| !r.1.done) {
                let (a, b) = (bound[nodes[r.a].slot], bound[nodes[r.b].slot]);
                if r.shortest && !(a && b) || !(a || b) {
                    continue;
                }
                let lab = |n: &N| n.labels.first().and_then(|l| self.cat.label(l));
                let cost = |from: usize| self.fan(&r.types, r.p.dir, r.p.range, lab(&nodes[from]));
                let (c, rev) = if a && b {
                    (cost(r.a) * 0.01, false)
                } else if a {
                    (cost(r.a), false)
                } else {
                    (cost(r.b), true)
                };
                if best.is_none_or(|x| c < x.0) {
                    best = Some((c, i, rev));
                }
            }
            if let Some((c, i, rev)) = best {
                let r = &rels[i];
                let (from, to) = if rev { (r.b, r.a) } else { (r.a, r.b) };
                let (from, to, slot) = (nodes[from].slot, nodes[to].slot, r.slot);
                let dir = match (r.p.dir, rev) {
                    (Dir::Out, true) => Dir::In,
                    (Dir::In, true) => Dir::Out,
                    (d, _) => d,
                };
                let into = bound[to];
                self.rows = (self.rows * c).max(1.0);
                let star = r.p.range.map_or(String::new(), |(a, b)| {
                    if b == u32::MAX {
                        format!("*{a}..")
                    } else {
                        format!("*{a}..{b}")
                    }
                });
                let d = format!(
                    "({}){}[{}{star}]{}({})",
                    self.slot_name(from),
                    if dir == Dir::In { "<-" } else { "-" },
                    if r.p.types.is_empty() { String::new() } else { format!(":{}", r.p.types.join("|")) },
                    if dir == Dir::Out { "->" } else { "-" },
                    self.slot_name(to)
                );
                let (types, named, shortest) = (r.types.clone(), r.named, r.shortest);
                let props = match (&r.p.range, &r.p.props) {
                    (Some(_), Some(p)) => Some(self.plain(p, "a pattern")?),
                    _ => None,
                };
                let distinct_used = preds.iter().any(|p| slots(p).contains(&slot));
                let o = match r_range(&rels[i].p.range) {
                    None => self.op(
                        if into { "ExpandInto" } else { "Expand" },
                        d,
                        OpKind::Expand { from, rel: slot, to, into, dir, types },
                    ),
                    Some((min, max)) if shortest => self.op(
                        "ShortestPath",
                        d,
                        OpKind::Shortest { from, rel: slot, to, dir, types, min, max, props },
                    ),
                    Some((min, max)) => {
                        let prune = prune && !named && !distinct_used && min == 1;
                        self.op(
                            if prune { "ReachExpand" } else { "VarExpand" },
                            d,
                            OpKind::VarExpand { rev, from, rel: slot, to, into, dir, types, min, max, props, prune },
                        )
                    }
                };
                ops.push(o);
                bound[slot] = true;
                rels[i].done = true;
                if !bound[to] {
                    bound[to] = true;
                    let n = nodes.iter().find(|n| n.slot == to).unwrap();
                    if !n.labels.is_empty() {
                        preds.push(Ex::LabelIds(
                            Box::new(Ex::Slot(to)),
                            n.labels.iter().map(|l| self.cat.label(l)).collect(),
                        ));
                    }
                }
                continue;
            }
            // otherwise start a new component at its cheapest node
            let mut pick: Option<(f64, usize, &'static str, String, OpKind, Option<(String, String)>)> = None;
            for (i, n) in nodes.iter().enumerate().filter(|n| !bound[n.1.slot]) {
                let (c, name, d, k, w) = self.anchor(n.slot, &n.labels, &preds, &bound);
                if pick.as_ref().is_none_or(|p| c < p.0) {
                    pick = Some((c, i, name, d, k, w));
                }
            }
            let Some((c, i, name, d, k, wants)) = pick else { break };
            self.rows = (self.rows * c).max(1.0);
            let covered = match &k {
                OpKind::AllNodes { .. } | OpKind::NodeById { .. } => None,
                OpKind::LabelScan { label, .. } => *label,
                OpKind::IndexSeek { label, .. } => Some(*label),
                OpKind::IndexRange { index, .. } => self.cat.indexes.iter().find(|x| x.id == *index).map(|x| x.label),
                _ => None,
            };
            let o = self.op(name, d, k);
            self.descs[o.id].wants = wants;
            ops.push(o);
            bound[nodes[i].slot] = true;
            let rest: Vec<_> =
                nodes[i].labels.iter().map(|l| self.cat.label(l)).filter(|l| l.is_none() || *l != covered).collect();
            if !rest.is_empty() {
                preds.push(Ex::LabelIds(Box::new(Ex::Slot(nodes[i].slot)), rest));
            }
        }
        if rels.iter().any(|r| !r.done) || !preds.is_empty() {
            return Err("this pattern can't be planned".into());
        }
        Ok(ops)
    }

    #[allow(clippy::type_complexity)]
    fn anchor(
        &self,
        slot: usize,
        labels: &[String],
        preds: &[Ex],
        bound: &[bool],
    ) -> (f64, &'static str, String, OpKind, Option<(String, String)>) {
        let me = self.slot_name(slot);
        let free = |e: &Ex| slots(e).iter().all(|s| *s < bound.len() && bound[*s]);
        let mut wants = None;
        let mut ranges: Vec<(u32, u32, String, Option<(Ex, bool)>, Option<(Ex, bool)>, Option<Ex>)> = vec![];
        let mut found: Vec<(f64, &'static str, String, OpKind)> = vec![];
        for p in preds {
            let Ex::Bin(op, a, b) = p else { continue };
            for (l, r, op) in [(a, b, Some(*op)), (b, a, flip(*op))] {
                let Some(op) = op else { continue };
                if !free(r) {
                    continue;
                }
                if op == Bin::Eq
                    && matches!(&**l, Ex::Func(f, _, v) if f == "id" && matches!(v[0], Ex::Slot(s) if s == slot))
                {
                    return (
                        1.0,
                        "NodeById",
                        format!("{me} = {}", self.text(r)),
                        OpKind::NodeById { slot, id: (**r).clone() },
                        None,
                    );
                }
                let Ex::Prop(o, prop) = &**l else { continue };
                if !matches!(**o, Ex::Slot(s) if s == slot) {
                    continue;
                }
                if !matches!(op, Bin::Eq | Bin::In | Bin::Lt | Bin::Le | Bin::Gt | Bin::Ge | Bin::Starts) {
                    continue;
                }
                for name in labels {
                    let Some(label) = self.cat.label(name) else { continue };
                    let Some(ix) = self.cat.index(label, prop, |k| matches!(k, Kind::Range { .. })) else {
                        wants = wants.or(Some((name.clone(), prop.clone())));
                        continue;
                    };
                    let n = self.cat.label_n[label as usize] as f64;
                    let uniq = ix.kind == Kind::Range { unique: true };
                    let d = format!("{me}:{name}.{prop}");
                    match op {
                        Bin::Eq | Bin::In => {
                            let many = op == Bin::In;
                            let c = if uniq { 1.0 } else { (self.per_key)(ix).clamp(1.0, n.max(1.0)) }
                                * if many { 10.0 } else { 1.0 };
                            let d = format!("{d} {} {}", if many { "IN" } else { "=" }, self.text(r));
                            let k = OpKind::IndexSeek { slot, index: ix.id, label, key: (**r).clone(), many };
                            if uniq && !many {
                                return (c, "IndexSeek", d, k, None); // one row at most: nothing beats it
                            }
                            found.push((c, "IndexSeek", d, k));
                        }
                        _ => {
                            let at = ranges.iter().position(|x| x.0 == ix.id).unwrap_or_else(|| {
                                ranges.push((ix.id, label, d, None, None, None));
                                ranges.len() - 1
                            });
                            let x = &mut ranges[at];
                            match op {
                                Bin::Gt | Bin::Ge if x.3.is_none() => x.3 = Some(((**r).clone(), op == Bin::Ge)),
                                Bin::Lt | Bin::Le if x.4.is_none() => x.4 = Some(((**r).clone(), op == Bin::Le)),
                                Bin::Starts if x.5.is_none() => x.5 = Some((**r).clone()),
                                _ => {}
                            }
                        }
                    }
                }
            }
        }
        for (index, label, d, lo, hi, prefix) in ranges {
            let c = self.cat.label_n[label as usize] as f64
                * if lo.is_some() && hi.is_some() || prefix.is_some() { 0.1 } else { 0.3 };
            found.push((c, "IndexRange", d, OpKind::IndexRange { slot, index, label, lo, hi, prefix }));
        }
        if found.len() > 1 {
            let c = found.iter().map(|f| f.0).fold(f64::MAX, f64::min);
            let d = found.iter().map(|f| f.2.as_str()).collect::<Vec<_>>().join(" or ");
            let from: Vec<OpKind> = found.into_iter().map(|f| f.3).collect();
            let label = match &from[0] {
                OpKind::IndexSeek { label, .. } | OpKind::IndexRange { label, .. } => *label,
                _ => unreachable!(),
            };
            return (c, "IndexPick", d, OpKind::IndexPick { slot, label, from }, wants);
        }
        if let Some((c, n, d, k)) = found.pop() {
            return (c, n, d, k, wants);
        }
        // the rarest label
        let l = labels
            .iter()
            .map(|l| (self.cat.label(l), l))
            .min_by_key(|(i, _)| i.map_or(0, |i| self.cat.label_n[i as usize]));
        match l {
            Some((id, n)) => (
                id.map_or(0.0, |i| self.cat.label_n[i as usize] as f64),
                "LabelScan",
                format!("{me}:{n}"),
                OpKind::LabelScan { slot, label: id },
                wants,
            ),
            None => (self.cat.nodes as f64 * 1.1, "AllNodesScan", me, OpKind::AllNodes { slot }, None),
        }
    }

    fn make(&mut self, p: &Pattern) -> Res<Make> {
        let mut m = Make { nodes: vec![], rels: vec![], path: None };
        let mut at = vec![];
        for n in &p.nodes {
            let props = n.props.as_ref().map(|e| self.plain(e, "CREATE")).transpose()?;
            let known = n.var.as_ref().and_then(|v| self.get(v));
            if known.is_some() && (props.is_some() || !n.labels.is_empty()) {
                return Err(format!(
                    "`{}` is already defined, so it can't be given labels or properties here",
                    n.var.as_ref().unwrap()
                )
                .into());
            }
            let s = known.unwrap_or_else(|| self.fresh(n.var.as_deref()));
            m.nodes.push((s, known.is_some(), n.labels.clone(), props));
            at.push(s);
        }
        for (i, r) in p.rels.iter().enumerate() {
            let (a, b) = match r.dir {
                Dir::In => (at[i + 1], at[i]),
                _ => (at[i], at[i + 1]),
            };
            if r.types.len() != 1 || r.range.is_some() {
                return Err("a relationship needs exactly one type to be created".into());
            }
            if r.var.as_ref().is_some_and(|v| self.get(v).is_some()) {
                return Err(format!("relationship `{}` is already defined", r.var.as_ref().unwrap()).into());
            }
            let props = r.props.as_ref().map(|e| self.plain(e, "CREATE")).transpose()?;
            let s = self.fresh(r.var.as_deref());
            m.rels.push((s, a, b, r.types[0].clone(), props));
        }
        if let Some(v) = &p.var {
            m.path = Some((self.fresh(Some(v)), at[0], m.rels.iter().map(|r| r.0).collect()));
        }
        Ok(m)
    }

    fn sets(&mut self, v: &[SetItem]) -> Res<Vec<SetOp>> {
        let var = |c: &Self, n: &String| c.get(n).ok_or_else(|| crate::Error::from(format!("`{n}` is not defined")));
        v.iter()
            .map(|s| {
                Ok(match s {
                    SetItem::Prop(t, p, e) => SetOp::Prop(self.ex(t)?, p.clone(), self.plain(e, "SET")?),
                    SetItem::All(n, e, m) => SetOp::All(var(self, n)?, self.plain(e, "SET")?, *m),
                    SetItem::Labels(n, l) => SetOp::Labels(var(self, n)?, l.clone(), true),
                    SetItem::Unlabel(n, l) => SetOp::Labels(var(self, n)?, l.clone(), false),
                })
            })
            .collect()
    }

    fn project(&mut self, p: &Proj) -> Res<(Op, Vec<String>)> {
        let mut items = p.items.clone();
        if p.star {
            items = self.scope.iter().map(|(n, _)| (Ex::Var(n.clone()), n.clone())).collect();
            if items.is_empty() {
                return Err("RETURN * needs at least one variable".into());
            }
        }
        let names: Vec<String> = items.iter().map(|i| i.1.clone()).collect();
        for (i, n) in names.iter().enumerate() {
            if names[..i].contains(n) {
                return Err(format!("column `{n}` appears twice").into());
            }
        }
        let grouped = items.iter().any(|i| has_agg(&i.0));
        let mut aggs = vec![];
        let mut out = vec![];
        for (e, _) in &items {
            let e = self.ex(e)?;
            out.push(pull(e, &mut aggs)?);
        }
        let keys = (0..items.len()).filter(|i| !has_agg(&out[*i])).collect();
        // ORDER BY sees the output columns first. Without grouping it can also use input variables.
        let order_out = grouped || p.distinct;
        let mut order = vec![];
        for (e, d) in &p.order {
            let e = if order_out {
                let s = to_columns(e, &items);
                let mut stray = None;
                walk(&s, &mut |x| {
                    if let Ex::Var(v) = x {
                        stray = Some(v.clone())
                    } else if matches!(x, Ex::CountStar | Ex::Exists(..)) {
                        stray = Some("this expression".into())
                    }
                });
                if let Some(v) = stray {
                    return Err(format!("ORDER BY can only use returned columns here, and `{v}` isn't one").into());
                }
                self.ex(&s)?
            } else {
                let s = from_columns(e, &items);
                self.plain(&s, "ORDER BY")?
            };
            order.push((e, *d));
        }
        let skip = p.skip.as_ref().map(|e| self.plain(e, "SKIP")).transpose()?;
        let limit = p.limit.as_ref().map(|e| self.plain(e, "LIMIT")).transpose()?;
        for e in skip.iter().chain(&limit) {
            if !slots(e).is_empty() {
                return Err("SKIP and LIMIT can't use variables".into());
            }
        }
        self.next_nest = out
            .iter()
            .map(|e| {
                self.deep(e)
                    + aggs
                        .iter()
                        .filter(|a| a.name == "collect")
                        .filter_map(|a| a.arg.as_ref())
                        .map(|e| self.deep(e) + 1)
                        .max()
                        .unwrap_or(0)
            })
            .collect();
        if self.next_nest.iter().any(|n| *n > 400) {
            return Err("the query builds lists nested too deeply".into());
        }
        let mut d =
            names.iter().map(|n| n.split_whitespace().collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join(", ");
        if d.len() > 90 {
            d = d.chars().take(90).collect::<String>() + "..";
        }
        let name = if grouped {
            "Aggregate"
        } else if p.distinct {
            "Distinct"
        } else if !order.is_empty() {
            if limit.is_some() {
                "TopK"
            } else {
                "Sort"
            }
        } else {
            "Project"
        };
        let op = self.op(
            name,
            d,
            OpKind::Project(Project {
                items: out,
                aggs,
                keys,
                grouped,
                distinct: p.distinct,
                order,
                order_out,
                skip,
                limit,
            }),
        );
        Ok((op, names))
    }
}

fn r_range(r: &Option<(u32, u32)>) -> Option<(u32, u32)> {
    *r
}
fn flip(b: Bin) -> Option<Bin> {
    Some(match b {
        Bin::Eq => Bin::Eq,
        Bin::Lt => Bin::Gt,
        Bin::Le => Bin::Ge,
        Bin::Gt => Bin::Lt,
        Bin::Ge => Bin::Le,
        _ => return None,
    })
}

/// Rebuild an expression, replacing the subtrees `f` recognises.
fn map(e: Ex, f: &mut dyn FnMut(&Ex) -> Res<Option<Ex>>) -> Res<Ex> {
    if let Some(x) = f(&e)? {
        return Ok(x);
    }
    let mut b = |x: Box<Ex>| map(*x, f).map(Box::new);
    Ok(match e {
        Ex::Prop(a, p) => Ex::Prop(b(a)?, p),
        Ex::Not(a) => Ex::Not(b(a)?),
        Ex::Neg(a) => Ex::Neg(b(a)?),
        Ex::IsNull(a, y) => Ex::IsNull(b(a)?, y),
        Ex::Bin(o, x, y) => Ex::Bin(o, b(x)?, b(y)?),
        Ex::Index(x, y) => Ex::Index(b(x)?, b(y)?),
        Ex::Slice(x, y, z) => Ex::Slice(b(x)?, y.map(&mut b).transpose()?, z.map(&mut b).transpose()?),
        Ex::Func(n, d, v) => Ex::Func(n, d, v.into_iter().map(|x| map(x, f)).collect::<Res<_>>()?),
        Ex::List(v) => Ex::List(v.into_iter().map(|x| map(x, f)).collect::<Res<_>>()?),
        Ex::Map(v) => Ex::Map(v.into_iter().map(|(k, x)| Ok((k, map(x, f)?))).collect::<Res<_>>()?),
        Ex::Case(s, w, e) => Ex::Case(
            s.map(|x| map(*x, f).map(Box::new)).transpose()?,
            w.into_iter().map(|(x, y)| Ok((map(x, f)?, map(y, f)?))).collect::<Res<_>>()?,
            e.map(|x| map(*x, f).map(Box::new)).transpose()?,
        ),
        Ex::Comp(v, l, w, m) => Ex::Comp(v, b(l)?, w.map(&mut b).transpose()?, m.map(&mut b).transpose()?),
        Ex::Quant(q, v, l, c) => Ex::Quant(q, v, b(l)?, b(c)?),
        e => e,
    })
}

/// Replace aggregate calls with references to their results.
fn pull(e: Ex, aggs: &mut Vec<Agg>) -> Res<Ex> {
    map(e, &mut |x| {
        let a = match x {
            Ex::CountStar => Agg { name: "count".into(), distinct: false, arg: None },
            Ex::Func(n, d, v) if is_agg(n) => {
                if has_agg(&v[0]) {
                    return Err("an aggregate can't contain another aggregate".into());
                }
                Agg { name: n.clone(), distinct: *d, arg: Some(v[0].clone()) }
            }
            _ => return Ok(None),
        };
        aggs.push(a);
        Ok(Some(Ex::Agg(aggs.len() - 1)))
    })
}
fn to_columns(e: &Ex, items: &[(Ex, String)]) -> Ex {
    map(e.clone(), &mut |x| {
        let t = format!("{x:?}");
        Ok(items.iter().position(|(i, n)| matches!(x, Ex::Var(v) if v == n) || format!("{i:?}") == t).map(Ex::Slot))
    })
    .unwrap()
}
fn from_columns(e: &Ex, items: &[(Ex, String)]) -> Ex {
    map(e.clone(), &mut |x| Ok(items.iter().find(|(_, n)| matches!(x, Ex::Var(v) if v == n)).map(|i| i.0.clone())))
        .unwrap()
}

/// True if duplicates produced by a MATCH can't change what the next projection returns.
fn dedups(next: &[Clause]) -> bool {
    let p = match next.first() {
        Some(Clause::With(p) | Clause::Return(p)) => p,
        _ => return false,
    };
    let (mut any, mut ok) = (false, true);
    for (e, _) in &p.items {
        walk(e, &mut |x| match x {
            Ex::CountStar => ok = false,
            Ex::Func(n, d, _) if is_agg(n) => {
                any = true;
                ok &= *d || n == "min" || n == "max"
            }
            _ => {}
        });
    }
    ok && (p.distinct || any) && !p.star
}

pub fn plan(clauses: &[Clause], cat: &Cat, per_key: &dyn Fn(&Index) -> f64) -> Res<Plan> {
    let mut c = C {
        cat,
        per_key,
        scope: vec![],
        width: 0,
        locals: vec![],
        descs: vec![],
        depth: 0,
        rows: 1.0,
        nest: vec![],
        next_nest: vec![],
    };
    let (mut stages, mut ops, mut columns) = (vec![], vec![], vec![]);
    let mut clauses = clauses.to_vec();
    if let Some(Clause::Call { name, yields, .. }) = clauses.last_mut() {
        // a lone CALL returns what it yields
        if yields.is_empty() {
            if let Some((_, o)) = PROCS.iter().find(|p| p.0 == name) {
                *yields = o.iter().map(|s| (s.to_string(), s.to_string())).collect();
            }
        }
        clauses.push(Clause::Return(Proj { star: true, ..Default::default() }));
    }
    for (i, cl) in clauses.iter().enumerate() {
        // operators call each other, so their number is bounded by the stack
        if c.descs.len() > 500 {
            return Err("the query has over 500 steps: split it up".into());
        }
        let sink = match cl {
            Clause::Match { optional, pats, filter } => {
                let prune = dedups(&clauses[i + 1..]);
                if *optional {
                    let rows = c.rows;
                    c.depth += 1;
                    let sub = c.matching(pats, filter.as_ref(), prune)?;
                    c.depth -= 1;
                    c.rows = c.rows.max(rows);
                    let o = c.op("Optional", "keeps the row when nothing matches".into(), OpKind::Optional(sub));
                    ops.push(o);
                } else {
                    let m = c.matching(pats, filter.as_ref(), prune)?;
                    ops.extend(m);
                }
                continue;
            }
            Clause::Unwind(e, n) => {
                let ex = c.plain(e, "UNWIND")?;
                if c.get(n).is_some() {
                    return Err(format!("`{n}` is already defined").into());
                }
                let slot = c.fresh(Some(n));
                let deep = c.deep(&ex);
                c.set_nest(slot, deep);
                c.rows *= 10.0;
                let o = c.op("Unwind", n.clone(), OpKind::Unwind { ex, slot });
                ops.push(o);
                continue;
            }
            Clause::Call { name, args, yields, filter } => {
                let (_, outs) = PROCS
                    .iter()
                    .find(|p| p.0 == name)
                    .ok_or_else(|| format!("unknown procedure {name}. There are {}", PROCS.map(|p| p.0).join(", ")))?;
                let args = args.iter().map(|a| c.plain(a, "CALL")).collect::<Res<Vec<_>>>()?;
                let mut o = vec![];
                for (y, a) in yields {
                    let i = outs
                        .iter()
                        .position(|x| x == y)
                        .ok_or_else(|| format!("{name} doesn't yield {y}: it yields {}", outs.join(", ")))?;
                    if c.get(a).is_some() {
                        return Err(format!("`{a}` is already defined").into());
                    }
                    o.push((i, c.fresh(Some(a))));
                }
                c.rows *= 10.0;
                let op = c.op("Call", name.clone(), OpKind::Call { name: name.clone(), args, outs: o });
                ops.push(op);
                if let Some(f) = filter {
                    let f = c.plain(f, "WHERE")?;
                    let d = c.text(&f);
                    let o = c.op("Filter", d, OpKind::Filter(f));
                    ops.push(o);
                }
                continue;
            }
            Clause::With(p) | Clause::Return(p) => {
                let (op, names) = c.project(p)?;
                let width = c.width;
                c.scope = names.iter().cloned().zip(0..).collect();
                c.nest = std::mem::take(&mut c.next_nest);
                c.width = names.len();
                let filter = p
                    .filter
                    .as_ref()
                    .map(|f| {
                        let f = c.plain(f, "WHERE")?;
                        let d = c.text(&f);
                        Ok::<_, crate::Error>(c.op("Filter", d, OpKind::Filter(f)))
                    })
                    .transpose()?;
                // subqueries in that filter need room of their own
                let extra = c.width;
                if matches!(cl, Clause::Return(_)) {
                    columns = names;
                }
                stages.push(Stage { width, ops: std::mem::take(&mut ops), sink: op, filter, filter_width: extra });
                c.width = extra;
                continue;
            }
            Clause::Create(ps) => {
                let m = ps.iter().map(|p| c.make(p)).collect::<Res<Vec<_>>>()?;
                let d = ps
                    .iter()
                    .map(|p| {
                        format!(
                            "{} nodes, {} relationships",
                            p.nodes
                                .iter()
                                .filter(|n| n.var.is_none() || !n.labels.is_empty() || n.props.is_some())
                                .count(),
                            p.rels.len()
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("; ");
                c.op("Create", d, OpKind::Create(m))
            }
            Clause::Merge(p, a, b) => {
                let n = c.scope.len();
                let rows = c.rows;
                c.depth += 1;
                let w = c.width;
                let mut look = p.clone();
                look.rels.iter_mut().for_each(|r| {
                    if r.types.len() == 1 && r.range.is_none() {
                    } else {
                        r.types.clear()
                    }
                });
                let find = c.matching(&[look], None, false)?;
                c.depth -= 1;
                c.rows = rows;
                // the created pattern binds the same slots the search did
                let after = (c.scope.split_off(n), c.width);
                c.width = w;
                let make = c.make(p)?;
                c.width = c.width.max(after.1);
                let (on_create, on_match) = (c.sets(a)?, c.sets(b)?);
                c.op(
                    "Merge",
                    p.nodes.iter().flat_map(|n| n.labels.first().cloned()).collect::<Vec<_>>().join(", "),
                    OpKind::Merge { find, make, on_create, on_match },
                )
            }
            Clause::Set(s) => {
                let s = c.sets(s)?;
                c.op("Set", format!("{} assignments", s.len()), OpKind::Set(s))
            }
            Clause::Delete(d, es) => {
                let es = es.iter().map(|e| c.plain(e, "DELETE")).collect::<Res<Vec<_>>>()?;
                c.op(if *d { "DetachDelete" } else { "Delete" }, String::new(), OpKind::Delete(*d, es))
            }
        };
        stages.push(Stage { width: c.width, ops: std::mem::take(&mut ops), sink, filter: None, filter_width: 0 });
    }
    Ok(Plan { stages, columns, descs: c.descs })
}
