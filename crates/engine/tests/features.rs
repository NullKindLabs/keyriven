mod common;

use common::{assert_envelope, Sandbox};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

#[test]
fn calculator_prefix_and_local_boundaries() {
    let sandbox = Sandbox::new("calc");
    sandbox.write_config(&json!({
        "search": {"roots": []},
        "history": {"enabled": false},
        "mcp": {"servers": []}
    }));
    let mut engine = sandbox.spawn();

    let response = engine.search("= 2+2");
    assert_envelope(&response, 1);
    assert_eq!(
        response["items"],
        json!([{"title":"4","subtitle":"Calculator","action":"copy","value":"4"}])
    );
    assert_eq!(engine.search("   = 2 * (3 + 4)")["items"][0]["value"], "14");
    assert_eq!(
        engine.search("= sqrt(81) + abs(-1)")["items"][0]["value"],
        "10"
    );
    assert_eq!(engine.search("= 1/0")["items"], json!([]));
    assert!(engine.search("= 1/0")["error"].is_null());
    assert_eq!(engine.search("= 2+")["items"], json!([]));
    assert_eq!(engine.search("=")["items"], json!([]));

    let ai = engine.search("? summarize this");
    assert_envelope(&ai, ai["id"].as_u64().unwrap());
    assert_eq!(ai["items"], json!([]));
    assert!(ai["error"].as_str().unwrap().contains("desktop"));

    let (status, _stderr) = engine.finish();
    assert!(status.success());
}

