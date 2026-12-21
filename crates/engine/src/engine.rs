use crate::calculator;
use crate::commands;
use crate::config::{Config, RuntimePaths};
use crate::history::History;
use crate::mcp::McpManager;
use crate::protocol::{parse_request, Item, Request, Response};
use crate::search;
use crate::util::{read_line_bounded, truncate_output, truncate_text, LineRead};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::{self, BufRead, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug)]
enum PendingAction {
    Shell {
        command: String,
    },
    Mcp {
        server: String,
        tool: String,
        arguments: Value,
    },
}

#[derive(Debug)]
struct PendingEntry {
    action: PendingAction,
    created_at: Instant,
    expires_at: Instant,
}

pub struct Engine {
    config: Config,
    history: History,
    mcp: McpManager,
    pending: HashMap<String, PendingEntry>,
}

static TOKEN_COUNTER: AtomicU64 = AtomicU64::new(0);

fn random_token() -> String {
    let mut bytes = [0u8; 16];
    let filled = std::fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .is_ok();
    if !filled {
        let counter = TOKEN_COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let mut state = nanos
            ^ ((std::process::id() as u128) << 64)
            ^ ((counter as u128) << 16)
            ^ 0x9e37_79b9_7f4a_7c15_u128;
        for chunk in bytes.chunks_mut(8) {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            chunk.copy_from_slice(&(state as u64).to_le_bytes());
        }
    } else {
        TOKEN_COUNTER.fetch_add(1, Ordering::Relaxed);
    }
    let mut token = String::with_capacity(36);
    token.push_str("act_");
    for byte in bytes {
        let _ = write!(&mut token, "{byte:02x}");
    }
    token
}

impl Engine {
    /// Load config from runtime paths, load history and discover MCP servers.
    /// Returns non-fatal diagnostics meant for stderr.
    pub fn bootstrap(paths: &RuntimePaths) -> (Self, Vec<String>) {
        let mut diagnostics = Vec::new();
        let config = match &paths.config_path {
            Some(path) => match std::fs::read_to_string(path) {
                Ok(text) => match Config::from_json_str(&text) {
                    Ok(config) => config,
                    Err(err) => {
                        diagnostics.push(format!(
                            "config could not be parsed ({}); using defaults",
                            truncate_text(&err, 120)
                        ));
                        Config::default().sanitized()
                    }
                },
                Err(err) if err.kind() == io::ErrorKind::NotFound => Config::default().sanitized(),
                Err(err) => {
                    diagnostics.push(format!(
                        "config could not be read ({}); using defaults",
                        err.kind()
                    ));
                    Config::default().sanitized()
                }
            },
            None => Config::default().sanitized(),
        };
        let (engine, startup_diagnostics) = Self::discover(config, &paths.data_dir);
        diagnostics.extend(startup_diagnostics);
        (engine, diagnostics)
    }

    /// Build an engine from an explicit configuration and data directory.
    pub fn discover(config: Config, data_dir: &Path) -> (Self, Vec<String>) {
        let config = config.sanitized();
        let mut diagnostics = Vec::new();
        let history_path = data_dir.join("history.json");
        let (history, history_diag) = History::load(
            history_path,
            config.history.enabled,
            config.history.max_entries,
        );
        if let Some(diag) = history_diag {
            diagnostics.push(diag);
        }
        let (mcp, mcp_diagnostics) = McpManager::discover(&config.mcp);
        diagnostics.extend(mcp_diagnostics);
        let engine = Self {
            config,
            history,
            mcp,
            pending: HashMap::new(),
        };
        (engine, diagnostics)
    }

    pub fn max_line_bytes(&self) -> usize {
        self.config.limits.max_line_bytes
    }

    pub fn error_response(&self, id: u64, message: &str) -> Response {
        Response::error_bounded(id, message, self.config.error_limit())
    }

    pub fn handle_line(&mut self, line: &str) -> Response {
        match parse_request(line) {
            Ok(request) => self.handle_request(request),
            Err(err) => self.error_response(err.id, &err.message),
        }
    }

