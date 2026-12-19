//! Store only structured, allow-listed metadata. Never serialize a request or response body.
use super::*;
use rusqlite::{params, Connection};
use serde::Serialize;

use rcua_protocol::RequestEntry as Entry;
#[derive(Default, Deserialize)]
pub struct Filter {
    #[serde(default)]
    kind: String,
    #[serde(default)]
    sort: String,
    #[serde(default)]
    client: String,
    #[serde(default)]
    origin: String,
    #[serde(default)]
    node: String,
    #[serde(default)]
    tool: String,
    #[serde(skip)]
    slow: i64,
    #[serde(skip)]
    large: i64,

    #[serde(default)]
    since: i64,
    #[serde(default)]
    until: Option<i64>,
    #[serde(default)]
    q: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    source: String,
    #[serde(default)]
    page: u32,
    #[serde(default)]
    limit: Option<u32>,
}
#[derive(Clone, Copy, Deserialize, Serialize)]
pub struct Limits {
    days: i64,
    mb: i64,
}

struct Database {
    conn: Connection,
    limits: Limits,
    last_clean: i64,
}
#[derive(Clone)]
pub struct Logs {
    database: Arc<Mutex<Option<Database>>>,
    writer: std::sync::mpsc::SyncSender<Entry>,
}
impl Database {
    fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        conn.execute_batch("PRAGMA auto_vacuum=INCREMENTAL; PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
 CREATE TABLE IF NOT EXISTS limits(days INTEGER,mb INTEGER);
 INSERT INTO limits SELECT 30,200 WHERE NOT EXISTS(SELECT 1 FROM limits);
 CREATE TABLE IF NOT EXISTS requests(id TEXT PRIMARY KEY,ts INTEGER,source TEXT,status TEXT,op TEXT,target TEXT,duration INTEGER,entry TEXT);
 CREATE INDEX IF NOT EXISTS recent ON requests(ts DESC);
 CREATE INDEX IF NOT EXISTS by_status ON requests(status,ts DESC);
 CREATE INDEX IF NOT EXISTS by_source ON requests(source,ts DESC);")?;
        // Older databases keep their original JSON and NULL measurements.
        if conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? < 1 {
            conn.execute_batch(
                "BEGIN;
            ALTER TABLE requests ADD COLUMN received INTEGER;
            ALTER TABLE requests ADD COLUMN sent INTEGER;
            ALTER TABLE requests ADD COLUMN image INTEGER;
            ALTER TABLE requests ADD COLUMN client TEXT;
            ALTER TABLE requests ADD COLUMN origin TEXT;
            ALTER TABLE requests ADD COLUMN node TEXT;
            ALTER TABLE requests ADD COLUMN trace TEXT;
            UPDATE requests SET origin=json_extract(entry,'$.origin');
            PRAGMA user_version=1; COMMIT;",
            )?;
        }
        let limits = conn.query_row("SELECT days,mb FROM limits", [], |r| {
            Ok(Limits {
                days: r.get(0)?,
                mb: r.get(1)?,
            })
        })?;
        let mut db = Self {
            conn,
            limits,
            last_clean: 0,
        };
        db.clean(true)?;
        Ok(db)
    }
    fn bytes(&self) -> Result<i64> {
        Ok(self.conn.query_row("SELECT (page_count-freelist_count)*page_size FROM pragma_page_count,pragma_freelist_count,pragma_page_size",[],|r|r.get(0))?)
    }
    fn clean(&mut self, force: bool) -> Result<()> {
        let now = Utc::now().timestamp_millis();
        if force || now - self.last_clean >= 86400000 {
            self.conn.execute(
                "DELETE FROM requests WHERE ts<?",
                [now - self.limits.days * 86400000],
            )?;
            self.last_clean = now;
        }
        let mut shrink = force;
        while self.bytes()? > self.limits.mb * 1048576 {
            if self.conn.execute("DELETE FROM requests WHERE rowid IN (SELECT rowid FROM requests ORDER BY ts LIMIT 500)",[])?==0 {break}
            shrink = true;
        }
        if shrink {
            self.conn.execute_batch("PRAGMA incremental_vacuum;")?;
        }
        Ok(())
    }
    fn insert(&mut self, batch: &[Entry]) -> Result<()> {
        let tx = self.conn.transaction()?;
        for e in batch {
            tx.execute(
                "INSERT INTO requests VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
                params![
                    e.id,
                    e.timestamp,
                    e.source,
                    e.status,
                    e.operation,
                    e.target,
                    e.duration,
                    serde_json::to_string(e)?,
                    e.request_bytes,
                    e.response_bytes,
                    e.image_bytes,
                    [
                        e.credential.as_deref(),
                        e.client_name.as_deref(),
                        e.client_id.as_deref()
                    ]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" "),
                    e.origin,
                    e.peer.as_ref().or(e.node.as_ref()),
                    e.trace_id
                ],
            )?;
        }
        tx.commit()?;
        self.clean(false)
    }
    fn list(&mut self, f: Filter) -> Result<Value> {
        self.clean(false)?;
        let limit = f.limit.unwrap_or(50).clamp(1, 500);
        let cond=" FROM requests WHERE ts>=?1 AND ts<=?2 AND (?3='' OR status=?3) AND (?4='' OR source=?4)
 AND (?5='' OR instr(lower(op||' '||target||' '||id||' '||coalesce(trace,'')||' '||coalesce(client,'')||' '||coalesce(origin,'')||' '||coalesce(node,'')),lower(?5))>0)
 AND (?6='' OR (?6='slow' AND duration>=?7) OR (?6='large' AND sent>=?8) OR (?6='images' AND image IS NOT NULL) OR (?6='noImages' AND image IS NULL))
 AND (?9='' OR instr(lower(client),lower(?9))>0) AND (?10='' OR origin=?10)
 AND (?11='' OR node=?11) AND (?12='' OR op=?12)";
        let args = params![
            f.since,
            f.until.unwrap_or(i64::MAX),
            f.status,
            f.source,
            f.q,
            f.kind,
            f.slow,
            f.large,
            f.client,
            f.origin,
            f.node,
            f.tool
        ];
        // Nearest-rank P95 over the complete filtered set, independent of pagination.
        let sql = format!(
            "SELECT count(*), count(*) FILTER (WHERE status='ok'),
            count(*) FILTER (WHERE status='blocked'), avg(duration), sum(received),
            sum(sent), sum(image), max(duration) FILTER (WHERE (pos-1)*100 < 95*n)
            FROM (SELECT status,duration,received,sent,image,
            row_number() OVER (ORDER BY duration) AS pos, count(*) OVER () AS n {cond})"
        );
        let stats = self.conn.query_row(&sql, args, |r| {
            Ok(json!({
                "total":r.get::<_,i64>(0)?,
                "success":r.get::<_,i64>(1)?,
                "blocked":r.get::<_,i64>(2)?,
                "avg":r.get::<_,Option<f64>>(3)?,
                "received":r.get::<_,Option<i64>>(4)?,
                "sent":r.get::<_,Option<i64>>(5)?,
                "image":r.get::<_,Option<i64>>(6)?,
                "p95":r.get::<_,Option<i64>>(7)?
            }))
        })?;
        let order = match f.sort.as_str() {
            "duration" => "duration DESC,",
            "received" => "received DESC,",
            "sent" => "sent DESC,",
            _ => "",
        };
        let mut stmt = self.conn.prepare(&format!(
            "SELECT entry{cond} ORDER BY {order}ts DESC,rowid DESC LIMIT {limit} OFFSET {}",
            u64::from(f.page) * u64::from(limit)
        ))?;
        let mut items = vec![];
        for row in stmt.query_map(args, |r| r.get::<_, String>(0))? {
            items.push(serde_json::from_str::<Entry>(&row?)?);
        }
        Ok(json!({"items":items,"stats":stats,"limits":self.limits,"bytes":self.bytes()?}))
    }
}
impl Logs {
    pub fn open(path: &Path, events: broadcast::Sender<MonitorWsMessage>) -> Self {
        let db = Database::open(path)
            .map_err(|e| tracing::error!("Request history unavailable: {e}"))
            .ok();
        let database = Arc::new(Mutex::new(db));
        let (writer, rx) = std::sync::mpsc::sync_channel::<Entry>(1024);
        let shared = database.clone();
        // Drain concurrent calls in a single transaction. Publish only after commit so
        // opening a detail or refreshing the activity view sees the same data.
        std::thread::spawn(move || loop {
            let first = match rx.recv_timeout(Duration::from_secs(3600)) {
                Ok(item) => item,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                Err(_) => {
                    if let Some(db) = shared.lock().as_mut() {
                        if let Err(err) = db.clean(false) {
                            tracing::error!("Log cleanup: {err}")
                        }
                    }
                    continue;
                }
            };
            let mut batch = vec![first];
            batch.extend(rx.try_iter().take(63));
            let result = shared.lock().as_mut().map(|db| db.insert(&batch));
            if let Some(Err(err)) = result {
                tracing::error!("Log write: {err}");
                continue;
            }
            if result.is_some() {
                for item in batch {
                    let _ = events.send(MonitorWsMessage::Request {
                        item: Box::new(item),
                    });
                }
            }
        });
        Self { database, writer }
    }
    fn enqueue(&self, entry: Entry) {
        if self.writer.try_send(entry).is_err() {
            tracing::error!("Request history writer unavailable or full")
        }
    }
    pub fn control(&self, state: RuntimeControlState) {
        if REQUEST.try_with(|_| ()).is_ok() {
            return;
        }
        let operation = match state {
            RuntimeControlState::Running => "control_resume",
            RuntimeControlState::Paused => "control_pause",
            RuntimeControlState::Killed => "control_kill",
        }
        .into();
        self.enqueue(new_entry("Desktop", String::new(), operation))
    }
    async fn run<F: FnOnce(&mut Database) -> Result<Value> + Send + 'static>(
        &self,
        f: F,
    ) -> Result<Json<Value>, (StatusCode, String)> {
        let db = self.clone();
        tokio::task::spawn_blocking(move || {
            let mut lock = db.database.lock();
            f(lock
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("history unavailable"))?)
        })
        .await
        .map_err(anyhow::Error::from)
        .and_then(|r| r)
        .map(Json)
        .map_err(|e| {
            tracing::error!("Request history: {e}");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "Request history unavailable".into(),
            )
        })
    }
}
pub async fn list(State(s): State<AppState>, Query(mut f): Query<Filter>) -> impl IntoResponse {
    let cfg = s.config.read().performance;
    f.slow = cfg.slow_ms as i64;
    f.large = (cfg.large_kib * 1024) as i64;
    s.logs.run(move |db| db.list(f)).await
}
pub async fn clear(State(s): State<AppState>) -> impl IntoResponse {
    s.logs
        .run(|db| {
            db.conn.execute("DELETE FROM requests", [])?;
            db.clean(true)?;
            db.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
            Ok(json!({}))
        })
        .await
}
pub async fn limits(State(s): State<AppState>, Json(l): Json<Limits>) -> Response {
    if !(1..=365).contains(&l.days) || !(10..=2048).contains(&l.mb) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    s.logs
        .run(move |db| {
            db.conn
                .execute("UPDATE limits SET days=?,mb=?", params![l.days, l.mb])?;
            db.limits = l;
            db.clean(true)?;
            Ok(json!(l))
        })
        .await
        .into_response()
}

