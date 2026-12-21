//! End-to-end protocol test against the Python mock engine: spawn via
//! `KEYRIVEN_ENGINE_PATH`, JSON Lines in/out, confirm→run token flow, and
//! missing-engine recovery. Kept in one test because it owns the
//! process-global env var.

use keyriven::engine::{Action, EngineClient, EngineEvent, EngineResponse};
use keyriven::search::{engine_query, plain_engine_query};
use std::time::Duration;

fn mock_engine_path() -> std::path::PathBuf {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mock_engine.py");
    // The fixture is invoked directly (shebang); ensure it is executable.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755));
    }
    path
}

fn recv_resp(client: &EngineClient, expect_id: u64) -> EngineResponse {
    loop {
        match client.recv_timeout(Duration::from_secs(5)) {
            Ok(EngineEvent::Response(resp)) => {
                if resp.id == expect_id {
                    return resp;
                }
            }
            Ok(EngineEvent::Exited) => panic!("engine exited unexpectedly"),
            Err(e) => panic!("timed out waiting for engine response {expect_id}: {e}"),
        }
    }
}

#[test]
fn mock_engine_protocol_end_to_end() {
    std::env::set_var("KEYRIVEN_ENGINE_PATH", mock_engine_path());
    let client = EngineClient::new();

    // Calculator search (= prefix): copy-able result.
    let id = client
        .search("= 6*7")
        .expect("search should spawn mock engine");
    let resp = recv_resp(&client, id);
    assert_eq!(resp.items.len(), 1);
    assert_eq!(resp.items[0].title, "42");
    assert_eq!(resp.items[0].action, Action::Copy);
    assert_eq!(resp.items[0].value, "42");
    assert_eq!(resp.error, None);

    // Command search (> prefix): confirm item carrying an opaque token,
    // then run with the token unchanged.
    let id = client.search(">echo hello").unwrap();
    let resp = recv_resp(&client, id);
    assert_eq!(resp.items[0].action, Action::Confirm);
    let token = resp.items[0].value.clone();
    assert!(token.starts_with("mock-run:"), "opaque token: {token}");
    let id = client.run(&token).unwrap();
    let resp = recv_resp(&client, id);
    assert_eq!(resp.items[0].action, Action::Display);
    assert_eq!(resp.items[0].value, "mock ran: echo hello");

    // MCP-ish search (@ prefix).
    let id = client.search("@weather Paris").unwrap();
    let resp = recv_resp(&client, id);
    assert_eq!(resp.items[0].value, "tool output: weather Paris");

    // Plain file search via the `/` prefix: `/` is stripped locally and the
    // remainder is sent as a plain engine query (no prefix on the wire).
    assert_eq!(plain_engine_query("/notes.txt"), Some("notes.txt"));
    let plain = engine_query("/notes.txt").expect("valid / query reaches engine");
    assert_eq!(plain, "notes.txt", "slash stripped before forwarding");
    let id = client.search(plain).unwrap();
    let resp = recv_resp(&client, id);
    assert_eq!(resp.items.len(), 1);
    assert_eq!(resp.items[0].action, Action::Display);
    assert_eq!(resp.items[0].value, "file:notes.txt");
    assert_eq!(resp.error, None);
    // Empty / special-prefixed remainders are refused locally, never sent.
    for q in ["/", "/=2+2", "/>ls", "/@tool", "/?hi", "//x"] {
        assert_eq!(engine_query(q), None, "{q:?} must not be forwarded");
    }

    // Bad expression: readable error in the envelope, engine stays alive.
    let id = client.search("= 1/0").unwrap();
    let resp = recv_resp(&client, id);
    assert!(
        resp.error.is_some(),
        "expected readable error, got {resp:?}"
    );

    // Missing engine: readable error, no panic, desktop keeps working.
    std::env::set_var("KEYRIVEN_ENGINE_PATH", "/nonexistent/keyriven-engine");
    let client2 = EngineClient::new();
    match client2.search("=1+1") {
        Ok(_) => panic!("search should fail without an engine (found one on PATH/sibling?)"),
        Err(e) => assert!(e.contains("not found"), "readable error expected: {e}"),
    }
    std::env::remove_var("KEYRIVEN_ENGINE_PATH");
}
