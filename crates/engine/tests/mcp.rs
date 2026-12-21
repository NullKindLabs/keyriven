mod common;

use common::{assert_envelope, fixture_path, Sandbox};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

fn mock_server(name: &str, timeout_ms: u64) -> Value {
    json!({
        "name": name,
        "command": "python3",
        "args": [fixture_path().to_string_lossy()],
        "timeout_ms": timeout_ms
    })
}

fn mcp_config(servers: Vec<Value>, timeout_ms: u64, max_output_bytes: usize) -> Value {
    json!({
        "search": {"roots": []},
        "history": {"enabled": false},
        "mcp": {
            "timeout_ms": timeout_ms,
            "max_output_bytes": max_output_bytes,
            "servers": servers
        }
    })
}

#[test]
fn mcp_discovery_confirmation_invocation_and_argument_errors() {
    let sandbox = Sandbox::new("mcp-basic");
    sandbox.write_config(&mcp_config(vec![mock_server("mock", 1000)], 1000, 4096));
    let mut engine = sandbox.spawn();

    // Discovery covers both tools/list pages (echo is page 1, structured page 2).
    let search = engine.search(r#"@echo {"message":"hi"}"#);
    assert_envelope(&search, 1);
    assert!(search["error"].is_null(), "search: {search}");
    let item = &search["items"][0];
    assert_eq!(item["action"], "confirm");
    assert!(item["title"].as_str().unwrap().contains("mock.echo"));
    assert!(item["subtitle"].as_str().unwrap().contains("Echo"));
    let token = item["value"].as_str().unwrap().to_owned();
    assert!(token.starts_with("act_"));
    assert!(!token.contains("hi"));

    let run = engine.run(&token);
    assert_envelope(&run, 2);
    assert!(run["error"].is_null());
    assert_eq!(run["items"][0]["action"], "display");
    assert_eq!(run["items"][0]["value"], "echo:hi");

    // Single-use token.
    let replay = engine.run(&token);
    assert!(replay["error"]
        .as_str()
        .unwrap()
        .contains("Unknown or expired"));

    // Qualified server.tool form and default empty arguments.
    let qualified = engine.search(r#"@mock.echo {"message":"qualified"}"#);
    let token = qualified["items"][0]["value"].as_str().unwrap();
    let run = engine.run(token);
    assert_eq!(run["items"][0]["value"], "echo:qualified");

    let default_args = engine.search("@echo");
    let token = default_args["items"][0]["value"].as_str().unwrap();
    let run = engine.run(token);
    assert_eq!(run["items"][0]["value"], "echo:echo-default");

    // Second page tool proves pagination was followed.
    let structured = engine.search("@structured {}");
    assert!(structured["error"].is_null(), "structured: {structured}");
    let token = structured["items"][0]["value"].as_str().unwrap();
    let run = engine.run(token);
    assert_eq!(run["items"][0]["value"], r#"{"answer":42}"#);

    // Argument validation happens at search time and never invokes the tool.
    let bad_json = engine.search("@echo {bad}");
    assert_eq!(bad_json["items"], json!([]));
    assert!(bad_json["error"].as_str().unwrap().contains("Invalid JSON"));

    let non_object = engine.search("@echo [1,2]");
    assert_eq!(non_object["items"], json!([]));
    assert!(non_object["error"]
        .as_str()
        .unwrap()
        .contains("JSON object"));

    let unknown = engine.search("@nope {}");
    assert_eq!(unknown["items"], json!([]));
    assert!(unknown["error"]
        .as_str()
        .unwrap()
        .contains("Unknown MCP tool"));

    let empty = engine.search("@");
    assert_eq!(empty["items"], json!([]));
    assert!(empty["error"].is_null());

    let (status, stderr) = engine.finish();
    assert!(status.success());
    assert!(
        !stderr.contains("hi"),
        "tool arguments leaked to stderr: {stderr}"
    );
}

#[test]
fn mcp_errors_timeout_truncation_and_crash_recovery() {
    let sandbox = Sandbox::new("mcp-recovery");
    sandbox.write_config(&mcp_config(vec![mock_server("mock", 400)], 400, 128));
    let mut engine = sandbox.spawn();

    // Large response is bounded.
    let big = engine.search("@big {}");
    let token = big["items"][0]["value"].as_str().unwrap().to_owned();
    let run = engine.run(&token);
    let value = run["items"][0]["value"].as_str().unwrap();
    assert!(value.len() <= 128, "value len {}", value.len());
    assert!(value.contains("truncated"));

    // Tool-level error becomes a readable protocol error.
    let fail = engine.search("@fail {}");
    let token = fail["items"][0]["value"].as_str().unwrap().to_owned();
    let run = engine.run(&token);
    assert_eq!(run["items"], json!([]));
    assert!(run["error"].as_str().unwrap().contains("mock tool failure"));

    // Timeout is bounded and the client recovers on the next invocation.
    let slow = engine.search("@slow {}");
    let token = slow["items"][0]["value"].as_str().unwrap().to_owned();
    let started = Instant::now();
    let run = engine.run(&token);
    let elapsed = started.elapsed();
    assert_eq!(run["items"], json!([]));
    assert!(run["error"].as_str().unwrap().contains("timed out"));
    assert!(elapsed < Duration::from_secs(2), "elapsed {elapsed:?}");

    let echo = engine.search(r#"@echo {"message":"after-timeout"}"#);
    let token = echo["items"][0]["value"].as_str().unwrap().to_owned();
    let run = engine.run(&token);
    assert_eq!(run["items"][0]["value"], "echo:after-timeout");

    // Server crash after a response is recovered from transparently.
    let crash = engine.search("@crash {}");
    let token = crash["items"][0]["value"].as_str().unwrap().to_owned();
    let run = engine.run(&token);
    assert_eq!(run["items"][0]["value"], "bye");
    // Let the mock process finish exiting before the next call.
    std::thread::sleep(Duration::from_millis(100));

    let echo = engine.search(r#"@echo {"message":"after-crash"}"#);
    let token = echo["items"][0]["value"].as_str().unwrap().to_owned();
    let run = engine.run(&token);
    assert_eq!(run["items"][0]["value"], "echo:after-crash");

    let (status, _stderr) = engine.finish();
    assert!(status.success());
}

#[test]
fn mcp_missing_and_hung_servers_isolated_and_bounded_at_startup() {
    let sandbox = Sandbox::new("mcp-missing");
    sandbox.write_config(&mcp_config(
        vec![
            mock_server("mock", 1000),
            json!({
                "name": "missing",
                "command": "/definitely/not/a/real/keyriven-program",
                "timeout_ms": 100
            }),
            json!({
                "name": "hung",
                "command": "sleep",
                "args": ["5"],
                "timeout_ms": 120
            }),
            json!({
                "name": "disabled",
                "command": "/definitely/not/real",
                "enabled": false
            }),
        ],
        1000,
        4096,
    ));
    let started = Instant::now();
    let mut engine = sandbox.spawn();
    let response = engine.search("= 1+1");
    let startup_elapsed = started.elapsed();
    assert_envelope(&response, 1);
    assert_eq!(response["items"][0]["value"], "2");
    assert!(
        startup_elapsed < Duration::from_secs(3),
        "startup blocked too long: {startup_elapsed:?}"
    );

    // Good server still works while bad servers are skipped.
    let echo = engine.search(r#"@echo {"message":"ok"}"#);
    let token = echo["items"][0]["value"].as_str().unwrap().to_owned();
    let run = engine.run(&token);
    assert_eq!(run["items"][0]["value"], "echo:ok");

    let missing = engine.search("@missing.tool {}");
    assert_eq!(missing["items"], json!([]));
    assert!(missing["error"].is_string());

    let (status, stderr) = engine.finish();
    assert!(status.success());
    assert!(stderr.contains("'missing' unavailable"), "stderr: {stderr}");
    assert!(stderr.contains("'hung' unavailable"), "stderr: {stderr}");
}

#[test]
fn mcp_ambiguous_names_require_qualified_form() {
    let sandbox = Sandbox::new("mcp-ambiguous");
    sandbox.write_config(&mcp_config(
        vec![mock_server("mock_a", 1000), mock_server("mock_b", 1000)],
        1000,
        4096,
    ));
    let mut engine = sandbox.spawn();
    let ambiguous = engine.search(r#"@echo {"message":"x"}"#);
    assert_eq!(ambiguous["items"], json!([]));
    assert!(ambiguous["error"].as_str().unwrap().contains("ambiguous"));

    let qualified = engine.search(r#"@mock_b.echo {"message":"b"}"#);
    let token = qualified["items"][0]["value"].as_str().unwrap().to_owned();
    let run = engine.run(&token);
    assert_eq!(run["items"][0]["value"], "echo:b");

    let (status, stderr) = engine.finish();
    assert!(status.success());
    assert!(!stderr.contains("'mock_a' unavailable"), "stderr: {stderr}");
    assert!(!stderr.contains("'mock_b' unavailable"), "stderr: {stderr}");
}
