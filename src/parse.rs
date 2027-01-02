//! Lexer and recursive-descent parser for the Cypher subset in docs/QUERY.md.
use crate::graph::{Dir, Kind};
use crate::plan::Op;
use crate::value::Value;
use crate::Res;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Bin {
    Or,
    Xor,
    And,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    In,
    Starts,
    Ends,
    Contains,
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Pow,
}

#[derive(Clone, Debug)]
pub enum Ex {
    Lit(Value),
    Param(String),
    Var(String),
    Slot(usize),
    Local(usize),
    Agg(usize),
    Prop(Box<Ex>, String),
    Not(Box<Ex>),
    Neg(Box<Ex>),
    IsNull(Box<Ex>, bool),
    Bin(Bin, Box<Ex>, Box<Ex>),
    Func(String, bool, Vec<Ex>),
    CountStar,
    List(Vec<Ex>),
    Map(Vec<(String, Ex)>),
    Index(Box<Ex>, Box<Ex>),
    Slice(Box<Ex>, Option<Box<Ex>>, Option<Box<Ex>>),
    Case(Option<Box<Ex>>, Vec<(Ex, Ex)>, Option<Box<Ex>>),
    /// variable, list, filter, mapping
    Comp(String, Box<Ex>, Option<Box<Ex>>, Option<Box<Ex>>),
    /// any, all, none, single
    Quant(String, String, Box<Ex>, Box<Ex>),
    Labels(Box<Ex>, Vec<String>),
    LabelIds(Box<Ex>, Vec<Option<u32>>),
    Exists(Vec<Pattern>, Option<Box<Ex>>),
    Sub(Arc<Vec<Op>>),
    /// relationship slots of one MATCH that must not share an edge
    Distinct(usize, usize),
}

