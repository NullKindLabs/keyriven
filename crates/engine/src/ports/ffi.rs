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
        let mut session = lock_session(core);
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

fn ok_or_error_json(result: Result<serde_json::Value, String>) -> *mut c_char {
    let value = match result {
        Ok(value) => value,
        Err(error) => serde_json::json!({"ok": false, "error": error}),
    };
    to_owned_c_string(value.to_string())
}

/// Local personalization JSON (favorites, quicklinks/aliases, snippets and
/// clipboard preferences). Returns `{"ok":true,"personalization":{...}}`.
/// Release with `keyriven_core_string_free`.
///
/// # Safety
/// `core` must be NULL or a live session pointer.
#[no_mangle]
pub unsafe extern "C" fn keyriven_core_personalization_get(core: *mut KeyrivenCore) -> *mut c_char {
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<serde_json::Value, String> {
        if core.is_null() {
            return Err("Shared core is unavailable".to_string());
        }
        // SAFETY: non-null core from keyriven_core_new; access serialized.
        let core = unsafe { &*core };
        let session = lock_session(core);
        Ok(serde_json::json!({
            "ok": true,
            "personalization": session.personalization(),
        }))
    }));
    ok_or_error_json(outcome.unwrap_or_else(|_| Err("Personalization unavailable".to_string())))
}

/// Replace local personalization from a JSON object with the same shape as
/// `keyriven_core_personalization_get`'s `personalization` field. Returns the
/// validated personalization or a readable validation error. Atomic local
/// write; nothing leaves the machine. Release with `keyriven_core_string_free`.
///
/// # Safety
/// `core` must be NULL or live; `json` must be a NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn keyriven_core_personalization_set(
    core: *mut KeyrivenCore,
    json: *const c_char,
) -> *mut c_char {
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<serde_json::Value, String> {
        if core.is_null() {
            return Err("Shared core is unavailable".to_string());
        }
        let text =
            cstr_to_string(json).ok_or_else(|| "Invalid personalization JSON".to_string())?;
        let data: crate::ports::personal::Personalization =
            serde_json::from_str(&text).map_err(|_| "Invalid personalization JSON".to_string())?;
        // SAFETY: non-null core from keyriven_core_new; access serialized.
        let core = unsafe { &*core };
        let mut session = lock_session(core);
        let saved = session.set_personalization(data)?;
        Ok(serde_json::json!({"ok": true, "personalization": saved}))
    }));
    ok_or_error_json(
        outcome.unwrap_or_else(|_| Err("Personalization could not be saved".to_string())),
    )
}

/// Toggle a favorite (kind: app/quicklink/snippet). Returns
/// `{"ok":true,"favorite":bool,"personalization":{...}}`. Persisted locally.
/// Release with `keyriven_core_string_free`.
///
/// # Safety
/// `core` must be NULL or live; `kind` and `key` must be NUL-terminated UTF-8.
#[no_mangle]
pub unsafe extern "C" fn keyriven_core_favorite_toggle(
    core: *mut KeyrivenCore,
    kind: *const c_char,
    key: *const c_char,
) -> *mut c_char {
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<serde_json::Value, String> {
        if core.is_null() {
            return Err("Shared core is unavailable".to_string());
        }
        let kind = cstr_to_string(kind).ok_or_else(|| "Invalid favorite kind".to_string())?;
        let key = cstr_to_string(key).ok_or_else(|| "Invalid favorite key".to_string())?;
        // SAFETY: non-null core from keyriven_core_new; access serialized.
        let core = unsafe { &*core };
        let mut session = lock_session(core);
        let (favorite, personalization) = session.toggle_favorite(&kind, &key)?;
        Ok(serde_json::json!({
            "ok": true,
            "favorite": favorite,
            "personalization": personalization,
        }))
    }));
    ok_or_error_json(outcome.unwrap_or_else(|_| Err("Favorite could not be updated".to_string())))
}

/// Safe contextual action metadata for one result. Request JSON:
/// `{"kind":"clipboard","action":"copy","favorite":false,"pinned":false}`.
/// Returns `{"ok":true,"actions":[{"id","label","kind"}]}`. Clipboard rows
/// include explicit management actions; native clients confirm Clear history.
/// Release with `keyriven_core_string_free`.
///
/// # Safety
/// `request_json` must be NULL or a NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn keyriven_core_context_actions(request_json: *const c_char) -> *mut c_char {
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<serde_json::Value, String> {
        let text = cstr_to_string(request_json)
            .ok_or_else(|| "Invalid context action request".to_string())?;
        let parsed: serde_json::Value = serde_json::from_str(&text)
            .map_err(|_| "Invalid context action request".to_string())?;
        let kind = parsed
            .get("kind")
            .and_then(|value| value.as_str())
            .unwrap_or("");
        let action = parsed
            .get("action")
            .and_then(|value| value.as_str())
            .unwrap_or("");
        let favorite = parsed
            .get("favorite")
            .and_then(|value| value.as_bool())
            .unwrap_or(false);
        let pinned = parsed
            .get("pinned")
            .and_then(|value| value.as_bool())
            .unwrap_or(false);
        Ok(serde_json::json!({
            "ok": true,
            "actions": crate::ports::actions::context_actions(kind, action, favorite, pinned),
        }))
    }));
    ok_or_error_json(outcome.unwrap_or_else(|_| Err("Context actions unavailable".to_string())))
}

fn current_epoch_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

