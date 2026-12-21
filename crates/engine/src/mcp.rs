//! Local stdio MCP client: startup tool discovery and confirmed invocation with
//! bounded timeouts. Only configured local commands are spawned; no network.

use crate::config::{McpConfig, McpServerConfig};
use crate::process;
use crate::util::{read_line_bounded, truncate_text, LineRead};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::{BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

const MAX_MCP_LINE_BYTES: usize = 4 * 1024 * 1024;
const MAX_TOOL_PAGES: usize = 16;
const PROTOCOL_VERSION: &str = "2025-03-26";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpTool {
    pub server: String,
    pub name: String,
    pub description: String,
}

#[derive(Debug)]
enum Incoming {
    Message(Value),
    ProtocolError(String),
}

#[derive(Debug)]
struct DiscoveredTool {
    name: String,
    description: String,
}

struct McpClient {
    config: McpServerConfig,
    timeout_ms: u64,
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    rx: Option<Receiver<Incoming>>,
    next_id: u64,
    alive: bool,
}

impl McpClient {
    fn new(config: McpServerConfig, timeout_ms: u64) -> Self {
        Self {
            config,
            timeout_ms,
            child: None,
            stdin: None,
            rx: None,
            next_id: 1,
            alive: false,
        }
    }

    fn spawn_process(&mut self) -> Result<(), String> {
        let mut cmd = Command::new(&self.config.command);
        cmd.args(&self.config.args)
            .envs(&self.config.env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        process::detach_process_group(&mut cmd);
        let mut child = cmd
            .spawn()
            .map_err(|err| format!("failed to start process ({})", err.kind()))?;
        let Some(stdin) = child.stdin.take() else {
            process::terminate_child(&mut child);
            return Err("could not open server stdin".to_owned());
        };
        let Some(stdout) = child.stdout.take() else {
            process::terminate_child(&mut child);
            return Err("could not open server stdout".to_owned());
        };
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                match read_line_bounded(&mut reader, MAX_MCP_LINE_BYTES) {
                    Ok(Some(LineRead::Line(line))) => {
                        let trimmed = line.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        match serde_json::from_str::<Value>(trimmed) {
                            Ok(value) => {
                                if tx.send(Incoming::Message(value)).is_err() {
                                    break;
                                }
                            }
                            Err(_) => {
                                let _ = tx.send(Incoming::ProtocolError(
                                    "MCP server sent invalid JSON".to_owned(),
                                ));
                                break;
                            }
                        }
                    }
                    Ok(Some(LineRead::TooLong)) => {
                        let _ = tx.send(Incoming::ProtocolError(
                            "MCP server message exceeded the size limit".to_owned(),
                        ));
                        break;
                    }
                    Ok(Some(LineRead::InvalidUtf8)) => {
                        let _ = tx.send(Incoming::ProtocolError(
                            "MCP server sent invalid UTF-8".to_owned(),
                        ));
                        break;
                    }
                    Ok(None) | Err(_) => break,
                }
            }
        });
        self.child = Some(child);
        self.stdin = Some(stdin);
        self.rx = Some(rx);
        self.next_id = 1;
        self.alive = true;
        Ok(())
    }

    fn shutdown(&mut self) {
        self.alive = false;
        self.stdin.take();
        self.rx.take();
        if let Some(mut child) = self.child.take() {
            process::kill_process_group(child.id());
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn write_message(&mut self, value: &Value) -> Result<(), String> {
        let mut line =
            serde_json::to_string(value).map_err(|_| "could not encode MCP request".to_owned())?;
        line.push('\n');
        let Some(stdin) = self.stdin.as_mut() else {
            return Err("MCP server input is unavailable".to_owned());
        };
        let result = stdin.write_all(line.as_bytes()).and_then(|_| stdin.flush());
        match result {
            Ok(()) => Ok(()),
            Err(err) => {
                self.shutdown();
                Err(format!("MCP server input closed ({})", err.kind()))
            }
        }
    }

    fn notify(&mut self, method: &str) -> Result<(), String> {
        let message = json!({"jsonrpc": "2.0", "method": method});
        self.write_message(&message)
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        if !self.alive {
            return Err("MCP server is not running".to_owned());
        }
        // Detect a server that exited between requests.
        let exited = match self.child.as_mut() {
            Some(child) => match child.try_wait() {
                Ok(Some(status)) => Some(status.to_string()),
                Ok(None) => None,
                Err(_) => None,
            },
            None => Some("not running".to_owned()),
        };
        if let Some(status) = exited {
            self.shutdown();
            return Err(format!("MCP server exited ({status})"));
        }

        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        if self.next_id == 0 {
            self.next_id = 1;
        }
        let message = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        });
        self.write_message(&message)?;

        let deadline = Instant::now() + Duration::from_millis(self.timeout_ms);
        loop {
            let now = Instant::now();
            if now >= deadline {
                self.shutdown();
                return Err(format!(
                    "MCP request timed out after {} ms",
                    self.timeout_ms
                ));
            }
            let received = {
                let Some(rx) = self.rx.as_ref() else {
                    self.shutdown();
                    return Err("MCP server is not running".to_owned());
                };
                rx.recv_timeout(deadline.saturating_duration_since(now))
            };
            match received {
                Ok(Incoming::Message(value)) => {
                    let is_response = value.get("method").is_none()
                        && value.get("id").and_then(Value::as_u64) == Some(id);
                    if is_response {
                        if let Some(error) = value.get("error") {
                            return Err(format_rpc_error(error));
                        }
                        return Ok(value.get("result").cloned().unwrap_or(Value::Null));
                    }
                    // Reply to unsupported server-initiated requests, ignore
                    // notifications and stale responses.
                    if value.get("method").is_some() {
                        if let Some(request_id) = value.get("id").cloned() {
                            let reply = json!({
                                "jsonrpc": "2.0",
                                "id": request_id,
                                "error": {
                                    "code": -32601,
                                    "message": "Method not supported by keyriven-engine"
                                }
                            });
                            let _ = self.write_message(&reply);
                        }
                    }
                }
                Ok(Incoming::ProtocolError(message)) => {
                    self.shutdown();
                    return Err(message);
                }
                Err(RecvTimeoutError::Timeout) => {
                    self.shutdown();
                    return Err(format!(
                        "MCP request timed out after {} ms",
                        self.timeout_ms
                    ));
                }
                Err(RecvTimeoutError::Disconnected) => {
                    self.shutdown();
                    return Err("MCP server closed its output".to_owned());
                }
            }
        }
    }

    fn start(&mut self) -> Result<Vec<DiscoveredTool>, String> {
        self.spawn_process()?;
        let init_params = json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": {
                "name": "keyriven-engine",
                "version": env!("CARGO_PKG_VERSION")
            }
        });
        self.request("initialize", init_params)?;
        self.notify("notifications/initialized")?;
        self.list_tools()
    }

    fn list_tools(&mut self) -> Result<Vec<DiscoveredTool>, String> {
        let mut tools: Vec<DiscoveredTool> = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_TOOL_PAGES {
            let params = match &cursor {
                Some(cursor) => json!({ "cursor": cursor }),
                None => json!({}),
            };
            let result = self.request("tools/list", params)?;
            if let Some(array) = result.get("tools").and_then(Value::as_array) {
                for tool in array {
                    let Some(name) = tool.get("name").and_then(Value::as_str) else {
                        continue;
                    };
                    let name = name.trim();
                    if name.is_empty() || tools.iter().any(|existing| existing.name == name) {
                        continue;
                    }
                    let description = tool
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    tools.push(DiscoveredTool {
                        name: name.to_owned(),
                        description,
                    });
                }
            }
            let next = result
                .get("nextCursor")
                .and_then(Value::as_str)
                .filter(|next| !next.is_empty())
                .map(str::to_owned);
            match next {
                Some(next) if cursor.as_deref() != Some(next.as_str()) => cursor = Some(next),
                _ => break,
            }
        }
        Ok(tools)
    }

    fn is_running(&mut self) -> bool {
        if !self.alive {
            return false;
        }
        let exited = match self.child.as_mut() {
            Some(child) => matches!(child.try_wait(), Ok(Some(_))),
            None => true,
        };
        if exited {
            self.shutdown();
            false
        } else {
            true
        }
    }
}

