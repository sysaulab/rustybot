use crate::protocol::{self, RequestEnvelope};
use rustybot_core::agent_events::AgentEvent;
use rustybot_core::assets::{AssetProgress, DownloadAssetsRequest};
use rustybot_core::engine::{
    ChatRequest, ConversationRequest, Engine, EngineError, ListErasRequest, MemoryNodeRequest,
    MemorySearchRequest, TranscriptRequest,
};
use rustybot_core::settings::SettingsPatch;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub async fn run(
    socket_path: PathBuf,
    engine: Arc<Engine>,
    shutdown: CancellationToken,
) -> anyhow::Result<()> {
    if let Some(parent) = socket_path.parent() {
        std::fs::create_dir_all(parent)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
    }
    if socket_path.as_os_str().len() > 100 {
        anyhow::bail!(
            "socket path is too long for a Unix socket: {}",
            socket_path.display()
        );
    }
    if socket_path.exists() {
        match UnixStream::connect(&socket_path).await {
            Ok(_) => anyhow::bail!(
                "another rustybot-service is already listening at {}",
                socket_path.display()
            ),
            Err(_) => {
                let _ = std::fs::remove_file(&socket_path);
            }
        }
    }
    let listener = UnixListener::bind(&socket_path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600));
    }
    let pid_path = socket_path.with_file_name("rustybot.pid");
    let _ = std::fs::write(&pid_path, std::process::id().to_string());

    loop {
        tokio::select! {
            _ = shutdown.cancelled() => break,
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, _)) => {
                        let engine = engine.clone();
                        let shutdown = shutdown.clone();
                        tokio::spawn(async move {
                            if let Err(error) = handle_connection(stream, engine, shutdown).await {
                                tracing::debug!(%error, "connection ended");
                            }
                        });
                    }
                    Err(error) => tracing::warn!(%error, "accept failed"),
                }
            }
        }
    }

    let _ = std::fs::remove_file(&socket_path);
    let _ = std::fs::remove_file(&pid_path);
    engine.flush().ok();
    Ok(())
}

async fn handle_connection(
    stream: UnixStream,
    engine: Arc<Engine>,
    shutdown: CancellationToken,
) -> anyhow::Result<()> {
    let (read_half, write_half) = stream.into_split();
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let writer = tokio::spawn(async move {
        let mut write_half = write_half;
        while let Some(line) = rx.recv().await {
            if write_half.write_all(line.as_bytes()).await.is_err() {
                break;
            }
            if write_half.write_all(b"\n").await.is_err() {
                break;
            }
        }
    });

    let active: Arc<Mutex<HashSet<Uuid>>> = Arc::new(Mutex::new(HashSet::new()));
    let mut lines = BufReader::new(read_half).lines();

    loop {
        tokio::select! {
            _ = shutdown.cancelled() => break,
            line = lines.next_line() => {
                let line = match line {
                    Ok(Some(line)) => line,
                    Ok(None) => break,
                    Err(_) => break,
                };
                if line.trim().is_empty() {
                    continue;
                }
                let envelope: RequestEnvelope = match serde_json::from_str(&line) {
                    Ok(envelope) => envelope,
                    Err(error) => {
                        let _ = tx.send(protocol::error(
                            "unknown",
                            "bad_request",
                            &error.to_string(),
                            false,
                        ));
                        continue;
                    }
                };
                match envelope.method.as_str() {
                    "chat" => {
                        let engine = engine.clone();
                        let tx = tx.clone();
                        let active = active.clone();
                        tokio::spawn(async move {
                            handle_chat(engine, envelope, tx, active).await;
                        });
                    }
                    "download_assets" => {
                        let engine = engine.clone();
                        let tx = tx.clone();
                        tokio::spawn(async move {
                            handle_download(engine, envelope, tx).await;
                        });
                    }
                    _ => {
                        let response = match handle_unary(
                            &engine,
                            &envelope.method,
                            envelope.params,
                            &shutdown,
                        )
                        .await
                        {
                            Ok(result) => protocol::ok(&envelope.id, result),
                            Err(error) => protocol::error(
                                &envelope.id,
                                error.code(),
                                &error.to_string(),
                                error.retryable(),
                            ),
                        };
                        let _ = tx.send(response);
                    }
                }
            }
        }
    }

    for turn_id in active
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .drain()
    {
        engine.cancel(turn_id);
    }
    drop(tx);
    let _ = writer.await;
    Ok(())
}

async fn handle_chat(
    engine: Arc<Engine>,
    envelope: RequestEnvelope,
    tx: mpsc::UnboundedSender<String>,
    active: Arc<Mutex<HashSet<Uuid>>>,
) {
    let mut request: ChatRequest = match serde_json::from_value(envelope.params) {
        Ok(request) => request,
        Err(error) => {
            let _ = tx.send(protocol::error(
                &envelope.id,
                "invalid_params",
                &error.to_string(),
                false,
            ));
            return;
        }
    };
    let turn_id = request.turn_id.unwrap_or_else(Uuid::now_v7);
    request.turn_id = Some(turn_id);
    active
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert(turn_id);

    let id = envelope.id.clone();
    let tx_sink = tx.clone();
    let id_sink = id.clone();
    let sink = move |event: AgentEvent| {
        let data = serde_json::to_value(&event).unwrap_or(Value::Null);
        let _ = tx_sink.send(protocol::event(&id_sink, "agent_event", data));
    };

    let result = engine.chat(request, &sink).await;
    active
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .remove(&turn_id);
    match result {
        Ok(summary) => {
            let name = if summary.cancelled {
                "cancelled"
            } else {
                "finished"
            };
            let data = serde_json::to_value(&summary).unwrap_or(Value::Null);
            let _ = tx.send(protocol::event(&id, name, data));
        }
        Err(error) => {
            let _ = tx.send(protocol::error(
                &id,
                error.code(),
                &error.to_string(),
                error.retryable(),
            ));
        }
    }
}