    pub fn handle_request(&mut self, request: Request) -> Response {
        match request {
            Request::Search { id, query } => {
                if query.len() > self.config.limits.max_query_bytes {
                    return self.error_response(
                        id,
                        &format!(
                            "Query exceeds maximum length of {} bytes",
                            self.config.limits.max_query_bytes
                        ),
                    );
                }
                self.handle_search(id, &query)
            }
            Request::Run { id, value } => {
                if value.len() > self.config.limits.max_value_bytes {
                    return self.error_response(
                        id,
                        &format!(
                            "Run value exceeds maximum length of {} bytes",
                            self.config.limits.max_value_bytes
                        ),
                    );
                }
                self.handle_run(id, &value)
            }
        }
    }

    fn handle_search(&mut self, id: u64, raw_query: &str) -> Response {
        let query = raw_query.trim();
        if query.is_empty() {
            return Response::ok(id, Vec::new());
        }
        if let Some(expression) = query.strip_prefix('=') {
            return match calculator::evaluate(expression) {
                Ok(result) => {
                    let result = truncate_text(&result, self.config.limits.max_title_bytes);
                    let item = Item::copy(result.clone(), "Calculator", result);
                    Response::ok(id, vec![item])
                }
                // Incomplete or invalid calculations simply yield no result
                // while the user is still typing.
                Err(_) => Response::ok(id, Vec::new()),
            };
        }
        if let Some(rest) = query.strip_prefix('>') {
            return self.prepare_shell(id, rest.trim());
        }
        if let Some(rest) = query.strip_prefix('@') {
            return self.prepare_mcp(id, rest.trim());
        }
        if query.starts_with('?') {
            return self.error_response(id, "AI queries are handled by the desktop application");
        }
        let items = search::search_files(query, &self.config, &mut self.history);
        Response::ok(id, items)
    }

    fn prepare_shell(&mut self, id: u64, command: &str) -> Response {
        if !self.config.shell.enabled {
            return self.error_response(id, "Shell commands are disabled in configuration");
        }
        if command.is_empty() {
            return Response::ok(id, Vec::new());
        }
        if command.len() > self.config.shell.max_command_bytes {
            return self.error_response(
                id,
                &format!(
                    "Shell command exceeds maximum length of {} bytes",
                    self.config.shell.max_command_bytes
                ),
            );
        }
        if command.contains('\0') {
            return self.error_response(id, "Shell command contains NUL");
        }
        let token = self.store_pending(PendingAction::Shell {
            command: command.to_owned(),
        });
        let title = truncate_text(
            &format!("Run shell command: {command}"),
            self.config.limits.max_title_bytes,
        );
        let subtitle = truncate_text(
            &format!(
                "Shell command · press Enter to confirm · timeout {} ms",
                self.config.shell.timeout_ms
            ),
            self.config.limits.max_subtitle_bytes,
        );
        Response::ok(id, vec![Item::confirm(title, subtitle, token)])
    }

    fn prepare_mcp(&mut self, id: u64, rest: &str) -> Response {
        if rest.is_empty() {
            return Response::ok(id, Vec::new());
        }
        let mut parts = rest.splitn(2, char::is_whitespace);
        let identifier = parts.next().unwrap_or("").trim();
        let arguments_text = parts.next().unwrap_or("").trim();
        if identifier.is_empty() {
            return Response::ok(id, Vec::new());
        }
        let (server, tool, description) = match self.mcp.resolve(identifier) {
            Ok(tool) => (
                tool.server.clone(),
                tool.name.clone(),
                tool.description.clone(),
            ),
            Err(message) => return self.error_response(id, &message),
        };
        let arguments: Value = if arguments_text.is_empty() {
            json!({})
        } else {
            match serde_json::from_str::<Value>(arguments_text) {
                Ok(value) if value.is_object() => value,
                Ok(_) => {
                    return self.error_response(id, "MCP tool arguments must be a JSON object")
                }
                Err(_) => {
                    return self.error_response(
                        id,
                        &format!("Invalid JSON arguments for MCP tool {identifier}"),
                    )
                }
            }
        };
        let token = self.store_pending(PendingAction::Mcp {
            server: server.clone(),
            tool: tool.clone(),
            arguments: arguments.clone(),
        });
        let args_preview = serde_json::to_string(&arguments).unwrap_or_default();
        let description = description.trim();
        let subtitle_raw = if description.is_empty() {
            format!("MCP · {server}.{tool} · arguments {args_preview}")
        } else {
            format!("MCP · {description} · arguments {args_preview}")
        };
        let title = truncate_text(
            &format!("Call MCP tool {server}.{tool}"),
            self.config.limits.max_title_bytes,
        );
        let subtitle = truncate_text(&subtitle_raw, self.config.limits.max_subtitle_bytes);
        Response::ok(id, vec![Item::confirm(title, subtitle, token)])
    }

