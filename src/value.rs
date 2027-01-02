use crate::Res;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(Arc<str>),
    List(Arc<Vec<Value>>),
    Map(Arc<BTreeMap<String, Value>>),
    Node(u64),
    Edge(u64),
    Path(Arc<(Vec<u64>, Vec<u64>)>),
}
use Value::*;

pub type Props = BTreeMap<String, Value>;

impl Value {
    pub fn str(s: &str) -> Value {
        Str(s.into())
    }
    pub fn list(v: Vec<Value>) -> Value {
        List(Arc::new(v))
    }
    pub fn is_null(&self) -> bool {
        matches!(self, Null)
    }
    pub fn num(&self) -> Option<f64> {
        match self {
            Int(i) => Some(*i as f64),
            Float(f) => Some(*f),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        if let Str(s) = self {
            Some(s)
        } else {
            None
        }
    }
    pub fn kind(&self) -> &'static str {
        match self {
            Null => "null",
            Bool(_) => "boolean",
            Int(_) => "integer",
            Float(_) => "float",
            Str(_) => "string",
            List(_) => "list",
            Map(_) => "map",
            Node(_) => "node",
            Edge(_) => "relationship",
            Path(_) => "path",
        }
    }
    fn rank(&self) -> u8 {
        match self {
            Map(_) => 0,
            Node(_) => 1,
            Edge(_) => 2,
            List(_) => 3,
            Path(_) => 4,
            Str(_) => 5,
            Bool(_) => 6,
            Int(_) | Float(_) => 7,
            Null => 8,
        }
    }
    /// Total order for ORDER BY, grouping and DISTINCT. Nulls sort last.
    pub fn order(&self, o: &Value) -> Ordering {
        match (self, o) {
            (Bool(a), Bool(b)) => a.cmp(b),
            (Int(a), Int(b)) => a.cmp(b),
            (Str(a), Str(b)) => a.cmp(b),
            (Node(a), Node(b)) | (Edge(a), Edge(b)) => a.cmp(b),
            (Path(a), Path(b)) => a.cmp(b),
            (List(a), List(b)) => {
                for (x, y) in a.iter().zip(b.iter()) {
                    let c = x.order(y);
                    if c != Ordering::Equal {
                        return c;
                    }
                }
                a.len().cmp(&b.len())
            }
            (Map(a), Map(b)) => {
                for ((k, x), (l, y)) in a.iter().zip(b.iter()) {
                    let c = k.cmp(l).then_with(|| x.order(y));
                    if c != Ordering::Equal {
                        return c;
                    }
                }
                a.len().cmp(&b.len())
            }
            (Float(a), Float(b)) => cmp_f(*a, *b),
            (Int(a), Float(b)) => cmp_if(*a, *b),
            (Float(a), Int(b)) => cmp_if(*b, *a).reverse(),
            _ => self.rank().cmp(&o.rank()),
        }
    }
    /// Cypher comparison: None means the answer is null.
    pub fn compare(&self, o: &Value) -> Option<Ordering> {
        if self.is_null() || o.is_null() || self.rank() != o.rank() {
            return None;
        }
        if self.num().is_some_and(f64::is_nan) || o.num().is_some_and(f64::is_nan) {
            return None;
        }
        Some(self.order(o))
    }
    pub fn equals(&self, o: &Value) -> Option<bool> {
        if self.is_null() || o.is_null() {
            return None;
        }
        if let (List(a), List(b)) = (self, o) {
            // a missing value inside makes the answer unknown, unless something else already differs
            let same: Vec<_> = a.iter().zip(b.iter()).map(|(x, y)| x.equals(y)).collect();
            return if a.len() != b.len() || same.contains(&Some(false)) {
                Some(false)
            } else if same.contains(&None) {
                None
            } else {
                Some(true)
            };
        }
        Some(self.compare(o) == Some(Ordering::Equal))
    }
    /// Hash key for grouping. 1 and 1.0 group together, as they compare equal.
    pub fn key(&self, out: &mut Vec<u8>) {
        out.push(self.rank());
        match self {
            Null => {}
            Bool(b) => out.push(*b as u8),
            Int(_) | Float(_) => num_key(self, out),
            Str(s) => {
                out.extend((s.len() as u32).to_le_bytes());
                out.extend(s.as_bytes())
            }
            Node(i) | Edge(i) => out.extend(i.to_le_bytes()),
            List(l) => {
                out.extend((l.len() as u32).to_le_bytes());
                l.iter().for_each(|v| v.key(out))
            }
            Map(m) => {
                out.extend((m.len() as u32).to_le_bytes());
                for (k, v) in m.iter() {
                    Value::str(k).key(out);
                    v.key(out)
                }
            }
            Path(p) => {
                out.extend((p.0.len() as u32).to_le_bytes());
                p.0.iter().chain(&p.1).for_each(|i| out.extend(i.to_le_bytes()))
            }
        }
    }
}

