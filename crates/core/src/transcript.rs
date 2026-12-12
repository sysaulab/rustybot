//! Full conversation transcript, separate from the compacting hot buffer.
//!
//! The hot buffer is the prompt context and may roll off; the transcript is the
//! durable record the UI reloads, including tool calls, reasoning, usage-adjacent
//! metadata, compactions, and errors.

use crate::ids::{NodeId, SessionId, TenantId};
use crate::llm::{FinishReason, Usage};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const TRANSCRIPT_SCHEMA_VERSION: u16 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum TranscriptEntry {
    User {
        id: Uuid,
        content: String,
        token_count: usize,
        created_at_ms: i64,
    },
    Assistant {
        id: Uuid,
        content: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning: Option<String>,
        token_count: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        finish_reason: Option<FinishReason>,
        /// The model that produced this answer; absent in older transcripts.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default)]
        cancelled: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usage: Option<Usage>,
        created_at_ms: i64,
    },
    Tool {
        id: Uuid,
        call_id: String,
        name: String,
        arguments: serde_json::Value,
        result: serde_json::Value,
        ok: bool,
        duration_ms: u64,
        created_at_ms: i64,
    },
    Compaction {
        id: Uuid,
        node_id: NodeId,
        rolled_off: usize,
        tokens_before: usize,
        tokens_after: usize,
        created_at_ms: i64,
    },
    Error {
        id: Uuid,
        code: String,
        message: String,
        created_at_ms: i64,
    },
}

impl TranscriptEntry {
    pub fn created_at_ms(&self) -> i64 {
        match self {
            TranscriptEntry::User { created_at_ms, .. }
            | TranscriptEntry::Assistant { created_at_ms, .. }
            | TranscriptEntry::Tool { created_at_ms, .. }
            | TranscriptEntry::Compaction { created_at_ms, .. }
            | TranscriptEntry::Error { created_at_ms, .. } => *created_at_ms,
        }
    }

    pub fn preview(&self) -> String {
        match self {
            TranscriptEntry::User { content, .. } | TranscriptEntry::Assistant { content, .. } => {
                truncate(content, 120)
            }
            TranscriptEntry::Tool { name, ok, .. } => {
                format!("{name} ({})", if *ok { "ok" } else { "error" })
            }
            TranscriptEntry::Compaction { rolled_off, .. } => {
                format!("compacted {rolled_off} turns")
            }
            TranscriptEntry::Error { code, message, .. } => {
                truncate(&format!("{code}: {message}"), 120)
            }
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionMeta {
    pub tenant_id: TenantId,
    pub session_id: SessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub next_seq: u64,
    pub entry_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_preview: Option<String>,
    pub schema_version: u16,
}

impl SessionMeta {
    pub fn new(tenant_id: TenantId, session_id: SessionId, now_ms: i64) -> Self {
        Self {
            tenant_id,
            session_id,
            title: None,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
            next_seq: 1,
            entry_count: 0,
            last_preview: None,
            schema_version: TRANSCRIPT_SCHEMA_VERSION,
        }
    }

    pub fn info(&self) -> SessionInfo {
        SessionInfo {
            session_id: self.session_id,
            title: self.title.clone(),
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
            entry_count: self.entry_count,
            last_preview: self.last_preview.clone(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StoredTranscriptEntry {
    pub seq: u64,
    pub entry: TranscriptEntry,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionInfo {
    pub session_id: SessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub entry_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_preview: Option<String>,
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
