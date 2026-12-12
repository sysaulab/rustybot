//! Server-Sent Events decoding and OpenAI stream response assembly.
//!
//! Tolerant by design: handles split chunks, CRLF, multi-line `data:`,
//! comments, `[DONE]`, reasoning variants, indexed tool-call fragments, and
//! usage in a final chunk.

use crate::llm::{
    ChatMessage, FinishReason, LlmEventSink, LlmResponse, LlmStreamEvent, ToolCall, Usage,
};
use anyhow::Result;
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Default)]
pub struct SseDecoder {
    buffer: Vec<u8>,
}

impl SseDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Accepts arbitrary byte chunks and returns complete SSE data payloads.
    pub fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        self.buffer.extend_from_slice(chunk);
        let mut out = Vec::new();
        while let Some((end, sep_len)) = find_event_end(&self.buffer) {
            let raw: Vec<u8> = self.buffer.drain(..end).collect();
            self.buffer.drain(..sep_len);
            if let Some(data) = parse_event(&raw) {
                out.push(data);
            }
        }
        out
    }

    /// Flushes a final event with no trailing blank line.
    pub fn finish(&mut self) -> Vec<String> {
        if self.buffer.is_empty() {
            return Vec::new();
        }
        let raw: Vec<u8> = std::mem::take(&mut self.buffer);
        parse_event(&raw).into_iter().collect()
    }
}

fn find_event_end(buffer: &[u8]) -> Option<(usize, usize)> {
    // Prefer the CRLF form when present.
    if let Some(pos) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
        return Some((pos, 4));
    }
    buffer
        .windows(2)
        .position(|w| w == b"\n\n")
        .map(|pos| (pos, 2))
}

fn parse_event(raw: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(raw);
    let mut data_lines = Vec::new();
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() || line.starts_with(':') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("data:") {
            let rest = rest.strip_prefix(' ').unwrap_or(rest);
            data_lines.push(rest.to_string());
        }
        // `event:`, `id:`, `retry:` are ignored for chat completions.
    }
    if !data_lines.is_empty() {
        return Some(data_lines.join("\n"));
    }
    // Some compatible servers emit bare JSON lines.
    let trimmed = text.trim();
    if trimmed.starts_with('{') || trimmed == "[DONE]" {
        Some(trimmed.to_string())
    } else {
        None
    }
}

struct PartialToolCall {
    id: String,
    name: String,
    arguments: String,
}

pub struct StreamAssembler<'a> {
    sink: &'a dyn LlmEventSink,
    content: String,
    reasoning: String,
    tool_calls: BTreeMap<usize, PartialToolCall>,
    finish_reason: Option<FinishReason>,
    usage: Option<Usage>,
}

impl<'a> StreamAssembler<'a> {
    pub fn new(sink: &'a dyn LlmEventSink) -> Self {
        Self {
            sink,
            content: String::new(),
            reasoning: String::new(),
            tool_calls: BTreeMap::new(),
            finish_reason: None,
            usage: None,
        }
    }

    pub fn reasoning(&self) -> &str {
        &self.reasoning
    }

    pub fn push(&mut self, value: &Value) -> Result<()> {
        if let Some(usage) = parse_usage(value) {
            self.usage = Some(usage);
        }
        if let Some(choices) = value.get("choices").and_then(Value::as_array) {
            if let Some(choice) = choices.first() {
                if choice.get("usage").is_some() {
                    if let Some(usage) = parse_usage(choice) {
                        self.usage = Some(usage);
                    }
                }
                if let Some(delta) = choice.get("delta") {
                    if let Some(text) = delta_content(delta.get("content")) {
                        self.content.push_str(&text);
                        self.sink.emit(LlmStreamEvent::ContentDelta { text });
                    }
                    let reasoning = delta
                        .get("reasoning_content")
                        .or_else(|| delta.get("reasoning"))
                        .and_then(Value::as_str);
                    if let Some(text) = reasoning.filter(|text| !text.is_empty()) {
                        self.reasoning.push_str(text);
                        self.sink.emit(LlmStreamEvent::ReasoningDelta {
                            text: text.to_string(),
                        });
                    }
                    if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
                        for call in calls {
                            self.push_tool_delta(call);
                        }
                    }
                }
                if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
                    self.finish_reason = Some(finish_reason(reason));
                }
            }
        }
        Ok(())
    }

    fn push_tool_delta(&mut self, call: &Value) {
        let index = call.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
        let id = call.get("id").and_then(Value::as_str).unwrap_or("");
        let name = call
            .get("function")
            .and_then(|function| function.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let arguments = call
            .get("function")
            .and_then(|function| function.get("arguments"))
            .and_then(Value::as_str)
            .unwrap_or("");

        let entry = self
            .tool_calls
            .entry(index)
            .or_insert_with(|| PartialToolCall {
                id: String::new(),
                name: String::new(),
                arguments: String::new(),
            });
        if !id.is_empty() {
            entry.id.push_str(id);
        }
        if !name.is_empty() {
            entry.name.push_str(name);
        }
        entry.arguments.push_str(arguments);

        self.sink.emit(LlmStreamEvent::ToolCallDelta {
            index,
            id: (!id.is_empty()).then(|| id.to_string()),
            name: (!name.is_empty()).then(|| name.to_string()),
            arguments_delta: arguments.to_string(),
        });
    }

    pub fn into_response(self) -> LlmResponse {
        let mut tool_calls = Vec::new();
        for (index, partial) in self.tool_calls {
            let id = if partial.id.is_empty() {
                format!("call_{index}")
            } else {
                partial.id
            };
            let arguments = serde_json::from_str(&partial.arguments)
                .unwrap_or(Value::String(partial.arguments));
            tool_calls.push(ToolCall {
                id,
                name: partial.name,
                arguments,
            });
        }
        let content = if self.content.is_empty() {
            None
        } else {
            Some(self.content)
        };
        let finish_reason = self.finish_reason.unwrap_or(FinishReason::Stop);
        LlmResponse {
            message: ChatMessage::Assistant {
                content,
                tool_calls: tool_calls.clone(),
            },
            tool_calls,
            finish_reason,
            usage: self.usage,
        }
    }
}

