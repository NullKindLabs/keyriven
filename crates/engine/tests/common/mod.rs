#![allow(dead_code)]

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static COUNTER: AtomicU64 = AtomicU64::new(0);

pub struct Sandbox {
    pub dir: PathBuf,
    pub config_path: PathBuf,
    pub data_dir: PathBuf,
    pub home: PathBuf,
}

impl Sandbox {
    pub fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "keyriven-engine-it-{}-{}-{}-{}",
            tag,
            std::process::id(),
            nanos,
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let home = dir.join("home");
        let data_dir = dir.join("data");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();
        let config_path = dir.join("config.json");
        Self {
            dir,
            config_path,
            data_dir,
            home,
        }
    }

    pub fn write_config(&self, config: &Value) {
        std::fs::write(
            &self.config_path,
            serde_json::to_vec_pretty(config).unwrap(),
        )
        .unwrap();
    }

    pub fn write_raw_config(&self, text: &str) {
        std::fs::write(&self.config_path, text).unwrap();
    }

    pub fn history_path(&self) -> PathBuf {
        self.data_dir.join("history.json")
    }

    fn base_command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_keyriven-engine"));
        command
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", self.dir.join("xdg-config"))
            .env("XDG_DATA_HOME", self.dir.join("xdg-data"))
            .env_remove("KEYRIVEN_ENGINE_CONFIG")
            .env_remove("KEYRIVEN_ENGINE_DATA_DIR");
        command
    }

    fn spawn_command(&self, command: &mut Command) -> EngineProcess {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().expect("spawn keyriven-engine");
        let stdin = child.stdin.take().expect("stdin pipe");
        let stdout = child.stdout.take().expect("stdout pipe");
        let stderr = child.stderr.take().expect("stderr pipe");
        EngineProcess {
            child,
            stdin: Some(stdin),
            stdout: BufReader::new(stdout),
            stderr: Some(stderr),
            next_id: 1,
        }
    }

    pub fn spawn(&self) -> EngineProcess {
        let mut command = self.base_command();
        command
            .env("KEYRIVEN_ENGINE_CONFIG", &self.config_path)
            .env("KEYRIVEN_ENGINE_DATA_DIR", &self.data_dir);
        self.spawn_command(&mut command)
    }

    /// Spawn with explicit extra env vars; KEYRIVEN config and data
    /// overrides are cleared first unless included in `envs`.
    pub fn spawn_with_env(&self, envs: &[(&str, &Path)]) -> EngineProcess {
        let mut command = self.base_command();
        for (key, value) in envs {
            command.env(key, value);
        }
        self.spawn_command(&mut command)
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub struct EngineProcess {
    pub child: Child,
    pub stdin: Option<ChildStdin>,
    pub stdout: BufReader<ChildStdout>,
    pub stderr: Option<ChildStderr>,
    pub next_id: u64,
}

impl EngineProcess {
    pub fn send_raw_bytes(&mut self, bytes: &[u8]) {
        let stdin = self.stdin.as_mut().expect("stdin open");
        stdin.write_all(bytes).expect("write stdin");
        stdin.flush().expect("flush stdin");
    }

    pub fn send_raw(&mut self, line: &str) {
        let mut bytes = line.as_bytes().to_vec();
        bytes.push(b'\n');
        self.send_raw_bytes(&bytes);
    }

    pub fn close_stdin(&mut self) {
        self.stdin.take();
    }

    pub fn send_request(&mut self, mut request: Value) -> u64 {
        let id = match request.get("id").and_then(Value::as_u64) {
            Some(id) => id,
            None => {
                let id = self.next_id;
                self.next_id += 1;
                request["id"] = json!(id);
                id
            }
        };
        self.send_raw(&request.to_string());
        id
    }

    pub fn read_line(&mut self) -> String {
        let mut line = String::new();
        let read = self.stdout.read_line(&mut line).expect("read stdout line");
        assert!(read > 0, "engine closed stdout unexpectedly");
        assert!(line.ends_with('\n'), "response line must end with newline");
        line
    }

    pub fn read_response(&mut self) -> Value {
        let line = self.read_line();
        serde_json::from_str(&line)
            .unwrap_or_else(|err| panic!("bad response line {line:?}: {err}"))
    }

    pub fn search(&mut self, query: &str) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let request = json!({"id": id, "op": "search", "query": query});
        self.send_raw(&request.to_string());
        let response = self.read_response();
        assert_eq!(
            response["id"],
            json!(id),
            "response id mismatch: {response}"
        );
        response
    }

    pub fn run(&mut self, value: &str) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let request = json!({"id": id, "op": "run", "value": value});
        self.send_raw(&request.to_string());
        let response = self.read_response();
        assert_eq!(
            response["id"],
            json!(id),
            "response id mismatch: {response}"
        );
        response
    }

    pub fn finish(mut self) -> (ExitStatus, String) {
        drop(self.stdin.take());
        let status = self.child.wait().expect("wait for engine");
        let mut stderr = String::new();
        if let Some(mut pipe) = self.stderr.take() {
            let _ = pipe.read_to_string(&mut stderr);
        }
        (status, stderr)
    }
}

pub fn assert_envelope(response: &Value, expected_id: u64) {
    let object = response.as_object().expect("response must be object");
    let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        vec!["error", "id", "items"],
        "envelope keys: {response}"
    );
    assert_eq!(response["id"], json!(expected_id));
    let items = response["items"].as_array().expect("items must be array");
    for item in items {
        let item_object = item.as_object().expect("item must be object");
        let mut item_keys: Vec<&str> = item_object.keys().map(String::as_str).collect();
        item_keys.sort_unstable();
        assert_eq!(
            item_keys,
            vec!["action", "subtitle", "title", "value"],
            "item keys: {item}"
        );
        for field in ["title", "subtitle", "action", "value"] {
            assert!(
                item[field].is_string(),
                "field {field} must be string: {item}"
            );
        }
        assert!(
            ["copy", "display", "confirm"].contains(&item["action"].as_str().unwrap()),
            "unexpected action: {item}"
        );
    }
    assert!(response["error"].is_null() || response["error"].is_string());
}

pub fn fixture_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mock_mcp.py")
}
