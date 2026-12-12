//! Deterministic scripted LLM for contract tests. No network.

use crate::llm::{ChatMessage, FinishReason, LlmClient, LlmRequest, LlmResponse, ToolCall};
use anyhow::Result;
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::Mutex;

#[derive(Clone, Debug)]
pub struct ScriptedStep {
    pub assistant_content: Option<String>,
    pub tool_calls: Vec<ToolCall>,
    pub finish_reason: FinishReason,
}

impl ScriptedStep {
    pub fn final_answer(content: &str) -> Self {
        Self {
            assistant_content: Some(content.to_string()),
            tool_calls: Vec::new(),
            finish_reason: FinishReason::Stop,
        }
    }
    pub fn calls(calls: Vec<ToolCall>) -> Self {
        Self {
            assistant_content: None,
            tool_calls: calls,
            finish_reason: FinishReason::ToolCalls,
        }
    }
}

pub fn call(id: &str, name: &str, arguments: Value) -> ToolCall {
    ToolCall {
        id: id.to_string(),
        name: name.to_string(),
        arguments,
    }
}

pub struct ScriptedLlm {
    steps: Mutex<VecDeque<ScriptedStep>>,
    requests: Mutex<Vec<LlmRequest>>,
    taken: Mutex<usize>,
}

impl ScriptedLlm {
    pub fn new(steps: Vec<ScriptedStep>) -> Self {
        Self {
            steps: Mutex::new(steps.into()),
            requests: Mutex::new(Vec::new()),
            taken: Mutex::new(0),
        }
    }

    pub fn steps_taken(&self) -> usize {
        *self.taken.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn remaining(&self) -> usize {
        self.steps.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    pub fn requests(&self) -> Vec<LlmRequest> {
        self.requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

#[async_trait::async_trait]
impl LlmClient for ScriptedLlm {
    async fn complete(&self, request: &LlmRequest) -> Result<LlmResponse> {
        self.requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(request.clone());

        let tool_results: Vec<Value> = request
            .messages
            .iter()
            .filter_map(|m| match m {
                ChatMessage::Tool { content, .. } => serde_json::from_str(content).ok(),
                _ => None,
            })
            .collect();

        let step = self
            .steps
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_front();
        let Some(step) = step else {
            return Ok(LlmResponse {
                message: ChatMessage::Assistant {
                    content: Some("(script exhausted)".to_string()),
                    tool_calls: Vec::new(),
                },
                tool_calls: Vec::new(),
                finish_reason: FinishReason::Stop,
                usage: None,
            });
        };
        *self.taken.lock().unwrap_or_else(|e| e.into_inner()) += 1;

        let resolved: Vec<ToolCall> = step
            .tool_calls
            .iter()
            .map(|c| ToolCall {
                id: c.id.clone(),
                name: c.name.clone(),
                arguments: resolve_value(&c.arguments, &tool_results),
            })
            .collect();

        Ok(LlmResponse {
            message: ChatMessage::Assistant {
                content: step.assistant_content.clone(),
                tool_calls: resolved.clone(),
            },
            tool_calls: resolved,
            finish_reason: step.finish_reason,
            usage: None,
        })
    }
}

fn resolve_value(value: &Value, tool_results: &[Value]) -> Value {
    match value {
        Value::String(s) => match resolve_string(s, tool_results) {
            Some(resolved) => Value::String(resolved),
            None => value.clone(),
        },
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|v| resolve_value(v, tool_results))
                .collect(),
        ),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), resolve_value(v, tool_results)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Supports `$tool[N]` and `$tool[N].results[0].node_id` placeholders.
fn resolve_string(s: &str, tool_results: &[Value]) -> Option<String> {
    let rest = s.strip_prefix("$tool[")?;
    let end = rest.find(']')?;
    let index: usize = rest[..end].parse().ok()?;
    let expr = &rest[end + 1..];
    let root = tool_results.get(index)?;
    if expr.is_empty() {
        return Some(root.to_string());
    }
    let pointer = to_pointer(expr);
    let value = if pointer.is_empty() {
        root
    } else {
        root.pointer(&pointer)?
    };
    Some(match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    })
}

fn to_pointer(expr: &str) -> String {
    let mut out = String::new();
    for ch in expr.chars() {
        match ch {
            '.' | '[' => out.push('/'),
            ']' => {}
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pointer_conversion() {
        assert_eq!(to_pointer(".results[0].node_id"), "/results/0/node_id");
    }

    #[test]
    fn resolves_nested_placeholder() {
        let tools = vec![json!({"results": [{"node_id": "abc"}]})];
        let v = json!({"link": ["$tool[0].results[0].node_id"]});
        assert_eq!(resolve_value(&v, &tools), json!({"link": ["abc"]}));
    }
}
