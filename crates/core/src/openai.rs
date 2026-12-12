//! OpenAI-compatible chat-completions client with streaming.
//!
//! Works with Ollama, llama.cpp server, vLLM, LM Studio, DeepSeek, OpenAI, and
//! anything else speaking `POST {base_url}/chat/completions`.

use crate::llm::{
    ChatMessage, FinishReason, LlmClient, LlmEventSink, LlmRequest, LlmResponse, LlmStreamEvent,
    ModelMetadata, ToolCall,
};
use crate::sse::{SseDecoder, StreamAssembler, parse_usage};
use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct OpenAiConfig {
    /// e.g. `http://localhost:11434/v1` (Ollama) or `http://localhost:8080/v1`.
    pub base_url: String,
    pub model: String,
    pub api_key: Option<String>,
    pub timeout_secs: u64,
    pub max_tokens: Option<u32>,
    /// Omit for reasoning models that reject sampling parameters.
    pub temperature: Option<f32>,
    /// Optional low/medium/high/xhigh/max (server-dependent).
    pub reasoning_effort: Option<String>,
    /// Use SSE streaming; non-streaming `complete` is always available.
    pub streaming: bool,
}

impl OpenAiConfig {
    pub fn new(base_url: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into(),
            model: model.into(),
            api_key: None,
            timeout_secs: 300,
            max_tokens: Some(4096),
            temperature: None,
            reasoning_effort: None,
            streaming: true,
        }
    }
}

pub struct OpenAiCompatibleClient {
    client: reqwest::Client,
    cfg: OpenAiConfig,
}

