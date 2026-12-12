use rustybot_core::llm::{ChatMessage, FinishReason, LlmClient, LlmRequest, ToolSpec};
use rustybot_core::openai::{OpenAiCompatibleClient, OpenAiConfig};
use serde_json::json;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

fn mock_server(status: &'static str, body: &'static str) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
    let addr = listener.local_addr().expect("local addr");
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let mut buffer = [0u8; 16384];
        let _ = stream.read(&mut buffer);
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream
            .write_all(response.as_bytes())
            .expect("write response");
    });
    (format!("http://{}/v1", addr), handle)
}

fn client(base_url: String) -> OpenAiCompatibleClient {
    let mut cfg = OpenAiConfig::new(base_url, "mock-model");
    cfg.max_tokens = Some(128);
    OpenAiCompatibleClient::new(cfg).expect("client")
}

#[tokio::test]
async fn parses_plain_answer() {
    let (base, handle) = mock_server(
        "200 OK",
        r#"{"choices":[{"message":{"role":"assistant","content":"hello"},"finish_reason":"stop"}]}"#,
    );
    let response = client(base)
        .complete(&LlmRequest {
            messages: vec![ChatMessage::User {
                content: "hi".to_string(),
            }],
            tools: vec![],
        })
        .await
        .expect("complete");
    assert_eq!(response.message.content(), Some("hello"));
    assert_eq!(response.finish_reason, FinishReason::Stop);
    assert!(response.tool_calls.is_empty());
    handle.join().unwrap();
}

#[tokio::test]
async fn parses_tool_call_and_arguments() {
    let (base, handle) = mock_server(
        "200 OK",
        r#"{"choices":[{"message":{"role":"assistant","content":null,"tool_calls":[{"id":"call_1","type":"function","function":{"name":"memory_recall","arguments":"{\"query\":\"kyoto\",\"mode\":\"focused\"}"}}]},"finish_reason":"tool_calls"}]}"#,
    );
    let tools = vec![ToolSpec {
        name: "memory_recall".to_string(),
        description: "retrieve".to_string(),
        parameters: json!({"type": "object"}),
    }];
    let response = client(base)
        .complete(&LlmRequest {
            messages: vec![ChatMessage::User {
                content: "hi".to_string(),
            }],
            tools,
        })
        .await
        .expect("complete");
    assert_eq!(response.finish_reason, FinishReason::ToolCalls);
    assert_eq!(response.tool_calls.len(), 1);
    assert_eq!(response.tool_calls[0].id, "call_1");
    assert_eq!(response.tool_calls[0].name, "memory_recall");
    assert_eq!(response.tool_calls[0].arguments["query"], "kyoto");
    assert_eq!(response.tool_calls[0].arguments["mode"], "focused");
    handle.join().unwrap();
}

#[tokio::test]
async fn errors_on_http_failure() {
    let (base, handle) = mock_server(
        "500 Internal Server Error",
        r#"{"error":{"message":"boom"}}"#,
    );
    let result = client(base)
        .complete(&LlmRequest {
            messages: vec![ChatMessage::User {
                content: "hi".to_string(),
            }],
            tools: vec![],
        })
        .await;
    let error = result.expect_err("HTTP 500 must error");
    let text = format!("{error:#}");
    assert!(text.contains("500"), "unexpected error: {text}");
    handle.join().unwrap();
}
