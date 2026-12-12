//! Agent tool loop. Every tool call is dispatched immediately when the
//! assistant message arrives — commits made here are `Provenance::Reasoning`.
//! Post-turn extraction runs afterward and produces `Provenance::Conversation`.

use crate::agent_events::{
    AgentEvent, CompactionReason, ContextUsage, EventSink, NodeView, NoopSink, RunSummary,
    TurnOptions,
};
use crate::ambient::{self, AmbientConfig};
use crate::domain::{EdgeKind, HotBuffer, MemoryKind, MemoryNode, Provenance, Role, YearRange};
use crate::embed::Embedder;
use crate::ids::{NodeId, SessionId, TenantId};
use crate::llm::{
    ChatMessage, FinishReason, LlmClient, LlmEventSink, LlmRequest, LlmStreamEvent, ToolCall,
    ToolSpec, Usage, tool_specs,
};
use crate::memory;
use crate::retrieval::{self, RecallMode, RetrievalConfig, VectorCache};
use crate::scratchpad::{self, ScratchpadOp};
use crate::store::{Direction, MemoryStore};
use crate::tokenizer::TokenCounter;
use anyhow::{Context, Result, anyhow};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[derive(Clone, Debug)]
pub struct AgentConfig {
    pub max_iterations: usize,
    pub max_consecutive_errors: usize,
    pub debug_tools: bool,
    pub scratchpad_budget: usize,
    pub hot_max_tokens: usize,
    pub hot_keep_tokens: usize,
    pub retrieval: RetrievalConfig,
    pub ambient: AmbientConfig,
    pub result_content_chars: usize,
    /// Model context capacity in tokens.
    pub context_window: usize,
    /// Compact when the estimated prompt exceeds this fraction of the window.
    pub compact_at_ratio: f32,
    /// Target prompt fraction after compaction.
    pub compact_to_ratio: f32,
    /// Model id, carried into run summaries for the UI.
    pub model: String,
    /// Rendered system prompt for this turn (persona + memory-tool guidance).
    pub system_prompt: String,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            max_iterations: 16,
            max_consecutive_errors: 3,
            debug_tools: false,
            scratchpad_budget: scratchpad::SCRATCHPAD_BUDGET,
            hot_max_tokens: 240,
            hot_keep_tokens: 120,
            retrieval: RetrievalConfig::default(),
            ambient: AmbientConfig::default(),
            result_content_chars: 600,
            context_window: 8192,
            compact_at_ratio: 0.5,
            compact_to_ratio: 0.25,
            model: String::new(),
            system_prompt: crate::prompt::render_system_prompt(
                crate::prompt::DEFAULT_SYSTEM_PROMPT,
                crate::prompt::DEFAULT_BOT_NAME,
            ),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct AgentOutcome {
    pub messages: Vec<ChatMessage>,
    pub iterations: usize,
    pub tool_calls: usize,
    pub reasoning_commits: Vec<MemoryNode>,
    pub conversation_commits: Vec<MemoryNode>,
    pub promotions: usize,
    pub memory_modifications: usize,
    pub recall_calls: usize,
    pub expand_calls: usize,
    pub scratchpad_edits: usize,
    pub overflow_errors: usize,
    pub conflicts: usize,
    pub compaction: Option<MemoryNode>,
    pub rolled_off: usize,
    pub final_answer: Option<String>,
    pub finish_reason: Option<FinishReason>,
    pub last_usage: Option<Usage>,
    pub turn_id: Uuid,
    pub user_turn_id: Uuid,
    pub assistant_turn_id: Option<Uuid>,
    pub cancelled: bool,
    pub context_usage: ContextUsage,
}

impl AgentOutcome {
    pub fn summary(
        &self,
        cfg: &AgentConfig,
        counter: &dyn TokenCounter,
        session: SessionId,
        duration_ms: u64,
        now_ms: i64,
    ) -> RunSummary {
        RunSummary {
            turn_id: self.turn_id,
            session_id: session,
            user_turn_id: self.user_turn_id,
            assistant_turn_id: self.assistant_turn_id,
            iterations: self.iterations,
            tool_calls: self.tool_calls,
            reasoning_commits: self.reasoning_commits.len(),
            conversation_commits: self.conversation_commits.len(),
            promotions: self.promotions,
            memory_modifications: self.memory_modifications,
            recall_calls: self.recall_calls,
            expand_calls: self.expand_calls,
            scratchpad_edits: self.scratchpad_edits,
            overflow_errors: self.overflow_errors,
            conflicts: self.conflicts,
            rolled_off: self.rolled_off,
            final_answer: self.final_answer.clone(),
            finish_reason: self.finish_reason,
            cancelled: self.cancelled,
            compaction: self
                .compaction
                .as_ref()
                .map(|node| NodeView::from_node(node, now_ms)),
            last_usage: self.last_usage,
            context: self.context_usage,
            duration_ms,
            model: cfg.model.clone(),
            counter_name: counter.name().to_string(),
        }
    }
}

fn tool_tokens(counter: &dyn TokenCounter, tools: &[ToolSpec]) -> usize {
    tools
        .iter()
        .map(|tool| {
            counter.count(&tool.name)
                + counter.count(&tool.description)
                + counter.count(&tool.parameters.to_string())
        })
        .sum()
}

fn message_tokens(counter: &dyn TokenCounter, message: &ChatMessage) -> usize {
    match message {
        ChatMessage::System { content } | ChatMessage::User { content } => counter.count(content),
        ChatMessage::Tool { content, .. } => counter.count(content),
        ChatMessage::Assistant {
            content,
            tool_calls,
        } => {
            content.as_deref().map(|c| counter.count(c)).unwrap_or(0)
                + tool_calls
                    .iter()
                    .map(|call| {
                        counter.count(&call.name) + counter.count(&call.arguments.to_string())
                    })
                    .sum::<usize>()
        }
    }
}

fn prompt_tokens(
    counter: &dyn TokenCounter,
    messages: &[ChatMessage],
    tools: &[ToolSpec],
) -> usize {
    messages
        .iter()
        .map(|message| message_tokens(counter, message))
        .sum::<usize>()
        + tool_tokens(counter, tools)
}

/// Replace older tool results with a compact marker, preserving the
/// assistant/tool pairing. The stable system+tools prefix is untouched.
fn compact_old_tool_results(messages: &mut [ChatMessage], keep_last: usize) {
    let indices: Vec<usize> = messages
        .iter()
        .enumerate()
        .filter_map(|(index, message)| matches!(message, ChatMessage::Tool { .. }).then_some(index))
        .collect();
    if indices.len() <= keep_last {
        return;
    }
    let marker = "{\"ok\":false,\"error\":{\"code\":\"context_compacted\",\"message\":\"older tool result removed from the prompt\"}}";
    for &index in &indices[..indices.len() - keep_last] {
        if let ChatMessage::Tool { content, .. } = &mut messages[index] {
            if content.len() > marker.len() {
                *content = marker.to_string();
            }
        }
    }
}

/// 50%-trigger / 25%-target policy, counting the system prompt, tool schemas,
/// user turn, and rendered ambient context. The hot buffer is compacted (with a
/// Compaction node) until the total fits the target.
#[allow(clippy::too_many_arguments)]
fn apply_context_policy(
    store: &dyn MemoryStore,
    embedder: &dyn Embedder,
    counter: &dyn TokenCounter,
    tenant: TenantId,
    session: SessionId,
    cfg: &AgentConfig,
    user_message: &str,
    now_ms: i64,
) -> Result<(String, Option<memory::CompactionOutcome>)> {
    let tools = tool_specs(cfg.debug_tools);
    let system_tokens = counter.count(&cfg.system_prompt);
    let tools_tokens = tool_tokens(counter, &tools);
    let user_tokens = counter.count(user_message);
    let mut ambient_text = ambient::render(store, tenant, &cfg.ambient)?;
    let fixed = system_tokens + tools_tokens + user_tokens + counter.count(&ambient_text);
    let limit = (cfg.context_window as f64 * cfg.compact_at_ratio as f64) as usize;
    let history = store
        .get_hot_buffer(tenant, session)?
        .map(|buffer| buffer.token_count)
        .unwrap_or(0);
    if fixed + history <= limit {
        return Ok((ambient_text, None));
    }

    let target = (cfg.context_window as f64 * cfg.compact_to_ratio as f64) as usize;
    let target_history = target.saturating_sub(fixed);
    let compaction =
        memory::compact_hot_buffer(store, embedder, tenant, session, target_history, now_ms)?;
    ambient_text = ambient::render(store, tenant, &cfg.ambient)?;

    let history_after = store
        .get_hot_buffer(tenant, session)?
        .map(|buffer| buffer.token_count)
        .unwrap_or(0);
    let fixed_after = system_tokens + tools_tokens + user_tokens + counter.count(&ambient_text);
    let total = fixed_after + history_after;
    if total > limit {
        eprintln!(
            "[context] warning: prompt is {total} tokens after compaction, above the {limit}-token trigger; the fixed system/tools/user/scratchpad/anchors context may be too large"
        );
    }
    Ok((ambient_text, compaction))
}

struct Runner<'a> {
    store: &'a dyn MemoryStore,
    embedder: &'a dyn Embedder,
    counter: &'a dyn TokenCounter,
    tenant: TenantId,
    cfg: &'a AgentConfig,
    cache: Option<VectorCache>,
    outcome: AgentOutcome,
    now_ms: i64,
}