/// Record one local clipboard text sample. Request:
/// `keyriven_core_clipboard_record(core, text, source, sensitive, now)`.
/// Returns `{"ok":true,"recorded":bool,"reason":...,"id":...}` where reasons
/// are bounded categories (disabled, paused, platform-sensitive, excluded,
/// too_large, empty, bounds). Never performs I/O beyond local bounded storage.
/// Release with `keyriven_core_string_free`.
///
/// # Safety
/// `core` must be NULL or live; `text`/`source` must be NUL-terminated UTF-8.
#[no_mangle]
pub unsafe extern "C" fn keyriven_core_clipboard_record(
    core: *mut KeyrivenCore,
    text: *const c_char,
    source: *const c_char,
    sensitive: i32,
    now_epoch_secs: u64,
) -> *mut c_char {
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<serde_json::Value, String> {
        if core.is_null() {
            return Err("Shared core is unavailable".to_string());
        }
        let text = cstr_to_string(text).ok_or_else(|| "Invalid clipboard text".to_string())?;
        let source = cstr_to_string(source).unwrap_or_default();
        // SAFETY: non-null core from keyriven_core_new; access serialized.
        let core = unsafe { &*core };
        let mut session = lock_session(core);
        let outcome = session.clipboard_record(&text, &source, sensitive != 0, now_epoch_secs);
        let mut value = serde_json::json!({
            "ok": true,
            "recorded": outcome.recorded,
        });
        if let Some(reason) = outcome.reason {
            value["reason"] = serde_json::Value::String(reason.to_string());
        }
        if let Some(id) = outcome.id {
            value["id"] = serde_json::Value::String(id);
        }
        Ok(value)
    }));
    ok_or_error_json(outcome.unwrap_or_else(|_| Err("Clipboard capture failed".to_string())))
}

/// List/search local clipboard history. `query_json` is optional JSON
/// `{"query":"..."}`. Returns entries (text only), pin flags, bounds and
/// enabled/paused state. Prunes expired entries on access. Release with
/// `keyriven_core_string_free`.
///
/// # Safety
/// `core` must be NULL or live; `query_json` must be NULL or NUL-terminated UTF-8.
#[no_mangle]
pub unsafe extern "C" fn keyriven_core_clipboard_list(
    core: *mut KeyrivenCore,
    query_json: *const c_char,
) -> *mut c_char {
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<serde_json::Value, String> {
        if core.is_null() {
            return Err("Shared core is unavailable".to_string());
        }
        let query = match cstr_to_string(query_json) {
            Some(text) if !text.trim().is_empty() => {
                let parsed: serde_json::Value = serde_json::from_str(&text)
                    .map_err(|_| "Invalid clipboard query JSON".to_string())?;
                parsed
                    .get("query")
                    .and_then(|value| value.as_str())
                    .unwrap_or("")
                    .to_string()
            }
            _ => String::new(),
        };
        // SAFETY: non-null core from keyriven_core_new; access serialized.
        let core = unsafe { &*core };
        let mut session = lock_session(core);
        let text = session.clipboard_list_json(&query, current_epoch_secs());
        serde_json::from_str(&text)
            .map_err(|_| "Clipboard response could not be encoded".to_string())
    }));
    ok_or_error_json(outcome.unwrap_or_else(|_| Err("Clipboard history unavailable".to_string())))
}

/// Pin or unpin one clipboard entry. Returns `{"ok":true,"pinned":bool}` or a
/// bounded error. Release with `keyriven_core_string_free`.
///
/// # Safety
/// `core` must be NULL or live; `id` must be NUL-terminated UTF-8.
#[no_mangle]
pub unsafe extern "C" fn keyriven_core_clipboard_pin(
    core: *mut KeyrivenCore,
    id: *const c_char,
    pinned: i32,
) -> *mut c_char {
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<serde_json::Value, String> {
        if core.is_null() {
            return Err("Shared core is unavailable".to_string());
        }
        let id = cstr_to_string(id).ok_or_else(|| "Invalid clipboard id".to_string())?;
        // SAFETY: non-null core from keyriven_core_new; access serialized.
        let core = unsafe { &*core };
        let mut session = lock_session(core);
        session.clipboard_pin(&id, pinned != 0, current_epoch_secs())?;
        Ok(serde_json::json!({"ok": true, "pinned": pinned != 0}))
    }));
    ok_or_error_json(
        outcome.unwrap_or_else(|_| Err("Clipboard entry could not be updated".to_string())),
    )
}

/// Delete one clipboard entry (management operation only; never exposed in
/// the contextual action panel). Release with `keyriven_core_string_free`.
///
/// # Safety
/// `core` must be NULL or live; `id` must be NUL-terminated UTF-8.
#[no_mangle]
pub unsafe extern "C" fn keyriven_core_clipboard_delete(
    core: *mut KeyrivenCore,
    id: *const c_char,
) -> *mut c_char {
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<serde_json::Value, String> {
        if core.is_null() {
            return Err("Shared core is unavailable".to_string());
        }
        let id = cstr_to_string(id).ok_or_else(|| "Invalid clipboard id".to_string())?;
        // SAFETY: non-null core from keyriven_core_new; access serialized.
        let core = unsafe { &*core };
        let mut session = lock_session(core);
        let deleted = session.clipboard_delete(&id)?;
        Ok(serde_json::json!({"ok": true, "deleted": deleted}))
    }));
    ok_or_error_json(
        outcome.unwrap_or_else(|_| Err("Clipboard entry could not be deleted".to_string())),
    )
}

