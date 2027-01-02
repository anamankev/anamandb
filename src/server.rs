//! HTTP API and console. Loopback only unless a token is set.
use crate::db::params;
use crate::{mcp, Db, Error, Opts, Res};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{header, HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Router;
use serde_json::{json, Value as J};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Semaphore;

pub struct Config {
    pub listen: String,
    pub token: Option<String>,
    pub read_token: Option<String>,
    /// tune without being asked
    pub auto_tune: bool,
    /// let agents write over /mcp
    pub agent_writes: bool,
    /// the database file. A backup is written next to it before it is sent, because there is room for it there
    pub file: std::path::PathBuf,
}

struct App {
    db: Arc<Db>,
    cfg: Config,
    slots: Semaphore,
    /// those who may only read get fewer, so they can't take the server away from everyone else
    readers: Semaphore,
}

/// Stops a read when its client hangs up, which drops this.
struct Gone(Arc<AtomicBool>);
impl Drop for Gone {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |x, (a, b)| x | (a ^ b)) == 0
}

/// Ok(true): may write. Ok(false): may only read.
fn access(app: &App, h: &HeaderMap) -> Result<bool, &'static str> {
    let get = |k| h.get(k).and_then(|v| v.to_str().ok()).unwrap_or("");
    if app.cfg.token.is_none() && app.cfg.read_token.is_none() {
        // No login, so make sure the browser really meant this address: a web page that points
        // its own domain at 127.0.0.1 still sends its own name here.
        let host = get(header::HOST);
        let name = if host.starts_with('[') {
            host.split(']').next().unwrap_or("").trim_start_matches('[')
        } else {
            host.split(':').next().unwrap_or("")
        };
        // Another site can't read an answer, but it could still start work here, such as a backup.
        let from = h.get("sec-fetch-site").and_then(|v| v.to_str().ok()).unwrap_or("none");
        if !matches!(from, "none" | "same-origin") {
            return Err("requests from other websites are refused");
        }
        return if matches!(name, "localhost" | "127.0.0.1" | "::1") {
            Ok(true)
        } else {
            Err("unexpected Host header")
        };
    }
    let t = get(header::AUTHORIZATION).strip_prefix("Bearer ").unwrap_or("");
    let is = |x: &Option<String>| x.as_ref().is_some_and(|x| same(x, t));
    if is(&app.cfg.token) {
        Ok(true)
    } else if is(&app.cfg.read_token) {
        Ok(false)
    } else {
        Err("a valid token is required")
    }
}

fn status(e: &Error) -> StatusCode {
    match e.code {
        "conflict" => StatusCode::CONFLICT,
        "read_only" => StatusCode::FORBIDDEN,
        "timeout" => StatusCode::REQUEST_TIMEOUT,
        "too_large" => StatusCode::PAYLOAD_TOO_LARGE,
        "storage" => StatusCode::INTERNAL_SERVER_ERROR,
        "not_found" => StatusCode::NOT_FOUND,
        "busy" => StatusCode::SERVICE_UNAVAILABLE,
        _ => StatusCode::BAD_REQUEST,
    }
}
fn reply(s: StatusCode, j: J) -> Response {
    (s, [(header::CONTENT_TYPE, "application/json"), (header::CACHE_CONTROL, "no-store")], j.to_string())
        .into_response()
}
fn fail(e: Error) -> Response {
    reply(status(&e), json!({"error": {"code": e.code, "message": e.msg}}))
}

/// How long a request may take in all, waiting included.
fn patience(b: &J, write: bool) -> Duration {
    Duration::from_millis(b["timeout_ms"].as_u64().unwrap_or(30_000).clamp(1, if write { 600_000 } else { 60_000 }))
}

fn route(db: &Db, post: bool, path: &str, b: &J, write: bool, left: Duration, gone: &Arc<AtomicBool>) -> Res<J> {
    let opts = Opts {
        read_only: !write,
        quiet: b["quiet"] == true,
        timeout: left,
        cancel: Some(gone.clone()),
        max_rows: b["max_rows"].as_u64().unwrap_or(10_000).clamp(1, 1_000_000) as usize,
        ..Default::default()
    };
    let trace = b["trace"] != false;
    Ok(match (post, path) {
        (true, "/v1/query") => {
            let q = b["query"].as_str().ok_or("query must be a string")?;
            db.run(q, params(&b["params"])?, &opts)?.json(trace)
        }
        (true, "/v1/transaction") => {
            let s = b["statements"].as_array().ok_or("statements must be a list")?;
            let s = s
                .iter()
                .map(|x| Ok((x["query"].as_str().ok_or("query must be a string")?.to_string(), params(&x["params"])?)))
                .collect::<Res<Vec<_>>>()?;
            json!({"results": db.transaction(s, &opts)?.iter().map(|r| r.json(trace)).collect::<Vec<_>>()})
        }
        (false, "/v1/schema") => db.schema()?,
        (false, "/v1/traces") => {
            json!({"traces": db.traces().iter().map(|t| json!({"id": t.id, "query": t.query, "at_ms": t.at_ms, "total_us": t.total_us, "advice": t.advice.len()})).collect::<Vec<_>>()})
        }
        (false, p) if p.starts_with("/v1/traces/") => {
            let t = p[11..].parse().ok().and_then(|i| db.trace(i));
            t.ok_or_else(|| Error::new("not_found", "no such trace: only the last 200 are kept".into()))?.json()
        }
        (false, "/v1/advice") => json!({"advice": db.advice()}),
        (false, "/v1/tuned") => json!({"changes": db.tuned()}),
        (true, "/v1/tune") if write => json!({"changes": db.tune(&opts)?}),
        (true, "/v1/tune") => return Err(Error::new("read_only", "tuning needs a token that can write".into())),
        _ => return Err(Error::new("not_found", format!("no such endpoint {path}"))),
    })
}