impl Drop for McpClient {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn format_rpc_error(error: &Value) -> String {
    let code = error.get("code").and_then(Value::as_i64);
    let message = error.get("message").and_then(Value::as_str).unwrap_or("");
    let message = truncate_text(message, 240);
    match (code, message.is_empty()) {
        (Some(code), false) => format!("MCP error {code}: {message}"),
        (Some(code), true) => format!("MCP error {code}"),
        (None, false) => format!("MCP error: {message}"),
        (None, true) => "MCP error".to_owned(),
    }
}

fn parse_tool_result(result: &Value) -> Result<String, String> {
    let is_error = result
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut parts: Vec<String> = Vec::new();
    let mut had_content_array = false;
    if let Some(content) = result.get("content").and_then(Value::as_array) {
        had_content_array = true;
        for item in content {
            match item.get("type").and_then(Value::as_str) {
                Some("text") => {
                    if let Some(text) = item.get("text").and_then(Value::as_str) {
                        parts.push(text.to_owned());
                    }
                }
                Some("image") => parts.push("[image content]".to_owned()),
                Some("audio") => parts.push("[audio content]".to_owned()),
                Some("resource") => {
                    let resource = item.get("resource");
                    let text = resource
                        .and_then(|resource| resource.get("text"))
                        .and_then(Value::as_str);
                    let uri = resource
                        .and_then(|resource| resource.get("uri"))
                        .and_then(Value::as_str);
                    match (text, uri) {
                        (Some(text), _) => parts.push(text.to_owned()),
                        (None, Some(uri)) => parts.push(format!("[resource: {uri}]")),
                        _ => parts.push("[resource content]".to_owned()),
                    }
                }
                Some("resource_link") => {
                    let uri = item.get("uri").and_then(Value::as_str).unwrap_or("");
                    if uri.is_empty() {
                        parts.push("[resource link]".to_owned());
                    } else {
                        parts.push(format!("[resource link: {uri}]"));
                    }
                }
                Some(other) => parts.push(format!("[{other} content]")),
                None => {}
            }
        }
    }
    let mut text = parts.join("\n");
    if text.is_empty() {
        if let Some(structured) = result.get("structuredContent") {
            if !structured.is_null() {
                text = serde_json::to_string(structured).unwrap_or_default();
            }
        }
    }
    if text.is_empty() && !had_content_array && !result.is_null() {
        text = serde_json::to_string(result).unwrap_or_default();
    }
    if is_error {
        if text.is_empty() {
            Err("MCP tool reported an error".to_owned())
        } else {
            Err(format!("MCP tool reported an error: {text}"))
        }
    } else {
        Ok(text)
    }
}

pub struct McpManager {
    default_timeout_ms: u64,
    configs: HashMap<String, McpServerConfig>,
    clients: HashMap<String, McpClient>,
    tools: Vec<McpTool>,
}

impl McpManager {
    /// Discover tools from all enabled servers. Failures are isolated per
    /// server: a broken or missing server yields a diagnostic and the engine
    /// continues working.
    pub fn discover(config: &McpConfig) -> (Self, Vec<String>) {
        let mut manager = Self {
            default_timeout_ms: config.timeout_ms,
            configs: HashMap::new(),
            clients: HashMap::new(),
            tools: Vec::new(),
        };
        let mut diagnostics = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();

        for server in &config.servers {
            if !server.enabled {
                continue;
            }
            let name = server.name.trim();
            if name.is_empty() {
                diagnostics.push("MCP server skipped: empty name".to_owned());
                continue;
            }
            if server.command.trim().is_empty() {
                diagnostics.push(format!("MCP server '{name}' skipped: empty command"));
                continue;
            }
            if !seen.insert(name.to_owned()) {
                diagnostics.push(format!("MCP server '{name}' skipped: duplicate name"));
                continue;
            }
            let mut cleaned = server.clone();
            cleaned.name = name.to_owned();
            cleaned.command = server.command.trim().to_owned();
            let timeout_ms = cleaned.timeout_ms.unwrap_or(config.timeout_ms);
            let mut client = McpClient::new(cleaned.clone(), timeout_ms);
            match client.start() {
                Ok(discovered) => {
                    if discovered.is_empty() {
                        client.shutdown();
                        diagnostics.push(format!("MCP server '{name}' exposes no tools"));
                        continue;
                    }
                    for tool in discovered {
                        manager.tools.push(McpTool {
                            server: name.to_owned(),
                            name: tool.name,
                            description: tool.description,
                        });
                    }
                    manager.configs.insert(name.to_owned(), cleaned);
                    manager.clients.insert(name.to_owned(), client);
                }
                Err(err) => {
                    client.shutdown();
                    diagnostics.push(format!("MCP server '{name}' unavailable: {err}"));
                }
            }
        }
        (manager, diagnostics)
    }