fn error_json(code: &str, message: &str) -> Value {
    json!({"ok": false, "error": {"code": code, "message": message}})
}

fn parse_node_id(s: &str) -> Result<NodeId> {
    NodeId::parse(s).map_err(|e| anyhow!("invalid node_id {s}: {e}"))
}

fn parse_year_range(value: Option<&Value>) -> Option<YearRange> {
    let arr = value?.as_array()?;
    if arr.len() != 2 {
        return None;
    }
    Some(YearRange::new(
        arr[0].as_i64()? as i32,
        arr[1].as_i64()? as i32,
    ))
}

fn parse_node_ids(value: Option<&Value>) -> Result<Vec<NodeId>> {
    let mut out = Vec::new();
    if let Some(items) = value.and_then(Value::as_array) {
        for item in items {
            if let Some(s) = item.as_str() {
                out.push(parse_node_id(s)?);
            }
        }
    }
    Ok(out)
}

fn parse_direction(s: &str) -> Result<Direction> {
    Ok(match s.to_ascii_lowercase().as_str() {
        "out" | "outgoing" => Direction::Out,
        "in" | "incoming" => Direction::In,
        "both" => Direction::Both,
        other => return Err(anyhow!("unknown direction {other}")),
    })
}

fn parse_kinds(value: Option<&Value>) -> Result<Vec<EdgeKind>> {
    let mut out = Vec::new();
    if let Some(items) = value.and_then(Value::as_array) {
        for item in items {
            if let Some(s) = item.as_str() {
                let kind = EdgeKind::parse(s).ok_or_else(|| anyhow!("unknown edge kind {s}"))?;
                out.push(kind);
            }
        }
    }
    Ok(out)
}