async fn handle_download(
    engine: Arc<Engine>,
    envelope: RequestEnvelope,
    tx: mpsc::UnboundedSender<String>,
) {
    let request: DownloadAssetsRequest = match serde_json::from_value(envelope.params) {
        Ok(request) => request,
        Err(error) => {
            let _ = tx.send(protocol::error(
                &envelope.id,
                "invalid_params",
                &error.to_string(),
                false,
            ));
            return;
        }
    };
    let id = envelope.id.clone();
    let tx_progress = tx.clone();
    let id_progress = id.clone();
    let progress = move |progress: AssetProgress| {
        let data = serde_json::to_value(&progress).unwrap_or(Value::Null);
        let _ = tx_progress.send(protocol::event(&id_progress, "asset_progress", data));
    };
    match engine.download_assets(request, &progress).await {
        Ok(status) => {
            let data = serde_json::to_value(&status).unwrap_or(Value::Null);
            let _ = tx.send(protocol::event(&id, "finished", data));
        }
        Err(error) => {
            let _ = tx.send(protocol::error(
                &id,
                error.code(),
                &error.to_string(),
                error.retryable(),
            ));
        }
    }
}

async fn handle_unary(
    engine: &Arc<Engine>,
    method: &str,
    params: Value,
    shutdown: &CancellationToken,
) -> Result<Value, EngineError> {
    match method {
        "ping" => {
            let snapshot = engine.settings_snapshot();
            Ok(json!({
                "pong": true,
                "protocol": protocol::PROTOCOL_VERSION,
                "version": env!("CARGO_PKG_VERSION"),
                "pid": std::process::id(),
                "uptime_ms": engine.started_at().elapsed().as_millis() as u64,
                "engine": {
                    "tenant": engine.tenant().to_string(),
                    "tenant_name": engine.tenant_name(),
                    "session_id": engine.session_id().to_string(),
                    "model": snapshot.settings.model,
                    "context_window": snapshot.model_context_window,
                    "tokenizer_name": snapshot.tokenizer_name,
                    "embedder": snapshot.settings.embedder,
                    "api_key_set": snapshot.api_key_set,
                    "degraded": snapshot.degraded,
                }
            }))
        }
        "transcript" => {
            let request: TranscriptRequest = from_params(params)?;
            Ok(to_value(engine.transcript(request)?)?)
        }
        "conversation" => {
            let request: ConversationRequest = from_params(params)?;
            Ok(to_value(engine.conversation(request)?)?)
        }
        "new_session" => Ok(to_value(engine.new_session()?)?),
        "clear_session" => Ok(to_value(engine.clear_session()?)?),
        "memory_search" => {
            let request: MemorySearchRequest = from_params(params)?;
            Ok(to_value(engine.memory_search(request)?)?)
        }
        "memory_node" => {
            let request: MemoryNodeRequest = from_params(params)?;
            Ok(to_value(engine.memory_node(request)?)?)
        }
        "list_eras" => {
            let request: ListErasRequest = from_params(params)?;
            Ok(to_value(engine.list_eras(request)?)?)
        }
        "scratchpad" => Ok(to_value(engine.scratchpad()?)?),
        "stats" => Ok(to_value(engine.stats()?)?),
        "settings" => Ok(to_value(engine.settings_snapshot())?),
        "update_settings" => {
            let patch: SettingsPatch = from_params(params)?;
            Ok(to_value(engine.update_settings(patch).await?)?)
        }
        "models" => {
            let probe = params
                .get("probe")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            Ok(to_value(engine.models(probe).await)?)
        }
        "assets_status" => Ok(to_value(engine.assets_status())?),
        "cancel" => {
            let turn_id = params
                .get("turn_id")
                .and_then(Value::as_str)
                .and_then(|value| Uuid::parse_str(value).ok())
                .ok_or_else(|| EngineError::Invalid("turn_id is required".to_string()))?;
            Ok(json!({
                "cancelled": engine.cancel(turn_id),
                "turn_id": turn_id.to_string()
            }))
        }
        "shutdown" => {
            engine.flush().ok();
            shutdown.cancel();
            Ok(json!({"ok": true}))
        }
        "set_api_key" => {
            let key = params
                .get("api_key")
                .and_then(Value::as_str)
                .map(str::to_string);
            engine.set_api_key(key)?;
            Ok(json!({"ok": true}))
        }
        other => Err(EngineError::UnknownMethod(other.to_string())),
    }
}

fn from_params<T: serde::de::DeserializeOwned>(params: Value) -> Result<T, EngineError> {
    serde_json::from_value(params).map_err(|error| EngineError::Invalid(error.to_string()))
}

fn to_value<T: serde::Serialize>(value: T) -> Result<Value, EngineError> {
    serde_json::to_value(value).map_err(|error| EngineError::Internal(error.to_string()))
}