    pub fn empty() -> Self {
        Self {
            default_timeout_ms: 1_500,
            configs: HashMap::new(),
            clients: HashMap::new(),
            tools: Vec::new(),
        }
    }

    pub fn tools(&self) -> &[McpTool] {
        &self.tools
    }

    pub fn resolve(&self, identifier: &str) -> Result<&McpTool, String> {
        if let Some(tool) = self
            .tools
            .iter()
            .find(|tool| format!("{}.{}", tool.server, tool.name) == identifier)
        {
            return Ok(tool);
        }
        let matches: Vec<&McpTool> = self
            .tools
            .iter()
            .filter(|tool| tool.name == identifier)
            .collect();
        match matches.len() {
            1 => Ok(matches[0]),
            0 => Err(format!("Unknown MCP tool: {identifier}")),
            _ => Err(format!(
                "MCP tool name is ambiguous; use server.tool: {identifier}"
            )),
        }
    }

    fn restart_client(
        &mut self,
        server: &str,
        stored_config: &McpServerConfig,
        tool: &str,
    ) -> Result<(), String> {
        let timeout_ms = stored_config.timeout_ms.unwrap_or(self.default_timeout_ms);
        let mut fresh = McpClient::new(stored_config.clone(), timeout_ms);
        match fresh.start() {
            Ok(discovered) => {
                if !discovered.iter().any(|entry| entry.name == tool) {
                    fresh.shutdown();
                    return Err(format!(
                        "MCP tool '{tool}' is no longer available on server '{server}'"
                    ));
                }
                self.clients.insert(server.to_owned(), fresh);
                Ok(())
            }
            Err(err) => {
                fresh.shutdown();
                Err(format!(
                    "MCP server '{server}' could not be restarted: {err}"
                ))
            }
        }
    }