/// Clear all local clipboard history entries. Release with
/// `keyriven_core_string_free`.
///
/// # Safety
/// `core` must be NULL or live.
#[no_mangle]
pub unsafe extern "C" fn keyriven_core_clipboard_clear(core: *mut KeyrivenCore) -> *mut c_char {
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<serde_json::Value, String> {
        if core.is_null() {
            return Err("Shared core is unavailable".to_string());
        }
        // SAFETY: non-null core from keyriven_core_new; access serialized.
        let core = unsafe { &*core };
        let mut session = lock_session(core);
        let cleared = session.clipboard_clear()?;
        Ok(serde_json::json!({"ok": true, "cleared": cleared}))
    }));
    ok_or_error_json(
        outcome.unwrap_or_else(|_| Err("Clipboard history could not be cleared".to_string())),
    )
}

/// Get persisted window-management settings plus platform defaults.
/// Request JSON may be NULL or `{"platform":"macos"|"windows"|...}`.
///
/// # Safety
/// `core` must be NULL or live; `request_json` must be NULL or valid UTF-8.
#[no_mangle]
pub unsafe extern "C" fn keyriven_core_wm_settings_get(
    core: *mut KeyrivenCore,
    request_json: *const c_char,
) -> *mut c_char {
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<serde_json::Value, String> {
        if core.is_null() {
            return Err("Shared core is unavailable".to_string());
        }
        let platform = match cstr_to_string(request_json) {
            Some(text) if !text.trim().is_empty() => {
                let v: serde_json::Value = serde_json::from_str(&text)
                    .map_err(|_| "Invalid window settings request JSON".to_string())?;
                crate::windows::shortcuts::PlatformKind::parse(
                    v.get("platform").and_then(|p| p.as_str()).unwrap_or(""),
                )
            }
            _ => crate::windows::shortcuts::PlatformKind::MacOs,
        };
        // SAFETY: non-null core from keyriven_core_new; access serialized.
        let core = unsafe { &*core };
        let session = lock_session(core);
        let defaults = crate::windows::shortcuts::WindowSettings::defaults_for(platform);
        let effective = session.wm().settings().filled_with_defaults(platform);
        Ok(serde_json::json!({
            "ok": true,
            "settings": effective,
            "defaults": defaults,
            "diagnostic": session.wm().settings_diagnostic(),
        }))
    }));
    ok_or_error_json(
        outcome.unwrap_or_else(|_| Err("Window-management settings unavailable".to_string())),
    )
}

/// Validate and atomically persist window-management settings (no window titles
/// are ever accepted or stored).
///
/// # Safety
/// `core` must be NULL or live; `json` must be a NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn keyriven_core_wm_settings_set(
    core: *mut KeyrivenCore,
    json: *const c_char,
) -> *mut c_char {
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<serde_json::Value, String> {
        if core.is_null() {
            return Err("Shared core is unavailable".to_string());
        }
        let text =
            cstr_to_string(json).ok_or_else(|| "Invalid window settings JSON".to_string())?;
        let data: crate::windows::shortcuts::WindowSettings =
            serde_json::from_str(&text).map_err(|_| "Invalid window settings JSON".to_string())?;
        // SAFETY: non-null core from keyriven_core_new; access serialized.
        let core = unsafe { &*core };
        let mut session = lock_session(core);
        let saved = session.wm_mut().set_settings(data)?;
        Ok(serde_json::json!({"ok": true, "settings": saved}))
    }));
    ok_or_error_json(
        outcome
            .unwrap_or_else(|_| Err("Window-management settings could not be saved".to_string())),
    )
}

/// Compute platform capabilities and attach them to the session (when `core`
/// is non-NULL). Request JSON:
/// `{"platform":"macos","accessibilityGranted":true}` (or `"windows"`, etc.).
///
/// # Safety
/// `core` may be NULL; `request_json` must be NULL or valid UTF-8.
#[no_mangle]
pub unsafe extern "C" fn keyriven_core_wm_capabilities(
    core: *mut KeyrivenCore,
    request_json: *const c_char,
) -> *mut c_char {
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<serde_json::Value, String> {
        let text = cstr_to_string(request_json)
            .ok_or_else(|| "Invalid capabilities request JSON".to_string())?;
        let v: serde_json::Value = serde_json::from_str(&text)
            .map_err(|_| "Invalid capabilities request JSON".to_string())?;
        let platform = crate::windows::shortcuts::PlatformKind::parse(
            v.get("platform").and_then(|p| p.as_str()).unwrap_or(""),
        );
        let report = match platform {
            crate::windows::shortcuts::PlatformKind::MacOs => {
                let granted = v
                    .get("accessibilityGranted")
                    .and_then(|b| b.as_bool())
                    .unwrap_or(false);
                let screen_recording = v
                    .get("screenRecordingGranted")
                    .and_then(|b| b.as_bool())
                    .unwrap_or(false);
                let screen_capture_api_available = v
                    .get("screenCaptureApiAvailable")
                    .and_then(|b| b.as_bool())
                    .unwrap_or(true);
                crate::windows::capabilities::macos_with_options(
                    granted,
                    screen_recording,
                    screen_capture_api_available,
                )
            }
            crate::windows::shortcuts::PlatformKind::Windows => {
                crate::windows::capabilities::windows()
            }
            crate::windows::shortcuts::PlatformKind::LinuxX11 => {
                let display = v
                    .get("displayAvailable")
                    .and_then(|b| b.as_bool())
                    .unwrap_or(false);
                let ewmh = v
                    .get("ewmhSupported")
                    .and_then(|b| b.as_bool())
                    .unwrap_or(false);
                crate::windows::capabilities::linux_x11(display, ewmh)
            }
            crate::windows::shortcuts::PlatformKind::LinuxWaylandGnome => {
                let desktop = v
                    .get("desktop")
                    .and_then(|s| s.as_str())
                    .unwrap_or("ubuntu:GNOME");
                let ext = v
                    .get("extensionAvailable")
                    .and_then(|b| b.as_bool())
                    .unwrap_or(false);
                let ver = v.get("extensionVersion").and_then(|s| s.as_str());
                crate::windows::capabilities::linux_wayland_gnome(desktop, ext, ver)
            }
            crate::windows::shortcuts::PlatformKind::LinuxWaylandGeneric => {
                let desktop = v
                    .get("desktop")
                    .and_then(|s| s.as_str())
                    .unwrap_or("Wayland");
                crate::windows::capabilities::linux_wayland_generic(desktop)
            }
        };
        if !core.is_null() {
            // SAFETY: non-null core from keyriven_core_new; access serialized.
            let core = unsafe { &*core };
            let mut session = lock_session(core);
            session.wm_mut().set_capabilities(report.clone());
        }
        Ok(serde_json::json!({"ok": true, "capabilities": report}))
    }));
    ok_or_error_json(
        outcome.unwrap_or_else(|_| Err("Window-management capabilities unavailable".to_string())),
    )
}