impl<'a> Runner<'a> {
    fn dispatch(&mut self, call: &ToolCall) -> Value {
        let result = match call.name.as_str() {
            "memory_recall" => self.recall(&call.arguments),
            "memory_expand" => self.expand(&call.arguments),
            "scratchpad_edit" => self.scratchpad_edit(&call.arguments),
            "memory_commit" => self.commit(&call.arguments),
            "memory_modify" => self.modify(&call.arguments),
            "memory_promote" if self.cfg.debug_tools => self.promote_call(&call.arguments),
            other => Err(anyhow!("unknown tool {other}")),
        };
        match result {
            Ok(value) => value,
            Err(e) => error_json("internal_error", &e.to_string()),
        }
    }

    fn recall(&mut self, args: &Value) -> Result<Value> {
        let query = args
            .get("query")
            .and_then(Value::as_str)
            .context("query is required")?;
        let mode = args
            .get("mode")
            .and_then(Value::as_str)
            .and_then(RecallMode::parse)
            .unwrap_or(RecallMode::Focused);
        let year_range = parse_year_range(args.get("year_range"));
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .map(|v| v as usize);
        if self.cache.is_none() {
            self.cache = Some(VectorCache::build(self.store, self.tenant)?);
        }
        let resp = match mode {
            RecallMode::Focused => retrieval::recall_focused(
                self.store,
                self.cache.as_ref().expect("cache built"),
                self.embedder,
                self.tenant,
                query,
                year_range,
                limit,
                &self.cfg.retrieval,
                self.now_ms,
            )?,
            RecallMode::Biography => retrieval::recall_biography(
                self.store,
                self.embedder,
                self.tenant,
                query,
                year_range,
                limit,
                &self.cfg.retrieval,
                self.now_ms,
            )?,
        };
        self.outcome.recall_calls += 1;
        let results: Vec<Value> = resp
            .results
            .iter()
            .map(|r| {
                json!({
                    "node_id": r.node.id.to_string(),
                    "kind": r.node.kind.as_str(),
                    "event_year": r.node.event_year,
                    "span": r.node.span,
                    "content": memory::truncate_chars(&r.node.content, self.cfg.result_content_chars),
                    "score": r.score,
                    "via": r.via,
                })
            })
            .collect();
        Ok(json!({
            "ok": true,
            "mode": resp.mode.as_str(),
            "query": resp.query,
            "year_range": resp.year_range,
            "era_seeds": resp.era_seeds,
            "truncated": resp.truncated,
            "stats": resp.stats,
            "results": results,
        }))
    }

