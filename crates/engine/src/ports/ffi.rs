//! C ABI for the native ports. All strings are UTF-8; returned strings are
//! owned by the caller and must be released with `keyriven_core_string_free`.
//! Every entry point catches panics so unwinding never crosses the C boundary.

use crate::ports::session::LauncherSession;
use std::ffi::{CStr, CString};
use std::os::raw::c_char;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

const CORE_VERSION: &[u8] = b"keyriven-core 0.1.0 (jsonl-protocol-1)\0";
const ERROR_JSON: &str = r#"{"mode":"error","query":"","results":[],"fileQuery":null,"filesReady":true,"error":"Shared core error"}"#;

pub struct KeyrivenCore {
    session: Mutex<LauncherSession>,
}

fn cstr_to_string(ptr: *const c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: callers pass NUL-terminated UTF-8 strings for the duration of the
    // call. Invalid UTF-8 is rejected instead of being interpreted.
    let text = unsafe { CStr::from_ptr(ptr) }.to_str().ok()?;
    Some(text.to_owned())
}

fn into_c_string(text: String) -> *mut c_char {
    match CString::new(text) {
        Ok(value) => value.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

fn lock_session(core: &KeyrivenCore) -> MutexGuard<'_, LauncherSession> {
    match core.session.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// Create a session. `usage_path` may be NULL for an in-memory store.
///
/// # Safety
/// `usage_path`, when non-NULL, must be a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn keyriven_core_new(usage_path: *const c_char) -> *mut KeyrivenCore {
    let result = catch_unwind(AssertUnwindSafe(|| {
        let usage_path = cstr_to_string(usage_path).map(PathBuf::from);
        Box::into_raw(Box::new(KeyrivenCore {
            session: Mutex::new(LauncherSession::new(usage_path)),
        }))
    }));
    result.unwrap_or(std::ptr::null_mut())
}

/// # Safety
/// `core` must be NULL or a live pointer returned by `keyriven_core_new` that
/// has not already been freed.
#[no_mangle]
pub unsafe extern "C" fn keyriven_core_free(core: *mut KeyrivenCore) {
    if core.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: the pointer came from `keyriven_core_new` and is freed once.
        unsafe {
            drop(Box::from_raw(core));
        }
    }));
}

/// Static version string. Do not free.
#[no_mangle]
pub extern "C" fn keyriven_core_version() -> *const c_char {
    CORE_VERSION.as_ptr() as *const c_char
}

/// Replace the native-discovered app catalog. JSON shape:
/// `{"apps":[{"id","name","subtitle","keywords","iconRef","launchTarget"}]}`.
/// Returns 0 on success, -1 on invalid input, -2 on a NULL core.
///
/// # Safety
/// `core` must be NULL or a live session pointer; `catalog_json` must be a
/// valid NUL-terminated UTF-8 string when non-NULL.
#[no_mangle]
pub unsafe extern "C" fn keyriven_core_set_catalog(
    core: *mut KeyrivenCore,
    catalog_json: *const c_char,
) -> i32 {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        if core.is_null() {
            return -2;
        }
        let Some(json) = cstr_to_string(catalog_json) else {
            return -1;
        };
        // SAFETY: non-null core from `keyriven_core_new`; access is serialized by
        // the session mutex.
        let core = unsafe { &*core };
        let mut session = lock_session(core);
        match session.set_catalog_json(&json) {
            Ok(()) => 0,
            Err(_) => -1,
        }
    }));
    outcome.unwrap_or(-1)
}

/// Replace the cached native file index. JSON shape:
/// `{"files":[{"path","subtitle"}]}`. Returns 0 / -1 / -2 as above.
///
/// # Safety
/// `core` must be NULL or a live session pointer; `files_json` must be a
/// valid NUL-terminated UTF-8 string when non-NULL.
#[no_mangle]
pub unsafe extern "C" fn keyriven_core_set_files(
    core: *mut KeyrivenCore,
    files_json: *const c_char,
) -> i32 {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        if core.is_null() {
            return -2;
        }
        let Some(json) = cstr_to_string(files_json) else {
            return -1;
        };
        // SAFETY: non-null core from `keyriven_core_new`; access is serialized by
        // the session mutex.
        let core = unsafe { &*core };
        let mut session = lock_session(core);
        match session.set_files_json(&json) {
            Ok(()) => 0,
            Err(_) => -1,
        }
    }));
    outcome.unwrap_or(-1)
}

