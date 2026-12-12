use rustybot_core::agent::{AgentConfig, run_agent_streaming};
use rustybot_core::agent_events::{AgentEvent, EventSink, TurnOptions};
use rustybot_core::embed::HashEmbedder;
use rustybot_core::ids::{SessionId, TenantId};
use rustybot_core::llm::{
    ChatMessage, FinishReason, LlmClient, LlmEventSink, LlmRequest, LlmResponse, LlmStreamEvent,
    ToolCall, Usage,
};
use rustybot_core::store::MemStore;
use rustybot_core::tokenizer::CharEstimator;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn usage() -> Usage {
    Usage {
        prompt_tokens: 10,
        completion_tokens: 2,
        total_tokens: 12,
        cached_tokens: 4,
    }
}

fn tool_call_response(query: &str) -> LlmResponse {
    let call = ToolCall {
        id: "c1".to_string(),
        name: "memory_recall".to_string(),
        arguments: serde_json::json!({"query": query}),
    };
    LlmResponse {
        message: ChatMessage::Assistant {
            content: None,
            tool_calls: vec![call.clone()],
        },
        tool_calls: vec![call],
        finish_reason: FinishReason::ToolCalls,
        usage: Some(usage()),
    }
}

struct StreamingFake {
    calls: Mutex<usize>,
}

#[async_trait::async_trait]
impl LlmClient for StreamingFake {
    async fn complete(&self, _request: &LlmRequest) -> anyhow::Result<LlmResponse> {
        anyhow::bail!("streaming fake only supports stream_complete")
    }

    async fn stream_complete(
        &self,
        _request: &LlmRequest,
        sink: &dyn LlmEventSink,
    ) -> anyhow::Result<LlmResponse> {
        let call = {
            let mut calls = self.calls.lock().unwrap();
            *calls += 1;
            *calls
        };
        if call == 1 {
            sink.emit(LlmStreamEvent::ReasoningDelta {
                text: "looking up".to_string(),
            });
            sink.emit(LlmStreamEvent::ToolCallDelta {
                index: 0,
                id: Some("c1".to_string()),
                name: Some("memory_recall".to_string()),
                arguments_delta: "{\"query\":\"hello\"}".to_string(),
            });
            Ok(tool_call_response("hello"))
        } else {
            sink.emit(LlmStreamEvent::ContentDelta {
                text: "Hel".to_string(),
            });
            sink.emit(LlmStreamEvent::ContentDelta {
                text: "lo".to_string(),
            });
            sink.emit(LlmStreamEvent::Finished {
                finish_reason: FinishReason::Stop,
                usage: Some(usage()),
            });
            Ok(LlmResponse {
                message: ChatMessage::Assistant {
                    content: Some("Hello".to_string()),
                    tool_calls: Vec::new(),
                },
                tool_calls: Vec::new(),
                finish_reason: FinishReason::Stop,
                usage: Some(usage()),
            })
        }
    }
}

struct SlowFake;

#[async_trait::async_trait]
impl LlmClient for SlowFake {
    async fn complete(&self, _request: &LlmRequest) -> anyhow::Result<LlmResponse> {
        anyhow::bail!("slow fake only supports stream_complete")
    }

    async fn stream_complete(
        &self,
        _request: &LlmRequest,
        sink: &dyn LlmEventSink,
    ) -> anyhow::Result<LlmResponse> {
        sink.emit(LlmStreamEvent::ContentDelta {
            text: "partial".to_string(),
        });
        tokio::time::sleep(Duration::from_secs(60)).await;
        anyhow::bail!("should have been cancelled")
    }
}

#[tokio::test]
async fn streaming_emits_tool_and_text_events() {
    let store = MemStore::new();
    let embedder = HashEmbedder::new(64);
    let counter = CharEstimator;
    let tenant = TenantId::fixed(1);
    let session = SessionId::fixed(1);
    let events = Arc::new(Mutex::new(Vec::<AgentEvent>::new()));
    let sink_events = events.clone();
    let sink = move |event: AgentEvent| {
        sink_events.lock().unwrap().push(event);
    };

    let fake = StreamingFake {
        calls: Mutex::new(0),
    };
    let cfg = AgentConfig {
        hot_max_tokens: usize::MAX,
        hot_keep_tokens: usize::MAX,
        context_window: 1_000_000,
        model: "fake".to_string(),
        ..Default::default()
    };
    let outcome = run_agent_streaming(
        &store,
        &embedder,
        &counter,
        &fake,
        tenant,
        session,
        "hello",
        &cfg,
        TurnOptions::new(),
        &sink,
    )
    .await
    .unwrap();

    assert_eq!(outcome.final_answer.as_deref(), Some("Hello"));
    assert_eq!(outcome.iterations, 2);
    assert_eq!(outcome.tool_calls, 1);
    assert!(!outcome.cancelled);

    let events = events.lock().unwrap();
    let types: Vec<&str> = events
        .iter()
        .map(|event| match event {
            AgentEvent::Started { .. } => "started",
            AgentEvent::IterationStarted { .. } => "iteration",
            AgentEvent::AssistantDelta { .. } => "assistant_delta",
            AgentEvent::ReasoningDelta { .. } => "reasoning_delta",
            AgentEvent::AssistantMessage { .. } => "assistant_message",
            AgentEvent::ToolCallStarted { .. } => "tool_started",
            AgentEvent::ToolCallFinished { .. } => "tool_finished",
            AgentEvent::ScratchpadChanged { .. } => "scratchpad",
            AgentEvent::MemoryCommitted { .. } => "memory_committed",
            AgentEvent::Compaction { .. } => "compaction",
            AgentEvent::Usage { .. } => "usage",
            AgentEvent::Finished { .. } => "finished",
            AgentEvent::Cancelled { .. } => "cancelled",
            AgentEvent::Error { .. } => "error",
        })
        .collect();
    assert_eq!(types.first(), Some(&"started"));
    assert!(types.contains(&"reasoning_delta"));
    assert!(types.contains(&"tool_started"));
    assert!(types.contains(&"tool_finished"));
    assert!(types.contains(&"assistant_delta"));
    assert!(types.contains(&"usage"));
    assert!(types.contains(&"memory_committed"));
    assert_eq!(types.last(), Some(&"finished"));
}

#[tokio::test]
async fn cancellation_keeps_partial_text() {
    let store = MemStore::new();
    let embedder = HashEmbedder::new(64);
    let counter = CharEstimator;
    let tenant = TenantId::fixed(1);
    let session = SessionId::fixed(1);
    let events = Arc::new(Mutex::new(Vec::<AgentEvent>::new()));
    let sink_events = events.clone();
    let sink = move |event: AgentEvent| {
        sink_events.lock().unwrap().push(event);
    };

    let options = TurnOptions::new();
    let cancel = options.cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        cancel.cancel();
    });

    let cfg = AgentConfig {
        hot_max_tokens: usize::MAX,
        hot_keep_tokens: usize::MAX,
        context_window: 1_000_000,
        ..Default::default()
    };
    let outcome = run_agent_streaming(
        &store, &embedder, &counter, &SlowFake, tenant, session, "hello", &cfg, options, &sink,
    )
    .await
    .unwrap();

    assert!(outcome.cancelled);
    assert_eq!(outcome.final_answer.as_deref(), Some("partial"));
    let events = events.lock().unwrap();
    assert!(
        events
            .iter()
            .any(|event| matches!(event, AgentEvent::Cancelled { .. }))
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, AgentEvent::Finished { .. }))
    );
}
