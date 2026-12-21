//! BYOK AI tests against a local mock OpenAI-compatible provider.
//! Verifies the request shape (Bearer key from config, chat/completions
//! body) and that errors never leak the key.

use keyriven::ai::{ask, AiConfig, AiError};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::Duration;

/// Start a one-shot mock provider. Returns (base_url, request_text_rx).
fn mock_provider(status: u16, body: &'static str) -> (String, std::sync::mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            // Read headers, then exactly Content-Length bytes of body.
            let mut data: Vec<u8> = Vec::new();
            let mut chunk = [0u8; 4096];
            let header_end = loop {
                match stream.read(&mut chunk) {
                    Ok(0) => break None,
                    Ok(n) => {
                        data.extend_from_slice(&chunk[..n]);
                        if let Some(pos) = find(&data, b"\r\n\r\n") {
                            break Some(pos + 4);
                        }
                    }
                    Err(_) => break None,
                }
            };
            if let Some(hend) = header_end {
                let headers = String::from_utf8_lossy(&data[..hend]).to_string();
                let len: usize = headers
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .and_then(|v| v.trim().parse().ok())
                    })
                    .unwrap_or(0);
                while data.len() < hend + len {
                    match stream.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => data.extend_from_slice(&chunk[..n]),
                        Err(_) => break,
                    }
                }
                let _ = tx.send(String::from_utf8_lossy(&data[..hend + len]).to_string());
            }
            let reason = if status == 200 { "OK" } else { "Unauthorized" };
            let resp = format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        }
    });
    (format!("http://{addr}/v1"), rx)
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn cfg(base_url: String) -> AiConfig {
    AiConfig {
        base_url,
        model: "mock-model".to_string(),
        api_key: Some("test-key-do-not-leak".to_string()),
    }
}

#[test]
fn asks_mock_provider_with_bearer_key() {
    let (base, rx) = mock_provider(
        200,
        r#"{"choices":[{"message":{"role":"assistant","content":"Mock answer: 4"}}]}"#,
    );
    let answer = ask(&cfg(base), "what is 2+2?").expect("mock provider should answer");
    assert_eq!(answer, "Mock answer: 4");
    let request = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(request.contains("POST /v1/chat/completions"), "{request}");
    assert!(request.contains("Bearer test-key-do-not-leak"), "{request}");
    assert!(
        request.contains("\"model\":\"mock-model\"")
            || request.contains("\"model\": \"mock-model\""),
        "{request}"
    );
    assert!(request.contains("what is 2+2?"), "{request}");
}

#[test]
fn http_error_is_reported_without_leaking_key() {
    let (base, _rx) = mock_provider(401, r#"{"error":"bad key"}"#);
    let err = ask(&cfg(base), "secret question").unwrap_err();
    assert_eq!(err, AiError::HttpStatus(401));
    let rendered = err.to_string();
    assert!(
        !rendered.contains("test-key-do-not-leak"),
        "key leaked: {rendered}"
    );
    assert!(
        !rendered.contains("secret question"),
        "question leaked: {rendered}"
    );
}

#[test]
fn missing_key_fails_before_network() {
    let mut c = cfg("http://127.0.0.1:1/v1".to_string());
    c.api_key = None;
    assert_eq!(ask(&c, "hello"), Err(AiError::MissingKey));
}