/// Replace the transient in-memory window and monitor snapshot. Titles are
/// never persisted to disk.
///
/// # Safety
/// `core` must be NULL or live; `snapshot_json` must be valid UTF-8.
#[no_mangle]
pub unsafe extern "C" fn keyriven_core_wm_set_snapshot(
    core: *mut KeyrivenCore,
    snapshot_json: *const c_char,
) -> *mut c_char {
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<serde_json::Value, String> {
        if core.is_null() {
            return Err("Shared core is unavailable".to_string());
        }
        let text = cstr_to_string(snapshot_json)
            .ok_or_else(|| "Invalid window snapshot JSON".to_string())?;
        let snapshot: crate::windows::model::WindowSnapshot =
            serde_json::from_str(&text).map_err(|_| "Invalid window snapshot JSON".to_string())?;
        // SAFETY: non-null core from keyriven_core_new; access serialized.
        let core = unsafe { &*core };
        let mut session = lock_session(core);
        session.wm_mut().set_snapshot(snapshot);
        let count = session.wm().ordered_windows(true).len();
        Ok(serde_json::json!({"ok": true, "windowCount": count}))
    }));
    ok_or_error_json(
        outcome.unwrap_or_else(|_| Err("Window snapshot could not be updated".to_string())),
    )
}

/// Evaluate per-action window shortcuts against opt-in state, OS reservations,
/// Keyriven's launcher shortcut, external occupied chords and duplicates.
///
/// # Safety
/// `core` must be NULL or live; `request_json` must be valid UTF-8.
#[no_mangle]
pub unsafe extern "C" fn keyriven_core_wm_plan_shortcuts(
    core: *mut KeyrivenCore,
    request_json: *const c_char,
) -> *mut c_char {
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<serde_json::Value, String> {
        if core.is_null() {
            return Err("Shared core is unavailable".to_string());
        }
        let text = cstr_to_string(request_json)
            .ok_or_else(|| "Invalid shortcut plan request JSON".to_string())?;
        let v: serde_json::Value = serde_json::from_str(&text)
            .map_err(|_| "Invalid shortcut plan request JSON".to_string())?;
        let platform = crate::windows::shortcuts::PlatformKind::parse(
            v.get("platform").and_then(|p| p.as_str()).unwrap_or(""),
        );
        let launcher_hotkey = v.get("launcherHotkey").and_then(|s| s.as_str());
        let occupied: Vec<crate::windows::shortcuts::OccupiedShortcut> = v
            .get("occupied")
            .cloned()
            .and_then(|raw| serde_json::from_value(raw).ok())
            .unwrap_or_default();
        // SAFETY: non-null core from keyriven_core_new; access serialized.
        let core = unsafe { &*core };
        let session = lock_session(core);
        let shortcuts = session
            .wm()
            .plan_shortcuts(platform, launcher_hotkey, &occupied);
        Ok(serde_json::json!({"ok": true, "shortcuts": shortcuts}))
    }));
    ok_or_error_json(outcome.unwrap_or_else(|_| Err("Shortcut planning failed".to_string())))
}