impl OpenAiCompatibleClient {
    pub fn new(cfg: OpenAiConfig) -> Result<Self> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(cfg.timeout_secs.max(1)))
            .user_agent(concat!("rustybot/", env!("CARGO_PKG_VERSION")))
            .build()
            .context("build reqwest client")?;
        Ok(Self { client, cfg })
    }

    pub fn config(&self) -> &OpenAiConfig {
        &self.cfg
    }

    pub fn endpoint(&self) -> String {
        let base = self.cfg.base_url.trim_end_matches('/');
        if base.ends_with("/chat/completions") {
            base.to_string()
        } else {
            format!("{base}/chat/completions")
        }
    }

    pub fn models_endpoint(&self) -> String {
        let base = self.cfg.base_url.trim_end_matches('/');
        let base = base.strip_suffix("/chat/completions").unwrap_or(base);
        format!("{base}/models")
    }

    /// Derives `<origin>/api/tags` only for local Ollama-like base URLs. Never
    /// probes a remote host or an arbitrary local port (LM Studio, vLLM, ...).
    pub fn ollama_tags_endpoint(&self) -> Option<String> {
        let base = self.cfg.base_url.trim().trim_end_matches('/');
        let base = base.strip_suffix("/chat/completions").unwrap_or(base);
        let base = base.strip_suffix("/v1").unwrap_or(base);
        let mut url = reqwest::Url::parse(base).ok()?;
        if !url.username().is_empty() || url.password().is_some() {
            return None;
        }
        let host = url.host_str()?.to_ascii_lowercase();
        if url.port_or_known_default()? != 11_434 {
            return None;
        }
        let is_local = matches!(
            host.as_str(),
            "localhost" | "127.0.0.1" | "::1" | "0.0.0.0" | "ollama" | "host.docker.internal"
        ) || host.ends_with(".local");
        if !is_local {
            return None;
        }
        let path = url.path().trim_end_matches('/');
        url.set_path(&format!("{path}/api/tags"));
        url.set_query(None);
        url.set_fragment(None);
        Some(url.to_string())
    }

    /// Parses `{"models":[...]}` from Ollama's `/api/tags`.
    pub(crate) fn parse_ollama_tags(text: &str) -> Result<Vec<ModelMetadata>> {
        let value: Value = serde_json::from_str(text)
            .with_context(|| format!("invalid Ollama tags JSON: {}", truncate(text, 300)))?;
        let models = value
            .get("models")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        Ok(models
            .iter()
            .filter_map(|item| {
                let id = item
                    .get("name")
                    .or_else(|| item.get("model"))
                    .and_then(Value::as_str)?
                    .trim()
                    .to_string();
                if id.is_empty() {
                    return None;
                }
                let details = item.get("details");
                let string_detail = |key: &str| {
                    details
                        .and_then(|details| details.get(key))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .map(str::to_string)
                };
                let context_length = details
                    .and_then(|details| details.get("context_length"))
                    .and_then(Value::as_u64)
                    .map(|length| length as usize)
                    .or_else(|| {
                        item.get("model_info")
                            .and_then(Value::as_object)
                            .and_then(|info| {
                                info.iter()
                                    .find(|(key, _)| key.ends_with(".context_length"))
                                    .and_then(|(_, value)| value.as_u64())
                            })
                            .map(|length| length as usize)
                    });
                let capabilities = item
                    .get("capabilities")
                    .and_then(Value::as_array)
                    .map(|caps| {
                        caps.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect::<Vec<_>>()
                    });
                Some(ModelMetadata {
                    id,
                    family: string_detail("family"),
                    context_length,
                    parameter_size: string_detail("parameter_size"),
                    quantization: string_detail("quantization_level"),
                    capabilities,
                })
            })
            .collect())
    }

    async fn fetch_ollama_metadata(&self) -> Result<Vec<ModelMetadata>> {
        let Some(endpoint) = self.ollama_tags_endpoint() else {
            return Ok(Vec::new());
        };
        // Local-only by construction; deliberately no bearer token.
        let response = self
            .client
            .get(&endpoint)
            .timeout(Duration::from_secs(2))
            .send()
            .await
            .with_context(|| format!("GET {endpoint}"))?;
        let status = response.status();
        let text = response.text().await.context("read Ollama tags response")?;
        if !status.is_success() {
            bail!(
                "tags endpoint returned HTTP {status}: {}",
                truncate(&text, 400)
            );
        }
        Self::parse_ollama_tags(&text)
    }

    pub fn with_api_key(mut self, key: Option<String>) -> Self {
        self.cfg.api_key = key;
        self
    }

    fn request_body(&self, request: &LlmRequest, stream: bool, include_usage: bool) -> Value {
        let messages: Vec<Value> = request.messages.iter().map(message_json).collect();
        let tools: Vec<Value> = request
            .tools
            .iter()
            .map(|tool| {
                json!({
                    "type": "function",
                    "function": {
                        "name": tool.name,
                        "description": tool.description,
                        "parameters": tool.parameters,
                    }
                })
            })
            .collect();

        let mut body = json!({
            "model": self.cfg.model,
            "messages": messages,
            "stream": stream,
        });
        if stream && include_usage {
            body["stream_options"] = json!({"include_usage": true});
        }
        if !tools.is_empty() {
            body["tools"] = json!(tools);
            body["tool_choice"] = json!("auto");
        }
        if let Some(max_tokens) = self.cfg.max_tokens {
            body["max_tokens"] = json!(max_tokens);
        }
        if let Some(temperature) = self.cfg.temperature {
            body["temperature"] = json!(temperature);
        }
        if let Some(effort) = &self.cfg.reasoning_effort {
            body["reasoning_effort"] = json!(effort);
        }
        body
    }

    fn parse_response(&self, body: &Value) -> Result<LlmResponse> {
        let choice = body
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|choices| choices.first())
            .ok_or_else(|| {
                anyhow!(
                    "LLM response has no choices[0]; body: {}",
                    truncate(&body.to_string(), 400)
                )
            })?;
        let message = choice
            .get("message")
            .ok_or_else(|| anyhow!("LLM response has no message"))?;

        let content = content_to_string(message.get("content"));
        let tool_calls = message
            .get("tool_calls")
            .and_then(Value::as_array)
            .map(|calls| {
                calls
                    .iter()
                    .enumerate()
                    .map(|(index, call)| parse_tool_call(call, index))
                    .collect::<Result<Vec<_>>>()
            })
            .transpose()?
            .unwrap_or_default();

        let finish_reason = match choice.get("finish_reason").and_then(Value::as_str) {
            Some("tool_calls") => FinishReason::ToolCalls,
            Some("length") => FinishReason::Length,
            _ => FinishReason::Stop,
        };

        Ok(LlmResponse {
            message: ChatMessage::Assistant {
                content: content.clone(),
                tool_calls: tool_calls.clone(),
            },
            tool_calls,
            finish_reason,
            usage: parse_usage(body),
        })
    }

    async fn complete_request(&self, request: &LlmRequest) -> Result<LlmResponse> {
        let body = self.request_body(request, false, false);
        let endpoint = self.endpoint();
        let mut http = self.client.post(&endpoint).json(&body);
        if let Some(api_key) = &self.cfg.api_key {
            http = http.bearer_auth(api_key);
        }
        let response = http
            .send()
            .await
            .with_context(|| format!("POST {endpoint}"))?;
        let status = response.status();
        let text = response.text().await.context("read LLM response body")?;
        if !status.is_success() {
            bail!(
                "LLM server returned HTTP {status} from {endpoint}: {}",
                truncate(&text, 800)
            );
        }
        let value: Value = serde_json::from_str(&text)
            .with_context(|| format!("invalid JSON from LLM: {}", truncate(&text, 400)))?;
        self.parse_response(&value)
    }

    async fn stream_request(
        &self,
        request: &LlmRequest,
        sink: &dyn LlmEventSink,
        include_usage: bool,
    ) -> Result<LlmResponse, StreamFailure> {
        let body = self.request_body(request, true, include_usage);
        let endpoint = self.endpoint();
        let mut http = self.client.post(&endpoint).json(&body);
        if let Some(api_key) = &self.cfg.api_key {
            http = http.bearer_auth(api_key);
        }
        let mut response = http
            .send()
            .await
            .map_err(|e| StreamFailure::Other(anyhow!("POST {endpoint}: {e}")))?;
        let status = response.status();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            return Err(StreamFailure::Http {
                status: status.as_u16(),
                body: truncate(&text, 800),
            });
        }

        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("");
        if !content_type.contains("text/event-stream") {
            // Some servers ignore `stream` and return a normal JSON response.
            let text = response
                .text()
                .await
                .map_err(|e| StreamFailure::Other(anyhow!("read LLM response body: {e}")))?;
            let value: Value = serde_json::from_str(&text).map_err(|e| {
                StreamFailure::Other(anyhow!(
                    "invalid JSON from LLM: {e}: {}",
                    truncate(&text, 400)
                ))
            })?;
            let response = self.parse_response(&value).map_err(StreamFailure::Other)?;
            emit_fallback(&response, sink);
            return Ok(response);
        }

        let mut decoder = SseDecoder::new();
        let mut assembler = StreamAssembler::new(sink);
        let mut saw_event = false;
        let mut done = false;
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| StreamFailure::Other(anyhow!("read LLM stream: {e}")))?
        {
            for data in decoder.push(&chunk) {
                if data == "[DONE]" {
                    done = true;
                    break;
                }
                match serde_json::from_str::<Value>(&data) {
                    Ok(value) => {
                        saw_event = true;
                        assembler.push(&value).map_err(StreamFailure::Other)?;
                    }
                    Err(error) => {
                        tracing::debug!(%error, "skipping malformed SSE payload");
                    }
                }
            }
            if done {
                break;
            }
        }
        if !done {
            for data in decoder.finish() {
                if data == "[DONE]" {
                    continue;
                }
                if let Ok(value) = serde_json::from_str::<Value>(&data) {
                    saw_event = true;
                    assembler.push(&value).map_err(StreamFailure::Other)?;
                }
            }
        }
        if !saw_event {
            return Err(StreamFailure::Other(anyhow!(
                "LLM stream returned no events"
            )));
        }
        let response = assembler.into_response();
        sink.emit(LlmStreamEvent::Finished {
            finish_reason: response.finish_reason,
            usage: response.usage,
        });
        Ok(response)
    }

    async fn non_streaming_fallback(
        &self,
        request: &LlmRequest,
        sink: &dyn LlmEventSink,
    ) -> Result<LlmResponse> {
        let response = self.complete_request(request).await?;
        emit_fallback(&response, sink);
        Ok(response)
    }
}