tokio::task_local! {static REQUEST: std::cell::RefCell<Entry>;}
pub fn update(f: impl FnOnce(&mut Entry)) {
    let _ = REQUEST.try_with(|e| f(&mut e.borrow_mut()));
}
pub fn target(w: &rcua_protocol::WindowInfo) {
    update(|e| {
        e.target = format!(
            "PID {} · #{}",
            w.pid,
            w.window_id.parse::<u64>().unwrap_or_default()
        )
    })
}
pub fn actions(req: &GuiActAndObserveRequest) {
    use rcua_protocol::GuiAction::*;
    update(|e| {
        e.actions = req
            .actions
            .iter()
            .take(64)
            .map(|a| match a {
                Click { x, y, .. } => format!("click ({x}, {y})"),
                ClickA11y { .. } => "click_a11y".to_string(),
                SetValueA11y { value, .. } => format!("set_value_a11y ({})", value.chars().count()),
                InvokeMenu { path } => format!("invoke_menu ({})", path.len()),
                TypeText { text, .. } => format!("type_text ({})", text.chars().count()),
                _ => serde_json::to_value(a).unwrap_or_default()["type"]
                    .as_str()
                    .unwrap_or("action")
                    .to_string(),
            })
            .collect()
    })
}

pub fn web_actions(req: &rcua_protocol::WebActAndObserveRequest) {
    use rcua_protocol::WebAction::*;
    update(|e| {
        e.actions = req
            .actions
            .iter()
            .take(64)
            .map(|a| match a {
                Open { .. } => "open".to_string(),
                Click { double, .. } => if *double { "dblclick" } else { "click" }.to_string(),
                Fill { text, .. } => format!("fill ({})", text.chars().count()),
                Type { text, .. } => format!("type ({})", text.chars().count()),
                Press { .. } => "press".to_string(),
                Hover { .. } => "hover".to_string(),
                Select { values, .. } => format!("select ({})", values.len()),
                Check { checked, .. } => if *checked { "check" } else { "uncheck" }.to_string(),
                Scroll { .. } => "scroll".to_string(),
                WaitFor { .. } => "wait_for".to_string(),
                Eval { script } => format!("eval ({})", script.chars().count()),
                CookiesSet { .. } => "cookies_set".to_string(),
                StorageSet { .. } => "storage_set".to_string(),
                Dialog { accept, .. } => if *accept { "dialog_accept" } else { "dialog_dismiss" }.to_string(),
                Navigate { .. } => "navigate".to_string(),
                TabSwitch { .. } => "tab_switch".to_string(),
            })
            .collect()
    })
}
use axum::body::{Body, Bytes};
use http_body::Body as HttpBody;
use std::sync::atomic::{AtomicU64, Ordering};

