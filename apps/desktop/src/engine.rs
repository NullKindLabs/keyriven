//! Asynchronous bridge to the sibling `keyriven-engine` process.
//!
//! Contract (see README.md): one persistent child, UTF-8 JSON Lines on
//! pipes, exactly one response per request, stdout reserved for protocol,
//! engine diagnostics on stderr (inherited, never parsed here). Desktop
//! keeps working when the engine is absent and respawns it on demand.
//! Stale response ids are ignored by the caller. No shell is involved:
//! the binary path is resolved (env override → sibling of `keyriven` →
//! `PATH`) and exec'd directly. Protocol fields are never interpolated
//! into a shell command, and neither are engine output values.
//!
//! Threading: a reader thread owns the child's stdout and posts parsed
//! responses into an `mpsc` channel; the UI drains the channel from a
//! GLib timeout so the interface never blocks on the engine. Writes are
//! serialized behind a mutex and flushed immediately.

use serde::Deserialize;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Hard bound on one protocol line from the engine (defends the UI from a
/// misbehaving/buggy engine flooding memory).
pub const MAX_LINE_BYTES: usize = 1024 * 1024;
/// Bound on items accepted from one engine response.
pub const MAX_ITEMS: usize = 20;

/// Longest engine `search` handling the engine will legitimately take:
/// `search.timeout_ms` is clamped to at most 5_000 ms (engine
/// `crates/engine/src/config.rs`). A `search` never executes a confirmed
/// operation — it only returns instant/plain results or prepares a token.
pub const ENGINE_MAX_SEARCH_TIMEOUT: Duration = Duration::from_millis(5_000);
/// Longest confirmed shell `run` the engine will legitimately take:
/// `shell.timeout_ms` is clamped to at most 120_000 ms (engine
/// `config.rs`; its default is 5_000 ms, which is why a flat 5 s desktop
/// deadline raced the engine's own timeout).
pub const ENGINE_MAX_SHELL_TIMEOUT: Duration = Duration::from_millis(120_000);
/// Longest single MCP request during a confirmed `run`: `mcp.timeout_ms`
/// (and any per-server override) is clamped to at most 60_000 ms (engine
/// `config.rs`).
pub const ENGINE_MAX_MCP_TIMEOUT: Duration = Duration::from_millis(60_000);
/// Grace beyond the engine's own bound for it to return its result or its
/// own timeout/error response (plus the UI's 50 ms poll) before the desktop
/// declares a timeout. The desktop deadline is only a safety net for a hung
/// engine; it must never fire first on a legitimate operation. (Written as
/// millisecond literals because `Duration` addition is not const-stable;
/// the tests pin both deadlines to engine-maximum-plus-grace.)
const RESPONSE_TIMEOUT_GRACE_MS: u64 = 10_000;
/// How long the UI waits for a `search` response: beyond every search
/// duration the engine is configured to support (5 s maximum), never the
/// old flat 5 s that raced an at-the-limit engine response.
pub const SEARCH_TIMEOUT: Duration = Duration::from_millis(5_000 + RESPONSE_TIMEOUT_GRACE_MS);
/// How long the UI waits for a confirmed `run` response: beyond the largest
/// duration the engine is configured to support for one operation (shell
/// 120 s; MCP 60 s) so longer confirmed operations are not dropped.
pub const RUN_TIMEOUT: Duration = Duration::from_millis(120_000 + RESPONSE_TIMEOUT_GRACE_MS);

/// Which engine operation is in flight, selecting its response deadline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PendingKind {
    Search,
    Run,
}

impl PendingKind {
    /// Desktop deadline for this kind of request.
    pub fn timeout(&self) -> Duration {
        match self {
            PendingKind::Search => SEARCH_TIMEOUT,
            PendingKind::Run => RUN_TIMEOUT,
        }
    }

    /// Whether a request started at `started` has passed its deadline by
    /// `now`. Strictly greater-than, mirroring the previous poll check: at
    /// exactly the deadline the request is still in flight.
    pub fn timed_out(&self, started: Instant, now: Instant) -> bool {
        now.checked_duration_since(started)
            .is_some_and(|elapsed| elapsed > self.timeout())
    }

