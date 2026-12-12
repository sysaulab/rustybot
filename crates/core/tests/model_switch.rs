use rustybot_core::agent_events::NoopSink;
use rustybot_core::domain::{HotBuffer, Role, Turn};
use rustybot_core::embed::HashEmbedder;
use rustybot_core::engine::{ChatRequest, Engine, EngineOptions, TranscriptRequest};
use rustybot_core::llm::{
    ChatMessage, FinishReason, LlmClient, LlmRequest, LlmResponse, ModelMetadata,
};
use rustybot_core::memory;
use rustybot_core::settings::{EmbedderKind, ResolvedPaths, Settings, SettingsPatch};
use rustybot_core::store::{MemStore, MemoryStore};
use rustybot_core::tokenizer::{CharEstimator, TokenCounter};
use rustybot_core::transcript::TranscriptEntry;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::thread;
use tempfile::TempDir;
use tokio::sync::Notify;
use uuid::Uuid;

fn settings() -> Settings {
    Settings {
        model: "model-a".to_string(),
        tokenizer: "char".to_string(),
        embedder: EmbedderKind::Hash,
        context_window: 10_000,
        tenant_name: "test".to_string(),
        onboarding_complete: true,
        ..Default::default()
    }
}

fn paths(dir: &TempDir) -> ResolvedPaths {
    let root = dir.path();
    ResolvedPaths {
        rustybot_dir: root.to_path_buf(),
        data_dir: root.join("data"),
        weights_dir: root.join("weights"),
        tokenizers_dir: root.join("tokenizers"),
        run_dir: root.join("run"),
        logs_dir: root.join("logs"),
        settings_path: root.join("settings.json"),
        socket_path: root.join("run").join("rustybot.sock"),
    }
}

async fn engine_with_llm(dir: &TempDir, settings: Settings, llm: Arc<dyn LlmClient>) -> Engine {
    Engine::open(EngineOptions {
        tenant_name: Some("test".to_string()),
        data_dir: None,
        paths: Some(paths(dir)),
        settings: Some(settings),
        store: Some(Arc::new(MemStore::new())),
        llm: Some(llm),
        embedder: Some(Arc::new(HashEmbedder::new(64))),
        persist_settings: false,
    })
    .await
    .unwrap()
}

struct SilentLlm;

#[async_trait::async_trait]
impl LlmClient for SilentLlm {
    async fn complete(&self, _request: &LlmRequest) -> anyhow::Result<LlmResponse> {
        Ok(LlmResponse {
            message: ChatMessage::Assistant {
                content: Some("ok".to_string()),
                tool_calls: Vec::new(),
            },
            tool_calls: Vec::new(),
            finish_reason: FinishReason::Stop,
            usage: None,
        })
    }
}

