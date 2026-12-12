# Architecture

## Crates

- **`rustybot-core`** owns the product logic. No UI and no socket.
  - `domain` / `ids`: memory kinds, provenance, nodes/edges, turns, scratchpad,
    hot buffer, tenant/session/node IDs (UUIDv5 tenant names).
  - `store`: `MemoryStore` trait, redb backend, in-memory test backend. Keys are
    tenant-prefixed; sessions and transcripts have their own tables.
  - `tokenizer` / `model_tokenizers`: exact generation-model tokenizer registry,
    family detection, tiktoken fallback.
  - `model_catalog`: merges `/v1/models` IDs with Ollama `/api/tags` metadata
    (context window, parameter size, quantization, capabilities).
  - `prompt`: canonical default system prompt, bot-name/prompt sanitization, and
    `{bot_name}` rendering.
  - `embed`: `Embedder` trait, deterministic hash backend, local fastembed
    backend (feature `fastembed`, statically linked ONNX Runtime).
  - `salience`: provenance/kind salience, decay, floors, reinforcement.
  - `scratchpad`: sectioned, versioned, hard 1000-token cap with CAS.
  - `retrieval`: vector cache, focused hop-and-jump, biography walks.
  - `memory`: commit/modify/promote/era rollup, timeline rebuild, hot-buffer
    compaction, extraction.
  - `ambient`: scratchpad + newest compaction summary + era anchors.
  - `llm` / `sse` / `openai`: provider-neutral messages, streaming events, SSE
    parsing, OpenAI-compatible client with non-streaming fallbacks.
  - `agent`: tool loop and event-emitting `run_agent_streaming`.
  - `transcript`: full durable conversation record (user, assistant, reasoning,
    tool calls/results, compaction, errors).
  - `settings`: persisted non-secret configuration; the API key is never saved.
  - `assets`: status and meter-friendly tokenizer/weights downloads.
  - `engine`: the facade used by the service and CLI.
- **`rustybot-service`** hosts one `Engine` behind a Unix socket. It maps
  `AgentEvent`s to NDJSON and owns turn cancellation.
- **`rustybot-cli`** is a direct-engine client for development.
- **`apps/macos`** is the native SwiftUI app; `RustybotKit` holds protocol and
  Markdown models plus tests.

## A turn

1. The app sends `chat` over the socket with the message and active session.
2. `Engine::chat` acquires the single-turn permit, appends the user transcript
   entry, and calls `run_agent_streaming`.
3. The context policy estimates the prompt from the rendered system prompt,
   tool schemas, ambient scaffolding, user text, and full hot-buffer history.
   If it exceeds 50% of the model window, the hot buffer is compacted to a 25%
   target and a `Compaction` node is written.
4. The request is shaped for prefix caching: stable system prompt and tools,
   then full history, then volatile ambient + current query.
5. The OpenAI-compatible client streams content, reasoning, and indexed tool-call
   fragments. Tool calls are dispatched immediately (mid-reasoning); their
   provenance is `Reasoning`.
6. Events stream to the app (`assistant_delta`, `tool_call_*`,
   `scratchpad_changed`, `memory_committed`, `compaction`, `usage`).
7. The assistant turn is appended to the hot buffer, post-turn extraction writes
   a `Conversation` memory, and the full transcript is appended.
8. The terminal `finished` carries a `RunSummary` (usage, context, commits).

## Model catalog and switching

The Settings model picker is driven by the provider's own catalog:
`/v1/models` supplies IDs and Ollama's `/api/tags` supplies metadata. Tags are
probed only for local Ollama-like base URLs (port 11434 on localhost,
`*.local`, `ollama`, `host.docker.internal`), with no bearer token; remote
providers and arbitrary local ports are never probed. Missing metadata falls
back to `default_context_window` and `detect_from_model`; the current model is
always seeded even without a probe.

A switch is **next-turn**: `Engine::chat` captures settings, tokenizer,
embedder, and LLM together under `settings_gate`, so an in-flight reply keeps
its model while the saved change applies to the next message. `update_settings`
builds every component before committing them atomically. A model change
without an explicit window derives `context_window`; a registry tokenizer is
reset to `auto` (while `char`, `tiktoken:*`, and custom paths are preserved);
`max_tokens` is clamped to the new window. The tokenizer parse runs in
`spawn_blocking`, and hot-buffer turn counts are recomputed after the counter
changes (or before the next turn if one was in flight). The transcript tags
each assistant answer with the model that produced it; the app shows the tag in
the message footer. The chat window has no model pill — switching lives in
Settings.