/// Plan one window action (`focus`, `minimize`, `close`, halves, quarters,
/// `maximize`, `center`, `restore`, `next_monitor`). Returns
/// `{"ok":true,"plan":{...}}` or `{"ok":false,"error":"..."}`.
///
/// # Safety
/// `core` must be NULL or live; `request_json` must be valid UTF-8.
#[no_mangle]
pub unsafe extern "C" fn keyriven_core_wm_plan_action(
    core: *mut KeyrivenCore,
    request_json: *const c_char,
) -> *mut c_char {
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<serde_json::Value, String> {
        if core.is_null() {
            return Err("Shared core is unavailable".to_string());
        }
        let text = cstr_to_string(request_json)
            .ok_or_else(|| "Invalid window action request JSON".to_string())?;
        let v: serde_json::Value = serde_json::from_str(&text)
            .map_err(|_| "Invalid window action request JSON".to_string())?;
        let action_raw = v.get("action").and_then(|s| s.as_str()).unwrap_or("");
        let action = crate::windows::model::WindowAction::parse(action_raw)
            .ok_or_else(|| format!("Unknown window action '{action_raw}'."))?;
        let window_id = v.get("windowId").and_then(|s| s.as_str());
        // SAFETY: non-null core from keyriven_core_new; access serialized.
        let core = unsafe { &*core };
        let mut session = lock_session(core);
        let plan = session.wm_mut().plan_action(window_id, action)?;
        Ok(serde_json::json!({"ok": true, "plan": plan}))
    }));
    ok_or_error_json(outcome.unwrap_or_else(|_| Err("Window action planning failed".to_string())))
}

/// Drive the MRU window switcher state machine. Request JSON:
/// `{"op":"begin"|"step"|"sync"|"release"|"cancel","reverse":false}`.
///
/// # Safety
/// `core` must be NULL or live; `request_json` must be valid UTF-8.
#[no_mangle]
pub unsafe extern "C" fn keyriven_core_wm_switcher(
    core: *mut KeyrivenCore,
    request_json: *const c_char,
) -> *mut c_char {
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<serde_json::Value, String> {
        if core.is_null() {
            return Err("Shared core is unavailable".to_string());
        }
        let text = cstr_to_string(request_json)
            .ok_or_else(|| "Invalid switcher request JSON".to_string())?;
        let v: serde_json::Value =
            serde_json::from_str(&text).map_err(|_| "Invalid switcher request JSON".to_string())?;
        let op = v.get("op").and_then(|s| s.as_str()).unwrap_or("");
        let reverse = v.get("reverse").and_then(|b| b.as_bool()).unwrap_or(false);
        // SAFETY: non-null core from keyriven_core_new; access serialized.
        let core = unsafe { &*core };
        let mut session = lock_session(core);
        match op {
            "begin" => Ok(
                serde_json::json!({"ok": true, "view": session.wm_mut().switcher_begin(reverse)}),
            ),
            "step" => {
                Ok(serde_json::json!({"ok": true, "view": session.wm_mut().switcher_step(reverse)}))
            }
            "sync" => Ok(serde_json::json!({"ok": true, "view": session.wm_mut().switcher_sync()})),
            "select" => {
                let window_id = v.get("windowId").and_then(|s| s.as_str()).unwrap_or("");
                Ok(
                    serde_json::json!({"ok": true, "view": session.wm_mut().switcher_select(window_id)}),
                )
            }
            "navigate" => {
                let dir_raw = v.get("direction").and_then(|s| s.as_str()).unwrap_or("");
                let direction = crate::windows::mru::SwitcherNavDirection::parse(dir_raw)
                    .ok_or_else(|| format!("Unknown navigation direction '{dir_raw}'."))?;
                let columns = v.get("columns").and_then(|n| n.as_u64()).unwrap_or(1) as usize;
                Ok(serde_json::json!({
                    "ok": true,
                    "view": session.wm_mut().switcher_navigate(direction, columns)
                }))
            }
            "filter" => {
                let query = v.get("query").and_then(|s| s.as_str()).unwrap_or("");
                Ok(
                    serde_json::json!({"ok": true, "view": session.wm_mut().switcher_filter(query)}),
                )
            }
            "action" => {
                let action_raw = v.get("action").and_then(|s| s.as_str()).unwrap_or("");
                let action = crate::windows::model::WindowAction::parse(action_raw)
                    .ok_or_else(|| format!("Unknown switcher action '{action_raw}'."))?;
                let window_id = v.get("windowId").and_then(|s| s.as_str());
                let plan = session.wm_mut().switcher_action(action, window_id)?;
                Ok(serde_json::json!({"ok": true, "plan": plan}))
            }
            "observe_focus" => {
                let window_id = v.get("windowId").and_then(|s| s.as_str()).unwrap_or("");
                session.wm_mut().observe_focus(window_id);
                Ok(serde_json::json!({"ok": true}))
            }
            "release" => {
                Ok(serde_json::json!({"ok": true, "decision": session.wm_mut().switcher_release()}))
            }
            "cancel" => {
                Ok(serde_json::json!({"ok": true, "decision": session.wm_mut().switcher_cancel()}))
            }
            _ => Err(format!("Unknown switcher operation '{op}'.")),
        }
    }));
    ok_or_error_json(outcome.unwrap_or_else(|_| Err("Window switcher failed".to_string())))
}

/// Capability-aware contextual actions for one live window id.
///
/// # Safety
/// `core` must be NULL or live; `window_id` must be valid UTF-8.
#[no_mangle]
pub unsafe extern "C" fn keyriven_core_wm_context_actions(
    core: *mut KeyrivenCore,
    window_id: *const c_char,
) -> *mut c_char {
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<serde_json::Value, String> {
        if core.is_null() {
            return Err("Shared core is unavailable".to_string());
        }
        let id = cstr_to_string(window_id).ok_or_else(|| "Invalid window id".to_string())?;
        // SAFETY: non-null core from keyriven_core_new; access serialized.
        let core = unsafe { &*core };
        let session = lock_session(core);
        let actions = session.wm().context_actions(&id)?;
        Ok(serde_json::json!({"ok": true, "actions": actions}))
    }));
    ok_or_error_json(
        outcome.unwrap_or_else(|_| Err("Window context actions unavailable".to_string())),
    )
}

