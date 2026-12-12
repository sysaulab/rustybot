# Rustybot

**1.0-beta** — a native macOS memory assistant with an inspectable long-term
memory graph. Rust owns the engine (storage, retrieval, tool loop, model
client) and a native SwiftUI app drives it through a private local helper.

## Layout

```
crates/core       rustybot-core: memory graph, scratchpad, retrieval,
                  salience, agent loop, streaming OpenAI-compatible client
crates/service    rustybot-service: NDJSON over a Unix socket
crates/cli        rustybot: direct-engine CLI for development/headless use
apps/macos        native SwiftUI app (SwiftPM)
scripts           build-app.sh, make-icon.swift
docs              architecture, protocol, tokenizers, Phase 0 report
```

## Build and run the app

```bash
bash scripts/build-app.sh
open dist/Rustybot.app
```

The script builds the Rust helper, builds the SwiftUI app with the installed
Command Line Tools, selects the app icon (`build/icon.icns`, then
`assets/icon.icns`, then a generated fallback), assembles `Rustybot.app`, and
ad-hoc signs it. See [`docs/macos-app.md`](docs/macos-app.md) for the CLT link
fix and troubleshooting.

## Install

```bash
./install.sh
```

The installer checks macOS 14+, Command Line Tools/Swift, and Rust 1.94 (the
workspace `rust-version`), installs a missing toolchain minimally via rustup,
builds the app with `scripts/build-app.sh`, and copies it to
`/Applications/Rustybot.app` (falling back to `~/Applications/Rustybot.app` if
`/Applications` is not writable). It never uses `sudo`, never opens the app, and
never runs `rustup update` or `cargo update`.

- `./install.sh --dry-run` checks prerequisites and prints the plan without
  changing anything.
- `./install.sh --user` forces `~/Applications`.
- Full Xcode is not required; it is only needed for `swift test`.

The app starts `rustybot-service` on first launch. Onboarding defaults to a
local Ollama endpoint (`http://localhost:11434/v1`, `beam:cloud`) and offers a
Host preset menu for local OpenAI-compatible servers (Ollama, LM Studio,
llama.cpp, vLLM) and cloud providers (OpenAI, Anthropic, Google Gemini,
DeepSeek, Groq, Mistral, OpenRouter, xAI, Together AI); the Base URL stays
editable for custom hosts. Apply & Test saves a typed API key, applies the host
and model, and probes that host. The key lives in the macOS Keychain, and
memories, weights, and tokenizers stay under `~/.rustybot`. Settings → Model
lists the provider's models with context and capability metadata, sets the
assistant name (default Rusty), and chooses the tokenizer; Settings → Prompt
edits the biographer prompt. Changes apply to the next turn.

Rustybot stays in the menu bar and Dock when its window closes. The chat is one
continuous timeline merged across all stored sessions: recent messages load on
launch and older ones lazy-load as you scroll up. There is no New Chat/Clear
reset UI; automatic context compaction stays internal while the full transcript
is kept.

The app and its system prompt are localized in English, French, and Spanish.
Settings → General → Language offers System, English, Français, and Español;
the change applies live, and each language keeps its own saved prompt.

## CLI

```bash
cargo run -p rustybot-cli -- chat --once "Hello"
cargo run -p rustybot-cli -- assets download
cargo run -p rustybot-cli -- stats
```

For release CLI builds under Command Line Tools, apply the Clang-runtime
`RUSTFLAGS` shown in [`docs/macos-app.md`](docs/macos-app.md). The release
helper built by the app script already includes it.

The CLI opens the database directly, so quit the app before using direct CLI
commands (the helper owns redb while it is running).

## Caches

| path | contents |
|---|---|
| `~/.rustybot/weights` | local embedding weights (fastembed/ONNX) |
| `~/.rustybot/tokenizers` | exact generation-model tokenizer JSON |
| `~/.rustybot/data/<tenant>` | per-tenant redb store and transcripts |
| `~/.rustybot/run` | socket and pid (0700/0600) |
| `~/.rustybot/logs` | helper log |

Overrides: `RUSTYBOT_WEIGHTS_DIR`, `RUSTYBOT_TOKENIZER_DIR`,
`RUSTYBOT_DATA_DIR`, `RUSTYBOT_RUN_DIR`, `RUSTYBOT_SOCKET`.

## Testing

```bash
cargo test --workspace
swift build --package-path apps/macos
```

The Swift package builds with Command Line Tools. `swift test` currently needs
full Xcode because the CLT test runner lacks `lib_TestingInterop.dylib`.

## Design records

- [`docs/architecture.md`](docs/architecture.md)
- [`docs/service-protocol.md`](docs/service-protocol.md)
- [`docs/tokenizers.md`](docs/tokenizers.md)
- [`docs/phase0-report.md`](docs/phase0-report.md) — store/embedder/tokenizer/retrieval decisions