    fn store_pending(&mut self, action: PendingAction) -> String {
        let now = Instant::now();
        self.pending.retain(|_, entry| entry.expires_at > now);
        while self.pending.len() >= self.config.limits.pending_actions {
            let oldest = self
                .pending
                .iter()
                .min_by_key(|(_, entry)| entry.created_at)
                .map(|(token, _)| token.clone());
            match oldest {
                Some(token) => {
                    self.pending.remove(&token);
                }
                None => break,
            }
        }
        let mut token = random_token();
        while self.pending.contains_key(&token) {
            token = random_token();
        }
        let ttl = Duration::from_millis(self.config.limits.pending_ttl_ms);
        self.pending.insert(
            token.clone(),
            PendingEntry {
                action,
                created_at: now,
                expires_at: now + ttl,
            },
        );
        token
    }

    fn handle_run(&mut self, id: u64, value: &str) -> Response {
        let now = Instant::now();
        self.pending.retain(|_, entry| entry.expires_at > now);
        let Some(entry) = self.pending.remove(value) else {
            return self.error_response(id, "Unknown or expired action token");
        };
        match entry.action {
            PendingAction::Shell { command } => {
                match commands::run_shell(&command, &self.config.shell) {
                    Ok(result) => {
                        let output =
                            truncate_output(&result.output, self.config.shell.max_output_bytes);
                        let title =
                            truncate_text("Command output", self.config.limits.max_title_bytes);
                        let subtitle =
                            truncate_text("Shell", self.config.limits.max_subtitle_bytes);
                        Response::ok(id, vec![Item::display(title, subtitle, output)])
                    }
                    Err(err) => self.error_response(id, &err.to_string()),
                }
            }
            PendingAction::Mcp {
                server,
                tool,
                arguments,
            } => match self.mcp.invoke(&server, &tool, &arguments) {
                Ok(text) => {
                    let output = truncate_output(&text, self.config.mcp.max_output_bytes);
                    let title = truncate_text(
                        &format!("MCP result: {server}.{tool}"),
                        self.config.limits.max_title_bytes,
                    );
                    let subtitle = truncate_text(
                        &format!("MCP · {server}"),
                        self.config.limits.max_subtitle_bytes,
                    );
                    Response::ok(id, vec![Item::display(title, subtitle, output)])
                }
                Err(err) => self.error_response(id, &err),
            },
        }
    }
}

fn write_response<W: Write>(writer: &mut W, response: &Response) -> io::Result<()> {
    let mut line = response.to_json_line();
    line.push('\n');
    writer.write_all(line.as_bytes())?;
    writer.flush()
}