#[derive(Clone, Debug, Default)]
pub struct NodePat {
    pub var: Option<String>,
    pub labels: Vec<String>,
    pub props: Option<Ex>,
}
#[derive(Clone, Debug)]
pub struct RelPat {
    pub var: Option<String>,
    pub types: Vec<String>,
    pub props: Option<Ex>,
    pub dir: Dir,
    pub range: Option<(u32, u32)>,
}
#[derive(Clone, Debug)]
pub struct Pattern {
    pub var: Option<String>,
    pub shortest: bool,
    pub nodes: Vec<NodePat>,
    pub rels: Vec<RelPat>,
}
#[derive(Clone, Debug, Default)]
pub struct Proj {
    pub star: bool,
    pub distinct: bool,
    pub items: Vec<(Ex, String)>,
    pub order: Vec<(Ex, bool)>,
    pub skip: Option<Ex>,
    pub limit: Option<Ex>,
    pub filter: Option<Ex>,
}
#[derive(Clone, Debug)]
pub enum SetItem {
    Prop(Ex, String, Ex),
    /// true: merge into the existing properties (+=)
    All(String, Ex, bool),
    Labels(String, Vec<String>),
    Unlabel(String, Vec<String>),
}
#[derive(Clone, Debug)]
pub enum Clause {
    Match { optional: bool, pats: Vec<Pattern>, filter: Option<Ex> },
    Unwind(Ex, String),
    Call { name: String, args: Vec<Ex>, yields: Vec<(String, String)>, filter: Option<Ex> },
    With(Proj),
    Return(Proj),
    Create(Vec<Pattern>),
    Merge(Pattern, Vec<SetItem>, Vec<SetItem>),
    Set(Vec<SetItem>),
    Delete(bool, Vec<Ex>),
}
#[derive(Clone, Debug)]
pub enum Stmt {
    /// UNION branches; the flag is UNION ALL
    Query(Vec<Vec<Clause>>, bool),
    CreateIndex {
        label: String,
        prop: String,
        kind: Kind,
        lax: bool,
    },
    DropIndex {
        label: String,
        prop: String,
        kind: Kind,
    },
    ShowIndexes,
}
#[derive(Clone, Debug)]
pub struct Parsed {
    pub explain: bool,
    pub stmt: Stmt,
}
impl Parsed {
    pub fn writes(&self) -> bool {
        match &self.stmt {
            Stmt::Query(b, _) => b
                .iter()
                .flatten()
                .any(|c| matches!(c, Clause::Create(_) | Clause::Merge(..) | Clause::Set(_) | Clause::Delete(..))),
            Stmt::ShowIndexes => false,
            _ => true,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum T {
    Id(String, bool), // quoted?
    Str(String),
    Int(i64),
    Float(f64),
    Param(String),
    S(&'static str),
    End,
}

const SYMS: [&str; 31] = [
    "<=", ">=", "<>", "!=", "=~", "+=", "..", "->", "<-", "(", ")", "[", "]", "{", "}", ",", ":", ".", ";", "|", "=",
    "<", ">", "+", "-", "*", "/", "%", "^", "$", "&",
];

fn lex(q: &str) -> Res<Vec<(T, usize)>> {
    let b = q.as_bytes();
    let (mut i, mut out) = (0, vec![]);
    while i < b.len() {
        let (c, at) = (b[i], i);
        if c.is_ascii_whitespace() {
            i += 1;
        } else if q[i..].starts_with("//") {
            while i < b.len() && b[i] != b'\n' {
                i += 1
            }
        } else if q[i..].starts_with("/*") {
            i = q[i..].find("*/").map(|e| i + e + 2).ok_or("unclosed comment")?;
        } else if c.is_ascii_digit() || (c == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit)) {
            let mut float = false;
            while i < b.len() {
                match b[i] {
                    b'0'..=b'9' => {}
                    b'.' if !float && b.get(i + 1).is_some_and(u8::is_ascii_digit) => float = true,
                    b'e' | b'E'
                        if b.get(i + 1).is_some_and(|n| {
                            n.is_ascii_digit()
                                || ((*n == b'-' || *n == b'+') && b.get(i + 2).is_some_and(u8::is_ascii_digit))
                        }) =>
                    {
                        float = true;
                        i += 1
                    }
                    _ => break,
                }
                i += 1;
            }
            let s = &q[at..i];
            out.push((
                if float {
                    T::Float(s.parse().map_err(|_| format!("bad number {s}"))?)
                } else {
                    T::Int(s.parse().map_err(|_| format!("integer {s} is out of range"))?)
                },
                at,
            ));
        } else if c == b'\'' || c == b'"' || c == b'`' {
            let mut s = String::new();
            let mut it = q[i + 1..].char_indices();
            loop {
                let Some((o, ch)) = it.next() else { return Err(at_err(q, at, "unclosed quote").into()) };
                if ch == c as char {
                    i += o + 2;
                    break;
                }
                if ch == '\\' && c != b'`' {
                    match it.next().map(|x| x.1) {
                        Some('n') => s.push('\n'),
                        Some('t') => s.push('\t'),
                        Some('r') => s.push('\r'),
                        Some('u') => {
                            let h: String = (0..4).filter_map(|_| it.next().map(|x| x.1)).collect();
                            s.push(u32::from_str_radix(&h, 16).ok().and_then(char::from_u32).ok_or("bad \\u escape")?)
                        }
                        Some(x) => s.push(x),
                        None => {}
                    }
                } else {
                    s.push(ch)
                }
            }
            out.push((if c == b'`' { T::Id(s, true) } else { T::Str(s) }, at));
        } else if c == b'$' || c == b'_' || q[i..].chars().next().unwrap().is_alphabetic() {
            i += (c == b'$') as usize;
            let s = i;
            for ch in q[i..].chars() {
                if !(ch.is_alphanumeric() || ch == '_') {
                    break;
                }
                i += ch.len_utf8();
            }
            let w = q[s..i].to_string();
            if w.is_empty() {
                return Err(at_err(q, at, "expected a parameter name").into());
            }
            out.push((if c == b'$' { T::Param(w) } else { T::Id(w, false) }, at));
        } else {
            let s =
                SYMS.iter().find(|s| q[i..].starts_with(**s)).ok_or_else(|| at_err(q, at, "unexpected character"))?;
            i += s.len();
            out.push((T::S(s), at));
        }
    }
    out.push((T::End, q.len()));
    Ok(out)
}

fn at_err(q: &str, at: usize, m: &str) -> String {
    let line = q[..at].matches('\n').count() + 1;
    let col = q[..at].rsplit('\n').next().unwrap_or("").chars().count() + 1;
    let near: String = q[at..].chars().take(20).collect();
    format!("{m} at line {line}, column {col}, near \"{}\"", if near.is_empty() { "end of query" } else { &near })
}

struct P<'a> {
    /// parsing gives up when this reaches 0
    steps: usize,
    q: &'a str,
    t: Vec<(T, usize)>,
    i: usize,
    depth: usize,
}

pub fn parse(q: &str) -> Res<Parsed> {
    if q.len() > 1 << 20 {
        return Err("the query text is over 1 MiB: pass data as parameters".into());
    }
    let t = lex(q)?;
    let mut p = P { q, steps: t.len() * 20 + 1000, t, i: 0, depth: 0 };
    let explain = p.kw("EXPLAIN");
    let _ = p.kw("PROFILE"); // every query is profiled
    let stmt = p.stmt()?;
    p.sym(";");
    if p.t[p.i].0 != T::End {
        return p.err("unexpected input");
    }
    Ok(Parsed { explain, stmt })
}

const CLAUSES: [&str; 15] = [
    "MATCH", "OPTIONAL", "UNWIND", "CALL", "WITH", "RETURN", "CREATE", "MERGE", "SET", "REMOVE", "DELETE", "DETACH",
    "UNION", "WHERE", "ON",
];

impl P<'_> {
    fn err<X>(&self, m: &str) -> Res<X> {
        Err(at_err(self.q, self.t[self.i].1, m).into())
    }
    fn is_kw(&self, off: usize, k: &str) -> bool {
        matches!(self.t.get(self.i + off), Some((T::Id(s, false), _)) if s.eq_ignore_ascii_case(k))
    }
    fn kw(&mut self, k: &str) -> bool {
        let y = self.is_kw(0, k);
        self.i += y as usize;
        y
    }
    fn need(&mut self, k: &str) -> Res<()> {
        if self.kw(k) {
            Ok(())
        } else {
            self.err(&format!("expected {k}"))
        }
    }
    fn is(&self, off: usize, s: &str) -> bool {
        matches!(self.t.get(self.i + off), Some((T::S(x), _)) if *x == s)
    }
    fn sym(&mut self, s: &str) -> bool {
        let y = self.is(0, s);
        self.i += y as usize;
        y
    }
    fn want(&mut self, s: &str) -> Res<()> {
        if self.sym(s) {
            Ok(())
        } else {
            self.err(&format!("expected {s}"))
        }
    }
    fn name(&mut self) -> Res<String> {
        if let T::Id(s, _) = &self.t[self.i].0 {
            let s = s.clone();
            self.i += 1;
            return Ok(s);
        }
        self.err("expected a name")
    }

    fn stmt(&mut self) -> Res<Stmt> {
        if self.kw("SHOW") {
            self.need("INDEXES")?;
            return Ok(Stmt::ShowIndexes);
        }
        let drop = self.is_kw(0, "DROP");
        if drop || (self.is_kw(0, "CREATE") && !self.is(1, "(") && !self.is(2, "=")) {
            self.i += 1;
            let mut kind = Kind::Range { unique: false };
            if self.kw("UNIQUE") {
                kind = Kind::Range { unique: true }
            } else if self.kw("VECTOR") {
                kind = Kind::Vector { dim: 0 }
            } else if self.kw("FULLTEXT") || self.kw("TEXT") {
                kind = Kind::Text
            }
            self.need("INDEX")?;
            let lax = self.kw("IF") && {
                self.need("NOT")?;
                self.need("EXISTS")?;
                true
            };
            // FOR (n:Label) ON (n.prop)  |  ON :Label(prop)
            let (label, prop);
            if self.kw("FOR") {
                self.want("(")?;
                self.name()?;
                self.want(":")?;
                label = self.name()?;
                self.want(")")?;
                self.need("ON")?;
                self.want("(")?;
                self.name()?;
                self.want(".")?;
                prop = self.name()?;
            } else {
                self.need("ON")?;
                self.want(":")?;
                label = self.name()?;
                self.want("(")?;
                prop = self.name()?;
            }
            self.want(")")?;
            if drop {
                return Ok(Stmt::DropIndex { label, prop, kind });
            }
            if let Kind::Vector { dim } = &mut kind {
                self.need("DIM")?;
                match self.t[self.i].0 {
                    T::Int(n @ 1..=8192) => *dim = n as usize,
                    _ => return self.err("expected a dimension from 1 to 8192"),
                }
                self.i += 1;
            }
            return Ok(Stmt::CreateIndex { label, prop, kind, lax });
        }
        let (mut branches, mut all) = (vec![self.clauses()?], None);
        while self.kw("UNION") {
            let a = self.kw("ALL");
            if all.is_some_and(|x| x != a) {
                return self.err("can't mix UNION and UNION ALL");
            }
            all = Some(a);
            branches.push(self.clauses()?);
        }
        Ok(Stmt::Query(branches, all.unwrap_or(true)))
    }

    fn clauses(&mut self) -> Res<Vec<Clause>> {
        let mut v = vec![];
        loop {
            let c = if self.is_kw(0, "MATCH") || self.is_kw(0, "OPTIONAL") {
                let optional = self.kw("OPTIONAL");
                self.need("MATCH")?;
                Clause::Match { optional, pats: self.patterns()?, filter: self.filter()? }
            } else if self.kw("UNWIND") {
                let e = self.expr()?;
                self.need("AS")?;
                Clause::Unwind(e, self.name()?)
            } else if self.kw("CALL") {
                let mut name = self.name()?;
                while self.sym(".") {
                    name = format!("{name}.{}", self.name()?);
                }
                self.want("(")?;
                let args = self.list(")")?;
                let mut yields = vec![];
                if self.kw("YIELD") {
                    loop {
                        let n = self.name()?;
                        let a = if self.kw("AS") { self.name()? } else { n.clone() };
                        yields.push((n, a));
                        if !self.sym(",") {
                            break;
                        }
                    }
                }
                Clause::Call { name: name.to_lowercase(), args, yields, filter: self.filter()? }
            } else if self.kw("WITH") {
                let mut p = self.proj()?;
                p.filter = self.filter()?;
                Clause::With(p)
            } else if self.kw("RETURN") {
                v.push(Clause::Return(self.proj()?));
                return Ok(v);
            } else if self.kw("CREATE") {
                Clause::Create(self.patterns()?)
            } else if self.kw("MERGE") {
                let p = self.pattern()?;
                let (mut c, mut m) = (vec![], vec![]);
                while self.kw("ON") {
                    let create = self.kw("CREATE");
                    if !create {
                        self.need("MATCH")?;
                    }
                    self.need("SET")?;
                    let s = self.set_items()?;
                    if create { &mut c } else { &mut m }.extend(s);
                }
                Clause::Merge(p, c, m)
            } else if self.kw("SET") {
                Clause::Set(self.set_items()?)
            } else if self.kw("REMOVE") {
                let mut s = vec![];
                loop {
                    let n = self.name()?;
                    if self.is(0, ":") {
                        s.push(SetItem::Unlabel(n, self.labels()?));
                    } else {
                        self.want(".")?;
                        s.push(SetItem::Prop(Ex::Var(n), self.name()?, Ex::Lit(Value::Null)));
                    }
                    if !self.sym(",") {
                        break;
                    }
                }
                Clause::Set(s)
            } else if self.is_kw(0, "DELETE") || self.is_kw(0, "DETACH") {
                let d = self.kw("DETACH");
                self.need("DELETE")?;
                let mut e = vec![self.expr()?];
                while self.sym(",") {
                    e.push(self.expr()?);
                }
                Clause::Delete(d, e)
            } else {
                break;
            };
            v.push(c);
        }
        match v.last() {
            None => self.err("expected a clause such as MATCH, CREATE or RETURN"),
            Some(Clause::Match { .. } | Clause::Unwind(..) | Clause::With(_)) => {
                self.err("the query must end with RETURN or a write")
            }
            Some(Clause::Call { .. }) if v.len() > 1 => self.err("the query must end with RETURN or a write"),
            _ => Ok(v),
        }
    }

    fn filter(&mut self) -> Res<Option<Ex>> {
        Ok(if self.kw("WHERE") { Some(self.expr()?) } else { None })
    }

    fn set_items(&mut self) -> Res<Vec<SetItem>> {
        let mut v = vec![];
        loop {
            let n = self.name()?;
            if self.is(0, ":") {
                v.push(SetItem::Labels(n, self.labels()?));
            } else if self.sym("=") {
                v.push(SetItem::All(n, self.expr()?, false));
            } else if self.sym("+=") {
                v.push(SetItem::All(n, self.expr()?, true));
            } else {
                self.want(".")?;
                let p = self.name()?;
                self.want("=")?;
                v.push(SetItem::Prop(Ex::Var(n), p, self.expr()?));
            }
            if !self.sym(",") {
                return Ok(v);
            }
        }
    }

    fn proj(&mut self) -> Res<Proj> {
        let mut p = Proj { distinct: self.kw("DISTINCT"), ..Default::default() };
        if self.sym("*") {
            p.star = true;
        } else {
            loop {
                let a = self.t[self.i].1;
                let e = self.expr()?;
                let text = self.q[a..self.t[self.i].1].trim().to_string();
                let n = if self.kw("AS") { self.name()? } else { text };
                p.items.push((e, n));
                if !self.sym(",") {
                    break;
                }
            }
        }
        if self.kw("ORDER") {
            self.need("BY")?;
            loop {
                let e = self.expr()?;
                let d = self.kw("DESC") || self.kw("DESCENDING");
                if !d {
                    let _ = self.kw("ASC") || self.kw("ASCENDING");
                }
                p.order.push((e, d));
                if !self.sym(",") {
                    break;
                }
            }
        }
        if self.kw("SKIP") {
            p.skip = Some(self.expr()?);
        }
        if self.kw("LIMIT") {
            p.limit = Some(self.expr()?);
        }
        Ok(p)
    }

    fn patterns(&mut self) -> Res<Vec<Pattern>> {
        let mut v = vec![self.pattern()?];
        while self.sym(",") {
            v.push(self.pattern()?);
        }
        Ok(v)
    }

    fn pattern(&mut self) -> Res<Pattern> {
        let var = if self.is(1, "=") {
            let n = self.name()?;
            self.i += 1;
            Some(n)
        } else {
            None
        };
        if self.kw("shortestPath") {
            self.want("(")?;
            let mut p = self.chain()?;
            self.want(")")?;
            if p.rels.len() != 1 || p.rels[0].range.is_none() {
                return self.err("shortestPath needs one variable-length relationship, such as -[:KNOWS*..10]-");
            }
            if p.rels[0].range.is_some_and(|r| r.0 > 1) {
                return self.err("shortestPath can't have a minimum above 1");
            }
            p.shortest = true;
            p.var = var;
            return Ok(p);
        }
        let mut p = self.chain()?;
        p.var = var;
        Ok(p)
    }

    fn chain(&mut self) -> Res<Pattern> {
        let mut p = Pattern { var: None, shortest: false, nodes: vec![self.node()?], rels: vec![] };
        while self.is(0, "-") || self.is(0, "<-") {
            let left = self.sym("<-");
            if !left {
                self.want("-")?;
            }
            let mut r = RelPat { var: None, types: vec![], props: None, dir: Dir::Both, range: None };
            if self.sym("[") {
                if matches!(self.t[self.i].0, T::Id(..)) {
                    r.var = Some(self.name()?);
                }
                if self.sym(":") {
                    r.types.push(self.name()?);
                    while self.sym("|") {
                        self.sym(":");
                        r.types.push(self.name()?);
                    }
                }
                if self.sym("*") {
                    let mut int = || match self.t[self.i].0 {
                        T::Int(n) => {
                            self.i += 1;
                            Some(n.clamp(0, u32::MAX as i64) as u32)
                        }
                        _ => None,
                    };
                    let a = int();
                    r.range = Some(if self.sym("..") {
                        let b = if let T::Int(n) = self.t[self.i].0 {
                            self.i += 1;
                            n.clamp(0, u32::MAX as i64) as u32
                        } else {
                            u32::MAX
                        };
                        (a.unwrap_or(1), b)
                    } else {
                        a.map_or((1, u32::MAX), |n| (n, n))
                    });
                }
                if self.is(0, "{") || matches!(self.t[self.i].0, T::Param(_)) {
                    r.props = Some(self.atom()?);
                }
                self.want("]")?;
            }
            let right = self.sym("->");
            if !right {
                self.want("-")?;
            }
            r.dir = match (left, right) {
                (true, false) => Dir::In,
                (false, true) => Dir::Out,
                _ => Dir::Both,
            };
            p.rels.push(r);
            p.nodes.push(self.node()?);
            if p.rels.len() > 64 {
                return self.err("a pattern can have at most 64 relationships");
            }
        }
        Ok(p)
    }

    fn node(&mut self) -> Res<NodePat> {
        self.want("(")?;
        let mut n = NodePat::default();
        if matches!(self.t[self.i].0, T::Id(..)) {
            n.var = Some(self.name()?);
        }
        if self.is(0, ":") {
            n.labels = self.labels()?;
        }
        if self.is(0, "{") || matches!(self.t[self.i].0, T::Param(_)) {
            n.props = Some(self.atom()?);
        }
        self.want(")")?;
        Ok(n)
    }

    fn labels(&mut self) -> Res<Vec<String>> {
        let mut v = vec![];
        while self.sym(":") {
            v.push(self.name()?);
        }
        Ok(v)
    }

    fn list(&mut self, end: &str) -> Res<Vec<Ex>> {
        let mut v = vec![];
        if self.sym(end) {
            return Ok(v);
        }
        loop {
            v.push(self.expr()?);
            if !self.sym(",") {
                self.want(end)?;
                return Ok(v);
            }
        }
    }

    fn expr(&mut self) -> Res<Ex> {
        self.bin(0)
    }

    fn deeper<X>(&mut self, f: impl FnOnce(&mut Self) -> Res<X>) -> Res<X> {
        if self.depth >= 100 {
            return self.err("the expression is nested too deeply");
        }
        self.depth += 1;
        let r = f(self);
        self.depth -= 1;
        r
    }

    fn op(&self) -> Option<(Bin, u8, usize)> {
        use Bin::*;
        Some(match &self.t[self.i].0 {
            T::Id(..) => {
                for (k, b, p) in
                    [("OR", Or, 1), ("XOR", Xor, 2), ("AND", And, 3), ("IN", In, 5), ("CONTAINS", Contains, 5)]
                {
                    if self.is_kw(0, k) {
                        return Some((b, p, 1));
                    }
                }
                if self.is_kw(1, "WITH") && self.is_kw(0, "STARTS") {
                    return Some((Starts, 5, 2));
                }
                if self.is_kw(1, "WITH") && self.is_kw(0, "ENDS") {
                    return Some((Ends, 5, 2));
                }
                return None;
            }
            T::S(s) => {
                let (b, p) = match *s {
                    "=" => (Eq, 5),
                    "<>" | "!=" => (Ne, 5),
                    "<" => (Lt, 5),
                    "<=" => (Le, 5),
                    ">" => (Gt, 5),
                    ">=" => (Ge, 5),
                    "+" => (Add, 6),
                    "-" => (Sub, 6),
                    "*" => (Mul, 7),
                    "/" => (Div, 7),
                    "%" => (Mod, 7),
                    "^" => (Pow, 8),
                    _ => return None,
                };
                (b, p, 1)
            }
            _ => return None,
        })
    }

    fn bin(&mut self, min: u8) -> Res<Ex> {
        self.deeper(|s| {
            let mut l = if s.kw("NOT") { Ex::Not(Box::new(s.bin(4)?)) } else { s.unary()? };
            let mut chain = 0;
            let mut last: Option<Ex> = None; // right side of the comparison just parsed
            loop {
                if min <= 5 && s.is_kw(0, "IS") {
                    s.i += 1;
                    let not = s.kw("NOT");
                    s.need("NULL")?;
                    l = Ex::IsNull(Box::new(l), !not);
                    continue;
                }
                let Some((op, p, n)) = s.op() else { return Ok(l) };
                if p < min.max(1) {
                    return Ok(l);
                }
                chain += 1;
                if chain > 1000 {
                    return s.err("the expression is too long: pass a list parameter and use IN");
                }
                s.i += n;
                let r = s.bin(p + 1)?;
                // a < b < c means a < b AND b < c
                let next = cmp_op(op).then(|| r.clone());
                l = match last.take().filter(|_| cmp_op(op)) {
                    Some(b) => Ex::Bin(Bin::And, Box::new(l), Box::new(Ex::Bin(op, Box::new(b), Box::new(r)))),
                    None => Ex::Bin(op, Box::new(l), Box::new(r)),
                };
                last = next;
            }
        })
    }

    fn unary(&mut self) -> Res<Ex> {
        if self.sym("-") {
            return Ok(match self.deeper(|s| s.unary())? {
                Ex::Lit(Value::Int(i)) => Ex::Lit(Value::Int(-i)),
                Ex::Lit(Value::Float(f)) => Ex::Lit(Value::Float(-f)),
                e => Ex::Neg(Box::new(e)),
            });
        }
        let _ = self.sym("+");
        let mut e = self.atom()?;
        let mut n = 0;
        loop {
            n += 1;
            if n > 100 {
                return self.err("the expression is nested too deeply");
            }
            if self.sym(".") {
                e = Ex::Prop(Box::new(e), self.name()?);
            } else if self.sym("[") {
                let a = if self.is(0, "..") { None } else { Some(Box::new(self.expr()?)) };
                e = if self.sym("..") {
                    let b = if self.is(0, "]") { None } else { Some(Box::new(self.expr()?)) };
                    Ex::Slice(Box::new(e), a, b)
                } else {
                    Ex::Index(Box::new(e), a.unwrap())
                };
                self.want("]")?;
            } else if self.is(0, ":") && matches!(e, Ex::Var(_)) {
                e = Ex::Labels(Box::new(e), self.labels()?);
            } else {
                return Ok(e);
            }
        }
    }

    fn atom(&mut self) -> Res<Ex> {
        // "(" is tried as a pattern and then as an expression, which doubles the work per nested level
        self.steps = self.steps.saturating_sub(1);
        if self.steps == 0 {
            return self.err("the expression is too tangled to parse: split it up");
        }
        let (t, _) = self.t[self.i].clone();
        match t {
            T::Str(s) => {
                self.i += 1;
                Ok(Ex::Lit(Value::str(&s)))
            }
            T::Int(n) => {
                self.i += 1;
                Ok(Ex::Lit(Value::Int(n)))
            }
            T::Float(n) => {
                self.i += 1;
                Ok(Ex::Lit(Value::Float(n)))
            }
            T::Param(n) => {
                self.i += 1;
                Ok(Ex::Param(n))
            }
            T::S("(") => {
                // `(a)-[..]->(b)` is an existence test; anything else is a parenthesised expression.
                let at = self.i;
                if let Ok(p) = self.chain() {
                    if !p.rels.is_empty() {
                        return Ok(Ex::Exists(vec![p], None));
                    }
                }
                self.i = at + 1;
                let e = self.expr()?;
                self.want(")")?;
                Ok(e)
            }
            T::S("[") => {
                self.i += 1;
                if matches!(self.t[self.i].0, T::Id(..)) && self.is_kw(1, "IN") {
                    let v = self.name()?;
                    self.i += 1;
                    let l = self.expr()?;
                    if self.sym(",") {
                        // a plain list whose first element happens to be an IN test
                        let mut v = vec![Ex::Bin(Bin::In, Box::new(Ex::Var(v)), Box::new(l))];
                        v.extend(self.list("]")?);
                        return Ok(Ex::List(v));
                    }
                    {
                        let f = self.filter()?.map(Box::new);
                        let m = if self.sym("|") { Some(Box::new(self.expr()?)) } else { None };
                        self.want("]")?;
                        return Ok(Ex::Comp(v, Box::new(l), f, m));
                    }
                }
                Ok(Ex::List(self.list("]")?))
            }
            T::S("{") => {
                self.i += 1;
                let mut v = vec![];
                if !self.sym("}") {
                    loop {
                        let k = if let T::Str(s) = &self.t[self.i].0 {
                            let s = s.clone();
                            self.i += 1;
                            s
                        } else {
                            self.name()?
                        };
                        self.want(":")?;
                        v.push((k, self.expr()?));
                        if !self.sym(",") {
                            self.want("}")?;
                            break;
                        }
                    }
                }
                Ok(Ex::Map(v))
            }
            T::Id(n, quoted) => {
                let low = n.to_lowercase();
                if !quoted {
                    match low.as_str() {
                        "true" | "false" if !self.is(1, "(") => {
                            self.i += 1;
                            return Ok(Ex::Lit(Value::Bool(low == "true")));
                        }
                        "null" => {
                            self.i += 1;
                            return Ok(Ex::Lit(Value::Null));
                        }
                        "case" => return self.case(),
                        "exists" if self.is(1, "{") => {
                            self.i += 2;
                            let _ = self.kw("MATCH");
                            let p = self.patterns()?;
                            let f = self.filter()?.map(Box::new);
                            self.want("}")?;
                            return Ok(Ex::Exists(p, f));
                        }
                        "any" | "all" | "none" | "single" if self.is(1, "(") => {
                            self.i += 2;
                            let v = self.name()?;
                            self.need("IN")?;
                            let l = self.expr()?;
                            self.need("WHERE")?;
                            let c = self.expr()?;
                            self.want(")")?;
                            return Ok(Ex::Quant(low, v, Box::new(l), Box::new(c)));
                        }
                        _ => {}
                    }
                }
                if self.is(1, "(") {
                    self.i += 2;
                    if low == "count" && self.sym("*") {
                        self.want(")")?;
                        return Ok(Ex::CountStar);
                    }
                    let d = self.kw("DISTINCT");
                    return Ok(Ex::Func(low, d, self.list(")")?));
                }
                if !quoted && CLAUSES.iter().any(|c| c.eq_ignore_ascii_case(&n)) {
                    return self.err("expected an expression");
                }
                self.i += 1;
                Ok(Ex::Var(n))
            }
            _ => self.err("expected an expression"),
        }
    }

    fn case(&mut self) -> Res<Ex> {
        self.i += 1;
        let subj = if self.is_kw(0, "WHEN") { None } else { Some(Box::new(self.expr()?)) };
        let mut w = vec![];
        while self.kw("WHEN") {
            let c = self.expr()?;
            self.need("THEN")?;
            w.push((c, self.expr()?));
        }
        let e = if self.kw("ELSE") { Some(Box::new(self.expr()?)) } else { None };
        self.need("END")?;
        if w.is_empty() {
            return self.err("CASE needs at least one WHEN");
        }
        Ok(Ex::Case(subj, w, e))
    }
}

fn cmp_op(b: Bin) -> bool {
    matches!(b, Bin::Eq | Bin::Ne | Bin::Lt | Bin::Le | Bin::Gt | Bin::Ge)
}