/// Run one search. Returns a JSON `SearchResponse` that must be freed with
/// `keyriven_core_string_free`. Invalid input yields an error-mode response.
///
/// # Safety
/// `core` must be NULL or a live session pointer; `request_json` must be a
/// valid NUL-terminated UTF-8 string when non-NULL.
#[no_mangle]
pub unsafe extern "C" fn keyriven_core_search(
    core: *mut KeyrivenCore,
    request_json: *const c_char,
) -> *mut c_char {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        if core.is_null() {
            return to_owned_c_string(ERROR_JSON.to_string());
        }
        let Some(json) = cstr_to_string(request_json) else {
            return to_owned_c_string(
                crate::ports::model::SearchResponse::error("Invalid search request string")
                    .to_string_json(),
            );
        };
        // SAFETY: non-null core from `keyriven_core_new`; access is serialized by
        // the session mutex.
        let core = unsafe { &*core };
        let session = lock_session(core);
        to_owned_c_string(session.search_json(&json))
    }));
    outcome.unwrap_or_else(|_| to_owned_c_string(ERROR_JSON.to_string()))
}

/// Record one successful app launch/file open. Returns 0 on success.
///
/// # Safety
/// `core` must be NULL or a live session pointer; `kind` and `identifier` must
/// be valid NUL-terminated UTF-8 strings when non-NULL.
#[no_mangle]
pub unsafe extern "C" fn keyriven_core_record_use(
    core: *mut KeyrivenCore,
    kind: *const c_char,
    identifier: *const c_char,
    now: u64,
) -> i32 {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        if core.is_null() {
            return -2;
        }
        let (Some(kind), Some(identifier)) = (cstr_to_string(kind), cstr_to_string(identifier))
        else {
            return -1;
        };
        // SAFETY: non-null core from `keyriven_core_new`; access is serialized by
        // the session mutex.
        let core = unsafe { &*core };
        let mut session = lock_session(core);
        match session.record_use(&kind, &identifier, now) {
            Ok(()) => 0,
            Err(_) => -1,
        }
    }));
    outcome.unwrap_or(-1)
}

fn ai_result_c_string(outcome: Result<serde_json::Value, String>) -> *mut c_char {
    let value = match outcome {
        Ok(value) => value,
        Err(error) => serde_json::json!({"ok": false, "error": error}),
    };
    to_owned_c_string(value.to_string())
}

/// Portable BYOK AI defaults JSON: `{"ok":true,"baseUrl":"...","model":"..."}`.
/// Release with `keyriven_core_string_free`.
#[no_mangle]
pub extern "C" fn keyriven_core_ai_defaults() -> *mut c_char {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        Ok(serde_json::json!({
            "ok": true,
            "baseUrl": crate::ports::ai::DEFAULT_BASE_URL,
            "model": crate::ports::ai::DEFAULT_MODEL,
        }))
    }));
    ai_result_c_string(outcome.unwrap_or_else(|_| Err("AI defaults unavailable".to_owned())))
}

/// Prepare one explicit `?` AI query. Request JSON:
/// `{"query":"? ...","baseUrl":"...","model":"..."}`. Returns
/// `{"ok":true,"question":"...","endpoint":"...","bodyJson":"..."}` or
/// `{"ok":false,"error":"..."}`. The API key is never passed to or returned
/// from the shared core. Release with `keyriven_core_string_free`.
///
/// # Safety
/// `request_json` must be NULL or a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn keyriven_core_ai_prepare(request_json: *const c_char) -> *mut c_char {
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<serde_json::Value, String> {
        let json = monitor_string_arg(request_json, "request_json")?;
        let request: crate::ports::ai::PrepareRequest =
            serde_json::from_str(&json).map_err(|_| "Invalid AI request JSON".to_string())?;
        let prepared = crate::ports::ai::prepare(&request.query, &request.base_url, &request.model)
            .map_err(|error| error.to_string())?;
        Ok(serde_json::json!({
            "ok": true,
            "question": prepared.question,
            "endpoint": prepared.endpoint,
            "bodyJson": prepared.body_json,
            "goEndpoint": prepared.go_endpoint,
        }))
    }));
    ai_result_c_string(outcome.unwrap_or_else(|_| Err("AI request preparation failed".to_owned())))
}

