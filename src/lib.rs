//! hopdb: records, relationships, text and vectors behind one query language, with a real trace for every query.
pub mod algo;
pub mod db;
pub mod demo;
pub mod exec;
pub mod fault;
pub mod graph;
pub mod kv;
pub mod mcp;
pub mod parse;
pub mod plan;
pub mod search;
#[cfg(not(target_family = "wasm"))]
pub mod server;
pub mod value;
#[cfg(target_family = "wasm")]
pub mod web;

pub use db::{Db, Opts, Reply};
pub use value::Value;

#[derive(Debug, Clone)]
pub struct Error {
    /// query, conflict, timeout, too_large, read_only or storage
    pub code: &'static str,
    pub msg: String,
}
pub type Res<T> = Result<T, Error>;

impl Error {
    pub fn new(code: &'static str, msg: String) -> Self {
        Error { code, msg }
    }
    pub fn storage(msg: String) -> Self {
        Error { code: "storage", msg }
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.msg)
    }
}
impl std::error::Error for Error {}
impl From<&str> for Error {
    fn from(s: &str) -> Self {
        Error { code: "query", msg: s.into() }
    }
}
impl From<String> for Error {
    fn from(msg: String) -> Self {
        Error { code: "query", msg }
    }
}
macro_rules! storage {
    ($($t:ty),*) => { $(impl From<$t> for Error { fn from(e: $t) -> Self { Error::storage(e.to_string()) } })* };
}
storage!(
    redb::Error,
    redb::StorageError,
    redb::TableError,
    redb::TransactionError,
    redb::CommitError,
    redb::DatabaseError,
    std::io::Error
);

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}