pub fn parse_usage(value: &Value) -> Option<Usage> {
    let usage = value.get("usage")?;
    let cached_tokens = usage
        .get("prompt_tokens_details")
        .and_then(|details| details.get("cached_tokens"))
        .and_then(Value::as_u64)
        .or_else(|| usage.get("prompt_cache_hit_tokens").and_then(Value::as_u64))
        .unwrap_or(0);
    Some(Usage {
        prompt_tokens: usage
            .get("prompt_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize,
        completion_tokens: usage
            .get("completion_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize,
        total_tokens: usage
            .get("total_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize,
        cached_tokens: cached_tokens as usize,
    })
}

fn delta_content(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
        Some(Value::Array(parts)) => {
            let text: String = parts
                .iter()
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("");
            if text.is_empty() { None } else { Some(text) }
        }
        _ => None,
    }
}

fn finish_reason(value: &str) -> FinishReason {
    match value {
        "tool_calls" => FinishReason::ToolCalls,
        "length" => FinishReason::Length,
        _ => FinishReason::Stop,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Sink {
        events: Mutex<Vec<LlmStreamEvent>>,
    }
    impl LlmEventSink for Sink {
        fn emit(&self, event: LlmStreamEvent) {
            self.events.lock().unwrap().push(event);
        }
    }

    #[test]
    fn decodes_split_crlf_multiline_and_done() {
        let mut decoder = SseDecoder::new();
        assert!(decoder.push(b"data: {\"a\":").is_empty());
        let events = decoder.push(b"1}\r\n\r\ndata: [DONE]\r\n\r\n");
        assert_eq!(events, vec!["{\"a\":1}", "[DONE]"]);
        let mut decoder = SseDecoder::new();
        let events = decoder.push(b"data: first\ndata: second\n\n");
        assert_eq!(events, vec!["first\nsecond"]);
    }

    #[test]
    fn assembles_content_reasoning_tools_and_usage() {
        let sink = Sink::default();
        let mut assembler = StreamAssembler::new(&sink);
        assembler
            .push(&serde_json::json!({
                "choices": [{"delta": {"content": "Hel"}}]
            }))
            .unwrap();
        assembler
            .push(&serde_json::json!({
                "choices": [{"delta": {"content": "lo", "reasoning": "think"}}]
            }))
            .unwrap();
        assembler
            .push(&serde_json::json!({
                "choices": [{"delta": {"tool_calls": [
                    {"index": 0, "id": "c1", "function": {"name": "memory_recall", "arguments": "{\"query\":"}},
                    {"index": 0, "function": {"arguments": "\"kyoto\"}"}}
                ]}, "finish_reason": "tool_calls"}]
            }))
            .unwrap();
        assembler
            .push(&serde_json::json!({
                "choices": [],
                "usage": {"prompt_tokens": 10, "completion_tokens": 2, "total_tokens": 12,
                          "prompt_tokens_details": {"cached_tokens": 6}}
            }))
            .unwrap();
        let response = assembler.into_response();
        assert_eq!(response.message.content(), Some("Hello"));
        assert_eq!(response.finish_reason, FinishReason::ToolCalls);
        assert_eq!(response.tool_calls.len(), 1);
        assert_eq!(response.tool_calls[0].name, "memory_recall");
        assert_eq!(response.tool_calls[0].arguments["query"], "kyoto");
        assert_eq!(response.usage.unwrap().cached_tokens, 6);
    }
}