fn copies(file: &std::path::Path) -> String {
    format!(".{}-copy-", file.file_name().unwrap_or_default().to_string_lossy())
}

/// A copy of the database as it is now, as a file. Needs the writing token because it is a lot of work.
fn backup(app: &App) -> Result<Response, Error> {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner()); // copies take disk space, so make one at a time
    let tmp = app.cfg.file.with_file_name(format!(
        "{}{}",
        copies(&app.cfg.file),
        N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    app.db.backup(&tmp)?;
    let file = std::fs::File::open(&tmp).and_then(|f| Ok((f.metadata()?.len(), f)));
    let _ = std::fs::remove_file(&tmp); // the open file stays readable, and nothing is left behind
    let (len, f) = file.map_err(|e| Error::storage(e.to_string()))?;
    let body = futures_util::stream::try_unfold(tokio::fs::File::from_std(f), |mut f| async move {
        let mut b = vec![0; 256 << 10];
        let n = tokio::io::AsyncReadExt::read(&mut f, &mut b).await?;
        b.truncate(n);
        Ok::<_, std::io::Error>((n > 0).then_some((Bytes::from(b), f)))
    });
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (header::CONTENT_LENGTH, len.to_string()),
            (header::CONTENT_DISPOSITION, "attachment; filename=\"backup.hop\"".into()),
            (header::CACHE_CONTROL, "no-store".into()),
        ],
        axum::body::Body::from_stream(body),
    )
        .into_response())
}

async fn serve_one(State(app): State<Arc<App>>, method: Method, uri: Uri, h: HeaderMap, body: Bytes) -> Response {
    let path = uri.path().to_string();
    if path == "/v1/health" {
        return reply(StatusCode::OK, json!({"ok": true, "version": env!("CARGO_PKG_VERSION")}));
    }
    if path == "/" {
        return ([(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-cache"),
            (header::CONTENT_SECURITY_POLICY, "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; connect-src 'self'; img-src data:; frame-ancestors 'none'; base-uri 'none'")],
            include_str!("console.html")).into_response();
    }
    let write = match access(&app, &h) {
        Ok(w) => w,
        Err(m) => return reply(StatusCode::UNAUTHORIZED, json!({"error": {"code": "unauthorized", "message": m}})),
    };
    let post = method == Method::POST;
    if !post && method != Method::GET {
        return reply(
            StatusCode::METHOD_NOT_ALLOWED,
            json!({"error": {"code": "method", "message": "use GET or POST"}}),
        );
    }
    // A form on another site can post here, but it can't send this content type without asking first.
    if post
        && !h.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|v| v.starts_with("application/json"))
    {
        return reply(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            json!({"error": {"code": "content_type", "message": "send application/json"}}),
        );
    }
    let b: J = if post && !body.is_empty() {
        match serde_json::from_slice(&body) {
            Ok(b) => b,
            Err(e) => return fail(format!("the body isn't valid JSON: {e}").into()),
        }
    } else {
        J::Null
    };
    let all_of_it = patience(&b, write);
    let began = std::time::Instant::now();
    let wait = tokio::time::timeout(all_of_it, async {
        let few = if write { None } else { Some(app.readers.acquire().await.ok()?) };
        Some((few, app.slots.acquire().await.ok()?))
    });
    let _slot = match wait.await {
        Ok(Some(s)) => s,
        Ok(None) => return fail(Error::storage("shutting down".into())),
        Err(_) => return fail(Error::new("busy", "the server was too busy to start this in time".into())),
    };
    let left = all_of_it.saturating_sub(began.elapsed()).max(Duration::from_millis(1));
    let (db, all) = (app.db.clone(), app.clone());
    let gone = Gone(Default::default());
    let flag = gone.0.clone();
    let done = tokio::task::spawn_blocking(move || {
        if path == "/v1/backup" && !post {
            return if write {
                backup(&all).unwrap_or_else(fail)
            } else {
                fail(Error::new("read_only", "a backup needs the token that can write".into()))
            };
        }
        if path == "/mcp" {
            if !post {
                return StatusCode::METHOD_NOT_ALLOWED.into_response();
            }
            return mcp::handle(&db, &b, write && all.cfg.agent_writes, Some(&flag))
                .map_or_else(|| StatusCode::ACCEPTED.into_response(), |r| reply(StatusCode::OK, r));
        }
        route(&db, post, &path, &b, write, left, &flag).map_or_else(fail, |j| reply(StatusCode::OK, j))
    })
    .await;
    done.unwrap_or_else(|_| fail(Error::storage("the query failed inside the database".into())))
}

