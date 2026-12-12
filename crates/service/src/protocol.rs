use serde::Deserialize;
use serde_json::{Value, json};

pub const PROTOCOL_VERSION: u16 = 1;

#[derive(Clone, Debug, Deserialize)]
pub struct RequestEnvelope {
    #[serde(default)]
    pub v: u16,
    pub id: String,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

pub fn ok(id: &str, result: Value) -> String {
    json!({"v": PROTOCOL_VERSION, "id": id, "ok": true, "result": result}).to_string()
}

pub fn error(id: &str, code: &str, message: &str, retryable: bool) -> String {
    json!({
        "v": PROTOCOL_VERSION,
        "id": id,
        "ok": false,
        "error": {"code": code, "message": message, "retryable": retryable}
    })
    .to_string()
}

pub fn event(id: &str, name: &str, data: Value) -> String {
    json!({"v": PROTOCOL_VERSION, "id": id, "event": name, "data": data}).to_string()
}
