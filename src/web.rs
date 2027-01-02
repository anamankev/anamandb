//! The engine for the website: the same code, in memory, called from JavaScript.
//! JS writes a JSON request into `alloc`ed memory and reads the JSON reply back.
use crate::{demo, Db};
use serde_json::{json, Value as J};
use std::cell::RefCell;

thread_local! {
    static DB: RefCell<Option<Db>> = const { RefCell::new(None) };
    static OUT: RefCell<Vec<u8>> = const { RefCell::new(vec![]) };
}

#[no_mangle]
pub extern "C" fn alloc(n: usize) -> *mut u8 {
    let mut v = Vec::with_capacity(n);
    let p = v.as_mut_ptr();
    std::mem::forget(v);
    p
}

fn answer(r: &J) -> J {
    match r["op"].as_str() {
        Some("embed") => return json!({"vector": demo::toy_embedding(r["text"].as_str().unwrap_or(""))}),
        Some("plug") => {
            return match crate::fault::pull_the_plug(r["seed"].as_u64().unwrap_or(1)) {
                Ok((acked, back, bad)) => json!({"acked": acked, "back": back, "problems": bad}),
                Err(e) => json!({"error": e.to_string()}),
            }
        }
        _ => {}
    }
    DB.with_borrow_mut(|db| {
        if r["op"] == "open" || db.is_none() {
            let raw = redb::Database::builder()
                .set_cache_size(32 << 20)
                .create_with_backend(redb::backends::InMemoryBackend::new());
            let made = raw.map_err(crate::Error::from).and_then(Db::with).and_then(|d| demo::load(&d).map(|_| d));
            match made {
                Ok(d) => *db = Some(d),
                Err(e) => return json!({"error": e.to_string()}),
            }
        }
        let db = db.as_ref().unwrap();
        let opts = crate::Opts {
            timeout: std::time::Duration::from_secs(5),
            max_rows: 20_000,
            quiet: r["quiet"] == true,
            ..Default::default()
        };
        let done = match r["op"].as_str() {
            Some("query") => crate::db::params(&r["params"])
                .and_then(|p| db.run(r["query"].as_str().unwrap_or(""), p, &opts))
                .map(|x| x.json(true)),
            Some("tune") => db.tune(&opts).map(|c| json!({"changes": c})),
            _ => db.schema(),
        };
        done.unwrap_or_else(|e| json!({"error": e.to_string()}))
    })
}

/// # Safety
/// `p` must come from `alloc(n)` and hold `n` bytes. Returns the reply's address; `reply_len` its size.
#[no_mangle]
pub unsafe extern "C" fn call(p: *mut u8, n: usize) -> *const u8 {
    let v = Vec::from_raw_parts(p, n, n);
    let r = serde_json::from_slice(&v).unwrap_or(J::Null);
    let s = answer(&r).to_string().into_bytes();
    OUT.with_borrow_mut(|o| {
        *o = s;
        o.as_ptr()
    })
}

#[no_mangle]
pub extern "C" fn reply_len() -> usize {
    OUT.with_borrow(|o| o.len())
}
