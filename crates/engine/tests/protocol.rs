mod common;

use common::{assert_envelope, Sandbox};
use serde_json::{json, Value};

fn minimal_config() -> Value {
    json!({
        "search": {"roots": []},
        "history": {"enabled": false},
        "shell": {"enabled": true, "timeout_ms": 1000, "max_output_bytes": 4096},
        "mcp": {"servers": []}
    })
}

#[test]
fn contract_fixture_matches_readme_exactly() {
    let sandbox = Sandbox::new("contract");
    sandbox.write_config(&minimal_config());
    let mut engine = sandbox.spawn();

    engine.send_raw(r#"{"id":1,"op":"search","query":"= 2+2"}"#);
    let response = engine.read_response();
    assert_eq!(
        response,
        json!({
            "id": 1,
            "items": [{"title":"4","subtitle":"Calculator","action":"copy","value":"4"}],
            "error": null
        })
    );
    assert_envelope(&response, 1);

    engine.send_raw(r#"{"id":2,"op":"run","value":"opaque engine token"}"#);
    let response = engine.read_response();
    assert_envelope(&response, 2);
    assert_eq!(response["items"], json!([]));
    assert!(response["error"].as_str().unwrap().len() > 3);

    engine.next_id = 3;
    let response = engine.search("= 3*3");
    assert_envelope(&response, 3);
    assert_eq!(response["items"][0]["value"], "9");

    let (status, stderr) = engine.finish();
    assert!(status.success());
    assert!(stderr.is_empty(), "unexpected diagnostics: {stderr}");
}

#[test]
fn invalid_requests_return_one_error_and_engine_recovers() {
    let sandbox = Sandbox::new("invalid");
    sandbox.write_config(&minimal_config());
    let mut engine = sandbox.spawn();

    let bad_lines: Vec<(&str, u64)> = vec![
        ("{not json", 0),
        ("[]", 0),
        ("null", 0),
        (r#"{"op":"search","query":"=1+1"}"#, 0),
        (r#"{"id":-1,"op":"search","query":"=1+1"}"#, 0),
        (r#"{"id":1.5,"op":"search","query":"=1+1"}"#, 0),
        (r#"{"id":1.0,"op":"search","query":"=1+1"}"#, 0),
        (r#"{"id":"1","op":"search","query":"=1+1"}"#, 0),
        (r#"{"id":null,"op":"search","query":"=1+1"}"#, 0),
        (r#"{"id":5}"#, 5),
        (r#"{"id":6,"op":42}"#, 6),
        (r#"{"id":7,"op":"unknown"}"#, 7),
        (r#"{"id":8,"op":"search"}"#, 8),
        (r#"{"id":9,"op":"search","query":123}"#, 9),
        (r#"{"id":10,"op":"run"}"#, 10),
        (r#"{"id":11,"op":"run","value":["x"]}"#, 11),
    ];
    for (line, expected_id) in bad_lines {
        engine.send_raw(line);
        let response = engine.read_response();
        assert_envelope(&response, expected_id);
        assert_eq!(response["items"], json!([]), "line: {line}");
        assert!(
            response["error"]
                .as_str()
                .map(|s| !s.is_empty())
                .unwrap_or(false),
            "expected readable error for {line}: {response}"
        );
    }

    // Blank lines are ignored, not answered.
    engine.send_raw("");
    engine.send_raw("   ");
    // Unknown extra fields are ignored and do not break valid requests.
    engine.send_raw(r#"{"id":20,"op":"search","query":"= 8+8","extra":{"ignored":true}}"#);
    let response = engine.read_response();
    assert_envelope(&response, 20);
    assert_eq!(response["items"][0]["value"], "16");

    let (status, _stderr) = engine.finish();
    assert!(status.success());
}

#[test]
fn framing_limits_utf8_and_field_bounds_recover() {
    let sandbox = Sandbox::new("framing");
    let mut config = minimal_config();
    config["limits"] = json!({
        "max_line_bytes": 512,
        "max_query_bytes": 64,
        "max_error_bytes": 200
    });
    sandbox.write_config(&config);
    let mut engine = sandbox.spawn();

    // Invalid UTF-8 is answered with ID 0 and does not kill the engine.
    engine.send_raw_bytes(&[0xff, 0xfe, b'\n']);
    let response = engine.read_response();
    assert_envelope(&response, 0);
    assert!(response["error"].as_str().unwrap().contains("UTF-8"));

    // An overlong line is drained and answered, then the next line works.
    let long_line = "x".repeat(2000);
    engine.send_raw(&long_line);
    let response = engine.read_response();
    assert_envelope(&response, 0);
    assert!(response["error"].as_str().unwrap().contains("exceeds"));

    // Overlong query field is rejected but does not kill the engine.
    let long_query = format!("= 1+{}", "1+".repeat(80));
    engine.send_raw(&json!({"id": 30, "op": "search", "query": long_query}).to_string());
    let response = engine.read_response();
    assert_envelope(&response, 30);
    assert!(response["error"]
        .as_str()
        .unwrap()
        .contains("maximum length"));

    engine.next_id = 31;
    let response = engine.search("= 2+2");
    assert_envelope(&response, 31);
    assert_eq!(response["items"][0]["value"], "4");

    // A request without trailing newline is still processed at EOF.
    engine.send_raw_bytes(br#"{"id":40,"op":"search","query":"= 5+5"}"#);
    engine.close_stdin();
    let response = engine.read_response();
    assert_envelope(&response, 40);
    assert_eq!(response["items"][0]["value"], "10");

    let (status, _stderr) = engine.finish();
    assert!(status.success());
}

#[test]
fn malformed_config_falls_back_to_defaults_with_stderr_diagnostic() {
    let sandbox = Sandbox::new("badconfig");
    sandbox.write_raw_config("{ this is not valid json");
    let mut engine = sandbox.spawn();

    let response = engine.search("= 6*7");
    assert_envelope(&response, 1);
    assert_eq!(response["items"][0]["value"], "42");

    let (status, stderr) = engine.finish();
    assert!(status.success());
    assert!(
        stderr.contains("config could not be parsed"),
        "expected config diagnostic, got: {stderr}"
    );
    assert!(!stderr.contains("search"));
}

#[test]
fn missing_config_file_uses_defaults_and_clean_eof() {
    let sandbox = Sandbox::new("noconfig");
    // Deliberately do not write config.json.
    let mut engine = sandbox.spawn();
    let response = engine.search("= 10-3");
    assert_envelope(&response, 1);
    assert_eq!(response["items"][0]["title"], "7");
    let response = engine.search("plain-query-with-no-files");
    assert_envelope(&response, 2);
    assert_eq!(response["items"], json!([]));
    assert!(response["error"].is_null());
    let (status, stderr) = engine.finish();
    assert!(status.success());
    assert!(stderr.is_empty(), "unexpected diagnostics: {stderr}");
}

#[test]
fn multiple_requests_flush_and_eof_exits_cleanly() {
    let sandbox = Sandbox::new("flush");
    sandbox.write_config(&minimal_config());
    let mut engine = sandbox.spawn();
    for index in 1..=10u64 {
        let query = format!("= {index}*2");
        let response = engine.search(&query);
        assert_envelope(&response, index);
        assert_eq!(response["items"][0]["value"], (index * 2).to_string());
    }
    // Verify no extra output beyond responses already consumed.
    let (status, stderr) = engine.finish();
    assert!(status.success());
    assert!(stderr.is_empty(), "unexpected diagnostics: {stderr}");
}
