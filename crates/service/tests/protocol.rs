use rustybot_service::{fake, server};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

async fn send(writer: &mut OwnedWriteHalf, id: &str, method: &str, params: Value) {
    let line = json!({"v": 1, "id": id, "method": method, "params": params}).to_string();
    writer.write_all(line.as_bytes()).await.unwrap();
    writer.write_all(b"\n").await.unwrap();
}

async fn read_line(reader: &mut BufReader<OwnedReadHalf>) -> Value {
    let mut line = String::new();
    let read = reader.read_line(&mut line).await.unwrap();
    assert!(read > 0, "server closed the connection");
    serde_json::from_str(&line).unwrap()
}

async fn connect(path: &PathBuf) -> UnixStream {
    for _ in 0..100 {
        if let Ok(stream) = UnixStream::connect(path).await {
            return stream;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("could not connect to {}", path.display());
}

#[tokio::test]
async fn service_protocol_end_to_end() {
    let socket = std::env::temp_dir().join(format!("rustybot-test-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&socket);
    let engine = Arc::new(fake::build_engine().await.expect("fake engine"));
    let shutdown = CancellationToken::new();
    let server_token = shutdown.clone();
    let socket_for_server = socket.clone();
    let server =
        tokio::spawn(async move { server::run(socket_for_server, engine, server_token).await });

    let stream = connect(&socket).await;
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);

    send(&mut write_half, "p1", "ping", json!({})).await;
    let ping = read_line(&mut reader).await;
    assert_eq!(ping["id"], "p1");
    assert_eq!(ping["result"]["pong"], true);

    send(
        &mut write_half,
        "s1",
        "memory_search",
        json!({"query": "Kyoto", "limit": 5}),
    )
    .await;
    let search = read_line(&mut reader).await;
    assert_eq!(search["id"], "s1");
    assert!(
        !search["result"]["results"].as_array().unwrap().is_empty(),
        "memory search should find Kyoto: {search}"
    );

    send(
        &mut write_half,
        "c1",
        "chat",
        json!({"message": "What do you remember about Kyoto?"}),
    )
    .await;
    let mut saw_delta = false;
    let terminal = loop {
        let value = read_line(&mut reader).await;
        if value["id"] != "c1" {
            continue;
        }
        if value.get("event").is_some() {
            let event = &value["data"];
            if event["type"] == "assistant_delta" {
                saw_delta = true;
            }
        }
        if value.get("event") == Some(&json!("finished"))
            || value.get("event") == Some(&json!("cancelled"))
        {
            break value;
        }
    };
    assert_eq!(terminal["event"], "finished");
    assert!(saw_delta, "expected streamed assistant deltas");
    assert_eq!(
        terminal["data"]["final_answer"],
        "Here is what I remember about Kyoto."
    );

    send(&mut write_half, "t1", "transcript", json!({"limit": 50})).await;
    let transcript = read_line(&mut reader).await;
    let entries = transcript["result"]["entries"].as_array().unwrap();
    assert!(entries.iter().any(|entry| entry["entry"]["role"] == "user"));
    assert!(entries.iter().any(|entry| entry["entry"]["role"] == "tool"));
    assert!(
        entries
            .iter()
            .any(|entry| entry["entry"]["role"] == "assistant")
    );

    send(&mut write_half, "st1", "stats", json!({})).await;
    let stats = read_line(&mut reader).await;
    assert!(stats["result"]["nodes"].as_u64().unwrap() >= 4);

    send(&mut write_half, "sc1", "scratchpad", json!({})).await;
    let scratchpad = read_line(&mut reader).await;
    assert_eq!(scratchpad["result"]["budget_tokens"], 1000);

    // Cancel a streaming turn by turn id.
    let turn_id = Uuid::now_v7();
    send(
        &mut write_half,
        "c2",
        "chat",
        json!({"message": "Tell me more", "turn_id": turn_id}),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    send(
        &mut write_half,
        "x1",
        "cancel",
        json!({"turn_id": turn_id.to_string()}),
    )
    .await;
    let mut cancelled = false;
    loop {
        let value = read_line(&mut reader).await;
        if value["id"] != "c2" {
            continue;
        }
        if value.get("event") == Some(&json!("cancelled")) {
            cancelled = true;
            break;
        }
        if value.get("event") == Some(&json!("finished")) {
            break;
        }
    }
    assert!(cancelled, "expected the turn to be cancelled");

    send(&mut write_half, "cv1", "conversation", json!({"limit": 50})).await;
    let conversation = read_line(&mut reader).await;
    let entries = conversation["result"]["entries"].as_array().unwrap();
    assert!(
        !entries.is_empty(),
        "conversation should merge the session transcript"
    );
    assert!(entries.iter().any(|entry| entry["entry"]["role"] == "user"));
    assert!(
        entries
            .iter()
            .any(|entry| entry["entry"]["role"] == "assistant")
    );

    send(&mut write_half, "m1", "models", json!({"probe": false})).await;
    let models = read_line(&mut reader).await;
    let catalog = models["result"]["catalog"].as_array().unwrap();
    assert!(!catalog.is_empty(), "models should seed the current model");
    assert_eq!(
        catalog
            .iter()
            .find(|model| model["is_current"] == true)
            .unwrap()["id"],
        "beam:cloud"
    );

    send(
        &mut write_half,
        "u1",
        "update_settings",
        json!({"model": "gemma3:4b"}),
    )
    .await;
    let updated = read_line(&mut reader).await;
    assert_eq!(updated["result"]["settings"]["model"], "gemma3:4b");
    assert_eq!(updated["result"]["settings"]["context_window"], 131_072);
    // The fake uses the non-registry `char` tokenizer, which is preserved.
    assert_eq!(updated["result"]["settings"]["tokenizer"], "char");

    send(&mut write_half, "p2", "ping", json!({})).await;
    let ping = read_line(&mut reader).await;
    assert_eq!(ping["result"]["engine"]["model"], "gemma3:4b");
    assert_eq!(ping["result"]["engine"]["context_window"], 131_072);

    send(
        &mut write_half,
        "u2",
        "update_settings",
        json!({
            "bot_name": "Ada",
            "system_prompt": "You are {bot_name}, a biographer.",
        }),
    )
    .await;
    let identity = read_line(&mut reader).await;
    assert_eq!(identity["result"]["settings"]["bot_name"], "Ada");
    assert_eq!(
        identity["result"]["settings"]["system_prompt"],
        "You are {bot_name}, a biographer."
    );
    assert_eq!(identity["result"]["default_bot_name"], "Rusty");
    assert!(
        identity["result"]["default_system_prompt"]
            .as_str()
            .unwrap()
            .contains("{bot_name}")
    );
    assert!(
        identity["result"]["max_system_prompt_chars"]
            .as_u64()
            .unwrap()
            > 0
    );

    send(
        &mut write_half,
        "u3",
        "update_settings",
        json!({"language": "fr"}),
    )
    .await;
    let french = read_line(&mut reader).await;
    assert_eq!(french["result"]["settings"]["language"], "fr");
    assert!(
        french["result"]["settings"]["system_prompt"]
            .as_str()
            .unwrap()
            .contains("biographe")
    );
    assert_eq!(french["result"]["default_bot_name"], "Rusty");
    assert!(
        french["result"]["default_system_prompt"]
            .as_str()
            .unwrap()
            .contains("{bot_name}")
    );

    send(
        &mut write_half,
        "u4",
        "update_settings",
        json!({"language": "en"}),
    )
    .await;
    let english = read_line(&mut reader).await;
    assert_eq!(english["result"]["settings"]["language"], "en");

    send(&mut write_half, "h1", "shutdown", json!({})).await;
    let shutdown_response = read_line(&mut reader).await;
    assert_eq!(shutdown_response["result"]["ok"], true);

    let result = tokio::time::timeout(Duration::from_secs(5), server)
        .await
        .expect("server shutdown timed out")
        .expect("server task");
    result.expect("server run");
    assert!(!socket.exists(), "socket should be removed on shutdown");
}
