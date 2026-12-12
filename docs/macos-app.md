# macOS app

## Build

```bash
bash scripts/build-app.sh
open dist/Rustybot.app
```

The script:

1. derives the Clang runtime archive from the active toolchain (CLT or full
   Xcode) and adds it to Cargo's rustflags (static ONNX Runtime/CoreML needs
   `libclang_rt.osx`);
2. builds `rustybot-service` release;
3. builds the SwiftPM executable;
4. selects the app icon: `build/icon.icns`, then `assets/icon.icns`, then the
   old `apps/macos/Resources/AppIcon.icns`, then a generated placeholder;
5. assembles `dist/Rustybot.app` with `Contents/MacOS/Rustybot`, the helper,
   and the selected `AppIcon.icns`;
6. validates the plist, checks linked libraries, and ad-hoc signs the helper
   and app.

## Install

```bash
./install.sh
```

The installer:

- checks macOS 14+, the selected developer directory, the macOS SDK,
  `swiftc`/`swift`, and the macOS build tools;
- if Command Line Tools are missing, runs `xcode-select --install`, explains
  the macOS dialog, and waits up to `RUSTYBOT_CLT_TIMEOUT` seconds (default
  1800). Full Xcode is not required for building;
- requires Rust 1.94 (the workspace `rust-version`) or newer. It uses an
  existing adequate Rust, or installs the `stable` toolchain minimally with
  rustup; if an installed `stable` is older than the workspace `rust-version`,
  it stops with instructions instead of updating it. It never calls
  `rustup update` or `cargo update`;
- builds through `scripts/build-app.sh`;
- stages and verifies the bundle, then installs to
  `/Applications/Rustybot.app` or, if `/Applications` is not writable,
  `~/Applications/Rustybot.app`;
- never uses `sudo`, never opens the app, and replaces an existing install
  safely (the old copy is restored if the swap is interrupted or fails).

Flags: `--dry-run` checks and prints the plan without changes; `--user` forces
`~/Applications`; `--help` shows the environment variables and exit codes. Quit
a running Rustybot before launching the installed copy
(`LSMultipleInstancesProhibited` prevents a second instance).

## App icon

The build resolves the icon in this order: `build/icon.icns`,
`assets/icon.icns`, `apps/macos/Resources/AppIcon.icns`; if none exists it
generates a placeholder. The proper icon is `assets/icon.icns`.
`build/icon.icns` is honored if you add it and is unignored for tracking.
`CFBundleIconFile` remains `AppIcon`, resolving to
`Contents/Resources/AppIcon.icns`.

## CLT-only notes

- The app compiles with Swift 6.3.2 and the Command Line Tools SDK.
- **`swift test` requires full Xcode** in this environment: the CLT test runner
  fails to load `lib_TestingInterop.dylib`. `swift build` works.
- Screen capture requires Terminal to have Screen Recording permission in
  System Settings → Privacy & Security.
- For manual release Rust builds, export the link fix first:

```bash
RUSTFLAGS="-L /Library/Developer/CommandLineTools/usr/lib/clang/21/lib/darwin -lclang_rt.osx" \
MACOSX_DEPLOYMENT_TARGET=14.0 \
cargo build --release -p rustybot-service
```

(The build script auto-detects the Clang version.)

## Helper lifecycle

- The app tries the default socket; if unavailable it launches the bundled
  helper with `--socket`, `--tenant local`, `--parent-pid`, `--log-level info`.
- `HF_HOME` and `RUSTYBOT_WEIGHTS_DIR` point at `~/.rustybot/weights`.
- stdout/stderr go to `~/.rustybot/logs/helper.log`.
- The helper watches the parent pid and exits shortly after the app quits.
- A stale socket is probed and removed on startup.

## Troubleshooting

- **"Engine unavailable"** — open `~/.rustybot/logs/helper.log`; check the socket
  path and permissions (`stat -f '%Sp %N' ~/.rustybot/run ~/.rustybot/run/rustybot.sock`).
- **redb lock** — quit the app before running direct CLI commands.
- **Menu bar icon missing** — confirm `Contents/Resources/trayicon.svg` exists
  in the app bundle; if the SVG cannot load, the app falls back to an SF Symbol.