    fn expand(&mut self, args: &Value) -> Result<Value> {
        let node_id = parse_node_id(
            args.get("node_id")
                .and_then(Value::as_str)
                .context("node_id is required")?,
        )?;
        let direction = args
            .get("direction")
            .and_then(Value::as_str)
            .map(parse_direction)
            .transpose()?;
        let kinds = parse_kinds(args.get("edge_kinds"))?;
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .map(|v| v as usize);
        let results = retrieval::memory_expand(
            self.store,
            self.tenant,
            node_id,
            direction,
            &kinds,
            limit,
            None,
            self.cfg.retrieval.apply_year_filter,
            self.now_ms,
        )?;
        self.outcome.expand_calls += 1;
        let results: Vec<Value> = results
            .iter()
            .map(|r| {
                json!({
                    "node_id": r.node.id.to_string(),
                    "kind": r.node.kind.as_str(),
                    "event_year": r.node.event_year,
                    "content": memory::truncate_chars(&r.node.content, self.cfg.result_content_chars),
                    "score": r.score,
                    "via": r.via,
                })
            })
            .collect();
        Ok(json!({"ok": true, "node_id": node_id.to_string(), "results": results}))
    }

    fn scratchpad_edit(&mut self, args: &Value) -> Result<Value> {
        let operation = args
            .get("operation")
            .and_then(Value::as_str)
            .context("operation is required")?;
        let section = args
            .get("section")
            .and_then(Value::as_str)
            .context("section is required")?
            .to_string();
        let content = args
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let expected_version = args.get("expected_version").and_then(Value::as_u64);
        let op = match operation {
            "replace" => ScratchpadOp::Replace { section, content },
            "append" => ScratchpadOp::Append { section, content },
            "clear_section" => ScratchpadOp::ClearSection { section },
            other => return Err(anyhow!("unknown scratchpad operation {other}")),
        };
        match scratchpad::edit(
            self.store,
            self.tenant,
            self.counter,
            op,
            expected_version,
            self.now_ms,
            self.cfg.scratchpad_budget,
        ) {
            Ok(sp) => {
                self.outcome.scratchpad_edits += 1;
                Ok(json!({
                    "ok": true,
                    "version": sp.version,
                    "token_count": sp.token_count,
                    "budget_tokens": self.cfg.scratchpad_budget,
                    "sections": sp.sections,
                    "render": sp.render(),
                }))
            }
            Err(e) => {
                match e.code() {
                    "scratchpad_budget_exceeded" => self.outcome.overflow_errors += 1,
                    "scratchpad_version_conflict" => self.outcome.conflicts += 1,
                    _ => {}
                }
                Ok(e.to_json())
            }
        }
    }

    fn commit(&mut self, args: &Value) -> Result<Value> {
        let kind_str = args
            .get("kind")
            .and_then(Value::as_str)
            .context("kind is required")?;
        let kind = MemoryKind::parse(kind_str).ok_or_else(|| anyhow!("unknown kind {kind_str}"))?;
        let content = args
            .get("content")
            .and_then(Value::as_str)
            .context("content is required")?;
        let event_year = args
            .get("event_year")
            .and_then(Value::as_i64)
            .map(|v| v as i32);
        let links = parse_node_ids(args.get("link_to_node_ids"))?;
        let node = memory::commit(
            self.store,
            self.embedder,
            self.tenant,
            kind,
            content,
            event_year,
            None,
            &links,
            Provenance::Reasoning,
            self.now_ms,
        )?;
        self.cache = None;
        self.outcome.reasoning_commits.push(node.clone());
        Ok(json!({
            "ok": true,
            "node_id": node.id.to_string(),
            "kind": node.kind.as_str(),
            "provenance": node.provenance.as_str(),
            "salience": node.salience_anchor,
            "event_year": node.event_year,
            "linked": links.iter().map(|n| n.to_string()).collect::<Vec<_>>(),
            "has_vector": true,
        }))
    }