enum StreamFailure {
    Http { status: u16, body: String },
    Other(anyhow::Error),
}

impl StreamFailure {
    fn into_anyhow(self) -> anyhow::Error {
        match self {
            StreamFailure::Http { status, body } => {
                anyhow!("LLM server returned HTTP {status}: {body}")
            }
            StreamFailure::Other(error) => error,
        }
    }
}

fn emit_fallback(response: &LlmResponse, sink: &dyn LlmEventSink) {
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
}

fn message_json(message: &ChatMessage) -> Value {
    match message {
        ChatMessage::System { content } => json!({"role": "system", "content": content}),
        ChatMessage::User { content } => json!({"role": "user", "content": content}),
        ChatMessage::Assistant {
            content,
            tool_calls,
        } => {
            let mut value = json!({"role": "assistant", "content": content});
            if !tool_calls.is_empty() {
                let calls: Vec<Value> = tool_calls
                    .iter()
                    .map(|call| {
                        json!({
                            "id": call.id,
                            "type": "function",
                            "function": {
                                "name": call.name,
                                "arguments": serde_json::to_string(&call.arguments)
                                    .unwrap_or_else(|_| "{}".to_string()),
                            }
                        })
                    })
                    .collect();
                value["tool_calls"] = json!(calls);
            }
            value
        }
        ChatMessage::Tool {
            tool_call_id,
            content,
        } => json!({
            "role": "tool",
            "tool_call_id": tool_call_id,
            "content": content,
        }),
    }
}

