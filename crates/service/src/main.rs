use rustybot_core::engine::{Engine, EngineOptions};
use rustybot_core::paths;
use rustybot_service::{fake, server};
use std::path::PathBuf;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut socket = paths::socket_path();
    let mut tenant = "local".to_string();
    let mut fake_mode = false;
    let mut parent_pid: Option<u32> = None;
    let mut level = "info".to_string();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--socket" if i + 1 < args.len() => {
                socket = PathBuf::from(&args[i + 1]);
                i += 1;
            }
            "--tenant" if i + 1 < args.len() => {
                tenant = args[i + 1].clone();
                i += 1;
            }
            "--parent-pid" if i + 1 < args.len() => {
                parent_pid = args[i + 1].parse().ok();
                i += 1;
            }
            "--log-level" if i + 1 < args.len() => {
                level = args[i + 1].clone();
                i += 1;
            }
            "--fake" => fake_mode = true,
            _ => {}
        }
        i += 1;
    }

    let _ = std::fs::create_dir_all(paths::logs_dir());
    let level = match level.as_str() {
        "debug" => tracing::Level::DEBUG,
        "warn" => tracing::Level::WARN,
        "error" => tracing::Level::ERROR,
        _ => tracing::Level::INFO,
    };
    tracing_subscriber::fmt()
        .with_max_level(level)
        .with_writer(|| std::io::stderr())
        .init();

    let engine = if fake_mode {
        fake::build_engine().await?
    } else {
        let mut options = EngineOptions::persistent();
        options.tenant_name = Some(tenant);
        let engine = Engine::open(options)
            .await
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        if let Ok(key) = std::env::var("OPENAI_API_KEY") {
            engine.set_api_key(Some(key))?;
        }
        engine
    };

    let shutdown = CancellationToken::new();
    if let Some(pid) = parent_pid {
        let token = shutdown.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(2)).await;
                if !process_alive(pid) {
                    token.cancel();
                    break;
                }
            }
        });
    }
    let signal_token = shutdown.clone();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            signal_token.cancel();
        }
    });

    server::run(socket, std::sync::Arc::new(engine), shutdown).await
}

fn process_alive(pid: u32) -> bool {
    // Signal 0 performs existence/permission checking without sending a signal.
    unsafe { libc::kill(pid as i32, 0) == 0 }
}