#[tokio::test]
async fn model_only_patch_derives_context_and_resets_registry_tokenizer() {
    let dir = TempDir::new().unwrap();
    let mut settings = settings();
    settings.tokenizer = "qwen2.5".to_string();
    let engine = engine_with_llm(&dir, settings, Arc::new(SilentLlm)).await;

    let snapshot = engine
        .update_settings(SettingsPatch {
            model: Some("gemma3:4b".to_string()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(snapshot.settings.model, "gemma3:4b");
    assert_eq!(snapshot.settings.context_window, 131_072);
    assert_eq!(snapshot.settings.tokenizer, "auto");
    assert_eq!(snapshot.model_context_window, 131_072);
}

#[tokio::test]
async fn explicit_context_window_wins() {
    let dir = TempDir::new().unwrap();
    let mut settings = settings();
    settings.tokenizer = "qwen2.5".to_string();
    let engine = engine_with_llm(&dir, settings, Arc::new(SilentLlm)).await;
    let snapshot = engine
        .update_settings(SettingsPatch {
            model: Some("gemma3:4b".to_string()),
            context_window: Some(4096),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(snapshot.settings.context_window, 4096);
    assert_eq!(snapshot.settings.tokenizer, "auto");
}

#[tokio::test]
async fn clamps_max_tokens_on_model_switch() {
    let dir = TempDir::new().unwrap();
    let mut settings = settings();
    settings.max_tokens = 8192;
    let engine = engine_with_llm(&dir, settings, Arc::new(SilentLlm)).await;
    let snapshot = engine
        .update_settings(SettingsPatch {
            model: Some("gemma:2b".to_string()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(snapshot.settings.context_window, 8192);
    assert_eq!(snapshot.settings.max_tokens, 8192 - 1024);
}

#[tokio::test]
async fn non_registry_tokenizer_is_preserved() {
    let dir = TempDir::new().unwrap();
    let engine = engine_with_llm(&dir, settings(), Arc::new(SilentLlm)).await;
    let snapshot = engine
        .update_settings(SettingsPatch {
            model: Some("qwen2.5:7b".to_string()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(snapshot.settings.tokenizer, "char");
    assert_eq!(snapshot.settings.context_window, 131_072);
}

struct CatalogLlm;

#[async_trait::async_trait]
impl LlmClient for CatalogLlm {
    async fn complete(&self, _request: &LlmRequest) -> anyhow::Result<LlmResponse> {
        Ok(LlmResponse {
            message: ChatMessage::Assistant {
                content: Some("ok".to_string()),
                tool_calls: Vec::new(),
            },
            tool_calls: Vec::new(),
            finish_reason: FinishReason::Stop,
            usage: None,
        })
    }

    async fn list_models(&self) -> anyhow::Result<Vec<String>> {
        Ok(vec![
            "beam:cloud".to_string(),
            "deepseek-v4-pro:cloud".to_string(),
        ])
    }

    async fn list_model_metadata(&self) -> anyhow::Result<Vec<ModelMetadata>> {
        Ok(vec![ModelMetadata {
            id: "deepseek-v4-pro:cloud".to_string(),
            family: Some("deepseek".to_string()),
            context_length: Some(1_048_576),
            parameter_size: Some("1.65T".to_string()),
            quantization: Some("FP8".to_string()),
            capabilities: Some(vec![
                "completion".to_string(),
                "tools".to_string(),
                "thinking".to_string(),
            ]),
        }])
    }
}

#[tokio::test]
async fn models_probe_builds_the_catalog() {
    let dir = TempDir::new().unwrap();
    let mut settings = settings();
    settings.model = "beam:cloud".to_string();
    settings.context_window = 1_048_576;
    let engine = engine_with_llm(&dir, settings, Arc::new(CatalogLlm)).await;

    let response = engine.models(true).await;
    assert_eq!(response.catalog.len(), 2);
    assert!(response.catalog[0].is_current);
    assert_eq!(response.catalog[0].id, "beam:cloud");
    let deepseek = response
        .catalog
        .iter()
        .find(|info| info.id == "deepseek-v4-pro:cloud")
        .unwrap();
    assert_eq!(deepseek.context_window, 1_048_576);
    assert_eq!(deepseek.parameter_size.as_deref(), Some("1.65T"));
    assert!(deepseek.capabilities.tools);
    assert!(deepseek.capabilities.thinking);
    assert_eq!(
        deepseek.source,
        rustybot_core::model_catalog::ModelSource::Merged
    );

    let no_probe = engine.models(false).await;
    assert_eq!(no_probe.catalog.len(), 1);
    assert!(no_probe.catalog[0].is_current);
}

#[tokio::test]
async fn recounts_hot_buffer_tokens() {
    let store = MemStore::new();
    let tenant = rustybot_core::ids::TenantId::fixed(1);
    let session = rustybot_core::ids::SessionId::fixed(1);
    let mut buffer = HotBuffer::empty(tenant, session);
    buffer.turns = vec![Turn {
        id: Uuid::new_v4(),
        role: Role::User,
        content: "hello world".to_string(),
        token_count: 999,
        tool_name: None,
        created_at_ms: 0,
    }];
    buffer.token_count = 999;
    store
        .cas_hot_buffer(tenant, session, Some(0), &buffer)
        .unwrap();

    let counter = CharEstimator;
    let expected = counter.count("hello world");
    let recounted = memory::recount_hot_buffer(&store, tenant, session, &counter, 100)
        .unwrap()
        .unwrap();
    assert_eq!(recounted.turns[0].token_count, expected);
    assert_eq!(recounted.token_count, expected);
    assert_eq!(recounted.version, 1);

    let again = memory::recount_hot_buffer(&store, tenant, session, &counter, 200)
        .unwrap()
        .unwrap();
    assert_eq!(
        again.version, 1,
        "no version bump when counts already match"
    );
    assert_eq!(again.updated_at_ms, 100);
}

struct GatedLlm {
    started: Arc<Notify>,
    release: Arc<Notify>,
}

#[async_trait::async_trait]
impl LlmClient for GatedLlm {
    async fn complete(&self, _request: &LlmRequest) -> anyhow::Result<LlmResponse> {
        self.started.notify_one();
        self.release.notified().await;
        Ok(LlmResponse {
            message: ChatMessage::Assistant {
                content: Some("answer-a".to_string()),
                tool_calls: Vec::new(),
            },
            tool_calls: Vec::new(),
            finish_reason: FinishReason::Stop,
            usage: None,
        })
    }
}

fn mock_server(body: &'static str) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
    let addr = listener.local_addr().expect("local addr");
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let mut buffer = [0u8; 16384];
        let _ = stream.read(&mut buffer);
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream
            .write_all(response.as_bytes())
            .expect("write response");
    });
    (format!("http://{}/v1", addr), handle)
}

#[tokio::test]
async fn in_flight_turn_keeps_old_model_and_next_turn_uses_new_model() {
    let dir = TempDir::new().unwrap();
    let (base_url, mock) = mock_server(
        r#"{"choices":[{"message":{"role":"assistant","content":"answer-b"},"finish_reason":"stop"}]}"#,
    );
    let mut settings = settings();
    settings.base_url = base_url;
    settings.model = "model-a".to_string();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let gated = Arc::new(GatedLlm {
        started: started.clone(),
        release: release.clone(),
    });
    let engine = Arc::new(engine_with_llm(&dir, settings, gated).await);

    let chat_engine = Arc::clone(&engine);
    let first = tokio::spawn(async move {
        chat_engine
            .chat(
                ChatRequest {
                    message: "hi".to_string(),
                    ..Default::default()
                },
                &NoopSink,
            )
            .await
    });

    started.notified().await;
    let snapshot = engine
        .update_settings(SettingsPatch {
            model: Some("model-b".to_string()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(snapshot.settings.model, "model-b");

    release.notify_one();
    let summary_a = first.await.unwrap().unwrap();
    assert_eq!(summary_a.model, "model-a");

    let page = engine
        .transcript(TranscriptRequest {
            limit: Some(20),
            ..Default::default()
        })
        .unwrap();
    let assistant_models: Vec<Option<String>> = page
        .entries
        .iter()
        .filter_map(|stored| match &stored.entry {
            TranscriptEntry::Assistant { model, .. } => Some(model.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(assistant_models, vec![Some("model-a".to_string())]);

    let summary_b = engine
        .chat(
            ChatRequest {
                message: "again".to_string(),
                ..Default::default()
            },
            &NoopSink,
        )
        .await
        .unwrap();
    assert_eq!(summary_b.model, "model-b");
    assert_eq!(summary_b.final_answer.as_deref(), Some("answer-b"));

    let page = engine
        .transcript(TranscriptRequest {
            limit: Some(20),
            ..Default::default()
        })
        .unwrap();
    let models: Vec<Option<String>> = page
        .entries
        .iter()
        .filter_map(|stored| match &stored.entry {
            TranscriptEntry::Assistant { model, .. } => Some(model.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        models,
        vec![Some("model-a".to_string()), Some("model-b".to_string())]
    );

    mock.join().unwrap();
}