fn content_to_string(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(text)) => {
            if text.is_empty() {
                None
            } else {
                Some(text.clone())
            }
        }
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

fn parse_tool_call(value: &Value, index: usize) -> Result<ToolCall> {
    let id = value
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("call_{index}"));
    let function = value
        .get("function")
        .ok_or_else(|| anyhow!("tool_call has no function object"))?;
    let name = function
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("tool_call has no function.name"))?;
    let arguments = match function.get("arguments") {
        Some(Value::String(raw)) => {
            serde_json::from_str(raw).unwrap_or_else(|_| Value::String(raw.clone()))
        }
        Some(value) => value.clone(),
        None => json!({}),
    };
    Ok(ToolCall {
        id,
        name: name.to_string(),
        arguments,
    })
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client(base_url: &str) -> OpenAiCompatibleClient {
        OpenAiCompatibleClient::new(OpenAiConfig::new(base_url, "test")).unwrap()
    }

    #[test]
    fn ollama_tags_endpoint_only_for_local_ollama() {
        assert_eq!(
            client("http://localhost:11434/v1").ollama_tags_endpoint(),
            Some("http://localhost:11434/api/tags".to_string())
        );
        assert_eq!(
            client("http://127.0.0.1:11434").ollama_tags_endpoint(),
            Some("http://127.0.0.1:11434/api/tags".to_string())
        );
        assert_eq!(
            client("http://localhost:11434/v1/chat/completions").ollama_tags_endpoint(),
            Some("http://localhost:11434/api/tags".to_string())
        );
        assert_eq!(
            client("http://ollama.local:11434/v1").ollama_tags_endpoint(),
            Some("http://ollama.local:11434/api/tags".to_string())
        );
        assert!(
            client("https://ollama.com/v1")
                .ollama_tags_endpoint()
                .is_none()
        );
        assert!(
            client("http://localhost:8080/v1")
                .ollama_tags_endpoint()
                .is_none()
        );
        assert!(
            client("https://api.example.com/v1")
                .ollama_tags_endpoint()
                .is_none()
        );
    }

    #[test]
    fn parses_ollama_tags_metadata() {
        let body = r#"{
            "models": [
                {
                    "name": "deepseek-v4-pro:cloud",
                    "model": "deepseek-v4-pro:cloud",
                    "details": {
                        "family": "deepseek",
                        "parameter_size": "1.65T",
                        "quantization_level": "FP8",
                        "context_length": 1048576
                    },
                    "capabilities": ["completion", "tools", "thinking"]
                },
                {
                    "name": "plain:1b",
                    "details": {"family": "", "parameter_size": "", "context_length": 8192}
                }
            ]
        }"#;
        let metadata = OpenAiCompatibleClient::parse_ollama_tags(body).unwrap();
        assert_eq!(metadata.len(), 2);
        assert_eq!(metadata[0].id, "deepseek-v4-pro:cloud");
        assert_eq!(metadata[0].family.as_deref(), Some("deepseek"));
        assert_eq!(metadata[0].context_length, Some(1_048_576));
        assert_eq!(metadata[0].parameter_size.as_deref(), Some("1.65T"));
        assert_eq!(metadata[0].quantization.as_deref(), Some("FP8"));
        assert_eq!(
            metadata[0].capabilities.as_ref().unwrap(),
            &vec![
                "completion".to_string(),
                "tools".to_string(),
                "thinking".to_string()
            ]
        );
        assert_eq!(metadata[1].id, "plain:1b");
        assert_eq!(metadata[1].family, None);
        assert_eq!(metadata[1].parameter_size, None);
        assert_eq!(metadata[1].capabilities, None);
    }

    #[test]
    fn parses_model_info_context_length() {
        let body = r#"{"models":[{"name":"x:1b","model_info":{"general.architecture":"x","x.context_length":32768}}]}"#;
        let metadata = OpenAiCompatibleClient::parse_ollama_tags(body).unwrap();
        assert_eq!(metadata[0].context_length, Some(32_768));
    }
}