- **History looks empty** — the continuous view loads all sessions. If a
  previous Clear Conversation removed a transcript, those entries are gone from
  the database, but the memory graph remains; current builds have no reset UI.
- **Onboarding keeps appearing** — finish onboarding, or set
  `"onboarding_complete": true` in `~/.rustybot/settings.json`.
- **Tokenizer warning** — `beam:cloud` has no exact tokenizer; the app shows the
  tiktoken o200k fallback. Gemma 4 uses the Gemma 3 tokenizer until a Gemma 4
  asset exists. Choose a family or custom path in Settings → Model → Tokenizer.
- **Model list is empty** — open Settings → Model and press "Refresh models";
  the provider must answer `/v1/models`. Ollama metadata needs a local port
  11434; remote OpenAI-compatible servers return IDs only. Refresh models
  probes the saved host, not the Base URL draft: after changing the Host,
  press Apply & Test first. Providers without `/v1/models` (some compatibility
  layers) still work when the model ID is typed.
- **Weights missing** — Settings → Memory → Download Weights, or run
  `rustybot assets download --weights`.
- **Installer cannot install Command Line Tools** — `xcode-select --install`
  opens a GUI dialog; finish it and re-run. If `xcode-select -p` points at an
  incomplete Xcode, run `sudo xcode-select -s /Library/Developer/CommandLineTools`.
  For a license error, run `sudo xcodebuild -license accept`.
- **`cargo` not found after the installer bootstraps rustup** — run
  `. "$HOME/.cargo/env"` (or open a new terminal) and re-run.
- **Installed to `~/Applications` instead of `/Applications`** — `/Applications`
  was not writable, or `--user` was passed. Both locations work; remove the
  unused copy to avoid LaunchServices ambiguity.
- **Dock/Finder still shows the old icon** — quit and relaunch the app; if it
  persists, run `killall Dock` or
  `lsregister -f /Applications/Rustybot.app`.
- **The installed app opens the old build** — quit all Rustybot copies first;
  `LSMultipleInstancesProhibited` keeps the first running instance. The
  installer prints running PIDs when it detects one.
- **Ad-hoc signature** — local-only; `spctl` will reject it. Developer ID
  signing and notarization are required for distribution.

## Assistant persona

Settings → Model sets the bot's name (default **Rusty**); Settings → Prompt
edits the full system prompt. The prompt defaults to a warm, mildly whimsical
biographer who invites the user to open up, asks specific questions, maps the
people/places/years/contradictions/gaps in memory, and uses the memory tools.
It is fully editable; `{bot_name}` is replaced at turn start. If the placeholder
is absent, the engine prepends a name line. Reset restores the helper's
canonical default prompt.

Persona edits apply to the next message; an in-flight reply keeps the previous
prompt. The name also appears in the empty-chat welcome ("Talk to Rusty"); the
app and window title stay Rustybot. The prompt is capped (20,000 characters)
and the name is capped at 40 characters and sanitized.

## Chat text size

The chat column (conversation, empty/loading states, and composer) has its own
text size, separate from Settings and the Memory Inspector. The **View** menu
offers **Increase Font Size** (⌘=), **Decrease Font Size** (⌘-), and **Reset Font
Size** (⌘0). Sizes range from 80% to 160% in ten steps; the default is 100%. The
chosen level is stored as `rustybot.chatFontLevel` and survives relaunches.
macOS does not honor SwiftUI's Dynamic Type for app text, so the app scales the
chat typography explicitly from AppKit's preferred text styles.

## Message details

Each assistant reply collapses its reasoning and tool calls into a single row
of small icons beneath the answer. Clicking an icon opens a tabbed panel with
the reasoning text or that tool call's arguments and result; clicking the
selected icon closes it. Only one panel is open at a time. The collapsed row is
compact, so tool-heavy turns no longer interrupt the conversation. Settings →
General → **Show thinking and tool activity in replies** hides the whole row,
including tool calls.

## Tokenizer picker

Settings → Model → Tokenizer selects `auto`, tiktoken o200k/cl100k, chars/4,
a downloaded family tokenizer, or a custom `tokenizer.json` path. Auto follows
the model family. Missing assets are marked and can be downloaded individually;
until then the engine falls back to tiktoken o200k. The active counter is shown,
and approximate counters are flagged. Tokenizer changes apply to the next
message and trigger a hot-buffer token recount. The detailed tokenizer asset
list and download-all action remain in the Memory tab.