## Assistant identity and tokenizer

The assistant name (`bot_name`, default **Rusty**) and the full system prompt
(`system_prompt`) are persisted settings. The prompt is a template: at turn
start the engine renders `{bot_name}` (or prepends a name line if the template
has no placeholder), then uses the same string for both the context-policy
count and the first system message. Edits apply to the next turn; an in-flight
turn keeps its snapshot. The helper serves the canonical default prompt and
name in `SettingsSnapshot` so the app's Reset action never duplicates the text.

The active tokenizer is a separate setting. The Model tab offers `auto`, the
tiktoken/char estimates, the downloaded family assets, and a custom
`tokenizer.json` path. Changing it rebuilds the counter and recounts the hot
buffer before the next turn; choosing the same tokenizer after downloading a
missing file also triggers a rebuild. Missing files fall back to tiktoken
o200k and are reported as a degraded reason.

## Localization

The app UI is localized with a small app-owned `Localizer` backed by
`en/fr/es.lproj/Localizable.strings`; it does not depend on Xcode's String
Catalog compiler, so the manually assembled CLT bundle works. The Settings
language preference (System/English/French/Spanish) resolves in the app, then
the effective code is stored in `Settings.language`. A localizer environment
makes the UI switch live.

The default system prompt exists in all three languages. `Settings` keeps a
`system_prompts` map (en/fr/es) with `system_prompt` mirroring the active
language; old settings with a single custom prompt migrate into their active
language slot. Switching language loads that language's saved/default prompt,
so per-language edits survive. Service error codes are mapped to localized app
messages; unknown codes fall back to the backend detail.

## Continuous conversation and persistence

The chat view is a single continuous timeline. `Engine::conversation` merges
every session for the tenant by `(created_at_ms, session_id, seq)` and pages it
with an exclusive cursor. The app requests the latest 30 transcript entries on
launch and 40 per older page; older pages lazy-load as the reader approaches the
top. The timeline is bottom-anchored to the newest message. After a turn, the
app merges only entries newer than the last loaded one, so previously loaded
older pages and the oldest cursor survive. New turns still append to the active
session. The merge is read-only, so old sessions from the earlier New Chat
behavior stay intact. `transcript` remains the per-session API for the CLI.

The full transcript is never compacted. Automatic hot-buffer compaction stays
internal for context safety; compaction entries are filtered from the visible
timeline. The model context is the active session's hot buffer plus the
tenant-wide memory graph, not the entire merged display.

The macOS app uses one `Window` plus a `MenuBarExtra`. The menu bar icon is the
black `assets/trayicon.svg` rendered as a template image (fallback SF Symbol).
Closing the window no longer terminates the app or helper; the menu bar and Dock
reopen the window. There is no launch-at-login item.

## Memory model

- `Episodic`, `Biographical`, `CoreAnchor`, `EraSummary` nodes.
- `Semantic`, `NextInTimeline`, `Summarizes` edges.
- Provenance: `Reasoning`, `Conversation`, `Compaction`, `Promotion`, `Import`.
- `Reasoning` memories start higher, decay with a 2× half-life, and carry a
  floor; `Conversation` memories decay normally.
- The hot buffer is the prompt context and may roll off; the transcript is the
  durable UI record and is never compacted.

## Tenancy and storage

Every store/engine call threads `TenantId`. Desktop uses one tenant
(`local`); keys are tenant-prefixed, so a future service can share one database.
redb is single-writer per process: the helper owns it while the app runs. The
fjall backend was a benchmark alternative and is not shipped.

## Native app

`AppState` (`@MainActor @Observable`) owns the view state and consumes
`AsyncThrowingStream` events from `ServiceClient` (POSIX Unix socket, NDJSON).
`ServiceProcess` launches the bundled helper and watches it; the helper exits
when its parent disappears. The app is unsandboxed for V1 so it can launch the
helper and use `~/.rustybot`; App Store distribution would require XPC and
Application Support paths.