struct Meter {
    body: Body,
    bytes: Arc<AtomicU64>,
    pending: Option<(Logs, Entry)>,
}
impl HttpBody for Meter {
    type Data = Bytes;
    type Error = axum::Error;
    fn size_hint(&self) -> http_body::SizeHint {
        self.body.size_hint()
    }
    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }
    fn poll_frame(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<http_body::Frame<Bytes>, axum::Error>>> {
        let frame = std::pin::Pin::new(&mut self.body).poll_frame(cx);
        if let std::task::Poll::Ready(Some(Ok(f))) = &frame {
            if let Some(data) = f.data_ref() {
                self.bytes.fetch_add(data.len() as u64, Ordering::Relaxed);
            }
        }
        frame
    }
}
impl Drop for Meter {
    fn drop(&mut self) {
        if let Some((logs, mut entry)) = self.pending.take() {
            entry.response_bytes = Some(self.bytes.load(Ordering::Relaxed));
            if !self.body.is_end_stream() {
                entry.status = "failed".into();
                entry.reason = "response_interrupted".into();
            }
            logs.enqueue(entry);
        }
    }
}
pub fn image(data: &str) {
    update(|e| {
        e.image_base64_bytes = Some(data.len() as u64);
        e.image_bytes = Some(
            (data.len() / 4 * 3).saturating_sub(data.len() - data.trim_end_matches('=').len())
                as u64,
        );
    })
}
pub async fn track(req: Request, next: Next, state: &AppState) -> Response {
    let path = req
        .extensions()
        .get::<axum::extract::MatchedPath>()
        .map(|p| p.as_str())
        .unwrap_or("");
    if path.starts_with("/api/requests")
        || matches!(
            path,
            "/api/node/info" | "/api/audit" | "/ws/monitor" | "/api/processes" | "/api/permissions"
        )
        || (req.method() == "GET"
            && matches!(
                path,
                "/api/config" | "/api/peers" | "/api/processes/{id}/logs"
            ))
    {
        return next.run(req).await;
    }
    let mcp = path == "/mcp";
    let origin = req
        .extensions()
        .get::<axum::extract::ConnectInfo<SocketAddr>>()
        .map(|x| x.0.ip().to_string())
        .unwrap_or_default();
    let start = Instant::now();
    let mut entry = new_entry(
        if mcp { "MCP" } else { "REST" },
        origin,
        if mcp {
            String::new()
        } else {
            path.trim_start_matches("/api/").replace('/', "_")
        },
    );
    let cfg = state.config.read().performance;
    entry.node = Some(state.config.read().node_name.clone());
    let h = req.headers();
    if cfg.log_client {
        entry.credential = identity::ACCESS.try_with(|(name, _)| name.clone()).ok();
        state.clients.identify(h, &mut entry);
        entry.via = h
            .get("x-rcua-via")
            .and_then(|v| v.to_str().ok())
            .and_then(identity::label);
    }
    entry.trace_id = Some(
        h.get("x-rcua-trace")
            .and_then(|v| v.to_str().ok()?.parse::<uuid::Uuid>().ok())
            .unwrap_or_else(uuid::Uuid::new_v4)
            .to_string(),
    );
    let read = Arc::new(AtomicU64::new(0));
    let req = if cfg.log_bytes {
        req.map(|body| {
            Body::new(Meter {
                body,
                bytes: read.clone(),
                pending: None,
            })
        })
    } else {
        req
    };
    let (((mut response, mut entry), denied), mut metrics) = rcua_gui::measure(
        rcua_policy::with_denial(REQUEST.scope(std::cell::RefCell::new(entry), async {
            let res = next.run(req).await;
            (res, REQUEST.with(|e| e.borrow().clone()))
        })),
    )
    .await;
    if entry.operation.is_empty() {
        return response;
    }
    if let Some(trace) = &entry.trace_id {
        response
            .headers_mut()
            .insert("x-rcua-trace", trace.parse().unwrap());
    }
    entry.http_status = Some(response.status().as_u16());
    if !cfg.log_timings {
        metrics.timings.clear();
    }
    if cfg.log_bytes {
        entry.request_bytes = Some(read.load(Ordering::Relaxed));
        if let Some(info) = &metrics.image_info {
            entry.image_bytes = Some(info.bytes as u64);
            entry.image_base64_bytes = Some(info.bytes.div_ceil(3) as u64 * 4);
        }
    } else {
        entry.image_bytes = None;
        entry.image_base64_bytes = None;
        metrics.image_info = None;
    }
    if metrics.capture_count > 0 || metrics.image_info.is_some() || !metrics.timings.is_empty() {
        entry.gui = Some(metrics);
    }
    entry.duration = start.elapsed().as_millis() as u64;
    if let Some(kind) = denied {
        entry.status = "blocked".into();
        entry.reason = kind
    } else if !response.status().is_success() {
        entry.status = "failed".into();
        entry.reason = response.status().to_string()
    }
    if cfg.log_bytes {
        entry.response_bytes = response.body().size_hint().exact();
        if entry.response_bytes.is_none() {
            return response.map(|body| {
                Body::new(Meter {
                    body,
                    bytes: Default::default(),
                    pending: Some((state.logs.clone(), entry)),
                })
            });
        }
    }
    state.logs.enqueue(entry);
    response
}
pub fn exit(code: i32, timeout: bool) {
    if timeout || code != 0 {
        update(|e| {
            e.status = "failed".into();
            e.reason = if timeout {
                "timeout".into()
            } else {
                format!("exit {code}")
            }
        })
    }
}

