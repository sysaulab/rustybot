//! Deterministic fake engine for UI development and protocol tests.

use anyhow::{Result, bail};
use rustybot_core::domain::{EdgeKind, MemoryEdge, MemoryKind, MemoryNode, Provenance, YearSpan};
use rustybot_core::embed::{Embedder, HashEmbedder};
use rustybot_core::engine::{Engine, EngineOptions};
use rustybot_core::ids::{NodeId, TenantId};
use rustybot_core::llm::{
    ChatMessage, FinishReason, LlmClient, LlmEventSink, LlmRequest, LlmResponse, LlmStreamEvent,
    ToolCall, Usage,
};
use rustybot_core::settings::{EmbedderKind, ResolvedPaths, Settings};
use rustybot_core::store::{MemStore, MemoryStore};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn usage() -> Usage {
    Usage {
        prompt_tokens: 1200,
        completion_tokens: 42,
        total_tokens: 1242,
        cached_tokens: 800,
    }
}

pub struct FakeStreamingLlm {
    turn: Mutex<usize>,
}

impl FakeStreamingLlm {
    pub fn new() -> Self {
        Self {
            turn: Mutex::new(0),
        }
    }
}

#[async_trait::async_trait]
impl LlmClient for FakeStreamingLlm {
    async fn complete(&self, _request: &LlmRequest) -> Result<LlmResponse> {
        bail!("fake engine only supports stream_complete")
    }

    async fn stream_complete(
        &self,
        _request: &LlmRequest,
        sink: &dyn LlmEventSink,
    ) -> Result<LlmResponse> {
        let turn = {
            let mut turn = self.turn.lock().unwrap_or_else(|error| error.into_inner());
            *turn += 1;
            *turn
        };
        if turn == 1 {
            sink.emit(LlmStreamEvent::ReasoningDelta {
                text: "Let me recall what I know.".to_string(),
            });
            sink.emit(LlmStreamEvent::ToolCallDelta {
                index: 0,
                id: Some("call_1".to_string()),
                name: Some("memory_recall".to_string()),
                arguments_delta: "{\"query\":\"Kyoto\"}".to_string(),
            });
            let call = ToolCall {
                id: "call_1".to_string(),
                name: "memory_recall".to_string(),
                arguments: serde_json::json!({"query": "Kyoto"}),
            };
            return Ok(LlmResponse {
                message: ChatMessage::Assistant {
                    content: None,
                    tool_calls: vec![call.clone()],
                },
                tool_calls: vec![call],
                finish_reason: FinishReason::ToolCalls,
                usage: Some(usage()),
            });
        }
        let text = "Here is what I remember about Kyoto.";
        for word in text.split_inclusive(' ') {
            sink.emit(LlmStreamEvent::ContentDelta {
                text: word.to_string(),
            });
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        sink.emit(LlmStreamEvent::Finished {
            finish_reason: FinishReason::Stop,
            usage: Some(usage()),
        });
        Ok(LlmResponse {
            message: ChatMessage::Assistant {
                content: Some(text.to_string()),
                tool_calls: Vec::new(),
            },
            tool_calls: Vec::new(),
            finish_reason: FinishReason::Stop,
            usage: Some(usage()),
        })
    }
}

pub fn seed_memory(
    store: &dyn MemoryStore,
    embedder: &dyn Embedder,
    tenant: TenantId,
) -> Result<()> {
    let now = 1_700_000_000_000i64;
    let lyon = MemoryNode::new(
        tenant,
        NodeId::fixed(1),
        MemoryKind::Episodic,
        Provenance::Conversation,
        "grew up in Lyon with my family",
        Some(1990),
        None,
        now,
    );
    let school = MemoryNode::new(
        tenant,
        NodeId::fixed(2),
        MemoryKind::Episodic,
        Provenance::Conversation,
        "attended school in Lyon",
        Some(1992),
        None,
        now,
    );
    let kyoto = MemoryNode::new(
        tenant,
        NodeId::fixed(3),
        MemoryKind::Episodic,
        Provenance::Reasoning,
        "moved to Kyoto for university",
        Some(2004),
        None,
        now,
    );
    let era = MemoryNode::new(
        tenant,
        NodeId::fixed(4),
        MemoryKind::EraSummary,
        Provenance::Compaction,
        "childhood in Lyon",
        None,
        Some(YearSpan::new(1985, 1995)),
        now,
    );
    for node in [&lyon, &school, &kyoto, &era] {
        let vector = embedder.embed_documents(&[node.content.clone()])?.remove(0);
        store.put_node(node, Some(&vector))?;
    }
    store.put_edge(&MemoryEdge::new(
        tenant,
        lyon.id,
        school.id,
        EdgeKind::Semantic,
        0.9,
        now,
    ))?;
    store.put_edge(&MemoryEdge::new(
        tenant,
        lyon.id,
        school.id,
        EdgeKind::NextInTimeline,
        0.9,
        now,
    ))?;
    store.put_edge(&MemoryEdge::new(
        tenant,
        school.id,
        kyoto.id,
        EdgeKind::NextInTimeline,
        0.9,
        now,
    ))?;
    store.put_edge(&MemoryEdge::new(
        tenant,
        era.id,
        lyon.id,
        EdgeKind::Summarizes,
        1.0,
        now,
    ))?;
    Ok(())
}

pub async fn build_engine() -> Result<Engine> {
    let store: Arc<dyn MemoryStore> = Arc::new(MemStore::new());
    let embedder: Arc<dyn Embedder> = Arc::new(HashEmbedder::new(384));
    let tenant = TenantId::from_name("fake");
    seed_memory(store.as_ref(), embedder.as_ref(), tenant)?;
    let settings = Settings {
        tokenizer: "char".to_string(),
        embedder: EmbedderKind::Hash,
        tenant_name: "fake".to_string(),
        onboarding_complete: true,
        context_window: 1_048_576,
        ..Default::default()
    };
    let llm: Arc<dyn LlmClient> = Arc::new(FakeStreamingLlm::new());
    let root = std::env::temp_dir().join(format!("rustybot-fake-{}", std::process::id()));
    let paths = ResolvedPaths {
        rustybot_dir: root.clone(),
        data_dir: root.join("data"),
        weights_dir: root.join("weights"),
        tokenizers_dir: root.join("tokenizers"),
        run_dir: root.join("run"),
        logs_dir: root.join("logs"),
        settings_path: root.join("settings.json"),
        socket_path: root.join("run").join("rustybot.sock"),
    };
    Engine::open(EngineOptions {
        tenant_name: Some("fake".to_string()),
        data_dir: None,
        paths: Some(paths),
        settings: Some(settings),
        store: Some(store),
        llm: Some(llm),
        embedder: Some(embedder),
        persist_settings: false,
    })
    .await
    .map_err(|error| anyhow::anyhow!(error.to_string()))
}