    /// User-facing notice when the deadline passes. A `search` has no side
    /// effects, so a neutral notice is enough. A `run` was explicitly
    /// confirmed and may have executed (or may still be executing) on the
    /// engine side even though no response arrived, so the notice must warn
    /// that it may have run and be checked before repeating — it must never
    /// suggest simply trying/running it again.
    pub fn timeout_message(&self) -> String {
        match self {
            PendingKind::Search => format!(
                "Engine search timed out after {}s — no results received",
                self.timeout().as_secs()
            ),
            PendingKind::Run => format!(
                "Confirmed operation timed out after {}s — it may have run or may still \
                 be running. Check its effects before repeating it; do not repeat it blindly.",
                self.timeout().as_secs()
            ),
        }
    }

    /// User-facing notice when the engine exits with this kind of request
    /// in flight. Same rule as [`PendingKind::timeout_message`]: for a
    /// `run` the outcome is unknown, so warn instead of implying the next
    /// query will simply restart and retry it.
    pub fn exited_message(&self) -> String {
        match self {
            PendingKind::Search => {
                "Engine exited — it will restart on your next engine (/ = > @) query".to_string()
            }
            PendingKind::Run => {
                "Engine exited during the confirmed operation — it may have run or \
                 partially run. Check its effects before repeating it; do not repeat it blindly."
                    .to_string()
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Copy,
    Display,
    Confirm,
}

impl Action {
    pub fn parse(s: &str) -> Option<Action> {
        match s {
            "copy" => Some(Action::Copy),
            "display" => Some(Action::Display),
            "confirm" => Some(Action::Confirm),
            _ => None,
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            Action::Copy => "copy",
            Action::Display => "display",
            Action::Confirm => "confirm",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineItem {
    pub title: String,
    pub subtitle: String,
    pub action: Action,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineResponse {
    pub id: u64,
    pub items: Vec<EngineItem>,
    pub error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawResponse {
    id: u64,
    #[serde(default)]
    items: Vec<RawItem>,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawItem {
    title: String,
    subtitle: String,
    action: String,
    value: String,
}

/// Parse one response line, enforcing the exact contract shape: unsigned
/// integer `id`, string `items[].title/subtitle/action/value`, optional
/// string `error`. Items with unknown actions are dropped (bounded), and
/// the result is truncated to [`MAX_ITEMS`].
pub fn parse_response(line: &str) -> Result<EngineResponse, String> {
    let raw: RawResponse =
        serde_json::from_str(line).map_err(|e| format!("invalid engine response: {e}"))?;
    let items = raw
        .items
        .into_iter()
        .filter_map(|it| {
            Action::parse(&it.action).map(|action| EngineItem {
                title: it.title,
                subtitle: it.subtitle,
                action,
                value: it.value,
            })
        })
        .take(MAX_ITEMS)
        .collect();
    Ok(EngineResponse {
        id: raw.id,
        items,
        error: raw.error,
    })
}

pub fn serialize_search(id: u64, query: &str) -> String {
    serde_json::json!({"id": id, "op": "search", "query": query}).to_string()
}

pub fn serialize_run(id: u64, value: &str) -> String {
    serde_json::json!({"id": id, "op": "run", "value": value}).to_string()
}

/// Resolve the engine binary: `$KEYRIVEN_ENGINE_PATH` (testing/overrides),
/// then a sibling `keyriven-engine` next to this executable, then `PATH`.
pub fn resolve_engine_path() -> Option<PathBuf> {
    if let Some(v) = std::env::var_os("KEYRIVEN_ENGINE_PATH") {
        if !v.is_empty() {
            let p = PathBuf::from(&v);
            if is_executable(&p) {
                return Some(p);
            }
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join("keyriven-engine");
            if is_executable(&sibling) {
                return Some(sibling);
            }
        }
    }
    find_on_path("keyriven-engine")
}

fn is_executable(p: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    p.metadata()
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if is_executable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

#[derive(Debug)]
pub enum EngineEvent {
    Response(EngineResponse),
    /// The child exited (or EOF); the next request will respawn it.
    Exited,
}

struct Inner {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
}

pub struct EngineClient {
    inner: Mutex<Inner>,
    next_id: Mutex<u64>,
    tx: Sender<EngineEvent>,
    rx: Receiver<EngineEvent>,
}

impl Default for EngineClient {
    fn default() -> Self {
        EngineClient::new()
    }
}

impl EngineClient {
    /// Create a client without spawning anything (spawn is lazy, on the
    /// first request, so startup and plain local searches stay fast).
    pub fn new() -> EngineClient {
        let (tx, rx) = channel::<EngineEvent>();
        EngineClient {
            inner: Mutex::new(Inner {
                child: None,
                stdin: None,
            }),
            next_id: Mutex::new(1),
            tx,
            rx,
        }
    }

    /// Drain one pending event without blocking (used by the UI poll).
    pub fn try_recv(&self) -> Option<EngineEvent> {
        self.rx.try_recv().ok()
    }

    /// Blocking receive with timeout (used by tests).
    pub fn recv_timeout(&self, timeout: Duration) -> Result<EngineEvent, RecvTimeoutError> {
        self.rx.recv_timeout(timeout)
    }

    /// Send a `search` request. Returns the request id, or a readable
    /// error when no engine is available / the write fails. Respawn of a
    /// dead engine is attempted exactly once per call.
    pub fn search(&self, query: &str) -> Result<u64, String> {
        let id = self.allocate_id();
        self.send_line(&serialize_search(id, query))?;
        Ok(id)
    }

    /// Send a `run` request with an opaque engine token, unchanged.
    pub fn run(&self, value: &str) -> Result<u64, String> {
        let id = self.allocate_id();
        self.send_line(&serialize_run(id, value))?;
        Ok(id)
    }

    fn allocate_id(&self) -> u64 {
        let mut next = self.next_id.lock().unwrap();
        let id = *next;
        *next = next.wrapping_add(1).max(1);
        id
    }

    fn send_line(&self, line: &str) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap();
        self.ensure_running(&mut inner)?;
        let stdin = inner
            .stdin
            .as_mut()
            .ok_or_else(|| "keyriven-engine stdin unavailable".to_string())?;
        stdin
            .write_all(line.as_bytes())
            .and_then(|_| stdin.write_all(b"\n"))
            .and_then(|_| stdin.flush())
            .map_err(|e| format!("failed to write to keyriven-engine: {e}"))
    }

    fn ensure_running(&self, inner: &mut Inner) -> Result<(), String> {
        if let Some(child) = inner.child.as_mut() {
            match child.try_wait() {
                Ok(Some(_)) => {
                    inner.child = None;
                    inner.stdin = None;
                }
                Ok(None) => return Ok(()),
                Err(_) => {
                    inner.child = None;
                    inner.stdin = None;
                }
            }
        }
        let path = resolve_engine_path().ok_or_else(|| {
            "keyriven-engine not found (looked next to keyriven and on PATH)".to_string()
        })?;
        // stderr is inherited: engine diagnostics never pollute protocol stdout.
        // Never log protocol fields.
        let mut child = Command::new(&path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| format!("failed to start keyriven-engine: {e}"))?;
        let mut stdout = child.stdout.take().expect("stdout piped");
        let stdin = child.stdin.take().expect("stdin piped");
        let tx = self.tx.clone();
        std::thread::spawn(move || reader_loop(&mut stdout, tx));
        inner.child = Some(child);
        inner.stdin = Some(stdin);
        Ok(())
    }
}

/// Read newline-delimited protocol messages with a hard size bound. An
/// over-long line is discarded up to its newline instead of growing memory.
fn reader_loop(stdout: &mut impl Read, tx: Sender<EngineEvent>) {
    let mut buf: Vec<u8> = Vec::with_capacity(8192);
    let mut chunk = [0u8; 8192];
    let mut discarding = false;
    loop {
        match stdout.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                for &byte in &chunk[..n] {
                    if byte == b'\n' {
                        if !discarding {
                            if let Ok(line) = std::str::from_utf8(&buf) {
                                let line = line.trim_end_matches('\r');
                                if !line.trim().is_empty() {
                                    match parse_response(line) {
                                        Ok(resp) => {
                                            if tx.send(EngineEvent::Response(resp)).is_err() {
                                                return;
                                            }
                                        }
                                        Err(_) => {
                                            // Malformed line: skip it. The
                                            // caller correlates by id anyway,
                                            // so a bad line cannot be trusted.
                                        }
                                    }
                                }
                            }
                        }
                        buf.clear();
                        discarding = false;
                    } else if !discarding {
                        buf.push(byte);
                        if buf.len() > MAX_LINE_BYTES {
                            discarding = true;
                            buf.clear();
                        }
                    }
                }
            }
            Err(_) => break,
        }
    }
    let _ = tx.send(EngineEvent::Exited);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn parse_contract_example() {
        let resp = parse_response(
            r#"{"id":1,"items":[{"title":"4","subtitle":"Calculator","action":"copy","value":"4"}],"error":null}"#,
        )
        .unwrap();
        assert_eq!(resp.id, 1);
        assert_eq!(resp.items.len(), 1);
        assert_eq!(resp.items[0].action, Action::Copy);
        assert_eq!(resp.items[0].value, "4");
        assert_eq!(resp.error, None);
    }

    #[test]
    fn parse_error_envelope() {
        let resp = parse_response(r#"{"id":2,"items":[],"error":"Readable message"}"#).unwrap();
        assert_eq!(resp.error.as_deref(), Some("Readable message"));
    }

    #[test]
    fn unknown_actions_dropped_and_items_bounded() {
        let many: String = (0..30)
            .map(|i| format!(r#"{{"title":"t{i}","subtitle":"s","action":"explode","value":"v"}}"#))
            .collect::<Vec<_>>()
            .join(",");
        let resp = parse_response(&format!(r#"{{"id":1,"items":[{many}],"error":null}}"#)).unwrap();
        assert!(resp.items.is_empty());

        let many_copy: String = (0..30)
            .map(|i| format!(r#"{{"title":"t{i}","subtitle":"s","action":"copy","value":"v"}}"#))
            .collect::<Vec<_>>()
            .join(",");
        let resp =
            parse_response(&format!(r#"{{"id":1,"items":[{many_copy}],"error":null}}"#)).unwrap();
        assert_eq!(resp.items.len(), MAX_ITEMS);
    }

    #[test]
    fn reject_malformed() {
        assert!(parse_response("not json").is_err());
        assert!(parse_response(r#"{"id":-1,"items":[]}"#).is_err()); // unsigned ids only
        assert!(parse_response(
            r#"{"id":1,"items":[{"title":1,"subtitle":"s","action":"copy","value":"v"}]}"#
        )
        .is_err());
        assert!(parse_response(r#"{"items":[]}"#).is_err()); // id required
    }

    #[test]
    fn serialize_exact_shape() {
        assert_eq!(
            serialize_search(1, "= 2+2"),
            r#"{"id":1,"op":"search","query":"= 2+2"}"#
        );
        assert_eq!(
            serialize_run(2, "opaque engine token"),
            r#"{"id":2,"op":"run","value":"opaque engine token"}"#
        );
    }

    #[test]
    fn reader_loop_parses_lines_and_survives_garbage() {
        let data = b"garbage line\n{\"id\":7,\"items\":[],\"error\":null}\n{\"id\":8,\"items\":[{\"title\":\"x\",\"subtitle\":\"y\",\"action\":\"display\",\"value\":\"z\"}],\"error\":null}\n".to_vec();
        let (tx, rx) = channel::<EngineEvent>();
        let mut cursor = Cursor::new(data);
        reader_loop(&mut cursor, tx);
        match rx.recv_timeout(Duration::from_secs(2)).unwrap() {
            EngineEvent::Response(r) => assert_eq!(r.id, 7),
            other => panic!("expected response 7, got {other:?}"),
        }
        match rx.recv_timeout(Duration::from_secs(2)).unwrap() {
            EngineEvent::Response(r) => assert_eq!(r.items[0].value, "z"),
            other => panic!("expected response 8, got {other:?}"),
        }
    }

    #[test]
    fn deadlines_exceed_engine_config_maxima() {
        // Engine config.rs clamps: search.timeout_ms <= 5_000,
        // shell.timeout_ms <= 120_000, mcp.timeout_ms <= 60_000. Desktop
        // deadlines must sit beyond those maxima (with grace) so a
        // legitimate at-the-limit engine response — including the engine's
        // own timeout/error at the default 5 s shell bound — is never raced
        // or dropped by a flat desktop deadline.
        assert_eq!(ENGINE_MAX_SEARCH_TIMEOUT, Duration::from_millis(5_000));
        assert_eq!(ENGINE_MAX_SHELL_TIMEOUT, Duration::from_millis(120_000));
        assert_eq!(ENGINE_MAX_MCP_TIMEOUT, Duration::from_millis(60_000));

        assert_eq!(SEARCH_TIMEOUT, Duration::from_secs(15));
        assert_eq!(
            SEARCH_TIMEOUT,
            ENGINE_MAX_SEARCH_TIMEOUT + Duration::from_secs(10)
        );
        assert!(SEARCH_TIMEOUT > ENGINE_MAX_SEARCH_TIMEOUT);

        assert_eq!(RUN_TIMEOUT, Duration::from_secs(130));
        assert_eq!(
            RUN_TIMEOUT,
            ENGINE_MAX_SHELL_TIMEOUT.max(ENGINE_MAX_MCP_TIMEOUT) + Duration::from_secs(10)
        );
        assert!(RUN_TIMEOUT > ENGINE_MAX_SHELL_TIMEOUT);
        assert!(RUN_TIMEOUT > ENGINE_MAX_MCP_TIMEOUT);
        assert!(RUN_TIMEOUT > Duration::from_secs(5));
        assert!(RUN_TIMEOUT > SEARCH_TIMEOUT);
    }

    #[test]
    fn pending_kind_selects_its_deadline() {
        assert_eq!(PendingKind::Search.timeout(), SEARCH_TIMEOUT);
        assert_eq!(PendingKind::Run.timeout(), RUN_TIMEOUT);

        let start = Instant::now();
        // An operation taking exactly the engine's maximum supported time
        // has not timed out on the desktop side (no 5 s race).
        assert!(!PendingKind::Search.timed_out(start, start + ENGINE_MAX_SEARCH_TIMEOUT));
        assert!(!PendingKind::Run.timed_out(start, start + ENGINE_MAX_SHELL_TIMEOUT));
        assert!(!PendingKind::Run.timed_out(start, start + ENGINE_MAX_MCP_TIMEOUT));
        // A longer confirmed operation (e.g. 60 s) is not dropped either.
        assert!(!PendingKind::Run.timed_out(start, start + Duration::from_secs(60)));
        // At exactly the desktop deadline it is still in flight; past it,
        // it has timed out.
        assert!(!PendingKind::Run.timed_out(start, start + RUN_TIMEOUT));
        assert!(!PendingKind::Search.timed_out(start, start + SEARCH_TIMEOUT));
        assert!(
            PendingKind::Search.timed_out(start, start + SEARCH_TIMEOUT + Duration::from_secs(1))
        );
        assert!(PendingKind::Run.timed_out(start, start + RUN_TIMEOUT + Duration::from_secs(1)));
    }

    #[test]
    fn timeout_feedback_never_suggests_rerunning() {
        let search = PendingKind::Search.timeout_message();
        let run = PendingKind::Run.timeout_message();
        assert!(search.contains("15s"), "{search}");
        assert!(run.contains("130s"), "{run}");
        assert_ne!(search, run);
        // The confirmed operation may have executed despite no response:
        // warn that it may have run and must be checked before repeating.
        assert!(run.contains("may have run"), "{run}");
        assert!(run.contains("before repeating it"), "{run}");
        for notice in [&search, &run, &PendingKind::Run.exited_message()] {
            let lower = notice.to_lowercase();
            assert!(!lower.contains("try again"), "{notice}");
            assert!(!lower.contains("please rerun"), "{notice}");
            assert!(!lower.contains("run it again"), "{notice}");
        }
        let exited_run = PendingKind::Run.exited_message();
        assert!(exited_run.contains("may have run"), "{exited_run}");
        assert!(exited_run.contains("before repeating it"), "{exited_run}");
        assert!(
            PendingKind::Search.exited_message().contains("restart"),
            "search exit keeps the harmless restart notice"
        );
    }

    #[test]
    fn client_without_engine_errors_readably() {
        let _guard = ENV_LOCK.lock().unwrap();
        // Point PATH at an empty dir and clear the overrides: resolution must
        // fail with a readable message, and the desktop stays usable.
        let saved_new = std::env::var_os("KEYRIVEN_ENGINE_PATH");
        std::env::set_var("KEYRIVEN_ENGINE_PATH", "/nonexistent/keyriven-engine");
        let client = EngineClient::new();
        let err = client.search("=1+1").unwrap_err();
        assert!(err.contains("not found"), "{err}");
        match saved_new {
            Some(v) => std::env::set_var("KEYRIVEN_ENGINE_PATH", v),
            None => std::env::remove_var("KEYRIVEN_ENGINE_PATH"),
        }
    }
}