    fn modify(&mut self, args: &Value) -> Result<Value> {
        let node_id = parse_node_id(
            args.get("node_id")
                .and_then(Value::as_str)
                .context("node_id is required")?,
        )?;
        let content = args
            .get("content")
            .and_then(Value::as_str)
            .context("content is required")?;
        let event_year = args
            .get("event_year")
            .and_then(Value::as_i64)
            .map(|v| v as i32);

        if self.store.get_node(self.tenant, node_id)?.is_none() {
            return Ok(error_json(
                "node_not_found",
                &format!(
                    "memory node {node_id} not found; use memory_recall or memory_expand to get a valid node_id"
                ),
            ));
        }

        let outcome = memory::modify(
            self.store,
            self.embedder,
            self.tenant,
            node_id,
            content,
            event_year,
            self.now_ms,
        )?;
        if outcome.changed {
            self.cache = None;
            self.outcome.memory_modifications += 1;
        }
        Ok(json!({
            "ok": true,
            "node_id": outcome.node.id.to_string(),
            "kind": outcome.node.kind.as_str(),
            "provenance": outcome.node.provenance.as_str(),
            "salience": outcome.node.salience_anchor,
            "event_year": outcome.node.event_year,
            "content": memory::truncate_chars(&outcome.node.content, self.cfg.result_content_chars),
            "changed": outcome.changed,
            "year_changed": outcome.year_changed,
            "timeline_rebuilt": outcome.timeline_rebuilt,
        }))
    }

    fn promote_call(&mut self, args: &Value) -> Result<Value> {
        let node_id = parse_node_id(
            args.get("node_id")
                .and_then(Value::as_str)
                .context("node_id is required")?,
        )?;
        let kind_str = args
            .get("new_kind")
            .and_then(Value::as_str)
            .context("new_kind is required")?;
        let kind = MemoryKind::parse(kind_str).ok_or_else(|| anyhow!("unknown kind {kind_str}"))?;
        let node = memory::promote(self.store, self.tenant, node_id, kind, self.now_ms)?;
        self.cache = None;
        self.outcome.promotions += 1;
        Ok(json!({
            "ok": true,
            "node_id": node.id.to_string(),
            "kind": node.kind.as_str(),
            "provenance": node.provenance.as_str(),
            "salience": node.salience_anchor,
        }))
    }
}

fn make_context_usage(
    counter: &dyn TokenCounter,
    messages: &[ChatMessage],
    tools: &[ToolSpec],
    cfg: &AgentConfig,
    history_tokens: usize,
) -> ContextUsage {
    let estimated_prompt_tokens = prompt_tokens(counter, messages, tools);
    ContextUsage {
        estimated_prompt_tokens,
        context_window: cfg.context_window,
        compact_at_tokens: (cfg.context_window as f64 * cfg.compact_at_ratio as f64) as usize,
        compact_to_tokens: (cfg.context_window as f64 * cfg.compact_to_ratio as f64) as usize,
        history_tokens,
        fixed_tokens: estimated_prompt_tokens.saturating_sub(history_tokens),
        percent: if cfg.context_window == 0 {
            0.0
        } else {
            estimated_prompt_tokens as f32 / cfg.context_window as f32 * 100.0
        },
    }
}

struct LlmBridge<'a> {
    turn_id: Uuid,
    sink: &'a dyn EventSink,
    content: Mutex<String>,
    reasoning: Mutex<String>,
}

impl<'a> LlmBridge<'a> {
    fn new(turn_id: Uuid, sink: &'a dyn EventSink) -> Self {
        Self {
            turn_id,
            sink,
            content: Mutex::new(String::new()),
            reasoning: Mutex::new(String::new()),
        }
    }

    fn take_content(&self) -> String {
        self.content
            .lock()
            .map(|content| content.clone())
            .unwrap_or_default()
    }
}

impl LlmEventSink for LlmBridge<'_> {
    fn emit(&self, event: LlmStreamEvent) {
        match event {
            LlmStreamEvent::ContentDelta { text } => {
                if let Ok(mut content) = self.content.lock() {
                    content.push_str(&text);
                }
                self.sink.emit(AgentEvent::AssistantDelta {
                    turn_id: self.turn_id,
                    text,
                });
            }
            LlmStreamEvent::ReasoningDelta { text } => {
                if let Ok(mut reasoning) = self.reasoning.lock() {
                    reasoning.push_str(&text);
                }
                self.sink.emit(AgentEvent::ReasoningDelta {
                    turn_id: self.turn_id,
                    text,
                });
            }
            LlmStreamEvent::ToolCallDelta { .. } | LlmStreamEvent::Finished { .. } => {}
        }
    }
}

fn emit_error(sink: &dyn EventSink, turn_id: Option<Uuid>, error: &anyhow::Error) {
    let message = error.to_string();
    let lower = message.to_ascii_lowercase();
    let code = if lower.contains("timeout") {
        "llm_timeout"
    } else if lower.contains("401") || lower.contains("403") || lower.contains("auth") {
        "llm_auth"
    } else if lower.contains("http") {
        "llm_http"
    } else if lower.contains("stream") {
        "llm_stream"
    } else {
        "internal"
    };
    let retryable = lower.contains("timeout")
        || lower.contains("http 5")
        || lower.contains("connection")
        || lower.contains("stream");
    sink.emit(AgentEvent::Error {
        turn_id,
        code: code.to_string(),
        message,
        retryable,
    });
}

