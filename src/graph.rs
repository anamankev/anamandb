//! Nodes, edges and their indexes as rows in `kv`. Every mutation goes through `Writer`, which
//! keeps both edge directions, label rows, counts and all indexes in step inside one transaction.
use crate::kv::{self, Kv};
use crate::search;
use crate::value::*;
use crate::{Error, Res};
use serde_json::{json, Value as J};
use std::collections::{BTreeMap, HashMap};

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Range { unique: bool },
    Vector { dim: usize },
    Text,
}

#[derive(Clone, Debug)]
pub struct Index {
    pub id: u32,
    pub label: u32,
    pub prop: String,
    pub kind: Kind,
    /// made by the tuner, and nobody has asked for it since
    pub auto: bool,
}

/// Names, index definitions and counts. Stored in the same transaction as the data it describes.
#[derive(Clone, Debug, Default)]
pub struct Cat {
    pub version: u64,
    pub schema: u64,
    pub next_node: u64,
    pub next_edge: u64,
    pub next_index: u32,
    pub labels: Vec<String>,
    pub types: Vec<String>,
    pub label_n: Vec<u64>,
    pub type_n: Vec<u64>,
    pub nodes: u64,
    pub edges: u64,
    pub indexes: Vec<Index>,
}

impl Cat {
    pub fn load(kv: &Kv) -> Res<Cat> {
        let Some(g) = kv.get(kv::META, b"cat")? else { return Ok(Cat::default()) };
        let j: J = serde_json::from_slice(g.value()).map_err(|e| Error::storage(format!("catalog: {e}")))?;
        let u = |k: &str| j[k].as_u64().unwrap_or(0);
        let s = |k: &str| {
            j[k].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
        };
        let n = |k: &str| j[k].as_array().map(|a| a.iter().filter_map(J::as_u64).collect()).unwrap_or_default();
        Ok(Cat {
            version: u("version"),
            schema: u("schema"),
            next_node: u("next_node"),
            next_edge: u("next_edge"),
            next_index: u("next_index") as u32,
            labels: s("labels"),
            types: s("types"),
            label_n: n("label_n"),
            type_n: n("type_n"),
            nodes: u("nodes"),
            edges: u("edges"),
            indexes: j["indexes"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|i| Index {
                    id: i["id"].as_u64().unwrap_or(0) as u32,
                    label: i["label"].as_u64().unwrap_or(0) as u32,
                    prop: i["prop"].as_str().unwrap_or("").into(),
                    kind: match i["kind"].as_str() {
                        Some("vector") => Kind::Vector { dim: i["dim"].as_u64().unwrap_or(0) as usize },
                        Some("text") => Kind::Text,
                        k => Kind::Range { unique: k == Some("unique") },
                    },
                    auto: i["auto"] == true,
                })
                .collect(),
        })
    }
    pub fn save(&self, kv: &mut Kv) -> Res<()> {
        let ix: Vec<J> = self
            .indexes
            .iter()
            .map(|i| {
                let (k, d) = match i.kind {
                    Kind::Vector { dim } => ("vector", dim),
                    Kind::Text => ("text", 0),
                    Kind::Range { unique } => (if unique { "unique" } else { "range" }, 0),
                };
                json!({"id": i.id, "label": i.label, "prop": i.prop, "kind": k, "dim": d, "auto": i.auto})
            })
            .collect();
        let j = json!({"version": self.version, "schema": self.schema, "next_node": self.next_node, "next_edge": self.next_edge,
            "next_index": self.next_index, "labels": self.labels, "types": self.types, "label_n": self.label_n,
            "type_n": self.type_n, "nodes": self.nodes, "edges": self.edges, "indexes": ix});
        kv.put(kv::META, b"cat", j.to_string().as_bytes())?;
        kv.put(kv::META, b"ver", &self.version.to_le_bytes())
    }
    pub fn label(&self, n: &str) -> Option<u32> {
        self.labels.iter().position(|x| x == n).map(|i| i as u32)
    }
    pub fn typ(&self, n: &str) -> Option<u32> {
        self.types.iter().position(|x| x == n).map(|i| i as u32)
    }
    pub fn index(&self, label: u32, prop: &str, f: impl Fn(&Kind) -> bool) -> Option<&Index> {
        self.indexes.iter().find(|i| i.label == label && i.prop == prop && f(&i.kind))
    }
}