/// Describe a provider HTTP failure safely. Returns
/// `{"ok":true,"message":"..."}`; the message is bounded and never includes
/// the API key, question, arbitrary response text or provider message body.
/// Release with `keyriven_core_string_free`.
///
/// # Safety
/// `response_body` must be NULL or a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn keyriven_core_ai_http_error(
    status: u32,
    response_body: *const c_char,
) -> *mut c_char {
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<serde_json::Value, String> {
        let status = u16::try_from(status).unwrap_or(0);
        let body = cstr_to_string(response_body).unwrap_or_default();
        let message = crate::ports::ai::http_error_message(status, &body);
        Ok(serde_json::json!({"ok": true, "message": message}))
    }));
    ai_result_c_string(outcome.unwrap_or_else(|_| Err("AI error message unavailable".to_owned())))
}

/// Parse one OpenAI-compatible chat-completion response body. Returns
/// `{"ok":true,"answer":"..."}` or `{"ok":false,"error":"..."}`. Errors never
/// echo the response body or question. Release with `keyriven_core_string_free`.
///
/// # Safety
/// `response_body` must be NULL or a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn keyriven_core_ai_parse_response(
    response_body: *const c_char,
) -> *mut c_char {
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<serde_json::Value, String> {
        let body = cstr_to_string(response_body)
            .ok_or_else(|| "Invalid AI response string".to_string())?;
        let answer = crate::ports::ai::parse_answer(&body).map_err(|error| error.to_string())?;
        Ok(serde_json::json!({"ok": true, "answer": answer}))
    }));
    ai_result_c_string(outcome.unwrap_or_else(|_| Err("AI response parsing failed".to_owned())))
}

/// Release a string returned by the search entry point or NULL.
///
/// # Safety
/// `ptr` must be NULL or an owned string pointer returned by this module that
/// has not already been freed.
#[no_mangle]
pub unsafe extern "C" fn keyriven_core_string_free(ptr: *mut c_char) {
    if ptr.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: the pointer came from `CString::into_raw` in this module.
        unsafe {
            drop(CString::from_raw(ptr));
        }
    }));
}

