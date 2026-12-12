use rustybot_core::agent::{AgentConfig, run_agent};
use rustybot_core::embed::HashEmbedder;
use rustybot_core::ids::{SessionId, TenantId};
use rustybot_core::openai::{OpenAiCompatibleClient, OpenAiConfig};
use rustybot_core::store::MemStore;
use rustybot_core::tokenizer::CharEstimator;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;

const TOOL_BODY: &str = r#"{"choices":[{"message":{"role":"assistant","content":null,"tool_calls":[{"id":"c1","type":"function","function":{"name":"memory_recall","arguments":"{\"query\":\"hello\"}"}}]},"finish_reason":"tool_calls"}]}"#;
const FINAL_BODY: &str = r#"{"choices":[{"message":{"role":"assistant","content":"done from the mock"},"finish_reason":"stop"}]}"#;

fn read_request(stream: &mut TcpStream) {
    let mut data = Vec::new();
    let mut buffer = [0u8; 4096];
    loop {
        let n = stream.read(&mut buffer).unwrap_or(0);
        if n == 0 {
            return;
        }
        data.extend_from_slice(&buffer[..n]);
        if let Some(pos) = data.windows(4).position(|window| window == b"\r\n\r\n") {
            let headers = String::from_utf8_lossy(&data[..pos]).to_ascii_lowercase();
            let length = headers
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
                .and_then(|value| value.trim().parse::<usize>().ok())
                .unwrap_or(0);
            let body_start = pos + 4;
            while data.len() < body_start + length {
                let n = stream.read(&mut buffer).unwrap_or(0);
                if n == 0 {
                    return;
                }
                data.extend_from_slice(&buffer[..n]);
            }
            return;
        }
    }
}

fn mock_server() -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    let handle = thread::spawn(move || {
        for body in [TOOL_BODY, FINAL_BODY] {
            let (mut stream, _) = listener.accept().expect("accept");
            read_request(&mut stream);
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).expect("write");
        }
    });
    (format!("http://{}/v1", addr), handle)
}

#[tokio::test]
async fn real_client_drives_the_agent_tool_loop() {
    let (base, handle) = mock_server();
    let store = MemStore::new();
    let embedder = HashEmbedder::new(64);
    let counter = CharEstimator;
    let client = OpenAiCompatibleClient::new(OpenAiConfig::new(base, "mock")).expect("client");
    let cfg = AgentConfig {
        hot_max_tokens: 1000,
        hot_keep_tokens: 500,
        ..Default::default()
    };

    let outcome = run_agent(
        &store,
        &embedder,
        &counter,
        &client,
        TenantId::fixed(1),
        SessionId::fixed(1),
        "hello",
        &cfg,
    )
    .await
    .expect("agent run");
    handle.join().unwrap();

    assert_eq!(outcome.final_answer.as_deref(), Some("done from the mock"));
    assert_eq!(outcome.tool_calls, 1);
    assert_eq!(outcome.recall_calls, 1);
    assert_eq!(outcome.iterations, 2);
}