/// Serve newline-delimited UTF-8 JSON requests until EOF. One response is
/// written per non-empty line and flushed immediately. Diagnostics never go to
/// stdout.
pub fn serve<R: BufRead, W: Write>(
    engine: &mut Engine,
    reader: &mut R,
    writer: &mut W,
) -> io::Result<()> {
    let limit = engine.max_line_bytes();
    loop {
        match read_line_bounded(reader, limit) {
            Ok(None) => break,
            Ok(Some(LineRead::Line(line))) => {
                if line.trim().is_empty() {
                    continue;
                }
                let response = engine.handle_line(&line);
                if let Err(err) = write_response(writer, &response) {
                    if err.kind() == io::ErrorKind::BrokenPipe {
                        break;
                    }
                    return Err(err);
                }
            }
            Ok(Some(LineRead::TooLong)) => {
                let response =
                    engine.error_response(0, &format!("Request line exceeds {limit} bytes"));
                if let Err(err) = write_response(writer, &response) {
                    if err.kind() == io::ErrorKind::BrokenPipe {
                        break;
                    }
                    return Err(err);
                }
            }
            Ok(Some(LineRead::InvalidUtf8)) => {
                let response = engine.error_response(0, "Request line is not valid UTF-8");
                if let Err(err) = write_response(writer, &response) {
                    if err.kind() == io::ErrorKind::BrokenPipe {
                        break;
                    }
                    return Err(err);
                }
            }
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::protocol::ACTION_CONFIRM;

    fn engine() -> Engine {
        let mut config = Config::default();
        config.search.roots = Vec::new();
        config.history.enabled = false;
        let dir = std::env::temp_dir().join(format!(
            "keyriven-engine-unit-{}-{}",
            std::process::id(),
            TOKEN_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        Engine::discover(config, &dir).0
    }

    #[test]
    fn calculator_search_matches_contract() {
        let mut engine = engine();
        let response = engine.handle_line(r#"{"id":1,"op":"search","query":"= 2+2"}"#);
        assert_eq!(
            response,
            Response::ok(1, vec![Item::copy("4", "Calculator", "4")])
        );
        let invalid = engine.handle_line(r#"{"id":2,"op":"search","query":"= 2+"}"#);
        assert_eq!(invalid, Response::ok(2, Vec::new()));
    }

    #[test]
    fn shell_requires_confirm_and_token_is_single_use() {
        let mut engine = engine();
        let search = engine.handle_line(r#"{"id":1,"op":"search","query":"> printf hi"}"#);
        assert!(search.error.is_none());
        assert_eq!(search.items.len(), 1);
        assert_eq!(search.items[0].action, ACTION_CONFIRM);
        let token = search.items[0].value.clone();
        assert!(!token.contains("printf"));
        let run = engine.handle_line(&format!(r#"{{"id":2,"op":"run","value":"{token}"}}"#));
        assert_eq!(run.error, None);
        assert_eq!(run.items[0].action, "display");
        assert_eq!(run.items[0].value, "hi");
        let replay = engine.handle_line(&format!(r#"{{"id":3,"op":"run","value":"{token}"}}"#));
        assert!(replay.error.unwrap().contains("Unknown or expired"));
    }

    #[test]
    fn run_rejects_raw_commands() {
        let mut engine = engine();
        let response = engine.handle_line(r#"{"id":1,"op":"run","value":"echo nope"}"#);
        assert!(response.items.is_empty());
        assert!(response.error.unwrap().contains("Unknown or expired"));
    }

    #[test]
    fn ai_queries_are_rejected_locally() {
        let mut engine = engine();
        let response = engine.handle_line(r#"{"id":1,"op":"search","query":"? what is this"}"#);
        assert!(response.error.unwrap().contains("desktop"));
    }

    #[test]
    fn serve_handles_framing_errors_and_recovers() {
        let mut engine = engine();
        let mut input = format!(
            "{{\"id\":1,\"op\":\"search\",\"query\":\"=2+2\"}}\n\n{}\n{{\"id\":2,\"op\":\"search\",\"query\":\"=3+3\"}}\n",
            "x".repeat(300)
        )
        .into_bytes();
        input.extend_from_slice(&[0xff, b'\n']);
        input.extend_from_slice(b"{\"id\":3,\"op\":\"search\",\"query\":\"=4+4\"}\n");
        let mut reader = io::Cursor::new(input);
        let mut output: Vec<u8> = Vec::new();
        serve(&mut engine, &mut reader, &mut output).unwrap();
        let text = String::from_utf8(output).unwrap();
        let lines: Vec<Value> = text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 5);
        assert_eq!(lines[0]["id"], 1);
        assert_eq!(lines[0]["items"][0]["value"], "4");
        assert_eq!(lines[1]["id"], 0);
        assert!(lines[1]["error"].is_string());
        assert_eq!(lines[2]["id"], 2);
        assert_eq!(lines[2]["items"][0]["value"], "6");
        assert_eq!(lines[3]["id"], 0);
        assert!(lines[3]["error"].is_string());
        assert_eq!(lines[4]["id"], 3);
        assert_eq!(lines[4]["items"][0]["value"], "8");
    }

    #[test]
    fn pending_tokens_expire() {
        let mut engine = engine();
        engine.config.limits.pending_ttl_ms = 50;
        let search = engine.handle_line(r#"{"id":1,"op":"search","query":"> true"}"#);
        let token = search.items[0].value.clone();
        std::thread::sleep(Duration::from_millis(80));
        let run = engine.handle_line(&format!(r#"{{"id":2,"op":"run","value":"{token}"}}"#));
        assert!(run.error.unwrap().contains("expired"));
    }

    #[test]
    fn missing_constructor_uses_empty_mcp() {
        let mut engine = engine();
        let response = engine.handle_line(r#"{"id":1,"op":"search","query":"@nope {}"}"#);
        assert!(response.error.unwrap().contains("Unknown MCP tool"));
    }
}
