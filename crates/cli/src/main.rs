//! `rustybot` CLI: a direct-engine chat/debug client.
//!
//! The desktop app owns the database while it is running; this CLI is for
//! development and headless use. The helper service is the app-facing surface.

use anyhow::{Context, Result, bail};
use rustybot_core::agent_events::AgentEvent;
use rustybot_core::assets::{self, AssetProgress};
use rustybot_core::engine::{ChatRequest, Engine, EngineOptions, MemorySearchRequest};
use rustybot_core::settings::{ResolvedPaths, SettingsPatch};
use serde_json::json;
use std::collections::HashMap;
use std::io::{self, Write};

fn main() {
    if let Err(error) = run() {
        eprintln!("error: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(command) = args.first().cloned() else {
        usage();
        return Ok(());
    };
    let opts = Opts::parse(&args[1..]);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    match command.as_str() {
        "chat" => runtime.block_on(chat(&opts)),
        "assets" => {
            let sub = args.get(1).map(String::as_str).unwrap_or("status");
            runtime.block_on(assets_command(sub, &opts))
        }
        "download-tokenizers" => runtime.block_on(assets_command("download", &opts)),
        "stats" => runtime.block_on(stats(&opts)),
        "scratchpad" => runtime.block_on(scratchpad(&opts)),
        "memory" => runtime.block_on(memory(&opts, args.get(1).map(String::as_str))),
        "new-session" => runtime.block_on(new_session(&opts)),
        "clear-session" => runtime.block_on(clear_session(&opts)),
        "-h" | "--help" | "help" => {
            usage();
            Ok(())
        }
        other => bail!("unknown command `{other}`"),
    }
}

fn usage() {
    println!(
        "rustybot <command>\n\n\
         Commands:\n\
         \x20 chat [--once TEXT] [--model M] [--base-url URL] [--tokenizer SPEC] [--tenant NAME]\n\
         \x20      [--context-window N] [--compact-at 50] [--compact-to 25] [--reasoning-effort low]\n\
         \x20 assets status\n\
         \x20 assets download [--only deepseek,gemma] [--weights]\n\
         \x20 stats | scratchpad | memory <query> | new-session | clear-session\n\
         \x20 download-tokenizers   (alias for assets download)\n"
    );
}

struct Opts {
    map: HashMap<String, String>,
    flags: Vec<String>,
}

impl Opts {
    fn parse(args: &[String]) -> Self {
        let mut map = HashMap::new();
        let mut flags = Vec::new();
        let mut i = 0;
        while i < args.len() {
            let arg = &args[i];
            if let Some(rest) = arg.strip_prefix("--") {
                if let Some((key, value)) = rest.split_once('=') {
                    map.insert(key.to_string(), value.to_string());
                } else if i + 1 < args.len() && !args[i + 1].starts_with("--") {
                    map.insert(rest.to_string(), args[i + 1].clone());
                    i += 1;
                } else {
                    flags.push(rest.to_string());
                }
            }
            i += 1;
        }
        Self { map, flags }
    }
    fn get(&self, key: &str) -> Option<&str> {
        self.map.get(key).map(String::as_str)
    }
    fn flag(&self, key: &str) -> bool {
        self.flags.iter().any(|flag| flag == key)
    }
    fn or<'a>(&'a self, key: &str, default: &'a str) -> &'a str {
        self.get(key).unwrap_or(default)
    }
}

async fn open_engine(opts: &Opts) -> Result<Engine> {
    let mut options = EngineOptions::persistent();
    options.tenant_name = Some(opts.or("tenant", "local").to_string());
    let engine = Engine::open(options)
        .await
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    if let Ok(key) = std::env::var("OPENAI_API_KEY") {
        engine
            .set_api_key(Some(key))
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    }
    let patch = SettingsPatch {
        model: opts.get("model").map(str::to_string),
        base_url: opts.get("base-url").map(str::to_string),
        tokenizer: opts.get("tokenizer").map(str::to_string),
        context_window: opts
            .get("context-window")
            .map(|value| value.parse::<usize>().context("--context-window"))
            .transpose()?,
        compact_at_ratio: opts
            .get("compact-at")
            .map(|value| {
                value
                    .parse::<f32>()
                    .map(|v| v / 100.0)
                    .context("--compact-at")
            })
            .transpose()?,
        compact_to_ratio: opts
            .get("compact-to")
            .map(|value| {
                value
                    .parse::<f32>()
                    .map(|v| v / 100.0)
                    .context("--compact-to")
            })
            .transpose()?,
        max_tokens: opts
            .get("max-tokens")
            .map(|value| value.parse::<u32>().context("--max-tokens"))
            .transpose()?,
        reasoning_effort: opts.get("reasoning-effort").map(str::to_string),
        ..Default::default()
    };
    engine
        .update_settings(patch)
        .await
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    Ok(engine)
}

async fn chat(opts: &Opts) -> Result<()> {
    let engine = open_engine(opts).await?;
    let snapshot = engine.settings_snapshot();
    eprintln!(
        "[chat] model={} tokenizer={} embedder={:?} context={} compact={:.0}%/{:.0}%",
        snapshot.settings.model,
        snapshot.tokenizer_name,
        snapshot.settings.embedder,
        snapshot.settings.context_window,
        snapshot.settings.compact_at_ratio * 100.0,
        snapshot.settings.compact_to_ratio * 100.0
    );

    let sink = |event: AgentEvent| match event {
        AgentEvent::AssistantDelta { text, .. } => {
            print!("{text}");
            let _ = io::stdout().flush();
        }
        AgentEvent::ToolCallStarted { name, .. } => {
            eprintln!("\n[tool] {name}");
        }
        AgentEvent::ToolCallFinished { name, ok, .. } => {
            eprintln!("[tool] {name} {}", if ok { "ok" } else { "failed" });
        }
        AgentEvent::Usage { usage, context, .. } => {
            eprintln!(
                "[usage] prompt={} cached={} completion={} context={:.1}%",
                usage.prompt_tokens, usage.cached_tokens, usage.completion_tokens, context.percent
            );
        }
        AgentEvent::Compaction { rolled_off, .. } => {
            eprintln!("[compacted {rolled_off} turns]");
        }
        AgentEvent::Error { message, .. } => {
            eprintln!("[error] {message}");
        }
        _ => {}
    };

    if let Some(text) = opts.get("once") {
        return one_turn(&engine, text, &sink).await;
    }

    let stdin = io::stdin();
    loop {
        print!("you> ");
        let _ = io::stdout().flush();
        let mut line = String::new();
        if stdin.read_line(&mut line)? == 0 {
            break;
        }
        let text = line.trim();
        if text.is_empty() {
            continue;
        }
        if text == "/quit" || text == "/exit" {
            break;
        }
        if let Err(error) = one_turn(&engine, text, &sink).await {
            eprintln!("error: {error:#}");
        }
    }
    Ok(())
}

async fn one_turn(
    engine: &Engine,
    text: &str,
    sink: &dyn rustybot_core::agent_events::EventSink,
) -> Result<()> {
    let summary = engine
        .chat(
            ChatRequest {
                message: text.to_string(),
                ..Default::default()
            },
            sink,
        )
        .await
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    println!();
    eprintln!(
        "[turn] tools={} commits={} promoted={} cancelled={}",
        summary.tool_calls,
        summary.reasoning_commits + summary.conversation_commits,
        summary.promotions,
        summary.cancelled
    );
    Ok(())
}

async fn assets_command(sub: &str, opts: &Opts) -> Result<()> {
    let paths = ResolvedPaths::resolve();
    match sub {
        "status" => {
            let status = assets::status(&paths, "MultilingualE5Small");
            println!("{}", serde_json::to_string_pretty(&status)?);
        }
        "download" => {
            let only: Option<Vec<String>> = opts.get("only").map(|value| {
                value
                    .split(',')
                    .map(|part| part.trim().to_string())
                    .collect()
            });
            assets::download_tokenizers(
                &paths.tokenizers_dir,
                only.as_deref(),
                &|progress: AssetProgress| {
                    println!(
                        "[tokenizer] {} {:?} {}/{}",
                        progress.asset,
                        progress.phase,
                        progress.bytes_downloaded,
                        progress
                            .bytes_total
                            .map(|total| total.to_string())
                            .unwrap_or_else(|| "?".to_string())
                    );
                },
            )
            .await?;
            if opts.flag("weights") {
                println!("[weights] initialising the local embedder (may download once)");
                let embedder =
                    tokio::task::spawn_blocking(rustybot_core::embed::build_fast_embedder)
                        .await??;
                println!("[weights] ready: {}", embedder.model_id());
            }
        }
        other => bail!("unknown assets subcommand `{other}`"),
    }
    Ok(())
}

async fn stats(opts: &Opts) -> Result<()> {
    let engine = open_engine(opts).await?;
    println!(
        "{}",
        serde_json::to_string_pretty(
            &engine
                .stats()
                .map_err(|error| anyhow::anyhow!(error.to_string()))?
        )?
    );
    Ok(())
}

async fn scratchpad(opts: &Opts) -> Result<()> {
    let engine = open_engine(opts).await?;
    let pad = engine
        .scratchpad()
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    println!(
        "version={} tokens={}/{}",
        pad.version, pad.token_count, pad.budget_tokens
    );
    println!("{}", pad.render);
    Ok(())
}

async fn memory(opts: &Opts, query: Option<&str>) -> Result<()> {
    let engine = open_engine(opts).await?;
    let response = engine
        .memory_search(MemorySearchRequest {
            query: query.unwrap_or("").to_string(),
            limit: Some(20),
            ..Default::default()
        })
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    let count = response.results.len();
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "mode": response.mode,
            "count": count,
            "results": response.results,
        }))?
    );
    Ok(())
}

async fn new_session(opts: &Opts) -> Result<()> {
    let engine = open_engine(opts).await?;
    let info = engine
        .new_session()
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    println!("{}", serde_json::to_string_pretty(&info)?);
    Ok(())
}

async fn clear_session(opts: &Opts) -> Result<()> {
    let engine = open_engine(opts).await?;
    let info = engine
        .clear_session()
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    println!("{}", serde_json::to_string_pretty(&info)?);
    Ok(())
}