#[test]
fn file_search_fuzzy_ranking_bounds_history_and_privacy() {
    let sandbox = Sandbox::new("files");
    let docs = sandbox.home.join("Documents");
    std::fs::create_dir_all(docs.join("docs")).unwrap();
    std::fs::create_dir_all(docs.join("node_modules")).unwrap();
    std::fs::write(docs.join("report-final.pdf"), b"final").unwrap();
    std::fs::write(docs.join("docs").join("report-draft.txt"), b"draft").unwrap();
    std::fs::write(docs.join(".hidden-report"), b"hidden").unwrap();
    std::fs::write(docs.join("node_modules").join("report.js"), b"ignored").unwrap();
    std::fs::write(docs.join("unrelated.txt"), b"other").unwrap();

    sandbox.write_config(&json!({
        "search": {
            "roots": ["~/Documents"],
            "max_results": 5,
            "max_files": 500,
            "max_depth": 3,
            "timeout_ms": 1000
        },
        "history": {"enabled": true, "max_entries": 50},
        "mcp": {"servers": []}
    }));

    let mut engine = sandbox.spawn();
    let response = engine.search("report");
    assert_envelope(&response, 1);
    assert!(response["error"].is_null());
    let items = response["items"].as_array().unwrap();
    assert_eq!(items.len(), 2, "items: {items:?}");
    assert_eq!(items[0]["title"], "report-final.pdf");
    assert_eq!(items[0]["action"], "display");
    assert_eq!(
        items[0]["value"],
        docs.join("report-final.pdf").to_string_lossy().as_ref()
    );
    assert_eq!(items[1]["title"], "report-draft.txt");
    assert!(items[1]["subtitle"].as_str().unwrap().contains("docs"));

    // Fuzzy multi-term search across path and name.
    let fuzzy = engine.search("rep draf");
    assert_eq!(fuzzy["items"].as_array().unwrap().len(), 1);
    assert_eq!(fuzzy["items"][0]["title"], "report-draft.txt");

    // Sensitive-looking input must never appear in history or diagnostics.
    let secret = "TOPSECRET-QUERY-92831";
    let response = engine.search(secret);
    assert_eq!(response["items"], json!([]));
    // Also ensure a shell confirm request with a secret does not persist it.
    let confirm = engine.search(&format!("> echo {secret}"));
    let token = confirm["items"][0]["value"].as_str().unwrap().to_owned();
    let run = engine.run(&token);
    assert_eq!(run["items"][0]["value"], secret);

    let history_text = std::fs::read_to_string(sandbox.history_path()).unwrap();
    assert!(!history_text.contains(secret));
    assert!(!history_text.contains("report"));
    assert!(!history_text.contains("Documents"));
    let history: Value = serde_json::from_str(&history_text).unwrap();
    assert_eq!(history["version"], 1);
    assert_eq!(history["entries"].as_array().unwrap().len(), 2);
    let first_uses: u64 = history["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["uses"].as_u64().unwrap())
        .sum();
    assert!(first_uses >= 2);

    // Restart: history persists and ranking stays stable.
    let (status, stderr) = engine.finish();
    assert!(status.success());
    assert!(
        !stderr.contains(secret),
        "secret leaked to stderr: {stderr}"
    );

    let mut engine = sandbox.spawn();
    let response = engine.search("report");
    assert_envelope(&response, 1);
    assert_eq!(response["items"][0]["title"], "report-final.pdf");
    let history_text = std::fs::read_to_string(sandbox.history_path()).unwrap();
    assert!(!history_text.contains(secret));
    let history: Value = serde_json::from_str(&history_text).unwrap();
    assert_eq!(history["entries"].as_array().unwrap().len(), 2);
    let second_uses: u64 = history["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["uses"].as_u64().unwrap())
        .sum();
    assert!(second_uses > first_uses);

    // Result count is bounded.
    for index in 0..20 {
        std::fs::write(docs.join(format!("bounded-{index}.txt")), b"x").unwrap();
    }
    let bounded = engine.search("bounded");
    assert_eq!(bounded["items"].as_array().unwrap().len(), 5);
    let (status, _stderr) = engine.finish();
    assert!(status.success());
}

#[test]
fn shell_requires_confirmation_token_and_enforces_bounds() {
    let sandbox = Sandbox::new("shell");
    let marker = sandbox.dir.join("marker.txt");
    sandbox.write_config(&json!({
        "search": {"roots": []},
        "history": {"enabled": true, "max_entries": 10},
        "shell": {
            "enabled": true,
            "timeout_ms": 200,
            "max_output_bytes": 128
        },
        "limits": {"pending_ttl_ms": 10000},
        "mcp": {"servers": []}
    }));
    let mut engine = sandbox.spawn();

    let secret = "SHELL-SECRET-ABC";
    let command = format!("printf hello > '{}'; printf {}", marker.display(), secret);
    let search = engine.search(&format!("> {command}"));
    assert_envelope(&search, 1);
    assert!(search["error"].is_null());
    let item = &search["items"][0];
    assert_eq!(item["action"], "confirm");
    assert!(item["title"].as_str().unwrap().contains("printf"));
    assert!(item["subtitle"].as_str().unwrap().contains("confirm"));
    let token = item["value"].as_str().unwrap().to_owned();
    assert!(token.starts_with("act_"));
    assert!(!token.contains("printf"));
    assert!(!token.contains(secret));
    // Searching has not executed anything.
    assert!(!marker.exists(), "shell executed before confirmation");

    let run = engine.run(&token);
    assert_envelope(&run, 2);
    assert!(run["error"].is_null());
    assert_eq!(run["items"][0]["action"], "display");
    assert_eq!(run["items"][0]["value"], secret);
    assert_eq!(std::fs::read_to_string(&marker).unwrap(), "hello");

    // Tokens are single-use.
    let replay = engine.run(&token);
    assert!(replay["items"].as_array().unwrap().is_empty());
    assert!(replay["error"]
        .as_str()
        .unwrap()
        .contains("Unknown or expired"));

    // Raw commands are never accepted by run.
    let raw = engine.run("printf nope");
    assert!(raw["error"].is_string());

    // Stderr and stdout combiner.
    let confirm = engine.search("> printf 'out'; printf 'err' >&2");
    let token = confirm["items"][0]["value"].as_str().unwrap();
    let run = engine.run(token);
    assert_eq!(run["items"][0]["value"], "out\nerr");

    // Nonzero exit status is a readable error.
    let confirm = engine.search("> printf 'bad' >&2; exit 7");
    let token = confirm["items"][0]["value"].as_str().unwrap();
    let run = engine.run(token);
    assert_eq!(run["items"], json!([]));
    let error = run["error"].as_str().unwrap();
    assert!(
        error.contains("7") && error.contains("bad"),
        "error: {error}"
    );

    // Output is truncated within max_output_bytes.
    let confirm = engine.search("> yes abcdef | head -c 5000");
    let token = confirm["items"][0]["value"].as_str().unwrap();
    let run = engine.run(token);
    let value = run["items"][0]["value"].as_str().unwrap();
    assert!(value.len() <= 128, "len {}", value.len());
    assert!(value.contains("truncated"));

    // Timeout is bounded and kills the command.
    let confirm = engine.search("> sleep 5");
    let token = confirm["items"][0]["value"].as_str().unwrap();
    let started = Instant::now();
    let run = engine.run(token);
    let elapsed = started.elapsed();
    assert_eq!(run["items"], json!([]));
    assert!(run["error"].as_str().unwrap().contains("timed out"));
    assert!(elapsed < Duration::from_secs(2), "elapsed {elapsed:?}");

    let empty = engine.search(">   ");
    assert_eq!(empty["items"], json!([]));
    assert!(empty["error"].is_null());

    let (status, stderr) = engine.finish();
    assert!(status.success());
    assert!(
        !stderr.contains(secret),
        "secret leaked to stderr: {stderr}"
    );
    if sandbox.history_path().exists() {
        let history_text = std::fs::read_to_string(sandbox.history_path()).unwrap();
        assert!(!history_text.contains(secret));
        assert!(!history_text.contains("printf"));
    }
}

#[test]
fn disabled_shell_returns_readable_error() {
    let sandbox = Sandbox::new("noshell");
    sandbox.write_config(&json!({
        "search": {"roots": []},
        "history": {"enabled": false},
        "shell": {"enabled": false},
        "mcp": {"servers": []}
    }));
    let mut engine = sandbox.spawn();
    let response = engine.search("> echo hi");
    assert_envelope(&response, 1);
    assert_eq!(response["items"], json!([]));
    assert!(response["error"].as_str().unwrap().contains("disabled"));
    let (status, _stderr) = engine.finish();
    assert!(status.success());
}

#[test]
fn pending_token_expiry_and_pending_capacity() {
    let sandbox = Sandbox::new("expiry");
    sandbox.write_config(&json!({
        "search": {"roots": []},
        "history": {"enabled": false},
        "limits": {"pending_ttl_ms": 500, "pending_actions": 2},
        "mcp": {"servers": []}
    }));
    let mut engine = sandbox.spawn();
    let first = engine.search("> echo one");
    let first_token = first["items"][0]["value"].as_str().unwrap().to_owned();
    let _second = engine.search("> echo two");
    let third = engine.search("> echo three");
    let third_token = third["items"][0]["value"].as_str().unwrap().to_owned();
    // Capacity 2 evicted the oldest token.
    let evicted = engine.run(&first_token);
    assert!(evicted["error"]
        .as_str()
        .unwrap()
        .contains("Unknown or expired"));
    let run = engine.run(&third_token);
    assert_eq!(run["items"][0]["value"], "three");

    let expiring = engine.search("> echo late");
    let token = expiring["items"][0]["value"].as_str().unwrap().to_owned();
    std::thread::sleep(Duration::from_millis(600));
    let expired = engine.run(&token);
    assert!(expired["error"]
        .as_str()
        .unwrap()
        .contains("Unknown or expired"));
    let (status, _stderr) = engine.finish();
    assert!(status.success());
}

#[test]
fn malformed_history_is_ignored_and_rebuilt() {
    let sandbox = Sandbox::new("badhistory");
    let docs = sandbox.home.join("Docs");
    std::fs::create_dir_all(&docs).unwrap();
    std::fs::write(docs.join("notes.txt"), b"x").unwrap();
    std::fs::write(sandbox.history_path(), b"{broken").unwrap();
    sandbox.write_config(&json!({
        "search": {"roots": ["~/Docs"], "max_results": 5},
        "history": {"enabled": true, "max_entries": 10},
        "mcp": {"servers": []}
    }));
    let mut engine = sandbox.spawn();
    let response = engine.search("notes");
    assert_eq!(response["items"][0]["title"], "notes.txt");
    let history: Value =
        serde_json::from_str(&std::fs::read_to_string(sandbox.history_path()).unwrap()).unwrap();
    assert_eq!(history["entries"].as_array().unwrap().len(), 1);
    let (status, stderr) = engine.finish();
    assert!(status.success());
    assert!(stderr.contains("history"), "stderr: {stderr}");
}