## Provider host presets

Settings → Model and onboarding show a **Host** menu before the Base URL field.
It offers local OpenAI-compatible servers (Ollama on 11434, LM Studio on 1234,
llama.cpp on 8080, vLLM on 8000) and cloud endpoints (OpenAI, Anthropic, Google
Gemini, DeepSeek, Groq, Mistral, OpenRouter, xAI, Together AI). Anthropic and
Gemini are reached through their OpenAI-compatible endpoints. Azure is not
listed because its deployment-specific path and `api-version` query cannot be
expressed as a base URL here.

Choosing a preset only replaces the draft Base URL; it never saves settings or
opens a connection, and the field stays editable for custom hosts. While the
draft differs from the saved host, the model catalog and Refresh models button
are hidden and a hint asks you to Apply & Test, which saves a typed API key,
persists model and base URL, and probes the new host. Refresh models always
probes the saved host, not the draft. The API key is a single Keychain item, so
switching hosts reuses the stored key; replace or clear it when the provider
changes.

## Model switching

Settings → Model is the only model switcher. The menu lists the current
provider's own models (`/v1/models` plus Ollama `/api/tags` metadata) with
context window, parameter size, quantization, and tool/thinking/vision badges.
The chat window has no model pill; each answer's footer still tags the model
that produced it.

A switch is next-turn: a reply that is already streaming finishes on the old
model, and the next message uses the new one. Settings shows that explicitly
while a turn is running. The engine re-derives the context window, resets a
registry tokenizer to `auto`, and clamps the output budget. Models that do not
advertise tool calling trigger a warning because memory tools may be ignored.
Each answer's footer shows the model that produced it, including after a
transcript reload. Persona and tokenizer changes follow the same next-turn
rule.

## Language and localization

Settings → General → Language offers System, English, Français, and Español.
System follows the first supported macOS preferred language; the app applies
the change immediately, and the engine stores the effective language. The
entire app UI (chat, settings, onboarding, inspector, menus, help and
accessibility labels) is localized with the app-owned `Localizer` and the
`en/fr/es.lproj` resources copied into the bundle.

The default system prompt is available in English, French, and Spanish.
Each language keeps its own saved prompt: switching language loads that
language's prompt, and edits in other languages are preserved. The Prompt tab
shows the active language's prompt and Reset restores that language's default.

Backend error codes are mapped to localized messages; the raw detail is kept
for diagnostics where useful. macOS-provided application menu items may remain
in the launch language until relaunch; the app-owned window, menu bar, and Chat
menu switch live.

## Persistent menu bar and continuous history

Rustybot keeps running when its main window closes. A menu bar icon (the black
`trayicon.svg` as a template image) and the Dock icon both reopen the single
chat window; **Open Rustybot** and **Settings…** are in the menu bar, which also
provides **Quit**. There is no launch-at-login item.

The chat is one continuous timeline merged read-only across every stored
session. It opens pinned to the newest message and loads only the latest 30
transcript entries. On macOS 15 and later, scrolling near the top lazily loads
40 more at a time; on macOS 14, the **Load earlier messages** button loads the
same pages. The button also appears when the loaded content is shorter than the
window. Older pages are preserved when a turn completes: the post-turn refresh
only appends entries newer than the last loaded one. There is no New
Chat/Clear Conversation/reset UI. Automatic hot-buffer compaction still runs
internally for context safety, but the full transcript is retained and
compaction markers are not shown. The model context is the active session's hot
buffer plus the tenant-wide memory graph; the merged timeline is the visible
history.

The empty-chat welcome/suggestions appear only when the store truly has no
messages, so they no longer flash over existing history. The editable prompt
and bot name persist normally.

## Keyboard

- ⌘= increase chat text size
- ⌘- decrease chat text size
- ⌘0 reset chat text size
- ⌘. stop response
- ⌘⇧M toggle memory inspector
- ⌘R refresh memory
- ⌘, settings
- ↩ send message
- ⇧↩ insert a newline in the message
- ⌘↩ send (button shortcut)
