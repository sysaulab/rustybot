use rustybot_core::agent_events::NoopSink;
use rustybot_core::embed::HashEmbedder;
use rustybot_core::engine::{ConversationRequest, Engine, EngineOptions};
use rustybot_core::fake_llm::ScriptedLlm;
use rustybot_core::ids::{SessionId, TenantId};
use rustybot_core::llm::LlmClient;
use rustybot_core::settings::{EmbedderKind, ResolvedPaths, Settings};
use rustybot_core::store::{MemStore, MemoryStore};
use rustybot_core::transcript::TranscriptEntry;
use std::sync::Arc;
use tempfile::TempDir;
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

fn user(content: &str, created_at_ms: i64) -> TranscriptEntry {
    TranscriptEntry::User {
        id: Uuid::new_v4(),
        content: content.to_string(),
        token_count: 1,
        created_at_ms,
    }
}

fn assistant(content: &str, created_at_ms: i64) -> TranscriptEntry {
    TranscriptEntry::Assistant {
        id: Uuid::new_v4(),
        content: content.to_string(),
        reasoning: None,
        token_count: 1,
        finish_reason: None,
        model: None,
        cancelled: false,
        usage: None,
        created_at_ms,
    }
}

#[tokio::test]
async fn merges_sessions_and_pages_with_a_cursor() {
    let dir = TempDir::new().unwrap();
    let store = Arc::new(MemStore::new());
    let llm: Arc<dyn LlmClient> = Arc::new(ScriptedLlm::new(vec![]));
    let engine = Engine::open(EngineOptions {
        tenant_name: Some("test".to_string()),
        data_dir: None,
        paths: Some(paths(&dir)),
        settings: Some(settings()),
        store: Some(store.clone()),
        llm: Some(llm),
        embedder: Some(Arc::new(HashEmbedder::new(64))),
        persist_settings: false,
    })
    .await
    .unwrap();

    let tenant = TenantId::from_name("test");
    let a = SessionId::fixed(1);
    let b = SessionId::fixed(2);
    store.append_transcript(tenant, a, &user("a1", 10)).unwrap();
    store
        .append_transcript(tenant, a, &assistant("a1-reply", 11))
        .unwrap();
    store.append_transcript(tenant, b, &user("b1", 20)).unwrap();
    store
        .append_transcript(tenant, b, &assistant("b1-reply", 21))
        .unwrap();
    store.append_transcript(tenant, a, &user("a2", 30)).unwrap();
    store
        .append_transcript(tenant, a, &assistant("a2-reply", 31))
        .unwrap();

    let page = engine
        .conversation(ConversationRequest {
            limit: Some(4),
            before: None,
        })
        .unwrap();
    let times: Vec<i64> = page
        .entries
        .iter()
        .map(|entry| entry.entry.created_at_ms())
        .collect();
    assert_eq!(times, vec![20, 21, 30, 31]);
    assert!(page.has_more);
    let oldest = page.oldest.expect("oldest cursor");

    let older = engine
        .conversation(ConversationRequest {
            limit: Some(4),
            before: Some(oldest),
        })
        .unwrap();
    let older_times: Vec<i64> = older
        .entries
        .iter()
        .map(|entry| entry.entry.created_at_ms())
        .collect();
    assert_eq!(older_times, vec![10, 11]);
    assert!(!older.has_more);
    assert!(older.entries.iter().all(|entry| entry.session_id == a));
}

#[tokio::test]
async fn conversation_is_available_without_a_chat_turn() {
    let dir = TempDir::new().unwrap();
    let store = Arc::new(MemStore::new());
    let llm: Arc<dyn LlmClient> = Arc::new(ScriptedLlm::new(vec![]));
    let engine = Engine::open(EngineOptions {
        tenant_name: Some("test".to_string()),
        data_dir: None,
        paths: Some(paths(&dir)),
        settings: Some(settings()),
        store: Some(store),
        llm: Some(llm),
        embedder: Some(Arc::new(HashEmbedder::new(64))),
        persist_settings: false,
    })
    .await
    .unwrap();

    let page = engine.conversation(ConversationRequest::default()).unwrap();
    assert!(page.entries.is_empty());
    assert!(!page.has_more);
    assert!(page.oldest.is_none());

    // The engine still chats into its active session through the normal path.
    engine
        .chat(
            rustybot_core::engine::ChatRequest {
                message: "hello".to_string(),
                ..Default::default()
            },
            &NoopSink,
        )
        .await
        .unwrap();
    let page = engine.conversation(ConversationRequest::default()).unwrap();
    assert!(!page.entries.is_empty());
}