pub fn serve(db: Arc<Db>, cfg: Config) -> Result<(), Box<dyn std::error::Error>> {
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().thread_stack_size(8 << 20).build()?;
    rt.block_on(async {
        let l = tokio::net::TcpListener::bind(&cfg.listen).await.map_err(|e| match e.kind() {
            std::io::ErrorKind::AddrInUse => {
                let (host, port) = cfg.listen.rsplit_once(':').unwrap_or((&cfg.listen, ""));
                format!("{} is already in use, perhaps by another hopdb. Stop that one, or pick another address: --listen {host}:{}", cfg.listen, port.parse().map_or(7980, |p: u16| p.wrapping_add(1).max(1024)))
            }
            _ => format!("can't listen on {}: {e}", cfg.listen),
        })?;
        let at = l.local_addr()?;
        if !at.ip().is_loopback() && cfg.token.is_none() {
            return Err("refusing to listen beyond this machine without HOPDB_TOKEN set".into());
        }
        // Left by a server that was killed in the middle of a backup. Nobody else can have this database open.
        let dir = cfg.file.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."));
        for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if f.file_name().to_string_lossy().strip_prefix(&copies(&cfg.file)).is_some_and(|n| n.parse::<u64>().is_ok()) {
                let _ = std::fs::remove_file(f.path());
            }
        }
        println!("hopdb: console and API on http://{at}  (MCP at /mcp{})", if cfg.auto_tune { ", tuning itself" } else { "" });
        if cfg.auto_tune {
            let db = Arc::downgrade(&db);
            std::thread::Builder::new().name("hopdb-tuner".into()).stack_size(16 << 20).spawn(move || loop {
                std::thread::sleep(Duration::from_secs(5));
                let Some(db) = db.upgrade() else { return };
                use std::io::Write;
                let mut out = std::io::stdout(); // a closed one must not stop the tuning
                match db.auto_tune(&Opts::default()) {
                    Ok(v) => v.iter().for_each(|c| drop(writeln!(out, "hopdb: {} {}, {:.0} us before, {:.0} us after", if c["kept"] == true { "kept" } else { "undid" },
                        c["change"].as_str().unwrap_or(""), c["before_us"].as_f64().unwrap_or(0.), c["after_us"].as_f64().unwrap_or(0.)))),
                    Err(e) => drop(writeln!(out, "hopdb: tuning failed: {e}")),
                }
            })?;
        }
        let app = Arc::new(App { db, cfg, slots: Semaphore::new(256), readers: Semaphore::new(64) });
        let r: Router = Router::new().fallback(|s: State<Arc<App>>, r: Request| async move {
            let (p, b) = r.into_parts();
            // turn strangers away before reading, let alone holding, what they send
            let open = matches!(p.uri.path(), "/" | "/v1/health");
            let max = if open || access(&s.0, &p.headers).is_err() { 0 } else { 64 << 20 };
            if max == 0 {
                return serve_one(s, p.method, p.uri, p.headers, Bytes::new()).await;
            }
            match tokio::time::timeout(Duration::from_secs(60), axum::body::to_bytes(b, max)).await {
                Ok(Ok(b)) => serve_one(s, p.method, p.uri, p.headers, b).await,
                Err(_) => reply(StatusCode::REQUEST_TIMEOUT, json!({"error": {"code": "timeout", "message": "the request body took over a minute to arrive"}})),
                Ok(Err(_)) => reply(StatusCode::PAYLOAD_TOO_LARGE, json!({"error": {"code": "too_large", "message": "the request body is over 64 MiB"}})),
            }
        }).layer(DefaultBodyLimit::disable()).with_state(app);
        axum::serve(l, r).with_graceful_shutdown(async {
            #[cfg(unix)]
            {
                let mut t = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signal handler");
                tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = t.recv() => {} }
            }
            #[cfg(not(unix))]
            let _ = tokio::signal::ctrl_c().await;
        }).await?;
        Ok(())
    })
}
