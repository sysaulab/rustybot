use rustybot_core::agent::{AgentConfig, run_agent};
use rustybot_core::agent_events::NoopSink;
use rustybot_core::embed::HashEmbedder;
use rustybot_core::engine::{ChatRequest, Engine, EngineError, EngineOptions};
use rustybot_core::fake_llm::{ScriptedLlm, ScriptedStep};
use rustybot_core::ids::{SessionId, TenantId};
use rustybot_core::llm::{ChatMessage, LlmClient};
use rustybot_core::settings::{EmbedderKind, ResolvedPaths, Settings, SettingsPatch};
use rustybot_core::store::MemStore;
use rustybot_core::tokenizer::CharEstimator;
use std::sync::Arc;
use tempfile::TempDir;

fn settings() -> Settings {
    Settings {
        model: "model-a".to_string(),
        tokenizer: "char".to_string(),
        embedder: EmbedderKind::Hash,
        context_window: 10_000,
        tenant_name: "test".to_string(),
        onboarding_complete: true,
        bot_name: "Ada".to_string(),
        system_prompt: "You are {bot_name}, a biographer.".to_string(),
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

async fn open_engine(dir: &TempDir, settings: Settings, llm: Arc<dyn LlmClient>) -> Engine {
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

#[tokio::test]
async fn custom_system_prompt_reaches_the_agent() {
    let store = MemStore::new();
    let embedder = HashEmbedder::new(64);
    let counter = CharEstimator;
    let llm = ScriptedLlm::new(vec![ScriptedStep::final_answer("ok")]);
    let cfg = AgentConfig {
        system_prompt: "You are Ada, a biographer.".to_string(),
        hot_max_tokens: usize::MAX,
        hot_keep_tokens: usize::MAX,
        ..Default::default()
    };

    run_agent(
        &store,
        &embedder,
        &counter,
        &llm,
        TenantId::fixed(1),
        SessionId::fixed(1),
        "hello",
        &cfg,
    )
    .await
    .unwrap();

    let requests = llm.requests();
    assert!(matches!(
        &requests[0].messages[0],
        ChatMessage::System { content } if content == "You are Ada, a biographer."
    ));
}

#[tokio::test]
async fn engine_renders_bot_name_into_the_system_prompt() {
    let dir = TempDir::new().unwrap();
    let scripted = Arc::new(ScriptedLlm::new(vec![ScriptedStep::final_answer("Hello!")]));
    let llm: Arc<dyn LlmClient> = scripted.clone();
    let engine = open_engine(&dir, settings(), llm).await;

    engine
        .chat(
            ChatRequest {
                message: "hi".to_string(),
                ..Default::default()
            },
            &NoopSink,
        )
        .await
        .unwrap();

    let requests = scripted.requests();
    assert!(matches!(
        &requests[0].messages[0],
        ChatMessage::System { content } if content == "You are Ada, a biographer."
    ));
}

#[tokio::test]
async fn overlong_prompt_is_rejected_before_commit() {
    let dir = TempDir::new().unwrap();
    let llm: Arc<dyn LlmClient> = Arc::new(ScriptedLlm::new(vec![]));
    let engine = open_engine(&dir, settings(), llm).await;
    let too_long = "x".repeat(rustybot_core::prompt::MAX_SYSTEM_PROMPT_CHARS + 1);

    let result = engine
        .update_settings(SettingsPatch {
            system_prompt: Some(too_long),
            ..Default::default()
        })
        .await;
    assert!(matches!(result, Err(EngineError::Invalid(_))));
    assert_eq!(engine.settings_snapshot().settings.bot_name, "Ada");
}

#[tokio::test]
async fn blank_identity_fields_fall_back_to_defaults() {
    let dir = TempDir::new().unwrap();
    let llm: Arc<dyn LlmClient> = Arc::new(ScriptedLlm::new(vec![]));
    let engine = open_engine(&dir, settings(), llm).await;

    let snapshot = engine
        .update_settings(SettingsPatch {
            bot_name: Some("   ".to_string()),
            system_prompt: Some("\n\t".to_string()),
            ..Default::default()
        })
        .await
        .unwrap();

    assert_eq!(
        snapshot.settings.bot_name,
        rustybot_core::prompt::DEFAULT_BOT_NAME
    );
    assert_eq!(
        snapshot.settings.system_prompt,
        rustybot_core::prompt::DEFAULT_SYSTEM_PROMPT
    );
    assert_eq!(
        snapshot.default_system_prompt,
        rustybot_core::prompt::DEFAULT_SYSTEM_PROMPT
    );
    assert_eq!(
        snapshot.max_system_prompt_chars,
        rustybot_core::prompt::MAX_SYSTEM_PROMPT_CHARS
    );
}
