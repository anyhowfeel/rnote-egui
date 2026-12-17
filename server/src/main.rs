use axum::{
    Router,
    body::to_bytes,
    extract::{Request, State},
    http::{HeaderValue, Method, StatusCode as Code},
    response::{IntoResponse, Response},
};
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    service::TowerToHyperService,
};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    env,
    sync::{Arc, Mutex},
    time::Duration,
};
use subtle::ConstantTimeEq;
use tokio::{net::TcpListener, sync::Semaphore, time::timeout};

const MAX: usize = 128 * 1024 * 1024;
struct Store {
    db: Mutex<Connection>,
    authorization: Vec<u8>,
    legacy: bool,
    transfers: Arc<Semaphore>,
}
fn open(file: &str, token: &str, legacy: bool) -> anyhow::Result<Router> {
    anyhow::ensure!(
        (24..=256).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_graphic()),
        "Set RNOTE_TOKEN_FILE or RNOTE_TOKEN to 24–256 printable ASCII characters without spaces"
    );
    let db = Connection::open(file)?;
    db.execute_batch("PRAGMA trusted_schema=OFF;
 PRAGMA max_page_count=2097152;
 CREATE TABLE IF NOT EXISTS items(path TEXT PRIMARY KEY,parent TEXT,name TEXT,rev INTEGER,data BLOB);
 CREATE INDEX IF NOT EXISTS children ON items(parent);
 INSERT OR IGNORE INTO items VALUES('',NULL,'',0,NULL);")?;
    let mode = if legacy { "legacy" } else { "encrypted" };
    db.execute_batch("CREATE TABLE IF NOT EXISTS workspace_mode(id INTEGER PRIMARY KEY CHECK(id=1), mode TEXT NOT NULL)")?;
    // Existing Node databases contain plaintext. Keep them separate from encrypted data.
    db.execute("INSERT OR IGNORE INTO workspace_mode SELECT 1, CASE WHEN EXISTS(SELECT 1 FROM items WHERE rev>0) THEN 'legacy' ELSE ? END", [mode])?;
    let saved: String = db.query_row("SELECT mode FROM workspace_mode WHERE id=1", [], |r| {
        r.get(0)
    })?;
    anyhow::ensure!(
        saved == mode,
        "Workspace mode mismatch. Use a separate database for encrypted documents."
    );
    let state = Store {
        db: Mutex::new(db),
        authorization: format!("Bearer {token}").into_bytes(),
        legacy,
        transfers: Arc::new(Semaphore::new(1)),
    };
    Ok(Router::new().fallback(handle).with_state(Arc::new(state)))
}
fn path(raw: &str) -> Option<String> {
    let raw = raw.strip_prefix("/v1/")?;
    if raw.len() > 4096 || raw.bytes().any(|b| b.is_ascii_uppercase()) {
        return None;
    }
    let path = String::from_utf8(hex::decode(raw).ok()?).ok()?;
    if !path.is_empty()
        && path.split('/').any(|p| {
            p.trim().is_empty()
                || matches!(p, "." | "..")
                || p.encode_utf16().count() > 200
                || p.contains(['\\', '�'])
                || p.chars().any(char::is_control)
        })
    {
        return None;
    }
    Some(path)
}
enum Action {
    Read,
    Folder,
    Write(i64, axum::body::Bytes),
}
async fn handle(State(store): State<Arc<Store>>, req: Request) -> Response {
    let mut response = process(store, req)
        .await
        .unwrap_or_else(IntoResponse::into_response);
    response
        .headers_mut()
        .insert("cache-control", HeaderValue::from_static("no-store"));
    response
}
async fn process(store: Arc<Store>, req: Request) -> Result<Response, Code> {
    let h = req.headers();
    let auth = h.get("authorization").ok_or(Code::UNAUTHORIZED)?;
    if !bool::from(store.authorization.as_slice().ct_eq(auth.as_bytes())) {
        return Err(Code::UNAUTHORIZED);
    }
    let p = path(
        req.uri()
            .path_and_query()
            .ok_or(Code::BAD_REQUEST)?
            .as_str(),
    )
    .ok_or(Code::BAD_REQUEST)?;
    let permit = store
        .transfers
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| Code::SERVICE_UNAVAILABLE)?;
    let action = match *req.method() {
        Method::GET => Action::Read,
        Method::PUT if !p.is_empty() => {
            if h.get("x-folder").is_some_and(|v| v == "1") {
                Action::Folder
            } else {
                let rev = h
                    .get("x-revision")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<i64>().ok())
                    .filter(|r| (0..9007199254740991).contains(r))
                    .ok_or(Code::BAD_REQUEST)?;
                if !p.ends_with(".rnote") {
                    return Err(Code::BAD_REQUEST);
                }
                let bytes = to_bytes(req.into_body(), MAX + 48)
                    .await
                    .map_err(|_| Code::PAYLOAD_TOO_LARGE)?;
                if bytes.is_empty() {
                    return Err(Code::BAD_REQUEST);
                }
                if !store.legacy && (!bytes.starts_with(b"RNOTE-E1") || bytes.len() <= 48) {
                    return Err(Code::UNSUPPORTED_MEDIA_TYPE);
                }
                if store.legacy && bytes.starts_with(b"RNOTE-E1") {
                    return Err(Code::UNSUPPORTED_MEDIA_TYPE);
                }
                if store.legacy && bytes.len() > MAX {
                    return Err(Code::PAYLOAD_TOO_LARGE);
                }
                Action::Write(rev, bytes)
            }
        }
        _ => return Err(Code::METHOD_NOT_ALLOWED),
    };
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let mut db = store.db.lock().map_err(|_| Code::INTERNAL_SERVER_ERROR)?;
        query(&mut db, &p, action).map_err(|_| Code::INTERNAL_SERVER_ERROR)
    })
    .await
    .map_err(|_| Code::INTERNAL_SERVER_ERROR)?
}
fn query(db: &mut Connection, p: &str, action: Action) -> rusqlite::Result<Response> {
    if matches!(action, Action::Read) {
        let rev = db
            .query_row("SELECT rev FROM items WHERE path=?", [p], |r| {
                r.get::<_, i64>(0)
            })
            .optional()?;
        match rev {
            None => return Ok(Code::NOT_FOUND.into_response()),
            Some(0) => {
                let mut stmt = db.prepare(
                    "SELECT name,rev FROM items WHERE parent=? ORDER BY rev>0,name LIMIT 2049",
                )?;
                let rows=stmt.query_map([p],|r|Ok(serde_json::json!({"name":r.get::<_,String>(0)?,"rev":r.get::<_,i64>(1)?})))?.collect::<Result<Vec<_>,_>>()?;
                if rows.len() > 2048 {
                    return Ok(Code::INSUFFICIENT_STORAGE.into_response());
                }
                return Ok(axum::Json(rows).into_response());
            }
            Some(_) => {
                let (rev, bytes) =
                    db.query_row("SELECT rev,data FROM items WHERE path=?", [p], |r| {
                        Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
                    })?;
                return Ok(([("x-revision", rev.to_string())], bytes).into_response());
            }
        }
    }
    let (parent, name) = p.rsplit_once('/').unwrap_or(("", p));
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if !tx
        .prepare("SELECT 1 FROM items WHERE path=? AND rev=0")?
        .exists([parent])?
    {
        return Ok(Code::NOT_FOUND.into_response());
    }
    if matches!(action, Action::Folder | Action::Write(0, _))
        && tx
            .prepare("SELECT 1 FROM items WHERE parent=? LIMIT 1 OFFSET 2047")?
            .exists([parent])?
    {
        return Ok(Code::INSUFFICIENT_STORAGE.into_response());
    }
    let (count, status) = match action {
        Action::Folder => (
            tx.execute(
                "INSERT OR IGNORE INTO items VALUES(?,?,?,0,NULL)",
                params![p, parent, name],
            )?,
            Code::CREATED,
        ),
        Action::Write(0, b) => (
            tx.execute(
                "INSERT OR IGNORE INTO items VALUES(?,?,?,1,?)",
                params![p, parent, name, b.as_ref()],
            )?,
            Code::OK,
        ),
        Action::Write(rev, b) => (
            tx.execute(
                "UPDATE items SET data=?,rev=rev+1 WHERE path=? AND rev=?",
                params![b.as_ref(), p, rev],
            )?,
            Code::OK,
        ),
        Action::Read => unreachable!(),
    };
    tx.commit()?;
    Ok(if count == 1 { status } else { Code::CONFLICT }.into_response())
}
#[tokio::main(worker_threads = 2)]
async fn main() -> anyhow::Result<()> {
    let port = env::var("PORT")
        .unwrap_or_else(|_| "8787".into())
        .parse::<u16>()?;
    if env::args().nth(1).as_deref() == Some("--healthcheck") {
        let address = (std::net::Ipv4Addr::LOCALHOST, port).into();
        std::net::TcpStream::connect_timeout(&address, Duration::from_secs(2))?;
        return Ok(());
    }
    let token = match (env::var_os("RNOTE_TOKEN_FILE"), env::var("RNOTE_TOKEN")) {
        (Some(file), Err(env::VarError::NotPresent)) => std::fs::read_to_string(file)?
            .trim_end_matches(['\r', '\n'])
            .to_owned(),
        (None, Ok(t)) => t,
        _ => anyhow::bail!("Configure exactly one of RNOTE_TOKEN_FILE or RNOTE_TOKEN"),
    };
    let app = open(
        &env::var("RNOTE_DB").unwrap_or_else(|_| "workspace.sqlite".into()),
        &token,
        env::var("RNOTE_LEGACY").as_deref() == Ok("1"),
    )?;
    let addr = env::var("RNOTE_BIND")
        .unwrap_or_else(|_| "127.0.0.1".into())
        .parse::<std::net::IpAddr>()?;
    let listener = TcpListener::bind((addr, port)).await?;
    eprintln!("Workspace listening on {}", listener.local_addr()?);
    let connections = Arc::new(Semaphore::new(4));
    loop {
        let slot = connections.clone().acquire_owned().await?;
        let (socket, _) = listener.accept().await?;
        let service = TowerToHyperService::new(app.clone());
        tokio::spawn(async move {
            let _slot = slot;
            let mut http = hyper::server::conn::http1::Builder::new();
            http.timer(TokioTimer::new())
                .header_read_timeout(Duration::from_secs(10))
                .max_buf_size(16384)
                .keep_alive(false);
            let _ = timeout(
                Duration::from_secs(120),
                http.serve_connection(TokioIo::new(socket), service),
            )
            .await;
        });
    }
}
