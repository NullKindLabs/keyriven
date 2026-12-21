//! Smoke test through the real desktop engine client to the real
//! `keyriven-engine` binary (no Python mock). Ignored by the default test run
//! because it needs a built engine:
//!
//! ```sh
//! KEYRIVEN_REAL_ENGINE=crates/engine/target/debug/keyriven-engine \
//!   cargo test --manifest-path apps/desktop/Cargo.toml \
//!   --test real_engine_smoke -- --ignored --nocapture
//! ```

use keyriven::engine::{Action, EngineClient, EngineEvent, EngineResponse};
use keyriven::search::engine_query;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn recv_resp(client: &EngineClient, expect_id: u64) -> EngineResponse {
    loop {
        match client.recv_timeout(Duration::from_secs(10)) {
            Ok(EngineEvent::Response(resp)) => {
                if resp.id == expect_id {
                    return resp;
                }
            }
            Ok(EngineEvent::Exited) => panic!("real engine exited unexpectedly"),
            Err(e) => panic!("timed out waiting for real engine response {expect_id}: {e}"),
        }
    }
}

fn temp_dir() -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "keyriven-real-engine-smoke-{}-{stamp}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
#[ignore = "requires KEYRIVEN_REAL_ENGINE=/path/to/keyriven-engine"]
fn real_desktop_client_to_real_engine_smoke() {
    let engine = std::env::var_os("KEYRIVEN_REAL_ENGINE")
        .map(PathBuf::from)
        .expect("set KEYRIVEN_REAL_ENGINE to the built keyriven-engine binary");
    let engine = fs::canonicalize(&engine)
        .unwrap_or_else(|e| panic!("cannot resolve {}: {e}", engine.display()));
    assert!(engine.is_file(), "engine not found: {}", engine.display());

    let base = temp_dir();
    let search_root = base.join("search-root");
    fs::create_dir_all(&search_root).unwrap();
    fs::write(search_root.join("smoke-notes.txt"), "smoke").unwrap();
    let config_path = base.join("engine-config.json");
    let config = serde_json::json!({
        "search": {
            "roots": [search_root.to_string_lossy()],
            "timeout_ms": 1000
        },
        "history": {"enabled": false},
        "mcp": {"servers": []}
    });
    fs::write(&config_path, config.to_string()).unwrap();

    std::env::set_var("KEYRIVEN_ENGINE_PATH", &engine);
    std::env::set_var("KEYRIVEN_ENGINE_CONFIG", &config_path);
    std::env::set_var("KEYRIVEN_ENGINE_DATA_DIR", base.join("data"));
    std::env::set_var("HOME", base.join("home"));
    std::env::set_var("XDG_CONFIG_HOME", base.join("xdg-config"));
    std::env::set_var("XDG_DATA_HOME", base.join("xdg-data"));

    let client = EngineClient::new();

    // Calculator: desktop serializes the request, engine returns copy item.
    let id = client.search("= 6*7").expect("spawn real engine");
    let resp = recv_resp(&client, id);
    assert_eq!(resp.error, None);
    assert_eq!(resp.items.len(), 1);
    assert_eq!(resp.items[0].title, "42");
    assert_eq!(resp.items[0].action, Action::Copy);
    assert_eq!(resp.items[0].value, "42");

    // Shell: search only prepares an opaque token; run executes it.
    let id = client.search("> printf keyriven-smoke").unwrap();
    let resp = recv_resp(&client, id);
    assert_eq!(resp.error, None);
    assert_eq!(resp.items.len(), 1);
    assert_eq!(resp.items[0].action, Action::Confirm);
    let token = resp.items[0].value.clone();
    assert!(token.starts_with("act_"), "opaque token: {token}");
    let id = client.run(&token).unwrap();
    let resp = recv_resp(&client, id);
    assert_eq!(resp.error, None);
    assert_eq!(resp.items.len(), 1);
    assert_eq!(resp.items[0].action, Action::Display);
    assert_eq!(resp.items[0].value, "keyriven-smoke");

    // Plain file search via desktop `/` routing (slash stripped locally).
    let plain = engine_query("/smoke-notes").expect("valid / query reaches engine");
    let id = client.search(plain).unwrap();
    let resp = recv_resp(&client, id);
    assert_eq!(resp.error, None);
    assert_eq!(resp.items.len(), 1);
    assert_eq!(resp.items[0].action, Action::Display);
    assert_eq!(
        resp.items[0].value,
        search_root.join("smoke-notes.txt").to_string_lossy()
    );

    let _ = fs::remove_dir_all(&base);
}
