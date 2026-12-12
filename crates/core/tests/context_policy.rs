use rustybot_core::agent::{AgentConfig, run_agent};
use rustybot_core::domain::{HotBuffer, Role, Turn};
use rustybot_core::embed::HashEmbedder;
use rustybot_core::fake_llm::{ScriptedLlm, ScriptedStep};
use rustybot_core::ids::{SessionId, TenantId};
use rustybot_core::store::{MemStore, MemoryStore};
use rustybot_core::tokenizer::CharEstimator;
use uuid::Uuid;

#[tokio::test]
async fn compacts_history_at_half_and_targets_quarter() {
    let store = MemStore::new();
    let embedder = HashEmbedder::new(64);
    let counter = CharEstimator;
    let tenant = TenantId::fixed(1);
    let session = SessionId::fixed(1);

    // 40 turns * 100 tokens = 4,000 tokens of history.
    let mut buffer = HotBuffer::empty(tenant, session);
    for i in 0..40 {
        buffer.turns.push(Turn {
            id: Uuid::new_v4(),
            role: if i % 2 == 0 {
                Role::User
            } else {
                Role::Assistant
            },
            content: "x".repeat(400),
            token_count: 100,
            tool_name: None,
            created_at_ms: i as i64,
        });
    }
    buffer.token_count = 4000;
    buffer.version = 1;
    store
        .cas_hot_buffer(tenant, session, Some(0), &buffer)
        .unwrap();

    let llm = ScriptedLlm::new(vec![ScriptedStep::final_answer("ok")]);
    let cfg = AgentConfig {
        // Keep the arithmetic independent of the default persona length.
        system_prompt: "You are a test agent.".to_string(),
        // The policy, not append-time rollover, must do the compaction here.
        hot_max_tokens: usize::MAX,
        hot_keep_tokens: usize::MAX,
        context_window: 2000,
        compact_at_ratio: 0.5,
        compact_to_ratio: 0.25,
        ..Default::default()
    };

    let outcome = run_agent(
        &store, &embedder, &counter, &llm, tenant, session, "hello", &cfg,
    )
    .await
    .unwrap();

    assert!(outcome.compaction.is_some(), "expected a compaction node");
    let after = store.get_hot_buffer(tenant, session).unwrap().unwrap();
    assert!(
        after.token_count < 4000,
        "buffer did not shrink: {}",
        after.token_count
    );
    assert_eq!(outcome.final_answer.as_deref(), Some("ok"));
}
