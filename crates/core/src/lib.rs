//! `rustybot-core` — the production memory + agent engine.
//!
//! This crate owns the tenant-isolated memory graph, scratchpad, retrieval,
//! provenance/salience, the agent tool loop, and the OpenAI-compatible client.

pub mod agent;
pub mod agent_events;
pub mod ambient;
pub mod assets;
pub mod domain;
pub mod embed;
pub mod engine;
pub mod fake_llm;
pub mod ids;
pub mod llm;
pub mod memory;
pub mod model_catalog;
pub mod model_tokenizers;
pub mod openai;
pub mod paths;
pub mod prompt;
pub mod retrieval;
pub mod salience;
pub mod scratchpad;
pub mod settings;
pub mod sse;
pub mod store;
pub mod tokenizer;
pub mod transcript;

pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
