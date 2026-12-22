# OpenCode Go (Chat Completions)

Keyriven can use an [OpenCode Go](https://opencode.ai/docs/console/go/)
subscription through the documented OpenAI-compatible Chat Completions
endpoint:

```text
Base URL: https://opencode.ai/inference/go/openai/v1
Model:    deepseek-v4.1-flash   (or another supported model below)
API key:  your OpenCode Go key
```

Configure it in Keyriven Settings (Linux settings file or Settings dialog;
macOS Settings / Windows Settings) or with environment variables:

```sh
KEYRIVEN_AI_API_KEY=...
KEYRIVEN_AI_BASE_URL=https://opencode.ai/inference/go/openai/v1
KEYRIVEN_AI_MODEL=deepseek-v4.1-flash
```

Keyriven sends requests to `POST {base}/chat/completions` with the generated
key as a Bearer token. Other OpenAI-compatible providers keep working
unchanged and do not receive the Go-specific headers below.

## Documented client identification and session header

OpenCode Go's docs ask clients to identify themselves with their own User-Agent
and to send a stable `x-opencode-session` ID per conversation. Keyriven follows
that documented use with its own identity rather than impersonating OpenCode,
Claude Code, Codex or another client:

- `User-Agent: Keyriven/0.1.0`
- `x-opencode-session: <32 lowercase hex characters>` — an opaque random value
  generated once per app session/conversation boundary, reused for requests
  from that client, and never persisted, logged or derived from the question,
  key or machine identity.

Both headers are scoped to the official endpoint only:
`https://opencode.ai/inference/go/openai/v1` (optionally with a trailing slash,
uppercase host or explicit `:443`). They are not sent to HTTP URLs, lookalike
hosts, other paths, or any other provider. Keyriven refuses redirects so the
API key and these headers stay on the configured endpoint.

Keyriven does not bypass Go usage limits, privacy settings, region rules or
abuse monitoring. Use the endpoint and model through the documented API with
your own key.

## Supported Chat Completions models

The list below is the snapshot of
`https://opencode.ai/inference/go/v1/models` checked on 2026-12-22, filtered to
chat models whose catalog entry advertises the Chat Completions API at the
official base URL. The catalog may change over time; fetch the models endpoint
for the current list.

| Model ID | Notes |
| --- | --- |
| `beam-contributor` | Chat Completions |
| `deepseek-v4.1-flash` | Chat Completions (recommended API) |
| `deepseek-v4.1-flash-fast` | Chat Completions |
| `deepseek-v4-pro` | Chat Completions |
| `glm-5.3` | Chat Completions |
| `glm-5.3-fast` | Chat Completions |
| `glm-5.3-flash` | Chat Completions |
| `glm-5.4` | Chat Completions |
| `hy4` | Chat Completions |
| `hy4-flash` | Chat Completions |
| `iceman-contributor-free` | Chat Completions |
| `kimi-k3` | Chat Completions |
| `kimi-k3.1-pro` | Chat Completions |
| `kimi-k3.1-pro-fast` | Chat Completions |
| `longcat-2.5` | Chat Completions |
| `mimo-v2.6-flash` | Chat Completions |
| `mimo-v2.6-pro` | Chat Completions |
| `minimax-m3.1-flash` | Chat Completions |
| `minimax-m4` | Chat Completions |
| `step-5` | Chat Completions |

Keyriven currently implements only the Chat Completions protocol. Some Go
models are catalogued with other native APIs and are **not supported** by this
client:

- **Responses-only models** (catalog `api.responses` only): `grok-4.7`,
  `gpt-5.6-luna`, `gpt-6-luna`, `muse-ember-1.1`,
  `subq-savant-1.4-free`. They remain unsupported unless a Responses protocol
  path is explicitly implemented and tested. Selecting one through Keyriven's
  Chat Completions request is expected to fail.
- **Other non-Chat-Completions entries**: `claude-haiku-5-5`, `minimax-m3`,
  `qwen3.8-max`, `qwen3.8-flash`, `qwen3.7-plus`, `qwen4-max` (Anthropic
  Messages) and `gemini-4-argon` (Gemini generateContent/interactions) also do
  not advertise `api.chat-completions` in the catalog snapshot. They are not
  validated through Keyriven's Chat Completions client. Decision (System One),
  embeddings and other non-chat endpoints are outside Keyriven's BYOK AI
  feature.

## Failure diagnostics and privacy

Keyriven never displays the API key, your question, the provider response body
or the provider's free-form error message. On a non-2xx response it shows:

- the HTTP status;
- optionally, a short machine-style `error.type` and/or `error.code` from a
  JSON error object, only when the token is at most 64 bytes of
  `[A-Za-z0-9_.:-]` characters.

Error bodies are inspected only up to 8 KiB; larger, non-JSON or string-form
error bodies produce only the HTTP status message. Malformed or oversized
successful responses and redirects produce fixed readable categories. The
same behavior applies to all providers, not just OpenCode Go.

Alpha 6 on macOS returned HTTP 400 for the documented Go base URL and valid
Chat Completions models, but the provider response body was not available, so
the root cause could not be confirmed. This release adds the documented
client identification and session headers plus safe diagnostics for future
failures.
