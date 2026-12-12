//! Wire-safe events emitted by the agent for the service/UI.
//!
//! These are deliberately independent of the provider stream types: the agent
//! translates LLM deltas and tool activity into a stable event vocabulary.

use crate::domain::{MemoryKind, MemoryNode, Provenance, YearSpan};
use crate::ids::{NodeId, SessionId};
use crate::llm::{FinishReason, Usage};
use crate::salience::effective_salience;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NodeView {
    pub id: NodeId,
    pub kind: MemoryKind,
    pub provenance: Provenance,
    pub content: String,
    pub event_year: Option<i32>,
    pub span: Option<YearSpan>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub salience_anchor: f32,
    pub effective_salience: f32,
    pub access_count: u32,
    pub source_turn_ids: Vec<Uuid>,
}

impl NodeView {
    pub fn from_node(node: &MemoryNode, now_ms: i64) -> Self {
        Self {
            id: node.id,
            kind: node.kind,
            provenance: node.provenance,
            content: node.content.clone(),
            event_year: node.event_year,
            span: node.span,
            created_at_ms: node.created_at_ms,
            updated_at_ms: node.updated_at_ms,
            salience_anchor: node.salience_anchor,
            effective_salience: effective_salience(node, now_ms),
            access_count: node.access_count,
            source_turn_ids: node.source_turn_ids.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct ContextUsage {
    pub estimated_prompt_tokens: usize,
    pub context_window: usize,
    pub compact_at_tokens: usize,
    pub compact_to_tokens: usize,
    pub history_tokens: usize,
    pub fixed_tokens: usize,
    pub percent: f32,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompactionReason {
    ContextPolicy,
    AppendRollover,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RunSummary {
    pub turn_id: Uuid,
    pub session_id: SessionId,
    pub user_turn_id: Uuid,
    pub assistant_turn_id: Option<Uuid>,
    pub iterations: usize,
    pub tool_calls: usize,
    pub reasoning_commits: usize,
    pub conversation_commits: usize,
    pub promotions: usize,
    #[serde(default)]
    pub memory_modifications: usize,
    pub recall_calls: usize,
    pub expand_calls: usize,
    pub scratchpad_edits: usize,
    pub overflow_errors: usize,
    pub conflicts: usize,
    pub rolled_off: usize,
    pub final_answer: Option<String>,
    pub finish_reason: Option<FinishReason>,
    pub cancelled: bool,
    pub compaction: Option<NodeView>,
    pub last_usage: Option<Usage>,
    pub context: ContextUsage,
    pub duration_ms: u64,
    pub model: String,
    pub counter_name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentEvent {
    Started {
        turn_id: Uuid,
        session_id: SessionId,
        user_turn_id: Uuid,
    },
    IterationStarted {
        turn_id: Uuid,
        iteration: usize,
    },
    AssistantDelta {
        turn_id: Uuid,
        text: String,
    },
    ReasoningDelta {
        turn_id: Uuid,
        text: String,
    },
    AssistantMessage {
        turn_id: Uuid,
        content: String,
        finish_reason: FinishReason,
    },
    ToolCallStarted {
        turn_id: Uuid,
        call_id: String,
        name: String,
        arguments: serde_json::Value,
        iteration: usize,
    },
    ToolCallFinished {
        turn_id: Uuid,
        call_id: String,
        name: String,
        ok: bool,
        duration_ms: u64,
        result: serde_json::Value,
        result_truncated: bool,
    },
    ScratchpadChanged {
        turn_id: Uuid,
        version: u64,
        token_count: usize,
        budget_tokens: usize,
        sections: BTreeMap<String, String>,
        render: String,
    },
    MemoryCommitted {
        turn_id: Uuid,
        node: NodeView,
    },
    Compaction {
        turn_id: Uuid,
        node: NodeView,
        rolled_off: usize,
        tokens_before: usize,
        tokens_after: usize,
        reason: CompactionReason,
    },
    Usage {
        turn_id: Uuid,
        usage: Usage,
        context: ContextUsage,
    },
    Finished {
        turn_id: Uuid,
        summary: Box<RunSummary>,
    },
    Cancelled {
        turn_id: Uuid,
        partial_text: String,
    },
    Error {
        turn_id: Option<Uuid>,
        code: String,
        message: String,
        retryable: bool,
    },
}

pub trait EventSink: Send + Sync {
    fn emit(&self, event: AgentEvent);
}

impl<F: Fn(AgentEvent) + Send + Sync> EventSink for F {
    fn emit(&self, event: AgentEvent) {
        self(event);
    }
}

pub struct NoopSink;

impl EventSink for NoopSink {
    fn emit(&self, _event: AgentEvent) {}
}

#[derive(Clone)]
pub struct TurnOptions {
    pub turn_id: Uuid,
    pub cancel: CancellationToken,
}

impl TurnOptions {
    pub fn new() -> Self {
        Self {
            turn_id: Uuid::now_v7(),
            cancel: CancellationToken::new(),
        }
    }
}

impl Default for TurnOptions {
    fn default() -> Self {
        Self::new()
    }
}
