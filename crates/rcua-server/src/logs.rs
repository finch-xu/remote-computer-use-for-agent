//! Store only structured, allow-listed metadata. Never serialize a request or response body.
use super::*;
use rusqlite::{params, Connection};
use serde::Serialize;

use rcua_protocol::RequestEntry as Entry;
#[derive(Default, Deserialize)]
pub struct Filter {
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
    writer: std::sync::mpsc::SyncSender<Pending>,
}
struct Pending {
    entry: Entry,
    done: Option<tokio::sync::oneshot::Sender<()>>,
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
    fn insert(&mut self, batch: &[Pending]) -> Result<()> {
        let tx = self.conn.transaction()?;
        for Pending { entry: e, .. } in batch {
            tx.execute(
                "INSERT INTO requests VALUES(?,?,?,?,?,?,?,?)",
                params![
                    e.id,
                    e.timestamp,
                    e.source,
                    e.status,
                    e.operation,
                    e.target,
                    e.duration,
                    serde_json::to_string(e)?
                ],
            )?;
        }
        tx.commit()?;
        self.clean(false)
    }
    fn list(&mut self, f: Filter) -> Result<Value> {
        self.clean(false)?;
        let limit = f.limit.unwrap_or(50).clamp(1, 500);
        let cond=" FROM requests WHERE ts>=?1 AND ts<=?2 AND (?3='' OR status=?3) AND (?4='' OR source=?4) AND (?5='' OR instr(lower(op||' '||target||' '||id),lower(?5))>0)";
        let args = params![
            f.since,
            f.until.unwrap_or(i64::MAX),
            f.status,
            f.source,
            f.q
        ];
        let stats=self.conn.query_row(&format!("SELECT count(*),count(case when status='ok' then 1 end),count(case when status='blocked' then 1 end),avg(duration){cond}"),args,|r| Ok(json!({"total":r.get::<_,i64>(0)?,"success":r.get::<_,i64>(1)?,"blocked":r.get::<_,i64>(2)?,"avg":r.get::<_,Option<f64>>(3)?})))?;
        let mut stmt = self.conn.prepare(&format!(
            "SELECT entry{cond} ORDER BY ts DESC,rowid DESC LIMIT {limit} OFFSET {}",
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
        let (writer, rx) = std::sync::mpsc::sync_channel::<Pending>(1024);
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
                    let _ = events.send(MonitorWsMessage::Request { item: item.entry });
                    if let Some(done) = item.done {
                        let _ = done.send(());
                    }
                }
            }
        });
        Self { database, writer }
    }
    fn enqueue(&self, entry: Entry, done: Option<tokio::sync::oneshot::Sender<()>>) {
        if self.writer.try_send(Pending { entry, done }).is_err() {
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
        self.enqueue(new_entry("Desktop", String::new(), operation), None)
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
pub async fn list(State(s): State<AppState>, Query(f): Query<Filter>) -> impl IntoResponse {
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
                TypeText { text } => format!("type_text ({})", text.chars().count()),
                _ => serde_json::to_value(a).unwrap_or_default()["type"]
                    .as_str()
                    .unwrap_or("action")
                    .to_string(),
            })
            .collect()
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
    let entry = new_entry(
        if mcp { "MCP" } else { "REST" },
        origin,
        if mcp {
            String::new()
        } else {
            path.trim_start_matches("/api/").replace('/', "_")
        },
    );
    let ((response, mut entry), denied) =
        rcua_policy::with_denial(REQUEST.scope(std::cell::RefCell::new(entry), async {
            let res = next.run(req).await;
            (res, REQUEST.with(|e| e.borrow().clone()))
        }))
        .await;
    if entry.operation.is_empty() {
        return response;
    }
    entry.duration = start.elapsed().as_millis() as u64;
    if let Some(kind) = denied {
        entry.status = "blocked".into();
        entry.reason = kind
    } else if !response.status().is_success() {
        entry.status = "failed".into();
        entry.reason = response.status().to_string()
    }
    let (done, ready) = tokio::sync::oneshot::channel();
    state.logs.enqueue(entry, Some(done));
    let _ = ready.await;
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
            batch.push(Pending { entry, done: None });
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
        "actions":[{"type":"type_text","text":"隐私secret"},{"type":"hotkey","keys":["secret"]}]
        }))
        .unwrap();
        REQUEST
            .scope(
                std::cell::RefCell::new(new_entry("MCP", String::new(), "gui_act".into())),
                async {
                    actions(&req);
                    REQUEST.with(|r| assert_eq!(r.borrow().actions, ["type_text (8)", "hotkey"]));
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
