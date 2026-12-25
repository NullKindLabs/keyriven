#ifndef KEYRIVEN_CORE_H
#define KEYRIVEN_CORE_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Opaque shared launcher session (Rust: crates/engine/src/ports). */
typedef struct KeyrivenCore KeyrivenCore;

/* Create a session; usage_path may be NULL for an in-memory store. */
KeyrivenCore *keyriven_core_new(const char *usage_path);

/* Destroy a session. NULL is a no-op. */
void keyriven_core_free(KeyrivenCore *core);

/* Static version string; do not free. */
const char *keyriven_core_version(void);

/* Replace the native-discovered app catalog JSON. Returns 0 on success. */
int32_t keyriven_core_set_catalog(KeyrivenCore *core, const char *catalog_json);

/* Replace the cached native file index JSON. Returns 0 on success. */
int32_t keyriven_core_set_files(KeyrivenCore *core, const char *files_json);

/*
 * Run one search. Returns an owned UTF-8 JSON response or NULL on allocation
 * failure. Release with keyriven_core_string_free.
 */
char *keyriven_core_search(KeyrivenCore *core, const char *request_json);

/* Record a successful open. `kind` is "app" or "file". Returns 0 on success. */
int32_t keyriven_core_record_use(
    KeyrivenCore *core,
    const char *kind,
    const char *identifier,
    uint64_t now_epoch_secs);

/*
 * BYOK AI (portable shaping only; the shared core never performs network I/O
 * and never receives the API key).
 *
 * Defaults: returns an owned UTF-8 JSON object
 * {"ok":true,"baseUrl":"...","model":"..."}. Release with
 * keyriven_core_string_free.
 */
char *keyriven_core_ai_defaults(void);

/*
 * Prepare one explicit `?` query. Request JSON:
 * {"query":"? ...","baseUrl":"...","model":"..."}
 * Returns an owned UTF-8 JSON object
 * {"ok":true,"question":"...","endpoint":"...","bodyJson":"...","goEndpoint":false}
 * or {"ok":false,"error":"..."}. Release with keyriven_core_string_free.
 */
char *keyriven_core_ai_prepare(const char *request_json);

/*
 * Describe a provider HTTP failure safely. Returns an owned UTF-8 JSON object
 * {"ok":true,"message":"..."}. The message is bounded and never echoes the API
 * key, question, arbitrary response text or provider message body. Release
 * with keyriven_core_string_free.
 */
char *keyriven_core_ai_http_error(uint32_t status, const char *response_body);

/*
 * Parse one OpenAI-compatible chat-completion response body. Returns an owned
 * UTF-8 JSON object {"ok":true,"answer":"..."} or {"ok":false,"error":"..."}.
 * Errors never echo the body, question or any secret. Release with
 * keyriven_core_string_free.
 */
char *keyriven_core_ai_parse_response(const char *response_body);

/* Release a string returned by keyriven_core_search, an AI entry point or a
 * monitor entry point. NULL is a no-op. */
void keyriven_core_string_free(char *ptr);

/*
 * Monitor: validate/normalize monitor configuration JSON. Returns an owned
 * UTF-8 JSON object {"ok":true,"config":{...}} or {"ok":false,"error":"..."}.
 * Release with keyriven_core_string_free.
 */
char *keyriven_core_monitor_config(const char *config_json);

/*
 * Monitor: validate/normalize one read-only helper metrics snapshot JSON.
 * Returns an owned UTF-8 JSON object {"ok":true,"snapshot":{...}} or
 * {"ok":false,"error":"..."}. Release with keyriven_core_string_free.
 */
char *keyriven_core_monitor_snapshot(const char *snapshot_json);

/*
 * Monitor: evaluate opt-in alerts for one host poll. Request JSON:
 * {"alerts":{...},"hostId":"...","hostName":"...","reachable":true,
 *  "snapshot":{...}|null,"previousActive":["..."]}
 * Returns an owned UTF-8 JSON object
 * {"ok":true,"active":[...],"raised":[...],"cleared":[...]} or
 * {"ok":false,"error":"..."}. Release with keyriven_core_string_free.
 */