fn cmp_f(a: f64, b: f64) -> Ordering {
    a.partial_cmp(&b).unwrap_or_else(|| a.is_nan().cmp(&b.is_nan()))
}

/// Exact integer against float, with no rounding above 2^53.
fn cmp_if(a: i64, b: f64) -> Ordering {
    if b.is_nan() || b >= 9223372036854775808.0 {
        return Ordering::Less;
    }
    if b < -9223372036854775808.0 {
        return Ordering::Greater;
    }
    let t = b.trunc();
    a.cmp(&(t as i64)).then_with(|| 0f64.partial_cmp(&(b - t)).unwrap())
}

/// Order-preserving bytes: the f64, then the exact distance from it, so big integers stay exact.
fn num_key(v: &Value, out: &mut Vec<u8>) {
    let (f, rest) = match v {
        Int(i) => {
            let f = *i as f64;
            (f, (*i as i128 - f as i128) as i64)
        }
        Float(f) => (if *f == 0.0 { 0.0 } else { *f }, 0),
        _ => unreachable!(),
    };
    let b = if f.is_nan() { u64::MAX } else { f.to_bits() };
    let b = if !f.is_nan() && b >> 63 == 1 {
        !b
    } else if f.is_nan() {
        b
    } else {
        b | 1 << 63
    };
    out.extend(b.to_be_bytes());
    out.extend(((rest as u64) ^ (1 << 63)).to_be_bytes());
}

/// Index key bytes. Memcmp order equals `Value::order` within a type. None: not indexable.
pub fn index_key(v: &Value) -> Option<Vec<u8>> {
    let mut o = vec![v.rank()];
    match v {
        Bool(b) => o.push(*b as u8),
        Int(_) | Float(_) => num_key(v, &mut o),
        Str(s) => {
            for &b in s.as_bytes() {
                o.push(b);
                if b == 0 {
                    o.push(255);
                }
            }
            o.extend([0, 0]);
        }
        _ => return None,
    }
    Some(o)
}

// ---- storage encoding ----

pub fn put_len(o: &mut Vec<u8>, mut n: usize) {
    while n >= 128 {
        o.push(n as u8 | 128);
        n >>= 7;
    }
    o.push(n as u8);
}

pub fn get_len(b: &[u8], p: &mut usize) -> usize {
    let (mut n, mut s) = (0usize, 0);
    loop {
        let x = b[*p];
        *p += 1;
        n |= ((x & 127) as usize) << s;
        if x < 128 {
            return n;
        }
        s += 7;
    }
}

/// Deeper values would overflow the stack of whoever reads them back.
const MAX_NEST: usize = 100;