/// Search eligible MRU-ordered windows by title or app name. Request JSON:
/// `{"query":"...","maxResults":8}`.
///
/// # Safety
/// `core` must be NULL or live; `request_json` must be NULL or valid UTF-8.
#[no_mangle]
pub unsafe extern "C" fn keyriven_core_wm_search(
    core: *mut KeyrivenCore,
    request_json: *const c_char,
) -> *mut c_char {
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<serde_json::Value, String> {
        if core.is_null() {
            return Err("Shared core is unavailable".to_string());
        }
        let (query, limit) = match cstr_to_string(request_json) {
            Some(text) if !text.trim().is_empty() => {
                let v: serde_json::Value = serde_json::from_str(&text)
                    .map_err(|_| "Invalid window search request JSON".to_string())?;
                (
                    v.get("query")
                        .and_then(|s| s.as_str())
                        .unwrap_or("")
                        .to_string(),
                    v.get("maxResults").and_then(|n| n.as_u64()).unwrap_or(8) as usize,
                )
            }
            _ => (String::new(), 8),
        };
        // SAFETY: non-null core from keyriven_core_new; access serialized.
        let core = unsafe { &*core };
        let session = lock_session(core);
        let results = session.wm().search(&query, limit);
        Ok(serde_json::json!({"ok": true, "results": results}))
    }));
    ok_or_error_json(outcome.unwrap_or_else(|_| Err("Window search failed".to_string())))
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
    #[test]
    fn ffi_personalization_context_and_clipboard_roundtrip() {
        let usage = std::env::temp_dir().join(format!(
            "keyriven-core-ffi-features-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let usage_c = c(usage.to_str().unwrap());
        let core = unsafe { keyriven_core_new(usage_c.as_ptr()) };
        assert!(!core.is_null());
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        let preferences = c(&json!({
            "favorites": [{"kind": "quicklink", "key": "https://github.com"}],
            "quicklinks": [{"label": "GitHub", "url": "https://github.com", "alias": "gh"}],
            "snippets": [{"name": "sig", "text": "Regards {date}"}],
            "clipboardEnabled": true,
            "clipboardPaused": false,
            "clipboardExclusions": ["password="]
        })
        .to_string());
        let set =
            owned_value(unsafe { keyriven_core_personalization_set(core, preferences.as_ptr()) });
        assert_eq!(set["ok"], true);
        assert_eq!(set["personalization"]["quicklinks"][0]["alias"], "gh");
        let got = owned_value(unsafe { keyriven_core_personalization_get(core) });
        assert_eq!(got["ok"], true);
        assert_eq!(got["personalization"]["snippets"][0]["name"], "sig");

        let search_gh = search(core, &json!({"query": "gh", "now": 1_760_000_000u64}));
        assert_eq!(search_gh["results"][0]["kind"], "quicklink");
        assert_eq!(search_gh["results"][0]["action"], "open_url");
        let search_sig = search(
            core,
            &json!({"query": "!sig", "now": 1_760_000_000u64, "date": "2026-12-22"}),
        );
        assert_eq!(search_sig["mode"], "snippet");
        assert_eq!(search_sig["results"][0]["value"], "Regards 2026-12-22");

        let kind = c("quicklink");
        let key = c("https://github.com");
        let toggled = owned_value(unsafe {
            keyriven_core_favorite_toggle(core, kind.as_ptr(), key.as_ptr())
        });
        assert_eq!(toggled["ok"], true);
        assert_eq!(toggled["favorite"], false);

        let action_request =
            c(&json!({"kind": "file", "action": "open_file", "favorite": false}).to_string());
        let actions =
            owned_value(unsafe { keyriven_core_context_actions(action_request.as_ptr()) });
        assert_eq!(actions["ok"], true);
        assert_eq!(actions["actions"][0]["kind"], "open_file");
        assert_eq!(actions["actions"][1]["kind"], "reveal_file");
        assert_eq!(actions["actions"][2]["kind"], "copy_path");

        let text = c("hello clipboard");
        let source = c("test");
        let recorded = owned_value(unsafe {
            keyriven_core_clipboard_record(core, text.as_ptr(), source.as_ptr(), 0, now)
        });
        assert_eq!(recorded["ok"], true);
        assert_eq!(recorded["recorded"], true);
        let id = recorded["id"].as_str().unwrap().to_owned();
        let sensitive = owned_value(unsafe {
            keyriven_core_clipboard_record(core, text.as_ptr(), source.as_ptr(), 1, now)
        });
        assert_eq!(sensitive["recorded"], false);
        assert_eq!(sensitive["reason"], "platform-sensitive");

        let query_c = c(r#"{"query":"clipboard"}"#);
        let listed = owned_value(unsafe { keyriven_core_clipboard_list(core, query_c.as_ptr()) });
        assert_eq!(listed["ok"], true);
        assert_eq!(listed["entries"][0]["text"], "hello clipboard");
        assert!(usage.with_file_name("personalization.json").is_file());
        assert!(usage.with_file_name("clipboard-history.json").is_file());

        let id_c = c(&id);
        let pinned = owned_value(unsafe { keyriven_core_clipboard_pin(core, id_c.as_ptr(), 1) });
        assert_eq!(pinned["ok"], true);
        let deleted = owned_value(unsafe { keyriven_core_clipboard_delete(core, id_c.as_ptr()) });
        assert_eq!(deleted["deleted"], true);
        let cleared = owned_value(unsafe { keyriven_core_clipboard_clear(core) });
        assert_eq!(cleared["ok"], true);

        unsafe { keyriven_core_free(core) };
        if let Some(dir) = usage.parent() {
            let _ = std::fs::remove_file(usage.with_file_name("personalization.json"));
            let _ = std::fs::remove_file(usage.with_file_name("clipboard-history.json"));
            let _ = std::fs::remove_file(&usage);
            let _ = dir;
        }
    }

    #[test]
    fn ffi_window_management_roundtrip_and_title_privacy() {
        let dir = std::env::temp_dir().join(format!(
            "keyriven-core-ffi-wm-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let usage = dir.join("usage.json");
        let usage_c = c(usage.to_str().unwrap());
        let core = unsafe { keyriven_core_new(usage_c.as_ptr()) };
        assert!(!core.is_null());

        let platform_req = c(r#"{"platform":"macos","accessibilityGranted":true}"#);
        let caps =
            owned_value(unsafe { keyriven_core_wm_capabilities(core, platform_req.as_ptr()) });
        assert_eq!(caps["ok"], true);
        assert_eq!(caps["capabilities"]["platform"], "macos");

        let get_res =
            owned_value(unsafe { keyriven_core_wm_settings_get(core, platform_req.as_ptr()) });
        assert_eq!(get_res["ok"], true);
        assert_eq!(get_res["settings"]["enabled"], false);
        assert_eq!(
            get_res["settings"]["shortcuts"]["switcher_next"],
            "option+tab"
        );

        let set_req = c(&json!({
            "enabled": true,
            "shortcuts": {
                "switcher_next": "option+tab",
                "switcher_prev": "option+shift+tab",
                "snap_left": "ctrl+alt+left",
                "snap_right": "ctrl+alt+right",
                "maximize": "ctrl+alt+up",
                "restore": "ctrl+alt+down"
            },
            "includeMinimizedInSwitcher": true
        })
        .to_string());
        let set_res = owned_value(unsafe { keyriven_core_wm_settings_set(core, set_req.as_ptr()) });
        assert_eq!(set_res["ok"], true);

        let snap = c(&json!({
            "windows": [
                {"id":"w1","pid":10,"appName":"Safari","title":"Private Tab Title","frame":{"x":100,"y":60,"width":900,"height":700},"monitorId":"m1","active":true,"normal":true},
                {"id":"w2","pid":20,"appName":"Notes","title":"Scratch","frame":{"x":200,"y":80,"width":600,"height":500},"monitorId":"m1","active":false,"normal":true},
                {"id":"self","pid":99,"appName":"Keyriven","title":"Keyriven","frame":{"x":0,"y":0,"width":680,"height":424},"monitorId":"m1","active":false,"normal":true}
            ],
            "monitors": [
                {"id":"m1","name":"Built-in","frame":{"x":0,"y":0,"width":1440,"height":900},"workArea":{"x":0,"y":24,"width":1440,"height":876},"scaleFactor":2.0,"primary":true}
            ],
            "activeWindowId": "w1",
            "selfPid": 99
        })
        .to_string());
        let snap_res = owned_value(unsafe { keyriven_core_wm_set_snapshot(core, snap.as_ptr()) });
        assert_eq!(snap_res["ok"], true);
        assert_eq!(snap_res["windowCount"], 2);

        let search_win = search(core, &json!({"query": ":private", "now": 1_760_000_000u64}));
        assert_eq!(search_win["mode"], "window");
        assert_eq!(search_win["results"][0]["kind"], "window");
        assert_eq!(search_win["results"][0]["value"], "w1");

        let plan_req = c(r#"{"windowId":"w1","action":"snap_left"}"#);
        let plan_res =
            owned_value(unsafe { keyriven_core_wm_plan_action(core, plan_req.as_ptr()) });
        assert_eq!(plan_res["ok"], true);
        assert_eq!(plan_res["plan"]["targetFrame"]["width"], 720);

        let begin = c(r#"{"op":"begin","reverse":false}"#);
        let sw_view = owned_value(unsafe { keyriven_core_wm_switcher(core, begin.as_ptr()) });
        assert_eq!(sw_view["view"]["selectedId"], "w2");

        let release = c(r#"{"op":"release"}"#);
        let sw_rel = owned_value(unsafe { keyriven_core_wm_switcher(core, release.as_ptr()) });
        assert_eq!(sw_rel["decision"]["status"], "activate");
        assert_eq!(sw_rel["decision"]["windowId"], "w2");

        let ctx_id = c("w1");
        let ctx_res =
            owned_value(unsafe { keyriven_core_wm_context_actions(core, ctx_id.as_ptr()) });
        assert_eq!(ctx_res["ok"], true);
        assert!(ctx_res["actions"].as_array().unwrap().len() >= 10);

        let wm_disk =
            std::fs::read_to_string(usage.with_file_name("window-management.json")).unwrap();
        assert!(!wm_disk.contains("Private Tab Title"));
        assert!(!wm_disk.contains("Safari"));

        unsafe { keyriven_core_free(core) };
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wm_ffi_screen_recording_capability_and_navigation_edge_cases() {
        let dir = std::env::temp_dir().join(format!(
            "keyriven-ffi-nav-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let usage = dir.join("usage.json");
        let core = unsafe { keyriven_core_new(c(usage.to_str().unwrap()).as_ptr()) };
        assert!(!core.is_null());

        let caps_req = c(r#"{"platform":"macos","accessibilityGranted":true,"screenRecordingGranted":true}"#);
        let caps_res = owned_value(unsafe { keyriven_core_wm_capabilities(core, caps_req.as_ptr()) });
        let ops = caps_res["capabilities"]["operations"].as_array().unwrap();
        let thumb_op = ops.iter().find(|o| o["op"] == "thumbnails").unwrap();
        assert_eq!(thumb_op["status"], "supported");

        // 5 windows in a 3-column grid (incomplete final row: [w1, w2, w3], [w4, w5]).
        let snap = c(&json!({
            "windows": [
                {"id": "w1", "pid": 1, "appName": "App1", "title": "One", "monitorId": "m1", "active": true},
                {"id": "w2", "pid": 2, "appName": "App2", "title": "Two", "monitorId": "m1"},
                {"id": "w3", "pid": 3, "appName": "App3", "title": "Three", "monitorId": "m1"},
                {"id": "w4", "pid": 4, "appName": "App4", "title": "Four", "monitorId": "m1"},
                {"id": "w5", "pid": 5, "appName": "App5", "title": "Five", "monitorId": "m1"}
            ],
            "monitors": [{"id": "m1", "name": "Main", "frame": {"x":0,"y":0,"width":1440,"height":900}, "workArea": {"x":0,"y":24,"width":1440,"height":876}, "scaleFactor": 2.0, "primary": true}],
            "activeWindowId": "w1"
        }).to_string());
        let snap_res = owned_value(unsafe { keyriven_core_wm_set_snapshot(core, snap.as_ptr()) });
        assert_eq!(snap_res["windowCount"], 5);

        let begin = c(r#"{"op":"begin","reverse":false}"#);
        let v0 = owned_value(unsafe { keyriven_core_wm_switcher(core, begin.as_ptr()) });
        assert_eq!(v0["view"]["selectedId"], "w2");

        // Down from w2 (row 0, col 1) -> w5 (row 1, col 1).
        let down = c(r#"{"op":"navigate","direction":"down","columns":3}"#);
        let v1 = owned_value(unsafe { keyriven_core_wm_switcher(core, down.as_ptr()) });
        assert_eq!(v1["view"]["selectedId"], "w5");

        // Wrap right from w5 -> w1.
        let right = c(r#"{"op":"navigate","direction":"right","columns":3}"#);
        let v2 = owned_value(unsafe { keyriven_core_wm_switcher(core, right.as_ptr()) });
        assert_eq!(v2["view"]["selectedId"], "w1");

        // Left from w1 wraps to w5.
        let left = c(r#"{"op":"navigate","direction":"left","columns":3}"#);
        let v3 = owned_value(unsafe { keyriven_core_wm_switcher(core, left.as_ptr()) });
        assert_eq!(v3["view"]["selectedId"], "w5");

        // Up from w3 (row 0, col 2) when last row has only 2 items stays in col 2 (w3).
        let sel_w3 = c(r#"{"op":"select","windowId":"w3"}"#);
        let _ = owned_value(unsafe { keyriven_core_wm_switcher(core, sel_w3.as_ptr()) });
        let up = c(r#"{"op":"navigate","direction":"up","columns":3}"#);
        let v4 = owned_value(unsafe { keyriven_core_wm_switcher(core, up.as_ptr()) });
        assert_eq!(v4["view"]["selectedId"], "w3");

        // Filtered-empty session returns no selection and refuses destructive close.
        let filt = c(r#"{"op":"filter","query":"does-not-exist-xyz"}"#);
        let vf = owned_value(unsafe { keyriven_core_wm_switcher(core, filt.as_ptr()) });
        assert_eq!(vf["view"]["items"].as_array().unwrap().len(), 0);
        assert!(vf["view"]["selectedId"].is_null());

        let act = c(r#"{"op":"action","action":"close"}"#);
        let act_res = owned_value(unsafe { keyriven_core_wm_switcher(core, act.as_ptr()) });
        assert_eq!(act_res["ok"], false);

        // Filter to empty and release -> Unavailable (must NOT activate previously selected w2).
        let rel_empty = c(r#"{"op":"release"}"#);
        let rel_res = owned_value(unsafe { keyriven_core_wm_switcher(core, rel_empty.as_ptr()) });
        assert_eq!(rel_res["decision"]["status"], "unavailable");

        // Begin selecting w2 -> filter to w5 -> release activates w5.
        let _ = owned_value(unsafe { keyriven_core_wm_switcher(core, begin.as_ptr()) });
        let filt_five = c(r#"{"op":"filter","query":"Five"}"#);
        let vf5 = owned_value(unsafe { keyriven_core_wm_switcher(core, filt_five.as_ptr()) });
        assert_eq!(vf5["view"]["selectedId"], "w5");
        let rel5 = owned_value(unsafe { keyriven_core_wm_switcher(core, rel_empty.as_ptr()) });
        assert_eq!(rel5["decision"]["status"], "activate");
        assert_eq!(rel5["decision"]["windowId"], "w5");

        unsafe { keyriven_core_free(core) };
        let _ = std::fs::remove_dir_all(&dir);
    }
}