fn emit_compaction(
    sink: &dyn EventSink,
    turn_id: Uuid,
    outcome: &memory::CompactionOutcome,
    reason: CompactionReason,
    now_ms: i64,
) {
    sink.emit(AgentEvent::Compaction {
        turn_id,
        node: NodeView::from_node(&outcome.node, now_ms),
        rolled_off: outcome.rolled_off,
        tokens_before: outcome.tokens_before,
        tokens_after: outcome.tokens_after,
        reason,
    });
}

fn emit_append_compaction(
    sink: &dyn EventSink,
    turn_id: Uuid,
    node: &MemoryNode,
    rolled_off: usize,
    rolled_tokens: usize,
    buffer_tokens: usize,
    now_ms: i64,
) {
    sink.emit(AgentEvent::Compaction {
        turn_id,
        node: NodeView::from_node(node, now_ms),
        rolled_off,
        tokens_before: buffer_tokens + rolled_tokens,
        tokens_after: buffer_tokens,
        reason: CompactionReason::AppendRollover,
    });
}

fn emit_scratchpad(sink: &dyn EventSink, turn_id: Uuid, result: &Value) {
    let version = result.get("version").and_then(Value::as_u64).unwrap_or(0);
    let token_count = result
        .get("token_count")
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize;
    let budget_tokens = result
        .get("budget_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize;
    let sections = result
        .get("sections")
        .and_then(|value| serde_json::from_value::<BTreeMap<String, String>>(value.clone()).ok())
        .unwrap_or_default();
    let render = result
        .get("render")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    sink.emit(AgentEvent::ScratchpadChanged {
        turn_id,
        version,
        token_count,
        budget_tokens,
        sections,
        render,
    });
}

fn emit_committed_node(
    store: &dyn MemoryStore,
    sink: &dyn EventSink,
    tenant: TenantId,
    turn_id: Uuid,
    result: &Value,
    now_ms: i64,
) {
    if let Some(node_id) = result
        .get("node_id")
        .and_then(Value::as_str)
        .and_then(|value| NodeId::parse(value).ok())
    {
        if let Ok(Some(node)) = store.get_node(tenant, node_id) {
            sink.emit(AgentEvent::MemoryCommitted {
                turn_id,
                node: NodeView::from_node(&node, now_ms),
            });
        }
    }
}

fn run_summary(
    runner: &Runner<'_>,
    cfg: &AgentConfig,
    counter: &dyn TokenCounter,
    session: SessionId,
    _turn_id: Uuid,
    _user_turn_id: Uuid,
    duration_ms: u64,
    now_ms: i64,
) -> RunSummary {
    runner
        .outcome
        .summary(cfg, counter, session, duration_ms, now_ms)
}

#[allow(clippy::too_many_arguments)]
pub async fn run_agent(
    store: &dyn MemoryStore,
    embedder: &dyn Embedder,
    counter: &dyn TokenCounter,
    llm: &dyn LlmClient,
    tenant: TenantId,
    session: SessionId,
    user_message: &str,
    cfg: &AgentConfig,
) -> Result<AgentOutcome> {
    run_agent_streaming(
        store,
        embedder,
        counter,
        llm,
        tenant,
        session,
        user_message,
        cfg,
        TurnOptions::new(),
        &NoopSink,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn run_agent_streaming(
    store: &dyn MemoryStore,
    embedder: &dyn Embedder,
    counter: &dyn TokenCounter,
    llm: &dyn LlmClient,
    tenant: TenantId,
    session: SessionId,
    user_message: &str,
    cfg: &AgentConfig,
    options: TurnOptions,
    sink: &dyn EventSink,
) -> Result<AgentOutcome> {
    let started = Instant::now();
    let now = now_ms();
    let turn_id = options.turn_id;
    let user_turn = memory::make_turn(Role::User, user_message, counter, None, now);
    let user_turn_id = user_turn.id;
    sink.emit(AgentEvent::Started {
        turn_id,
        session_id: session,
        user_turn_id,
    });

    let (ambient_text, policy_compaction) = match apply_context_policy(
        store,
        embedder,
        counter,
        tenant,
        session,
        cfg,
        user_message,
        now,
    ) {
        Ok(value) => value,
        Err(error) => {
            emit_error(sink, Some(turn_id), &error);
            return Err(error);
        }
    };
    if let Some(compaction) = &policy_compaction {
        emit_compaction(
            sink,
            turn_id,
            compaction,
            CompactionReason::ContextPolicy,
            now,
        );
    }

    let history = store
        .get_hot_buffer(tenant, session)?
        .unwrap_or_else(|| HotBuffer::empty(tenant, session));
    let mut messages = vec![ChatMessage::System {
        content: cfg.system_prompt.clone(),
    }];
    for turn in &history.turns {
        match turn.role {
            Role::User => messages.push(ChatMessage::User {
                content: turn.content.clone(),
            }),
            Role::Assistant => messages.push(ChatMessage::Assistant {
                content: Some(turn.content.clone()),
                tool_calls: Vec::new(),
            }),
            Role::System => messages.push(ChatMessage::System {
                content: turn.content.clone(),
            }),
            Role::Tool => {}
        }
    }
    messages.push(ChatMessage::User {
        content: format!("Ambient context:\n{ambient_text}\n\nUser: {user_message}"),
    });

    let tools = tool_specs(cfg.debug_tools);
    let history_tokens = store
        .get_hot_buffer(tenant, session)?
        .map(|buffer| buffer.token_count)
        .unwrap_or(0);
    let context_usage = make_context_usage(counter, &messages, &tools, cfg, history_tokens);

    let appended = match memory::append_turn(
        store,
        embedder,
        tenant,
        session,
        user_turn,
        cfg.hot_max_tokens,
        cfg.hot_keep_tokens,
        now,
    ) {
        Ok(value) => value,
        Err(error) => {
            emit_error(sink, Some(turn_id), &error);
            return Err(error);
        }
    };
    if let Some(node) = &appended.compacted {
        emit_append_compaction(
            sink,
            turn_id,
            node,
            appended.rolled_off,
            appended.rolled_tokens,
            appended.buffer.token_count,
            now,
        );
    }

    let mut runner = Runner {
        store,
        embedder,
        counter,
        tenant,
        cfg,
        cache: None,
        outcome: AgentOutcome {
            messages,
            compaction: policy_compaction
                .map(|outcome| outcome.node)
                .or(appended.compacted),
            rolled_off: appended.rolled_off,
            turn_id,
            user_turn_id,
            context_usage,
            ..Default::default()
        },
        now_ms: now,
    };

    let mut cancelled = false;
    let mut partial_text = String::new();
    let mut consecutive_errors = 0usize;
    for iteration in 0..cfg.max_iterations {
        let limit = (cfg.context_window as f64 * cfg.compact_at_ratio as f64) as usize;
        let history_tokens = store
            .get_hot_buffer(tenant, session)?
            .map(|buffer| buffer.token_count)
            .unwrap_or(0);
        runner.outcome.context_usage = make_context_usage(
            counter,
            &runner.outcome.messages,
            &tools,
            cfg,
            history_tokens,
        );
        sink.emit(AgentEvent::IterationStarted { turn_id, iteration });

        if prompt_tokens(counter, &runner.outcome.messages, &tools) > limit {
            compact_old_tool_results(&mut runner.outcome.messages, 2);
            if prompt_tokens(counter, &runner.outcome.messages, &tools) > limit {
                tracing::warn!(
                    "prompt still above the context trigger after tool-result compaction"
                );
            }
        }

        let request = LlmRequest {
            messages: runner.outcome.messages.clone(),
            tools: tools.clone(),
        };
        let bridge = LlmBridge::new(turn_id, sink);
        let response = tokio::select! {
            biased;
            _ = options.cancel.cancelled() => {
                cancelled = true;
                partial_text = bridge.take_content();
                break;
            }
            result = llm.stream_complete(&request, &bridge) => match result {
                Ok(response) => response,
                Err(error) => {
                    emit_error(sink, Some(turn_id), &error);
                    return Err(error);
                }
            },
        };

        runner.outcome.iterations += 1;
        runner.outcome.finish_reason = Some(response.finish_reason);
        runner.outcome.last_usage = response.usage;
        let history_tokens = store
            .get_hot_buffer(tenant, session)?
            .map(|buffer| buffer.token_count)
            .unwrap_or(0);
        let usage_context = make_context_usage(
            counter,
            &runner.outcome.messages,
            &tools,
            cfg,
            history_tokens,
        );
        runner.outcome.context_usage = usage_context;
        if let Some(usage) = response.usage {
            sink.emit(AgentEvent::Usage {
                turn_id,
                usage,
                context: usage_context,
            });
        }
        let content = response.message.content().unwrap_or("").to_string();
        sink.emit(AgentEvent::AssistantMessage {
            turn_id,
            content: content.clone(),
            finish_reason: response.finish_reason,
        });
        runner.outcome.messages.push(response.message.clone());

        if response.tool_calls.is_empty() {
            runner.outcome.final_answer = response.message.content().map(str::to_string);
            break;
        }

        for call in &response.tool_calls {
            sink.emit(AgentEvent::ToolCallStarted {
                turn_id,
                call_id: call.id.clone(),
                name: call.name.clone(),
                arguments: call.arguments.clone(),
                iteration,
            });
            let tool_started = Instant::now();
            let result = runner.dispatch(call);
            let duration_ms = tool_started.elapsed().as_millis() as u64;
            let ok = result.get("ok").and_then(Value::as_bool).unwrap_or(false);
            let serialized = result.to_string();
            let (preview, result_truncated) = if serialized.len() > 8192 {
                (
                    json!({
                        "ok": ok,
                        "truncated": true,
                        "preview": serialized.chars().take(2000).collect::<String>(),
                    }),
                    true,
                )
            } else {
                (result.clone(), false)
            };
            sink.emit(AgentEvent::ToolCallFinished {
                turn_id,
                call_id: call.id.clone(),
                name: call.name.clone(),
                ok,
                duration_ms,
                result: preview,
                result_truncated,
            });
            if ok {
                match call.name.as_str() {
                    "scratchpad_edit" => emit_scratchpad(sink, turn_id, &result),
                    "memory_commit" | "memory_promote" => {
                        emit_committed_node(store, sink, tenant, turn_id, &result, now)
                    }
                    "memory_modify"
                        if result
                            .get("changed")
                            .and_then(Value::as_bool)
                            .unwrap_or(true) =>
                    {
                        emit_committed_node(store, sink, tenant, turn_id, &result, now)
                    }
                    _ => {}
                }
            }
            consecutive_errors = if ok { 0 } else { consecutive_errors + 1 };
            runner.outcome.tool_calls += 1;
            runner.outcome.messages.push(ChatMessage::Tool {
                tool_call_id: call.id.clone(),
                content: result.to_string(),
            });
            if consecutive_errors >= cfg.max_consecutive_errors {
                break;
            }
        }
        if consecutive_errors >= cfg.max_consecutive_errors {
            break;
        }
    }

    if cancelled {
        runner.outcome.cancelled = true;
        if !partial_text.is_empty() {
            let assistant_turn =
                memory::make_turn(Role::Assistant, &partial_text, counter, None, now);
            runner.outcome.assistant_turn_id = Some(assistant_turn.id);
            let appended = memory::append_turn(
                store,
                embedder,
                tenant,
                session,
                assistant_turn,
                cfg.hot_max_tokens,
                cfg.hot_keep_tokens,
                now,
            )?;
            runner.outcome.rolled_off += appended.rolled_off;
            if let Some(node) = &appended.compacted {
                emit_append_compaction(
                    sink,
                    turn_id,
                    node,
                    appended.rolled_off,
                    appended.rolled_tokens,
                    appended.buffer.token_count,
                    now,
                );
            }
            runner.outcome.final_answer = Some(partial_text.clone());
        }
        sink.emit(AgentEvent::Cancelled {
            turn_id,
            partial_text,
        });
        return Ok(runner.outcome);
    }

    let final_answer = runner.outcome.final_answer.clone();
    if let Some(node) = memory::extract_conversation(
        store,
        embedder,
        tenant,
        session,
        final_answer.as_deref(),
        now,
    )? {
        sink.emit(AgentEvent::MemoryCommitted {
            turn_id,
            node: NodeView::from_node(&node, now),
        });
        runner.outcome.conversation_commits.push(node);
    }

    let assistant_turn = memory::make_turn(
        Role::Assistant,
        final_answer.as_deref().unwrap_or(""),
        counter,
        None,
        now,
    );
    runner.outcome.assistant_turn_id = Some(assistant_turn.id);
    let appended = memory::append_turn(
        store,
        embedder,
        tenant,
        session,
        assistant_turn,
        cfg.hot_max_tokens,
        cfg.hot_keep_tokens,
        now,
    )?;
    runner.outcome.rolled_off += appended.rolled_off;
    if let Some(node) = &appended.compacted {
        emit_append_compaction(
            sink,
            turn_id,
            node,
            appended.rolled_off,
            appended.rolled_tokens,
            appended.buffer.token_count,
            now,
        );
        runner.outcome.compaction = Some(node.clone());
    }

    let summary = run_summary(
        &runner,
        cfg,
        counter,
        session,
        turn_id,
        user_turn_id,
        started.elapsed().as_millis() as u64,
        now,
    );
    sink.emit(AgentEvent::Finished {
        turn_id,
        summary: Box::new(summary),
    });
    Ok(runner.outcome)
}
