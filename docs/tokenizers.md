# Exact generation-model tokenizers

These files are **not committed** because each is multi-MB. By default they
live in `~/.rustybot/tokenizers` (override with `RUSTYBOT_TOKENIZER_DIR`).
Fetch them with:

```bash
cargo run --release -p rustybot-cli -- assets download
```

The engine uses these for the hard scratchpad budget and result-cost caps. The
`tiktoken` counters are fallbacks only; `chars/4` is benchmark-only.

| family | file | source | approx size |
|---|---|---|---|
| DeepSeek V3 / R1 | `deepseek-v3.json` | `deepseek-ai/DeepSeek-V3` | 7.5 MB |
| DeepSeek V2 | `deepseek-v2.json` | `deepseek-ai/DeepSeek-V2` | 4.4 MB |
| Gemma 2 | `gemma-2.json` | `unsloth/gemma-2-2b` (public mirror; `google/gemma-2-2b` is gated) | 17 MB |
| Gemma 3 | `gemma-3.json` | `unsloth/gemma-3-1b-it` (public mirror; Google repos are gated) | 32 MB |
| Qwen 2.5 | `qwen2.5.json` | `Qwen/Qwen2.5-7B-Instruct` | 6.7 MB |
| Mistral v0.3 | `mistral-v0.3.json` | `mistralai/Mistral-7B-Instruct-v0.3` | 1.9 MB |
| Llama 3.2 | `llama-3.2.json` | `unsloth/Llama-3.2-3B-Instruct` (public mirror) | 16 MB |

Model-name detection maps `deepseek*` → V3/R1 tokenizer, `deepseek-coder-v2` →
V2, `gemma3*` and `gemma4*` → Gemma 3 (the closest available asset for Gemma 4),
other `gemma*` → Gemma 2, and `qwen*`, `mistral*`, `llama*` to their files.
Override with `--tokenizer <name|path|char|tiktoken>`.

In the app, **Settings → Model → Tokenizer** offers Auto, tiktoken o200k/cl100k,
chars/4, the downloaded family assets, and a custom `tokenizer.json` path.
Missing files are marked and can be downloaded individually; Auto falls back to
o200k. The detailed asset list and download-all action remain in the Memory tab.

Each tokenizer remains subject to its upstream model license/terms of use.