pub fn enc(v: &Value, o: &mut Vec<u8>) -> Res<()> {
    enc_at(v, o, 0)
}
fn enc_at(v: &Value, o: &mut Vec<u8>, deep: usize) -> Res<()> {
    if deep > MAX_NEST {
        return Err("lists and maps can be stored at most 100 levels deep".into());
    }
    match v {
        Null => o.push(0),
        Bool(b) => o.push(1 + *b as u8),
        Int(i) => {
            o.push(3);
            o.extend(i.to_le_bytes())
        }
        Float(f) => {
            o.push(4);
            o.extend(f.to_le_bytes())
        }
        Str(s) => {
            o.push(5);
            put_len(o, s.len());
            o.extend(s.as_bytes())
        }
        List(l) => {
            o.push(6);
            put_len(o, l.len());
            for v in l.iter() {
                enc_at(v, o, deep + 1)?
            }
        }
        Map(m) => {
            o.push(7);
            put_len(o, m.len());
            for (k, v) in m.iter() {
                put_len(o, k.len());
                o.extend(k.as_bytes());
                enc_at(v, o, deep + 1)?
            }
        }
        _ => return Err(format!("a {} can't be stored as a property", v.kind()).into()),
    }
    Ok(())
}

pub fn dec(b: &[u8], p: &mut usize) -> Value {
    let t = b[*p];
    *p += 1;
    let mut eight = || {
        let x: [u8; 8] = b[*p..*p + 8].try_into().unwrap();
        *p += 8;
        x
    };
    match t {
        0 => Null,
        1 => Bool(false),
        2 => Bool(true),
        3 => Int(i64::from_le_bytes(eight())),
        4 => Float(f64::from_le_bytes(eight())),
        5 => Value::str(dec_str(b, p)),
        6 => {
            let n = get_len(b, p);
            Value::list((0..n).map(|_| dec(b, p)).collect())
        }
        _ => {
            let n = get_len(b, p);
            Map(Arc::new((0..n).map(|_| (dec_str(b, p).to_string(), dec(b, p))).collect()))
        }
    }
}

pub fn dec_str<'a>(b: &'a [u8], p: &mut usize) -> &'a str {
    let n = get_len(b, p);
    let s = std::str::from_utf8(&b[*p..*p + n]).unwrap_or("\u{fffd}");
    *p += n;
    s
}

fn skip(b: &[u8], p: &mut usize) {
    let t = b[*p];
    *p += 1;
    match t {
        0..=2 => {}
        3 | 4 => *p += 8,
        5 => {
            let n = get_len(b, p);
            *p += n
        }
        6 => (0..get_len(b, p)).for_each(|_| skip(b, p)),
        _ => (0..get_len(b, p)).for_each(|_| {
            dec_str(b, p);
            skip(b, p)
        }),
    }
}

pub fn enc_props(m: &Props, o: &mut Vec<u8>) -> Res<()> {
    put_len(o, m.len());
    for (k, v) in m {
        put_len(o, k.len());
        o.extend(k.as_bytes());
        enc(v, o)?
    }
    Ok(())
}

pub fn dec_props(b: &[u8], p: &mut usize) -> Props {
    (0..get_len(b, p)).map(|_| (dec_str(b, p).to_string(), dec(b, p))).collect()
}

/// Read one property without decoding the others.
pub fn find_prop(b: &[u8], mut p: usize, key: &str) -> Value {
    for _ in 0..get_len(b, &mut p) {
        if dec_str(b, &mut p) == key {
            return dec(b, &mut p);
        }
        skip(b, &mut p);
    }
    Null
}

// ---- JSON ----

pub fn from_json(j: &serde_json::Value) -> Res<Value> {
    use serde_json::Value as J;
    Ok(match j {
        J::Null => Null,
        J::Bool(b) => Bool(*b),
        J::Number(n) => match (n.as_i64(), n.as_u64()) {
            (Some(i), _) => Int(i),
            // rounding it to a float would make different ids equal
            (None, Some(_)) => return Err(format!("{n} doesn't fit a signed 64-bit integer: send it as text").into()),
            _ => Float(n.as_f64().unwrap_or(f64::NAN)),
        },
        J::String(s) => Value::str(s),
        J::Array(a) => Value::list(a.iter().map(from_json).collect::<Res<_>>()?),
        J::Object(o) => Map(Arc::new(o.iter().map(|(k, v)| Ok((k.clone(), from_json(v)?))).collect::<Res<_>>()?)),
    })
}