fn to_owned_c_string(text: String) -> *mut c_char {
    let ptr = into_c_string(text);
    if !ptr.is_null() {
        return ptr;
    }
    CString::new(ERROR_JSON)
        .map(CString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

const MONITOR_ERROR_FALLBACK: &str = r#"{"ok":false,"error":"Shared core error"}"#;

fn monitor_error_json(message: &str) -> String {
    serde_json::json!({
        "ok": false,
        "error": crate::util::truncate_text(message.trim(), 280),
    })
    .to_string()
}

fn monitor_string_arg(ptr: *const c_char, name: &str) -> Result<String, String> {
    cstr_to_string(ptr).ok_or_else(|| format!("{name} must be a non-null UTF-8 string"))
}

fn monitor_result_c_string(result: Result<String, String>) -> *mut c_char {
    let text = result.unwrap_or_else(|err| monitor_error_json(&err));
    let ptr = into_c_string(text);
    if !ptr.is_null() {
        return ptr;
    }
    CString::new(MONITOR_ERROR_FALLBACK)
        .map(CString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

/// Validate and normalize monitor configuration JSON. Returns an owned JSON
/// object `{"ok":true,"config":{...}}` or `{"ok":false,"error":"..."}`. Release
/// with `keyriven_core_string_free`.
///
/// # Safety
/// `config_json` must be NULL or a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn keyriven_core_monitor_config(config_json: *const c_char) -> *mut c_char {
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<String, String> {
        let json = monitor_string_arg(config_json, "config_json")?;
        let config = crate::monitor::MonitorConfig::from_json_str(&json)?;
        serde_json::to_string(&serde_json::json!({"ok": true, "config": config}))
            .map_err(|err| format!("could not encode monitor config: {err}"))
    }));
    monitor_result_c_string(
        outcome.unwrap_or_else(|_| Err("monitor config validation failed".to_owned())),
    )
}

/// Validate and normalize one `keyriven-monitor` snapshot JSON payload. Returns
/// an owned JSON object `{"ok":true,"snapshot":{...}}` or
/// `{"ok":false,"error":"..."}`. Release with `keyriven_core_string_free`.
///
/// # Safety
/// `snapshot_json` must be NULL or a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn keyriven_core_monitor_snapshot(
    snapshot_json: *const c_char,
) -> *mut c_char {
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<String, String> {
        let json = monitor_string_arg(snapshot_json, "snapshot_json")?;
        let snapshot = crate::monitor::parse_snapshot_payload(&json)?;
        serde_json::to_string(&serde_json::json!({"ok": true, "snapshot": snapshot}))
            .map_err(|err| format!("could not encode metrics snapshot: {err}"))
    }));
    monitor_result_c_string(
        outcome.unwrap_or_else(|_| Err("metrics snapshot validation failed".to_owned())),
    )
}

/// Evaluate opt-in host alerts for one poll. `request_json` is
/// `{"alerts":{...},"hostId":"...","hostName":"...","reachable":true,
/// "snapshot":{...}|null,"previousActive":["..."]}`. Returns an owned JSON
/// object `{"ok":true,"active":[...],"raised":[...],"cleared":[...]}` or
/// `{"ok":false,"error":"..."}`. Release with `keyriven_core_string_free`.
///
/// # Safety
/// `request_json` must be NULL or a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn keyriven_core_monitor_alerts(request_json: *const c_char) -> *mut c_char {
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<String, String> {
        let json = monitor_string_arg(request_json, "request_json")?;
        let evaluation = crate::monitor::alerts::evaluate_alerts_request(&json)?;
        serde_json::to_string(&serde_json::json!({
            "ok": true,
            "active": evaluation.active,
            "raised": evaluation.raised,
            "cleared": evaluation.cleared,
        }))
        .map_err(|err| format!("could not encode alert evaluation: {err}"))
    }));
    monitor_result_c_string(outcome.unwrap_or_else(|_| Err("alert evaluation failed".to_owned())))
}

trait ResponseJson {
    fn to_string_json(&self) -> String;
}

impl ResponseJson for crate::ports::model::SearchResponse {
    fn to_string_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| ERROR_JSON.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn c(text: &str) -> CString {
        CString::new(text).unwrap()
    }

    fn search(core: *mut KeyrivenCore, request: &Value) -> Value {
        let request = c(&request.to_string());
        let raw = unsafe { keyriven_core_search(core, request.as_ptr()) };
        assert!(!raw.is_null());
        // SAFETY: raw is a valid NUL-terminated string returned by the core.
        let text = unsafe { CStr::from_ptr(raw) }.to_str().unwrap().to_owned();
        unsafe { keyriven_core_string_free(raw) };
        serde_json::from_str(&text).unwrap()
    }

    #[test]
    fn version_mentions_shared_core_and_protocol() {
        let version = unsafe { CStr::from_ptr(keyriven_core_version()) }
            .to_str()
            .unwrap();
        assert!(version.contains("keyriven-core"));
        assert!(version.contains("jsonl-protocol-1"));
    }