#[async_trait::async_trait]
impl LlmClient for OpenAiCompatibleClient {
    async fn complete(&self, request: &LlmRequest) -> Result<LlmResponse> {
        self.complete_request(request).await
    }

    async fn stream_complete(
        &self,
        request: &LlmRequest,
        sink: &dyn LlmEventSink,
    ) -> Result<LlmResponse> {
        if !self.cfg.streaming {
            return self.non_streaming_fallback(request, sink).await;
        }

        match self.stream_request(request, sink, true).await {
            Ok(response) => Ok(response),
            Err(StreamFailure::Http { status, body }) if matches!(status, 400 | 422) => {
                let lower = body.to_ascii_lowercase();
                if lower.contains("stream_options") {
                    match self.stream_request(request, sink, false).await {
                        Ok(response) => Ok(response),
                        Err(StreamFailure::Http { status, .. }) if matches!(status, 400 | 422) => {
                            self.non_streaming_fallback(request, sink).await
                        }
                        Err(other) => Err(other.into_anyhow()),
                    }
                } else if lower.contains("stream") || lower.contains("unsupported") {
                    self.non_streaming_fallback(request, sink).await
                } else {
                    Err(StreamFailure::Http { status, body }.into_anyhow())
                }
            }
            Err(other) => Err(other.into_anyhow()),
        }
    }

    async fn list_model_metadata(&self) -> Result<Vec<ModelMetadata>> {
        self.fetch_ollama_metadata().await
    }

    async fn list_models(&self) -> Result<Vec<String>> {
        let endpoint = self.models_endpoint();
        let mut http = self.client.get(&endpoint).timeout(Duration::from_secs(2));
        if let Some(api_key) = &self.cfg.api_key {
            http = http.bearer_auth(api_key);
        }
        let response = http
            .send()
            .await
            .with_context(|| format!("GET {endpoint}"))?;
        let status = response.status();
        let text = response.text().await.context("read models response")?;
        if !status.is_success() {
            bail!(
                "models endpoint returned HTTP {status}: {}",
                truncate(&text, 400)
            );
        }
        let value: Value = serde_json::from_str(&text)
            .with_context(|| format!("invalid models JSON: {}", truncate(&text, 300)))?;
        Ok(value
            .get("data")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.get("id").and_then(Value::as_str).map(str::to_string))
                    .collect()
            })
            .unwrap_or_default())
    }
}
