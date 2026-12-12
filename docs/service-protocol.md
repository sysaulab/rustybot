# Service protocol

The app talks to `rustybot-service` over a private Unix socket.

- Default socket: `~/.rustybot/run/rustybot.sock`
- Override: `RUSTYBOT_SOCKET` or `--socket <path>`
- Socket mode `0600`, run directory `0700`
- One JSON object per line; max line 8 MiB
- One helper per user; the helper exits when the app's parent process exits

## Envelopes

Request:

```json
{"v":1,"id":"uuid","method":"chat","params":{"message":"Hello"}}
```

Unary success:

```json
{"v":1,"id":"uuid","ok":true,"result":{ }}
```

Error:

```json
{"v":1,"id":"uuid","ok":false,"error":{"code":"busy","message":"another turn is already running","retryable":false}}
```

Stream event:

```json
{"v":1,"id":"uuid","event":"agent_event","data":{"type":"assistant_delta","turn_id":"...","text":"Hi"}}
```

A stream ends with exactly one of `finished` (data is a `RunSummary`),
`cancelled` (also a `RunSummary` with `cancelled: true`), or an `ok:false`
error.

## Methods

| method | streaming | params | result |
|---|---|---|---|
| `ping` | no | `{}` | engine/tenant/session/model/tokenizer/embedder info |
| `chat` | yes | `{message, session_id?, turn_id?}` | `agent_event`s + terminal `finished`/`cancelled` |
| `cancel` | no | `{turn_id}` | `{cancelled, turn_id}` |
| `transcript` | no | `{session_id?, limit?, before_seq?}` | `{session, entries, has_more}` |
| `conversation` | no | `{limit?, before?: {created_at_ms, session_id, seq}}` | merged entries, `has_more`, `oldest` cursor |
| `new_session` | no | `{}` | `SessionInfo` (CLI/compatibility; the app no longer uses it) |
| `clear_session` | no | `{}` | `SessionInfo` (CLI/compatibility; the app no longer uses it) |
| `memory_search` | no | `{query, mode?, year_range?, limit?, kinds?, provenance?}` | search response |
| `memory_node` | no | `{node_id, direction?, edge_kinds?, neighbor_limit?}` | node + neighbors + eras |
| `list_eras` | no | `{limit?, include_timeline?}` | eras + timeline |
| `scratchpad` | no | `{}` | version/tokens/sections/render |
| `stats` | no | `{}` | counts, paths, assets, settings |
| `settings` | no | `{}` | `SettingsSnapshot` |
| `update_settings` | no | settings patch | `SettingsSnapshot` |
| `models` | no | `{probe?}` | current model, context, `catalog`, suggested/provider models, tokenizer assets |
| `assets_status` | no | `{}` | tokenizer/weights/cache status |
| `download_assets` | yes | `{tokenizers?, weights?}` | `asset_progress` + terminal `finished` |
| `set_api_key` | no | `{api_key}` | `{ok:true}` |
| `shutdown` | no | `{}` | `{ok:true}`, then exits |

### `models.catalog`

Each entry has `id`, `family`, `tokenizer`, `context_window`,
`parameter_size?`, `quantization?`, `capabilities` (`completion`, `tools`,
`thinking`, `vision`, `audio`, `other`), `capabilities_known`, `source`
(`current`, `provider`, `ollama`, `merged`), and `is_current`. The current
model is always present, even with `probe:false`. With a probe, `/v1/models`
supplies IDs and a local Ollama `/api/tags` supplies metadata; the tags request
never carries the API key.

### Model switches

`update_settings` persists a switch, but it applies to the **next** turn; an
in-flight reply keeps its model. A model-only patch derives `context_window`
(unless supplied), resets a registry tokenizer to `auto` (unless supplied or
custom), and clamps `max_tokens` to the new window. The assistant transcript
entry carries `model` so the UI can label each answer.

### Continuous conversation

`conversation` reads **all sessions for the tenant** into one chronological,
read-only timeline for the app. Entries are sorted by
`(created_at_ms, session_id, seq)`; `before` is an exclusive cursor; `oldest` is
the cursor for the next older page; `has_more` says whether older entries
remain. `limit` defaults to 100 and is clamped to 500. The app requests 30
entries initially and 40 per older page; a post-turn refresh uses a 100-entry
window only to find the overlap with the already loaded timeline, then appends
newer entries without discarding older pages. New turns still append to the
active session; old sessions are never modified. `transcript` remains the
per-session API, and `new_session`/`clear_session` remain available for the CLI,
but the app no longer exposes reset actions.

### Assistant identity settings

`Settings`/`update_settings` accept optional `bot_name`, `system_prompt`, and
`language` (`en`/`fr`/`es`; the app resolves System before sending). The name is
trimmed, whitespace/braces are collapsed, and it is capped (40 characters). The
prompt is normalized (CRLF/control characters), capped at 20,000 characters,
and an empty value resets to the active language's default template. A prompt
over the limit is rejected with `invalid_params` before any settings change.
The prompt may contain `{bot_name}`; if it does not, the engine prepends the
name line. Both changes apply to the next turn.

`Settings.system_prompts` is the per-language map (`en`/`fr`/`es`) and
`system_prompt` mirrors the active language's entry. Old settings with one
prompt migrate into the active language slot. `SettingsSnapshot` includes the
canonical `default_bot_name`, the active language's `default_system_prompt`,
`max_bot_name_chars`, and `max_system_prompt_chars` for the app's
Reset/validation UI. These fields are additive; `PROTOCOL_VERSION` remains 1.

## Agent events (`agent_event.data`)

`type` is one of: `started`, `iteration_started`, `assistant_delta`,
`reasoning_delta`, `assistant_message`, `tool_call_started`,
`tool_call_finished`, `scratchpad_changed`, `memory_committed`, `compaction`,
`usage`, `finished`, `cancelled`, `error`.

The terminal `RunSummary` includes `final_answer`, `finish_reason`, `cancelled`,
`last_usage`, `context`, counts, and an optional `compaction` node.

## Errors

`bad_request`, `unknown_method`, `invalid_params`, `not_found`, `busy`,
`llm_error`, `llm_http`, `llm_timeout`, `llm_auth`, `llm_stream`, `store_error`,
`asset_error`, `restart_required`, `internal`.

Messages never include request bodies, headers, or API keys.

## Development fake

`rustybot-service --fake` uses an in-memory store, a seeded Lyon/Kyoto graph,
and a streaming scripted model. It serves the same protocol, so the UI can be
developed and screenshotted without Ollama or weights.