    #[test]
    fn ffi_round_trip_catalog_search_frecency_and_files() {
        let usage = std::env::temp_dir().join(format!(
            "keyriven-core-ffi-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let usage_c = c(usage.to_str().unwrap());
        let core = unsafe { keyriven_core_new(usage_c.as_ptr()) };
        assert!(!core.is_null());

        let catalog = c(&json!({
            "apps": [
                {"id": "calc", "name": "Calculator", "subtitle": "Application", "keywords": ["math"], "iconRef": "/Applications/Calculator.app", "launchTarget": "/Applications/Calculator.app"},
                {"id": "notes", "name": "Notes", "subtitle": "Application", "keywords": [], "iconRef": "/Applications/Notes.app", "launchTarget": "/Applications/Notes.app"}
            ]
        })
        .to_string());
        assert_eq!(
            unsafe { keyriven_core_set_catalog(core, catalog.as_ptr()) },
            0
        );

        let calc = search(
            core,
            &json!({"query": "= 6*7", "files": [], "filesReady": true, "maxResults": 6, "now": 1_760_000_000u64}),
        );
        assert_eq!(calc["mode"], "calculator");
        assert_eq!(calc["results"][0]["title"], "42");
        assert_eq!(calc["results"][0]["action"], "copy");

        let ranked = search(
            core,
            &json!({"query": "calc", "files": [], "filesReady": true, "maxResults": 6, "now": 1_760_000_000u64}),
        );
        assert_eq!(ranked["results"][0]["title"], "Calculator");

        let kind = c("app");
        let id = c("/Applications/Notes.app");
        assert_eq!(
            unsafe { keyriven_core_record_use(core, kind.as_ptr(), id.as_ptr(), 1_760_000_000) },
            0
        );
        let empty = search(
            core,
            &json!({"query": "", "files": [], "filesReady": true, "maxResults": 6, "now": 1_760_000_000u64}),
        );
        assert_eq!(empty["results"][0]["title"], "Notes");
        let raw_usage = std::fs::read_to_string(&usage).unwrap();
        assert!(!raw_usage.contains("Notes"));
        assert!(raw_usage.contains(&crate::ports::usage::UsageStore::key(
            "app",
            "/Applications/Notes.app"
        )));

        let files = c(
            &json!({"files": [{"path": "/Users/demo/report.pdf", "subtitle": "File · Documents"}]})
                .to_string(),
        );
        assert_eq!(unsafe { keyriven_core_set_files(core, files.as_ptr()) }, 0);
        let file_search = search(
            core,
            &json!({"query": "report", "files": [], "filesReady": true, "useIndexedFiles": true, "maxResults": 6, "now": 1_760_000_000u64}),
        );
        assert_eq!(file_search["results"][0]["kind"], "file");
        assert_eq!(file_search["results"][0]["action"], "open_file");

        let bad = c("{not json");
        let raw = unsafe { keyriven_core_search(core, bad.as_ptr()) };
        let value: Value =
            serde_json::from_str(unsafe { CStr::from_ptr(raw) }.to_str().unwrap()).unwrap();
        unsafe { keyriven_core_string_free(raw) };
        assert_eq!(value["mode"], "error");
        assert!(value["error"].is_string());

        unsafe { keyriven_core_free(core) };
        let _ = std::fs::remove_file(&usage);
    }

    fn owned_value(raw: *mut c_char) -> Value {
        assert!(!raw.is_null());
        // SAFETY: raw is a valid NUL-terminated string returned by the core.
        let text = unsafe { CStr::from_ptr(raw) }.to_str().unwrap().to_owned();
        unsafe { keyriven_core_string_free(raw) };
        serde_json::from_str(&text).unwrap()
    }

    #[test]
    fn ai_ffi_prepares_parses_and_never_echoes_secrets() {
        let defaults = owned_value(keyriven_core_ai_defaults());
        assert_eq!(defaults["ok"], true);
        assert_eq!(defaults["baseUrl"], crate::ports::ai::DEFAULT_BASE_URL);
        assert_eq!(defaults["model"], crate::ports::ai::DEFAULT_MODEL);

        let request = c(&json!({
            "query": "? what is 2+2?",
            "baseUrl": "https://api.example.com/v1/",
            "model": "mock-model"
        })
        .to_string());
        let prepared = owned_value(unsafe { keyriven_core_ai_prepare(request.as_ptr()) });
        assert_eq!(prepared["ok"], true);
        assert_eq!(prepared["question"], "what is 2+2?");
        assert_eq!(
            prepared["endpoint"],
            "https://api.example.com/v1/chat/completions"
        );
        assert_eq!(prepared["goEndpoint"], false);
        let body = prepared["bodyJson"].as_str().unwrap();
        assert!(body.contains("mock-model"));
        assert!(body.contains("what is 2+2?"));
        assert!(!serde_json::to_string(&prepared)
            .unwrap()
            .contains("test-key"));

        let go_request = c(&json!({
            "query": "? hello",
            "baseUrl": "https://opencode.ai/inference/go/openai/v1",
            "model": "deepseek-v4.1-flash"
        })
        .to_string());
        let go_prepared = owned_value(unsafe { keyriven_core_ai_prepare(go_request.as_ptr()) });
        assert_eq!(go_prepared["ok"], true);
        assert_eq!(go_prepared["goEndpoint"], true);

        let error_body = c(
            r#"{"error":{"type":"invalid_request_error","code":"missing_param","message":"secret question test-key"}}"#,
        );
        let described =
            owned_value(unsafe { keyriven_core_ai_http_error(400, error_body.as_ptr()) });
        assert_eq!(described["ok"], true);
        let message = described["message"].as_str().unwrap();
        assert!(message.contains("HTTP 400"));
        assert!(message.contains("invalid_request_error"));
        assert!(message.contains("missing_param"));
        assert!(!message.contains("secret question"));
        assert!(!message.contains("test-key"));

        let bad_request =
            c(&json!({"query": "? hi", "baseUrl": "ftp://x", "model": "m"}).to_string());
        let failed = owned_value(unsafe { keyriven_core_ai_prepare(bad_request.as_ptr()) });
        assert_eq!(failed["ok"], false);
        assert!(failed["error"].as_str().unwrap().contains("http"));

        let empty_question = c(&json!({"query": "?", "baseUrl": "", "model": ""}).to_string());
        let empty = owned_value(unsafe { keyriven_core_ai_prepare(empty_question.as_ptr()) });
        assert_eq!(empty["ok"], false);
        assert!(empty["error"].as_str().unwrap().contains("after '?'"));

        let response =
            c(r#"{"choices":[{"message":{"role":"assistant","content":"  Mock answer: 4  "}}]}"#);
        let parsed = owned_value(unsafe { keyriven_core_ai_parse_response(response.as_ptr()) });
        assert_eq!(parsed["ok"], true);
        assert_eq!(parsed["answer"], "Mock answer: 4");

        let secret_body = c("not json with secret-question");
        let bad = owned_value(unsafe { keyriven_core_ai_parse_response(secret_body.as_ptr()) });
        assert_eq!(bad["ok"], false);
        assert!(!serde_json::to_string(&bad)
            .unwrap()
            .contains("secret-question"));

        let malformed = c("{not json");
        let malformed_ai = owned_value(unsafe { keyriven_core_ai_prepare(malformed.as_ptr()) });
        assert_eq!(malformed_ai["ok"], false);
    }

    #[test]
    fn null_pointers_are_safe() {
        // A NULL usage path is valid and yields an in-memory store.
        let core = unsafe { keyriven_core_new(std::ptr::null()) };
        assert!(!core.is_null());
        unsafe {
            keyriven_core_free(core);
            keyriven_core_free(std::ptr::null_mut());
            keyriven_core_string_free(std::ptr::null_mut());
        }
        assert_eq!(
            unsafe { keyriven_core_set_catalog(std::ptr::null_mut(), std::ptr::null()) },
            -2
        );
        assert_eq!(
            unsafe {
                keyriven_core_record_use(
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    std::ptr::null(),
                    0,
                )
            },
            -2
        );
        let request = c("{}");
        let raw = unsafe { keyriven_core_search(std::ptr::null_mut(), request.as_ptr()) };
        assert!(!raw.is_null());
        unsafe { keyriven_core_string_free(raw) };
    }
}