fn new_entry(source: &str, origin: String, operation: String) -> Entry {
    Entry {
        id: uuid::Uuid::new_v4().to_string(),
        timestamp: Utc::now().timestamp_millis(),
        source: source.into(),
        origin,
        operation,
        status: "ok".into(),
        duration: 0,
        target: String::new(),
        actions: vec![],
        reason: String::new(),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn migrate_original_schema_twice() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("old.db");
        let conn = Connection::open(&path)?;
        conn.execute_batch("CREATE TABLE requests(id TEXT PRIMARY KEY,ts INTEGER,source TEXT,status TEXT,op TEXT,target TEXT,duration INTEGER,entry TEXT);")?;
        conn.execute(
            "INSERT INTO requests VALUES('old',?1,'REST','ok','app_windows','',2,?2)",
            params![
                Utc::now().timestamp_millis(),
                r#"{"origin":"::1","id":"old","duration":2}"#
            ],
        )?;
        drop(conn);
        for _ in 0..2 {
            let mut db = Database::open(&path)?;
            let result = db.list(Filter {
                origin: "::1".into(),
                ..Default::default()
            })?;
            assert_eq!(result["items"][0]["id"], "old");
            assert!(result["stats"]["received"].is_null());
            assert_eq!(result["stats"]["p95"], 2);
        }
        Ok(())
    }
    #[test]
    fn filters_percentiles_and_legacy_rows() -> Result<()> {
        let mut db = Database::open(Path::new(":memory:"))?;
        let mut batch = vec![];
        for n in 1..=20 {
            let mut e = new_entry("MCP", "::1".into(), "gui_observe".into());
            e.duration = n;
            e.response_bytes = Some(n * 100);
            e.client_name = Some("Codex".into());
            batch.push(e);
        }
        db.insert(&batch)?;
        let res = db.list(Filter {
            sort: "sent".into(),
            client: "code".into(),
            ..Default::default()
        })?;
        assert_eq!(res["stats"]["p95"], 19);
        assert_eq!(res["stats"]["sent"], 21000);
        assert_eq!(res["items"][0]["response_bytes"], 2000);
        assert_eq!(
            db.list(Filter {
                kind: "large".into(),
                large: 2000,
                ..Default::default()
            })?["stats"]["total"],
            1
        );
        let old: Entry = serde_json::from_str(r#"{"duration":3}"#)?;
        assert_eq!(old.request_bytes, None);
        Ok(())
    }
    #[test]
    fn reopen_filter_page_and_expire() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("logs.sqlite3");
        let mut db = Database::open(&path)?;
        let mut batch = Vec::new();
        for i in 0..56 {
            let mut entry = new_entry("MCP", String::new(), "gui_act".into());
            entry.target = format!("PID {i}");
            entry.duration = 100;
            if i == 0 {
                entry.status = "blocked".into()
            }
            if i == 1 {
                entry.timestamp -= 31 * 86400000
            }
            batch.push(entry);
        }
        db.insert(&batch)?;
        drop(db);
        let mut db = Database::open(&path)?;
        let res = db.list(Filter {
            page: 1,
            ..Default::default()
        })?;
        assert_eq!(res["stats"]["total"], 55);
        assert_eq!(res["items"].as_array().unwrap().len(), 5);
        assert_eq!(res["stats"]["avg"], 100.0);
        let res = db.list(Filter {
            q: "pid 0".into(),
            status: "blocked".into(),
            ..Default::default()
        })?;
        assert_eq!(res["stats"]["blocked"], 1);
        assert_eq!(res["items"][0]["target"], "PID 0");
        Ok(())
    }

    #[tokio::test]
    async fn redacts_text_and_keys() {
        let req: GuiActAndObserveRequest = serde_json::from_value(json!({
        "actions":[
            {"type":"type_text","text":"隐私secret"},
            {"type":"set_value_a11y","a11y_id":"s00000001:2","value":"password123"},
            {"type":"hotkey","keys":["secret"]}
        ]
        }))
        .unwrap();
        REQUEST
            .scope(
                std::cell::RefCell::new(new_entry("MCP", String::new(), "gui_act".into())),
                async {
                    actions(&req);
                    REQUEST.with(|r| {
                        assert_eq!(
                            r.borrow().actions,
                            ["type_text (8)", "set_value_a11y (11)", "hotkey"]
                        )
                    });
                },
            )
            .await;

        let web_req: rcua_protocol::WebActAndObserveRequest = serde_json::from_value(json!({
            "actions": [
                {"type": "fill", "selector": "@e1", "text": "my-secret"},
                {"type": "cookies_set", "name": "sid", "value": "topsecret"},
                {"type": "eval", "script": "document.cookie"}
            ]
        }))
        .unwrap();
        REQUEST
            .scope(
                std::cell::RefCell::new(new_entry("MCP", String::new(), "web_act".into())),
                async {
                    web_actions(&web_req);
                    REQUEST.with(|r| {
                        assert_eq!(
                            r.borrow().actions,
                            ["fill (9)", "cookies_set", "eval (15)"]
                        )
                    });
                },
            )
            .await;
    }

    #[tokio::test]
    async fn concurrent_denials_stay_with_their_request() {
        let policy = PolicyEngine::new(Default::default());
        let ((_, blocked), (_, allowed)) = tokio::join!(
            rcua_policy::with_denial(async {
                policy.record_audit("path_guard", "private", false, None, None);
                tokio::task::yield_now().await
            }),
            rcua_policy::with_denial(tokio::task::yield_now())
        );
        assert_eq!(blocked.as_deref(), Some("path_guard"));
        assert!(allowed.is_none());
    }
}
