//! Provider-neutral wire types shaped like OpenAI chat-completions, so a real
//! `OpenAiCompatibleClient` can implement `LlmClient` without changing the loop.

use anyhow::Result;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: serde_json::Value,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "lowercase")]
pub enum ChatMessage {
    System {
        content: String,
    },
    User {
        content: String,
    },
    Assistant {
        #[serde(skip_serializing_if = "Option::is_none")]
        content: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tool_calls: Vec<ToolCall>,
    },
    Tool {
        tool_call_id: String,
        content: String,
    },
}

impl ChatMessage {
    pub fn role_str(&self) -> &'static str {
        match self {
            ChatMessage::System { .. } => "system",
            ChatMessage::User { .. } => "user",
            ChatMessage::Assistant { .. } => "assistant",
            ChatMessage::Tool { .. } => "tool",
        }
    }
    pub fn content(&self) -> Option<&str> {
        match self {
            ChatMessage::System { content }
            | ChatMessage::User { content }
            | ChatMessage::Tool { content, .. } => Some(content),
            ChatMessage::Assistant { content, .. } => content.as_deref(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FinishReason {
    Stop,
    ToolCalls,
    Length,
}

/// Optional richer metadata a provider can report for one model. Ollama's
/// `/api/tags` is the current source; OpenAI-compatible `/v1/models` usually
/// returns IDs only.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ModelMetadata {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub family: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_length: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameter_size: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quantization: Option<String>,
    /// `None` means the provider did not report capabilities.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Vec<String>>,
}

#[derive(Clone, Debug)]
pub struct LlmRequest {
    pub messages: Vec<ChatMessage>,
    pub tools: Vec<ToolSpec>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub prompt_tokens: usize,
    pub completion_tokens: usize,
    pub total_tokens: usize,
    /// Prefix tokens served from the provider's KV/prompt cache.
    pub cached_tokens: usize,
}

#[derive(Clone, Debug)]
pub struct LlmResponse {
    pub message: ChatMessage,
    pub tool_calls: Vec<ToolCall>,
    pub finish_reason: FinishReason,
    pub usage: Option<Usage>,
}

#[derive(Clone, Debug)]
pub enum LlmStreamEvent {
    ContentDelta {
        text: String,
    },
    ReasoningDelta {
        text: String,
    },
    ToolCallDelta {
        index: usize,
        id: Option<String>,
        name: Option<String>,
        arguments_delta: String,
    },
    Finished {
        finish_reason: FinishReason,
        usage: Option<Usage>,
    },
}

pub trait LlmEventSink: Send + Sync {
    fn emit(&self, event: LlmStreamEvent);
}

impl<F: Fn(LlmStreamEvent) + Send + Sync> LlmEventSink for F {
    fn emit(&self, event: LlmStreamEvent) {
        self(event);
    }
}

#[async_trait::async_trait]
pub trait LlmClient: Send + Sync {
    async fn complete(&self, request: &LlmRequest) -> Result<LlmResponse>;

    /// Streaming entry point. The default replays `complete` as a single
    /// content delta and a finished event, so scripted/test clients need no
    /// changes.
    async fn stream_complete(
        &self,
        request: &LlmRequest,
        sink: &dyn LlmEventSink,
    ) -> Result<LlmResponse> {
        let response = self.complete(request).await?;
        if let Some(content) = response.message.content() {
            if !content.is_empty() {
                sink.emit(LlmStreamEvent::ContentDelta {
                    text: content.to_string(),
                });
            }
        }
        sink.emit(LlmStreamEvent::Finished {
            finish_reason: response.finish_reason,
            usage: response.usage,
        });
        Ok(response)
    }

    /// Lists provider models when the backend supports `GET /models`.
    async fn list_models(&self) -> Result<Vec<String>> {
        Ok(Vec::new())
    }

    /// Optional richer metadata for the provider's model list. The default is
    /// empty; scripted and fake clients need no changes.
    async fn list_model_metadata(&self) -> Result<Vec<ModelMetadata>> {
        Ok(Vec::new())
    }
}

fn tool(name: &str, description: &str, parameters: serde_json::Value) -> ToolSpec {
    ToolSpec {
        name: name.to_string(),
        description: description.to_string(),
        parameters,
    }
}

/// The five production tools, plus the spike-only promote tool when requested.
pub fn tool_specs(debug_tools: bool) -> Vec<ToolSpec> {
    let mut tools = vec![
        tool(
            "memory_recall",
            "Retrieve memory nodes. 'focused' does one vector leaf jump plus bounded graph expansion; 'biography' seeds from era summaries and walks the timeline chronologically.",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "query": {"type": "string"},
                    "mode": {"type": "string", "enum": ["focused", "biography"]},
                    "year_range": {"type": "array", "items": {"type": "integer"}, "minItems": 2, "maxItems": 2},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 50}
                },
                "required": ["query"],
                "additionalProperties": false
            }),
        ),
        tool(
            "memory_expand",
            "Inspect the immediate neighbors of a memory node without running a search.",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "node_id": {"type": "string"},
                    "direction": {"type": "string", "enum": ["out", "in", "both"]},
                    "edge_kinds": {"type": "array", "items": {"type": "string", "enum": ["semantic", "timeline", "summarizes"]}},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 32}
                },
                "required": ["node_id"],
                "additionalProperties": false
            }),
        ),
        tool(
            "scratchpad_edit",
            "Edit the <=1000-token working scratchpad. Use expected_version for optimistic concurrency.",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "operation": {"type": "string", "enum": ["replace", "append", "clear_section"]},
                    "section": {"type": "string"},
                    "content": {"type": "string"},
                    "expected_version": {"type": "integer", "minimum": 0}
                },
                "required": ["operation", "section"],
                "additionalProperties": false
            }),
        ),
        tool(
            "memory_commit",
            "Persist an important fact into the graph. Commits made during reasoning are treated as high-importance.",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "kind": {"type": "string", "enum": ["episodic", "biographical", "core_anchor"]},
                    "content": {"type": "string"},
                    "event_year": {"type": "integer"},
                    "link_to_node_ids": {"type": "array", "items": {"type": "string"}}
                },
                "required": ["kind", "content"],
                "additionalProperties": false
            }),
        ),
        tool(
            "memory_modify",
            "Correct an existing memory that is factually wrong or incomplete. Replaces the node's entire content with the content you provide (it is not a patch or an append) and re-embeds it. The node keeps its id, kind, provenance, and salience: a correction is not a reinforcement. Pass a node_id obtained from memory_recall or memory_expand. Optionally pass event_year to correct the date; omit event_year to leave the existing date unchanged. Use memory_commit for brand-new memories.",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "node_id": {"type": "string"},
                    "content": {"type": "string"},
                    "event_year": {"type": "integer"}
                },
                "required": ["node_id", "content"],
                "additionalProperties": false
            }),
        ),
    ];
    if debug_tools {
        tools.push(tool(
            "memory_promote",
            "Spike-only: promote a node to a higher kind.",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "node_id": {"type": "string"},
                    "new_kind": {"type": "string", "enum": ["episodic", "biographical", "core_anchor"]}
                },
                "required": ["node_id", "new_kind"],
                "additionalProperties": false
            }),
        ));
    }
    tools
}