char *keyriven_core_monitor_alerts(const char *request_json);

/*
 * Local personalization (favorites, quicklinks/aliases, snippets, clipboard
 * preferences). All entry points return owned UTF-8 JSON and stay local:
 * nothing is logged or sent over the network. Release returned strings with
 * keyriven_core_string_free.
 *
 * keyriven_core_personalization_get(core) ->
 *   {"ok":true,"personalization":{"favorites":[...],"quicklinks":[...],
 *    "snippets":[...],"clipboardEnabled":false,"clipboardPaused":false,
 *    "clipboardExclusions":[...]}}
 * keyriven_core_personalization_set(core, json) validates and atomically
 *   saves a personalization object (same shape as above); returns
 *   {"ok":true,"personalization":{...}} or {"ok":false,"error":"..."}.
 */
char *keyriven_core_personalization_get(KeyrivenCore *core);
char *keyriven_core_personalization_set(KeyrivenCore *core, const char *json);

/*
 * Toggle a favorite (kind: app, quicklink or snippet; key: opaque id).
 * Returns {"ok":true,"favorite":true|false,"personalization":{...}}.
 */
char *keyriven_core_favorite_toggle(KeyrivenCore *core, const char *kind, const char *key);

/*
 * Contextual action metadata for a result. Request JSON:
 * {"kind":"file","action":"open_file","favorite":false}
 * Returns {"ok":true,"actions":[{"id","label","kind"}]}. Never includes
 * destructive operations.
 */
char *keyriven_core_context_actions(const char *request_json);

/*
 * Opt-in local text-only clipboard history. Bounds, retention (7 days for
 * unpinned entries), exclusions and sensitive rejection live in the shared
 * core; native clients check OS sensitive markers before reading text.
 * keyriven_core_clipboard_record(core, text, source, sensitive, now) ->
 *   {"ok":true,"recorded":bool,"reason":"...", "id":"..."}
 * keyriven_core_clipboard_list(core, query_json) with {"query":"..."} ->
 *   {"ok":true,"enabled":bool,"paused":bool,"entries":[...],"totalBytes":...}
 * pin/delete/clear return {"ok":true,...} or {"ok":false,"error":"..."}.
 */
char *keyriven_core_clipboard_record(
    KeyrivenCore *core,
    const char *text,
    const char *source,
    int32_t sensitive,
    uint64_t now_epoch_secs);
char *keyriven_core_clipboard_list(KeyrivenCore *core, const char *query_json);
char *keyriven_core_clipboard_pin(KeyrivenCore *core, const char *id, int32_t pinned);
char *keyriven_core_clipboard_delete(KeyrivenCore *core, const char *id);
char *keyriven_core_clipboard_clear(KeyrivenCore *core);

/*
 * Optional cross-platform window management. All entry points return owned
 * UTF-8 JSON released with keyriven_core_string_free. Window titles stay in
 * transient memory only and are never persisted. Shortcut registration is
 * opt-in (`enabled: false` by default).
 */
char *keyriven_core_wm_settings_get(KeyrivenCore *core, const char *request_json);
char *keyriven_core_wm_settings_set(KeyrivenCore *core, const char *json);
char *keyriven_core_wm_capabilities(KeyrivenCore *core, const char *request_json);
char *keyriven_core_wm_set_snapshot(KeyrivenCore *core, const char *snapshot_json);
char *keyriven_core_wm_plan_shortcuts(KeyrivenCore *core, const char *request_json);
char *keyriven_core_wm_plan_action(KeyrivenCore *core, const char *request_json);
char *keyriven_core_wm_switcher(KeyrivenCore *core, const char *request_json);
char *keyriven_core_wm_context_actions(KeyrivenCore *core, const char *window_id);
char *keyriven_core_wm_search(KeyrivenCore *core, const char *request_json);

#ifdef __cplusplus
}
#endif

#endif /* KEYRIVEN_CORE_H */