// ---- keys ----

pub fn k2(a: u32, b: u64) -> [u8; 12] {
    let mut k = [0; 12];
    k[..4].copy_from_slice(&a.to_be_bytes());
    k[4..].copy_from_slice(&b.to_be_bytes());
    k
}
fn adj(a: u64, t: u32, b: u64, e: u64) -> [u8; 28] {
    let mut k = [0; 28];
    k[..8].copy_from_slice(&a.to_be_bytes());
    k[8..12].copy_from_slice(&t.to_be_bytes());
    k[12..20].copy_from_slice(&b.to_be_bytes());
    k[20..].copy_from_slice(&e.to_be_bytes());
    k
}
pub fn be64(b: &[u8]) -> u64 {
    u64::from_be_bytes(b.try_into().unwrap())
}
pub fn tail(k: &[u8]) -> u64 {
    be64(&k[k.len() - 8..])
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Dir {
    Out,
    In,
    Both,
}

#[derive(Clone, Debug, Default)]
pub struct Node {
    pub labels: Vec<u32>,
    pub props: Props,
}
#[derive(Clone, Debug)]
pub struct Edge {
    pub src: u64,
    pub dst: u64,
    pub typ: u32,
    pub props: Props,
}

fn enc_node(n: &Node) -> Res<Vec<u8>> {
    let mut o = vec![];
    put_len(&mut o, n.labels.len());
    n.labels.iter().for_each(|l| put_len(&mut o, *l as usize));
    enc_props(&n.props, &mut o)?;
    Ok(o)
}

// ---- reads ----

pub fn node(kv: &Kv, id: u64) -> Res<Option<Node>> {
    Ok(kv.get(kv::NODES, &id.to_be_bytes())?.map(|g| {
        let (b, mut p) = (g.value(), 0);
        let labels = (0..get_len(b, &mut p)).map(|_| get_len(b, &mut p) as u32).collect();
        Node { labels, props: dec_props(b, &mut p) }
    }))
}

pub fn node_prop(kv: &Kv, id: u64, key: &str) -> Res<Value> {
    Ok(kv.get(kv::NODES, &id.to_be_bytes())?.map_or(Value::Null, |g| {
        let (b, mut p) = (g.value(), 0);
        for _ in 0..get_len(b, &mut p) {
            get_len(b, &mut p);
        }
        find_prop(b, p, key)
    }))
}

/// (source, destination, type)
pub fn edge_ends(kv: &Kv, id: u64) -> Res<Option<(u64, u64, u32)>> {
    Ok(kv.get(kv::EDGES, &id.to_be_bytes())?.map(|g| {
        let b = g.value();
        (be64(&b[..8]), be64(&b[8..16]), u32::from_be_bytes(b[16..20].try_into().unwrap()))
    }))
}
pub fn edge_prop(kv: &Kv, id: u64, key: &str) -> Res<Value> {
    Ok(kv.get(kv::EDGES, &id.to_be_bytes())?.map_or(Value::Null, |g| find_prop(g.value(), 20, key)))
}
pub fn edge(kv: &Kv, id: u64) -> Res<Option<Edge>> {
    Ok(kv.get(kv::EDGES, &id.to_be_bytes())?.map(|g| {
        let b = g.value();
        Edge {
            src: be64(&b[..8]),
            dst: be64(&b[8..16]),
            typ: u32::from_be_bytes(b[16..20].try_into().unwrap()),
            props: dec_props(b, &mut 20),
        }
    }))
}

/// Visit a node's edges as (other end, edge, type). A self-loop is reported once for `Both`.
/// `types` empty means every type. `to` restricts to one far node.
pub fn neighbours(
    kv: &Kv,
    n: u64,
    dir: Dir,
    types: &[u32],
    to: Option<u64>,
    f: &mut dyn FnMut(u64, u64, u32) -> Res<bool>,
) -> Res<()> {
    let mut go = true;
    for (t, d) in [(kv::OUT, Dir::Out), (kv::IN, Dir::In)] {
        if dir != Dir::Both && dir != d {
            continue;
        }
        let mut one = |p: &[u8]| {
            if !go {
                return Ok(());
            }
            kv.prefix(t, p, &mut |k, _| {
                let o = be64(&k[12..20]);
                if to.is_some_and(|x| x != o) || (dir == Dir::Both && d == Dir::In && o == n) {
                    return Ok(true);
                }
                go = f(o, be64(&k[20..28]), u32::from_be_bytes(k[8..12].try_into().unwrap()))?;
                Ok(go)
            })
        };
        if types.is_empty() {
            one(&n.to_be_bytes())?;
        }
        for ty in types {
            let k = adj(n, *ty, to.unwrap_or(0), 0);
            one(&k[..if to.is_some() { 20 } else { 12 }])?;
        }
    }
    Ok(())
}

pub fn as_vec(v: &Value) -> Option<Vec<f32>> {
    let Value::List(l) = v else { return None };
    l.iter().map(|x| x.num().map(|f| f as f32).filter(|f| f.is_finite())).collect()
}

// ---- writes ----

/// (index, node, new vector). Applied to the in-memory ANN graph after commit.
pub type VecChange = (u32, u64, Option<Vec<f32>>);

#[derive(Default, Clone, Debug)]
pub struct Counts {
    pub nodes_created: u64,
    pub nodes_deleted: u64,
    pub edges_created: u64,
    pub edges_deleted: u64,
    pub props_set: u64,
}

pub struct Writer<'a, 't> {
    pub kv: &'a mut Kv<'t>,
    pub cat: &'a mut Cat,
    pub vecs: &'a mut Vec<VecChange>,
    pub n: Counts,
}

fn token(names: &mut Vec<String>, counts: &mut Vec<u64>, n: &str) -> Res<u32> {
    if let Some(i) = names.iter().position(|x| x == n) {
        return Ok(i as u32);
    }
    if names.len() >= 10_000 {
        return Err("more than 10,000 distinct labels or relationship types".into());
    }
    names.push(n.into());
    counts.push(0);
    Ok(names.len() as u32 - 1)
}

impl Writer<'_, '_> {
    pub fn label(&mut self, n: &str) -> Res<u32> {
        token(&mut self.cat.labels, &mut self.cat.label_n, n)
    }

    fn put_node(&mut self, id: u64, old: Option<&Node>, new: Option<&Node>) -> Res<()> {
        let key = id.to_be_bytes();
        match new {
            Some(n) => self.kv.put(kv::NODES, &key, &enc_node(n)?)?,
            None => drop(self.kv.del(kv::NODES, &key)?),
        }
        let none = vec![];
        let (ol, nl) = (old.map_or(&none, |n| &n.labels), new.map_or(&none, |n| &n.labels));
        for l in ol.iter().filter(|l| !nl.contains(l)) {
            self.kv.del(kv::LABEL, &k2(*l, id))?;
            self.cat.label_n[*l as usize] -= 1;
        }
        for l in nl.iter().filter(|l| !ol.contains(l)) {
            self.kv.put(kv::LABEL, &k2(*l, id), &[])?;
            self.cat.label_n[*l as usize] += 1;
        }
        for i in 0..self.cat.indexes.len() {
            let ix = &self.cat.indexes[i];
            let pick = |n: Option<&Node>| {
                n.filter(|n| n.labels.contains(&ix.label)).and_then(|n| n.props.get(&ix.prop)).cloned()
            };
            let (a, b) = (pick(old), pick(new));
            if a.is_none() && b.is_none()
                || matches!((&a, &b), (Some(x), Some(y)) if x.kind() == y.kind() && x.equals(y) == Some(true))
            {
                continue;
            }
            let ix = ix.clone();
            if let Some(v) = a {
                self.index_del(&ix, id, &v)?;
            }
            if let Some(v) = b {
                self.index_add(&ix, id, &v)?;
            }
        }
        Ok(())
    }

    fn index_add(&mut self, ix: &Index, id: u64, v: &Value) -> Res<()> {
        match &ix.kind {
            Kind::Range { unique } => {
                let Some(k) = index_key(v) else { return Ok(()) };
                let mut key = ix.id.to_be_bytes().to_vec();
                key.extend(k);
                if *unique {
                    let mut taken = false;
                    self.kv.prefix(kv::IDX, &key, &mut |k, _| {
                        taken = tail(k) != id;
                        Ok(!taken)
                    })?;
                    if taken {
                        let l = &self.cat.labels[ix.label as usize];
                        return Err(Error::new("conflict", format!("a {l} with this {} already exists", ix.prop)));
                    }
                }
                key.extend(id.to_be_bytes());
                self.kv.put(kv::IDX, &key, &[])
            }
            Kind::Text => {
                let Some(s) = v.as_str() else { return Ok(()) };
                let (tf, len) = search::terms(s);
                for (t, n) in tf {
                    self.kv.put(kv::FT, &search::posting(ix.id, &t, id), &n.to_le_bytes())?;
                }
                self.kv.put(kv::FTDOC, &k2(ix.id, id), &len.to_le_bytes())?;
                self.ft_total(ix.id, 1, len as i64)
            }
            Kind::Vector { dim } => {
                let Some(x) = as_vec(v).filter(|x| x.len() == *dim) else {
                    return Err(format!(
                        "{}.{} has a vector index: the value must be a list of {dim} numbers",
                        self.cat.labels[ix.label as usize], ix.prop
                    )
                    .into());
                };
                let b: Vec<u8> = x.iter().flat_map(|f| f.to_le_bytes()).collect();
                self.kv.put(kv::VEC, &k2(ix.id, id), &b)?;
                self.vecs.push((ix.id, id, Some(x)));
                Ok(())
            }
        }
    }

    fn index_del(&mut self, ix: &Index, id: u64, v: &Value) -> Res<()> {
        match &ix.kind {
            Kind::Range { .. } => {
                if let Some(k) = index_key(v) {
                    let mut key = ix.id.to_be_bytes().to_vec();
                    key.extend(k);
                    key.extend(id.to_be_bytes());
                    self.kv.del(kv::IDX, &key)?;
                }
            }
            Kind::Text => {
                if let Some(s) = v.as_str() {
                    let (tf, len) = search::terms(s);
                    for t in tf.keys() {
                        self.kv.del(kv::FT, &search::posting(ix.id, t, id))?;
                    }
                    self.kv.del(kv::FTDOC, &k2(ix.id, id))?;
                    self.ft_total(ix.id, -1, -(len as i64))?;
                }
            }
            Kind::Vector { .. } => {
                self.kv.del(kv::VEC, &k2(ix.id, id))?;
                self.vecs.push((ix.id, id, None));
            }
        }
        Ok(())
    }

    fn ft_total(&mut self, ix: u32, d: i64, len: i64) -> Res<()> {
        let (a, b) = search::totals(self.kv, ix)?;
        let mut v = ((a as i64 + d) as u64).to_le_bytes().to_vec();
        v.extend(((b as i64 + len) as u64).to_le_bytes());
        self.kv.put(kv::META, format!("ft{ix}").as_bytes(), &v)
    }

    pub fn create_node(&mut self, labels: &[String], mut props: Props) -> Res<u64> {
        props.retain(|_, v| !v.is_null());
        let mut ls = labels.iter().map(|l| self.label(l)).collect::<Res<Vec<_>>>()?;
        ls.sort();
        ls.dedup();
        let id = self.cat.next_node;
        self.cat.next_node += 1;
        self.cat.nodes += 1;
        self.n.nodes_created += 1;
        self.n.props_set += props.len() as u64;
        self.put_node(id, None, Some(&Node { labels: ls, props }))?;
        Ok(id)
    }

    pub fn update_node(&mut self, id: u64, f: impl FnOnce(&mut Self, &mut Node) -> Res<()>) -> Res<()> {
        let Some(old) = node(self.kv, id)? else { return Err("the node was deleted earlier in this query".into()) };
        let mut new = old.clone();
        f(self, &mut new)?;
        new.props.retain(|_, v| !v.is_null());
        new.labels.sort();
        new.labels.dedup();
        self.n.props_set += 1;
        self.put_node(id, Some(&old), Some(&new))
    }

    fn edge_row(&mut self, id: u64, e: &Edge) -> Res<()> {
        let mut o = e.src.to_be_bytes().to_vec();
        o.extend(e.dst.to_be_bytes());
        o.extend(e.typ.to_be_bytes());
        enc_props(&e.props, &mut o)?;
        self.kv.put(kv::EDGES, &id.to_be_bytes(), &o)
    }

    pub fn create_edge(&mut self, src: u64, typ: &str, dst: u64, mut props: Props) -> Res<u64> {
        for n in [src, dst] {
            if !self.kv.has(kv::NODES, &n.to_be_bytes())? {
                return Err("can't create a relationship to a deleted node".into());
            }
        }
        props.retain(|_, v| !v.is_null());
        let t = token(&mut self.cat.types, &mut self.cat.type_n, typ)?;
        let id = self.cat.next_edge;
        self.cat.next_edge += 1;
        self.cat.edges += 1;
        self.cat.type_n[t as usize] += 1;
        self.n.edges_created += 1;
        self.edge_row(id, &Edge { src, dst, typ: t, props })?;
        self.kv.put(kv::OUT, &adj(src, t, dst, id), &[])?;
        self.kv.put(kv::IN, &adj(dst, t, src, id), &[])?;
        Ok(id)
    }

    pub fn update_edge(&mut self, id: u64, f: impl FnOnce(&mut Props)) -> Res<()> {
        let Some(mut e) = edge(self.kv, id)? else {
            return Err("the relationship was deleted earlier in this query".into());
        };
        f(&mut e.props);
        e.props.retain(|_, v| !v.is_null());
        self.n.props_set += 1;
        self.edge_row(id, &e)
    }

    pub fn delete_edge(&mut self, id: u64) -> Res<()> {
        let Some((s, d, t)) = edge_ends(self.kv, id)? else { return Ok(()) };
        self.kv.del(kv::EDGES, &id.to_be_bytes())?;
        self.kv.del(kv::OUT, &adj(s, t, d, id))?;
        self.kv.del(kv::IN, &adj(d, t, s, id))?;
        self.cat.edges -= 1;
        self.cat.type_n[t as usize] -= 1;
        self.n.edges_deleted += 1;
        Ok(())
    }

    pub fn delete_node(&mut self, id: u64, detach: bool) -> Res<()> {
        let Some(old) = node(self.kv, id)? else { return Ok(()) };
        let mut es = vec![];
        neighbours(self.kv, id, Dir::Both, &[], None, &mut |_, e, _| {
            es.push(e);
            Ok(detach)
        })?;
        if !es.is_empty() && !detach {
            return Err(Error::new("conflict", "the node still has relationships: use DETACH DELETE".into()));
        }
        for e in es {
            self.delete_edge(e)?;
        }
        self.cat.nodes -= 1;
        self.n.nodes_deleted += 1;
        self.put_node(id, Some(&old), None)
    }

    pub fn create_index(&mut self, label: &str, prop: &str, kind: Kind, auto: bool) -> Res<()> {
        let l = self.label(label)?;
        let same = |k: &Kind| std::mem::discriminant(k) == std::mem::discriminant(&kind);
        if let Some(old) = self.cat.indexes.iter_mut().find(|i| i.label == l && i.prop == prop && same(&i.kind)) {
            match (&old.kind, &kind) {
                _ if auto => return Err(Error::new("conflict", format!("{label}.{prop} already has an index"))),
                (a, b) if a == b && old.auto => {
                    old.auto = false; // the tuner got there first: from now on it belongs to whoever asked
                    return Ok(());
                }
                // a unique index does all a plain one does, so it takes its place
                (Kind::Range { unique: false }, Kind::Range { unique: true }) => {
                    self.drop_index(label, prop, &kind)?;
                }
                (Kind::Range { unique: true }, _) => {
                    return Err(Error::new(
                        "conflict",
                        format!("{label}.{prop} already has a unique index, which also does what a plain one does"),
                    ))
                }
                _ => return Err(Error::new("conflict", format!("{label}.{prop} already has this kind of index"))),
            }
        }
        let ix = Index { id: self.cat.next_index, label: l, prop: prop.into(), kind, auto };
        self.cat.next_index += 1;
        self.cat.schema += 1;
        let mut ids = vec![];
        self.kv.prefix(kv::LABEL, &l.to_be_bytes(), &mut |k, _| {
            ids.push(tail(k));
            Ok(true)
        })?;
        for id in ids {
            let v = node_prop(self.kv, id, prop)?;
            if !v.is_null() {
                self.index_add(&ix, id, &v)?;
            }
        }
        self.cat.indexes.push(ix);
        Ok(())
    }

    pub fn drop_index(&mut self, label: &str, prop: &str, kind: &Kind) -> Res<u64> {
        let l = self.cat.label(label);
        let (gone, keep): (Vec<_>, Vec<_>) = self.cat.indexes.drain(..).partition(|i| {
            Some(i.label) == l && i.prop == prop && std::mem::discriminant(&i.kind) == std::mem::discriminant(kind)
        });
        self.cat.indexes = keep;
        self.cat.schema += 1;
        for i in &gone {
            for t in [kv::IDX, kv::FT, kv::FTDOC, kv::VEC] {
                let mut ks = vec![];
                self.kv.prefix(t, &i.id.to_be_bytes(), &mut |k, _| {
                    ks.push(k.to_vec());
                    Ok(true)
                })?;
                for k in ks {
                    self.kv.del(t, &k)?;
                }
            }
            self.kv.del(kv::META, format!("ft{}", i.id).as_bytes())?;
        }
        Ok(gone.len() as u64)
    }
}

/// How many rows an index holds per value, from its first few values.
pub fn per_key(kv: &Kv, ix: u32, rows: u64) -> Res<f64> {
    let base = ix.to_be_bytes();
    let end = kv::after(&base);
    let (mut at, mut keys, mut seen) = (Some(base.to_vec()), 0u64, 0u64);
    while let Some(from) = at.take().filter(|_| keys < 8) {
        let mut key: Option<Vec<u8>> = None;
        let mut n = 0;
        kv.range(kv::IDX, &from, end.as_deref(), &mut |k, _| {
            let v = &k[..k.len() - 8];
            if key.get_or_insert_with(|| v.to_vec()) != v {
                return Ok(false);
            }
            n += 1;
            Ok(n < 256)
        })?;
        let Some(k) = key else { return Ok(rows as f64 / keys.max(1) as f64) }; // that was all of them
        keys += 1;
        seen += n;
        at = kv::after(&k);
    }
    Ok(seen as f64 / keys.max(1) as f64)
}

/// Cross-check every table against every other one. Returns the problems found.
pub fn check(kv: &Kv, cat: &Cat) -> Res<Vec<String>> {
    let mut bad = vec![];
    let mut nodes: HashMap<u64, Node> = HashMap::new();
    let mut ids = vec![];
    kv.prefix(kv::NODES, &[], &mut |k, _| {
        ids.push(be64(k));
        Ok(true)
    })?;
    for id in ids {
        nodes.insert(id, node(kv, id)?.unwrap());
    }
    let (mut want_out, mut want_in) = (HashMap::new(), HashMap::new());
    let mut last_edge = None;
    let mut types: BTreeMap<u32, u64> = BTreeMap::new();
    kv.prefix(kv::EDGES, &[], &mut |k, b| {
        let (id, s, d) = (be64(k), be64(&b[..8]), be64(&b[8..16]));
        let t = u32::from_be_bytes(b[16..20].try_into().unwrap());
        if !nodes.contains_key(&s) || !nodes.contains_key(&d) {
            bad.push(format!("edge {id} points at a missing node"));
        }
        want_out.insert(adj(s, t, d, id).to_vec(), vec![]);
        want_in.insert(adj(d, t, s, id).to_vec(), vec![]);
        last_edge = last_edge.max(Some(id));
        *types.entry(t).or_default() += 1;
        Ok(true)
    })?;
    let mut same = |t: usize, name: &str, mut want: HashMap<Vec<u8>, Vec<u8>>, p: &[u8]| -> Res<()> {
        kv.prefix(t, p, &mut |k, v| {
            match want.remove(k) {
                None => bad.push(format!("{name}: a row that nothing accounts for")),
                Some(w) if w != v => bad.push(format!("{name}: a row holds the wrong value")),
                _ => {}
            }
            Ok(true)
        })?;
        if !want.is_empty() {
            bad.push(format!("{name}: {} rows missing", want.len()));
        }
        Ok(())
    };
    let ne = want_out.len() as u64;
    same(kv::OUT, "outgoing edges", want_out, &[])?;
    same(kv::IN, "incoming edges", want_in, &[])?;
    let labels: HashMap<_, _> =
        nodes.iter().flat_map(|(id, n)| n.labels.iter().map(|l| (k2(*l, *id).to_vec(), vec![]))).collect();
    same(kv::LABEL, "labels", labels, &[])?;
    let mut off = vec![];
    for ix in &cat.indexes {
        let name = format!("index {}.{}", cat.labels[ix.label as usize], ix.prop);
        let vals = nodes
            .iter()
            .filter(|(_, n)| n.labels.contains(&ix.label))
            .filter_map(|(id, n)| n.props.get(&ix.prop).map(|v| (*id, v)));
        let p = ix.id.to_be_bytes();
        match ix.kind {
            Kind::Range { .. } => same(
                kv::IDX,
                &name,
                vals.filter_map(|(id, v)| index_key(v).map(|k| ([&p[..], &k, &id.to_be_bytes()].concat(), vec![])))
                    .collect(),
                &p,
            )?,
            Kind::Text => {
                let docs: Vec<_> = vals.filter_map(|(id, v)| v.as_str().map(|s| (id, search::terms(s)))).collect();
                same(
                    kv::FTDOC,
                    &name,
                    docs.iter().map(|d| (k2(ix.id, d.0).to_vec(), d.1 .1.to_le_bytes().to_vec())).collect(),
                    &p,
                )?;
                same(
                    kv::FT,
                    &name,
                    docs.iter()
                        .flat_map(|(id, t)| {
                            t.0.iter().map(|(t, n)| (search::posting(ix.id, t, *id), n.to_le_bytes().to_vec()))
                        })
                        .collect(),
                    &p,
                )?;
                if search::totals(kv, ix.id)? != (docs.len() as u64, docs.iter().map(|d| d.1 .1 as u64).sum()) {
                    off.push(format!("{name}: stored totals disagree with the rows"));
                }
            }
            Kind::Vector { .. } => same(
                kv::VEC,
                &name,
                vals.map(|(id, v)| {
                    (
                        k2(ix.id, id).to_vec(),
                        as_vec(v).unwrap_or_default().iter().flat_map(|f| f.to_le_bytes()).collect(),
                    )
                })
                .collect(),
                &p,
            )?,
        }
    }
    bad.extend(off);
    let mut labels = vec![0u64; cat.labels.len()];
    nodes.values().flat_map(|n| &n.labels).for_each(|l| {
        if let Some(n) = labels.get_mut(*l as usize) {
            *n += 1
        }
    });
    let types: Vec<u64> = (0..cat.types.len() as u32).map(|t| types.get(&t).copied().unwrap_or(0)).collect();
    if cat.nodes != nodes.len() as u64 || cat.edges != ne || types != cat.type_n || labels != cat.label_n {
        bad.push("stored counts disagree with the rows".into());
    }
    if nodes.keys().max().is_some_and(|m| *m >= cat.next_node) || last_edge.is_some_and(|m| m >= cat.next_edge) {
        bad.push("the next id is already in use: a write would overwrite a row".into());
    }
    Ok(bad)
}