    pub fn invoke(
        &mut self,
        server: &str,
        tool: &str,
        arguments: &Value,
    ) -> Result<String, String> {
        if !arguments.is_object() {
            return Err("MCP tool arguments must be a JSON object".to_owned());
        }
        let Some(stored_config) = self.configs.get(server).cloned() else {
            return Err(format!("MCP server '{server}' is unavailable"));
        };
        for attempt in 0..2 {
            let running = match self.clients.get_mut(server) {
                Some(client) => client.is_running(),
                None => return Err(format!("MCP server '{server}' is unavailable")),
            };
            if !running {
                self.restart_client(server, &stored_config, tool)?;
            }
            let Some(client) = self.clients.get_mut(server) else {
                return Err(format!("MCP server '{server}' is unavailable"));
            };
            let params = json!({"name": tool, "arguments": arguments});
            match client.request("tools/call", params) {
                Ok(result) => return parse_tool_result(&result),
                Err(err) => {
                    // Only retry when the request was definitely not delivered
                    // (the server process was gone before/at write time).
                    // Retrying after an unanswered write could duplicate tool
                    // side effects.
                    let not_delivered = err.starts_with("MCP server input closed")
                        || err.starts_with("MCP server exited")
                        || err.starts_with("MCP server is not running")
                        || err.starts_with("MCP server input is unavailable");
                    if not_delivered && attempt == 0 {
                        if let Some(client) = self.clients.get_mut(server) {
                            client.shutdown();
                        }
                        self.restart_client(server, &stored_config, tool)?;
                        continue;
                    }
                    return Err(format!("MCP tool call failed: {err}"));
                }
            }
        }
        Err(format!("MCP server '{server}' is unavailable"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn parses_text_and_non_text_results() {
        let text = parse_tool_result(&json!({
            "content": [{"type": "text", "text": "hello"}, {"type": "text", "text": "world"}]
        }))
        .unwrap();
        assert_eq!(text, "hello\nworld");

        let mixed = parse_tool_result(&json!({
            "content": [{"type": "image", "data": "abc"}, {"type": "resource", "resource": {"uri": "file:///x"}}]
        }))
        .unwrap();
        assert_eq!(mixed, "[image content]\n[resource: file:///x]");

        let structured = parse_tool_result(&json!({"structuredContent": {"a": 1}})).unwrap();
        assert_eq!(structured, "{\"a\":1}");
    }

    #[test]
    fn error_results_become_errors() {
        let err = parse_tool_result(&json!({
            "isError": true,
            "content": [{"type": "text", "text": "nope"}]
        }))
        .unwrap_err();
        assert!(err.contains("nope"));
        let err = parse_tool_result(&json!({"isError": true, "content": []})).unwrap_err();
        assert!(err.contains("reported an error"));
    }

    #[test]
    fn missing_server_is_isolated() {
        let config = McpConfig {
            timeout_ms: 200,
            max_output_bytes: 4096,
            servers: vec![McpServerConfig {
                name: "missing".to_owned(),
                command: "/definitely/not/a/real/program".to_owned(),
                args: Vec::new(),
                env: BTreeMap::new(),
                timeout_ms: Some(100),
                enabled: true,
            }],
        };
        let (manager, diagnostics) = McpManager::discover(&config);
        assert!(manager.tools().is_empty());
        assert_eq!(diagnostics.len(), 1);
        assert!(diagnostics[0].contains("missing"));
        assert!(manager.resolve("anything").is_err());
    }

    #[test]
    fn rpc_error_formatting_is_bounded() {
        let text = format_rpc_error(&json!({"code": -32601, "message": "x".repeat(500)}));
        assert!(text.len() < 300);
        assert!(text.contains("-32601"));
    }
}
