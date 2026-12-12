use rustybot_core::agent_events::NoopSink;
use rustybot_core::embed::{Embedder, HashEmbedder};
use rustybot_core::engine::{
    ChatRequest, Engine, EngineOptions, MemorySearchRequest, TranscriptRequest,
};
use rustybot_core::fake_llm::{ScriptedLlm, ScriptedStep};
use rustybot_core::llm::LlmClient;
use rustybot_core::settings::{EmbedderKind, ResolvedPaths, Settings, SettingsPatch};
use rustybot_core::store::MemStore;
use rustybot_core::transcript::TranscriptEntry;
use std::sync::Arc;
use tempfile::TempDir;

fn settings() -> Settings {
    Settings {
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

#[tokio::test]
async fn engine_chats_records_and_inspects() {
    let dir = TempDir::new().unwrap();
    let llm: Arc<dyn LlmClient> =
        Arc::new(ScriptedLlm::new(vec![ScriptedStep::final_answer("Hello!")]));
    let embedder: Arc<dyn Embedder> = Arc::new(HashEmbedder::new(64));
    let engine = Engine::open(EngineOptions {
        tenant_name: Some("test".to_string()),
        data_dir: None,
        paths: Some(paths(&dir)),
        settings: Some(settings()),
        store: Some(Arc::new(MemStore::new())),
        llm: Some(llm),
        embedder: Some(embedder),
        persist_settings: false,
    })
    .await
    .unwrap();

    let summary = engine
        .chat(
            ChatRequest {
                message: "hi".to_string(),
                ..Default::default()
            },
            &NoopSink,
        )
        .await
        .unwrap();
    assert_eq!(summary.final_answer.as_deref(), Some("Hello!"));

    let page = engine
        .transcript(TranscriptRequest {
            limit: Some(20),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(page.entries.len(), 2);
    assert!(matches!(
        &page.entries[0].entry,
        TranscriptEntry::User { .. }
    ));
    assert!(matches!(
        &page.entries[1].entry,
        TranscriptEntry::Assistant { .. }
    ));

    let pad = engine.scratchpad().unwrap();
    assert_eq!(pad.budget_tokens, 1000);

    let stats = engine.stats().unwrap();
    assert_eq!(stats.nodes, 1, "post-turn conversation commit");
    assert_eq!(stats.transcript_entries, 2);

    let search = engine
        .memory_search(MemorySearchRequest::default())
        .unwrap();
    assert_eq!(search.results.len(), 1);

    let previous = engine.session_id();
    let info = engine.new_session().unwrap();
    assert_ne!(info.session_id, previous);
    assert_eq!(engine.session_id(), info.session_id);
    let page = engine.transcript(TranscriptRequest::default()).unwrap();
    assert!(page.entries.is_empty());
    engine.clear_session().unwrap();

    let snapshot = engine
        .update_settings(SettingsPatch {
            show_reasoning: Some(false),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(!snapshot.settings.show_reasoning);

    let error = engine
        .update_settings(SettingsPatch {
            tenant_name: Some("other".to_string()),
            ..Default::default()
        })
        .await;
    assert!(error.is_err());
}
