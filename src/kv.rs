//! Ordered key-value layer over redb (copy-on-write B-tree, MVCC snapshots, checksummed pages).
//! Everything above this file sees ten byte tables. A write transaction keeps an undo log, so
//! one failing statement can be rolled back without losing the others sharing its fsync.
use crate::Res;
use redb::{
    AccessGuard, Database, ReadOnlyTable, ReadTransaction, ReadableDatabase, ReadableTable, Table, TableDefinition,
    WriteTransaction,
};
use std::cell::{Cell, OnceCell};

pub const NODES: usize = 0; // node id -> labels, props
pub const EDGES: usize = 1; // edge id -> src, dst, type, props
pub const OUT: usize = 2; // src, type, dst, edge -> ()
pub const IN: usize = 3; // dst, type, src, edge -> ()
pub const LABEL: usize = 4; // label, node -> ()
pub const IDX: usize = 5; // index, ordered value, node -> ()
pub const FT: usize = 6; // index, term, 0, node -> term frequency
pub const FTDOC: usize = 7; // index, node -> document length
pub const VEC: usize = 8; // index, node -> f32s
pub const META: usize = 9;
const N: usize = 10;

type Def = TableDefinition<'static, &'static [u8], &'static [u8]>;
const DEFS: [Def; N] = [
    Def::new("nodes"),
    Def::new("edges"),
    Def::new("out"),
    Def::new("in"),
    Def::new("label"),
    Def::new("idx"),
    Def::new("ft"),
    Def::new("ftdoc"),
    Def::new("vec"),
    Def::new("meta"),
];

pub type Guard<'a> = AccessGuard<'a, &'static [u8]>;

/// What a query touched. Cells, because reads happen behind shared references.
#[derive(Default, Clone, Debug)]
pub struct Reads {
    pub gets: Cell<u64>,
    pub seeks: Cell<u64>,
    pub rows: Cell<u64>,
}

type RTable = ReadOnlyTable<&'static [u8], &'static [u8]>;

enum Tables<'t> {
    /// opened on first use, since most queries touch two or three
    R(Box<ReadTransaction>, [OnceCell<RTable>; N]),
    W(Vec<Table<'t, &'static [u8], &'static [u8]>>),
}

pub struct Kv<'t> {
    t: Tables<'t>,
    undo: Vec<(usize, Vec<u8>, Option<Vec<u8>>)>,
    pub reads: Reads,
}

pub fn init(db: &Database) -> Res<()> {
    let w = db.begin_write()?;
    for d in DEFS {
        w.open_table(d)?;
    }
    w.commit()?;
    Ok(())
}

pub fn read(db: &Database) -> Res<Kv<'static>> {
    let r: ReadTransaction = db.begin_read()?;
    Ok(Kv { t: Tables::R(Box::new(r), Default::default()), undo: vec![], reads: Reads::default() })
}

pub fn write(w: &WriteTransaction) -> Res<Kv<'_>> {
    let t = DEFS.iter().map(|d| w.open_table(*d)).collect::<Result<Vec<_>, _>>()?;
    Ok(Kv { t: Tables::W(t), undo: vec![], reads: Reads::default() })
}

/// Copy one snapshot into an empty database. Writers carry on meanwhile. Returns the number of rows.
#[cfg(not(target_family = "wasm"))]
pub fn copy(from: &Database, to: &Database) -> Res<u64> {
    let (r, w, mut n) = (from.begin_read()?, to.begin_write()?, 0);
    for d in DEFS {
        let mut t = w.open_table(d)?;
        for e in r.open_table(d)?.iter()? {
            let (k, v) = e?;
            t.insert(k.value(), v.value())?;
            n += 1;
        }
    }
    w.commit()?;
    Ok(n)
}

fn bump(c: &Cell<u64>, n: u64) {
    c.set(c.get() + n)
}

/// Smallest key greater than every key starting with `p`.
pub fn after(p: &[u8]) -> Option<Vec<u8>> {
    let mut v = p.to_vec();
    while let Some(l) = v.pop() {
        if l < 255 {
            v.push(l + 1);
            return Some(v);
        }
    }
    None
}

fn rtable<'a>(r: &ReadTransaction, c: &'a [OnceCell<RTable>; N], t: usize) -> Res<&'a RTable> {
    if c[t].get().is_none() {
        let _ = c[t].set(r.open_table(DEFS[t])?);
    }
    Ok(c[t].get().unwrap())
}

impl Kv<'_> {
    pub fn get(&self, t: usize, k: &[u8]) -> Res<Option<Guard<'_>>> {
        bump(&self.reads.gets, 1);
        Ok(match &self.t {
            Tables::R(r, c) => rtable(r, c, t)?.get(k)?,
            Tables::W(v) => v[t].get(k)?,
        })
    }

    pub fn has(&self, t: usize, k: &[u8]) -> Res<bool> {
        Ok(self.get(t, k)?.is_some())
    }

    /// Walk keys in `[lo, hi)`. The callback returns false to stop.
    pub fn range(
        &self,
        t: usize,
        lo: &[u8],
        hi: Option<&[u8]>,
        f: &mut dyn FnMut(&[u8], &[u8]) -> Res<bool>,
    ) -> Res<()> {
        bump(&self.reads.seeks, 1);
        macro_rules! go {
            ($tab:expr) => {
                match hi {
                    Some(h) if h <= lo => return Ok(()),
                    Some(h) => $tab.range(lo..h)?,
                    None => $tab.range(lo..)?,
                }
            };
        }
        let it = match &self.t {
            Tables::R(r, c) => go!(rtable(r, c, t)?),
            Tables::W(v) => go!(v[t]),
        };
        let mut n = 0;
        for e in it {
            let (k, v) = e?;
            n += 1;
            if !f(k.value(), v.value())? {
                break;
            }
        }
        bump(&self.reads.rows, n);
        Ok(())
    }

    pub fn prefix(&self, t: usize, p: &[u8], f: &mut dyn FnMut(&[u8], &[u8]) -> Res<bool>) -> Res<()> {
        let hi = after(p);
        self.range(t, p, hi.as_deref(), f)
    }

    pub fn writable(&self) -> bool {
        matches!(self.t, Tables::W(_))
    }

    pub fn put(&mut self, t: usize, k: &[u8], v: &[u8]) -> Res<()> {
        let Tables::W(tabs) = &mut self.t else { return Err("this is a read-only query".into()) };
        let old = tabs[t].insert(k, v)?.map(|g| g.value().to_vec());
        self.undo.push((t, k.to_vec(), old));
        Ok(())
    }

    pub fn del(&mut self, t: usize, k: &[u8]) -> Res<bool> {
        let Tables::W(tabs) = &mut self.t else { return Err("this is a read-only query".into()) };
        let old = tabs[t].remove(k)?.map(|g| g.value().to_vec());
        let had = old.is_some();
        if had {
            self.undo.push((t, k.to_vec(), old));
        }
        Ok(had)
    }

    /// Accept everything written since the last call.
    pub fn keep(&mut self) {
        self.undo.clear();
    }

    pub fn rollback(&mut self) -> Res<()> {
        let Tables::W(tabs) = &mut self.t else { return Ok(()) };
        for (t, k, old) in self.undo.drain(..).rev() {
            match old {
                Some(v) => drop(tabs[t].insert(&k[..], &v[..])?),
                None => drop(tabs[t].remove(&k[..])?),
            }
        }
        Ok(())
    }
}
