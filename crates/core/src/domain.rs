use crate::ids::{NodeId, SessionId, TenantId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

pub const SCHEMA_VERSION: u16 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MemoryKind {
    Episodic,
    Biographical,
    CoreAnchor,
    EraSummary,
}

impl MemoryKind {
    pub fn as_u8(self) -> u8 {
        match self {
            MemoryKind::Episodic => 0,
            MemoryKind::Biographical => 1,
            MemoryKind::CoreAnchor => 2,
            MemoryKind::EraSummary => 3,
        }
    }
    pub fn from_u8(b: u8) -> Option<Self> {
        Some(match b {
            0 => MemoryKind::Episodic,
            1 => MemoryKind::Biographical,
            2 => MemoryKind::CoreAnchor,
            3 => MemoryKind::EraSummary,
            _ => return None,
        })
    }
    pub fn as_str(self) -> &'static str {
        match self {
            MemoryKind::Episodic => "Episodic",
            MemoryKind::Biographical => "Biographical",
            MemoryKind::CoreAnchor => "CoreAnchor",
            MemoryKind::EraSummary => "EraSummary",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.to_ascii_lowercase().as_str() {
            "episodic" => MemoryKind::Episodic,
            "biographical" | "biography" => MemoryKind::Biographical,
            "coreanchor" | "core_anchor" | "core" => MemoryKind::CoreAnchor,
            "erasummary" | "era_summary" | "era" => MemoryKind::EraSummary,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EdgeKind {
    Semantic,
    NextInTimeline,
    Summarizes,
}

impl EdgeKind {
    pub fn as_u8(self) -> u8 {
        match self {
            EdgeKind::Semantic => 0,
            EdgeKind::NextInTimeline => 1,
            EdgeKind::Summarizes => 2,
        }
    }
    pub fn from_u8(b: u8) -> Option<Self> {
        Some(match b {
            0 => EdgeKind::Semantic,
            1 => EdgeKind::NextInTimeline,
            2 => EdgeKind::Summarizes,
            _ => return None,
        })
    }
    pub fn as_str(self) -> &'static str {
        match self {
            EdgeKind::Semantic => "Semantic",
            EdgeKind::NextInTimeline => "NextInTimeline",
            EdgeKind::Summarizes => "Summarizes",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.to_ascii_lowercase().as_str() {
            "semantic" => EdgeKind::Semantic,
            "nextintimeline" | "next_in_timeline" | "timeline" => EdgeKind::NextInTimeline,
            "summarizes" | "summary" => EdgeKind::Summarizes,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Provenance {
    /// Model-issued commit executed inside the tool loop, before the final answer.
    Reasoning,
    /// Auto-extracted from chat history after the turn.
    Conversation,
    /// Produced by hot-buffer or era summarization.
    Compaction,
    /// Explicit promotion of a working-memory note.
    Promotion,
    /// Bulk import.
    Import,
}

impl Provenance {
    pub fn as_str(self) -> &'static str {
        match self {
            Provenance::Reasoning => "Reasoning",
            Provenance::Conversation => "Conversation",
            Provenance::Compaction => "Compaction",
            Provenance::Promotion => "Promotion",
            Provenance::Import => "Import",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct YearSpan {
    pub start: i32,
    pub end: i32,
}

impl YearSpan {
    pub fn new(start: i32, end: i32) -> Self {
        Self {
            start: start.min(end),
            end: start.max(end),
        }
    }
    pub fn contains(self, year: i32) -> bool {
        year >= self.start && year <= self.end
    }
    pub fn overlaps(self, other: YearSpan) -> bool {
        self.start <= other.end && other.start <= self.end
    }
    pub fn overlap_ratio(self, other: YearSpan) -> f32 {
        let start = self.start.max(other.start);
        let end = self.end.min(other.end);
        if end < start {
            0.0
        } else {
            let inter = (end - start + 1) as f32;
            let union = (self.end.max(other.end) - self.start.min(other.start) + 1) as f32;
            inter / union.max(1.0)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct YearRange {
    pub start: i32,
    pub end: i32,
}

impl YearRange {
    pub fn new(start: i32, end: i32) -> Self {
        Self {
            start: start.min(end),
            end: start.max(end),
        }
    }
    pub fn contains(self, year: i32) -> bool {
        year >= self.start && year <= self.end
    }
    pub fn as_span(self) -> YearSpan {
        YearSpan::new(self.start, self.end)
    }
    /// A node matches when its event year is in range, or its era span overlaps.
    /// Undated non-anchor nodes are excluded from a dated query.
    pub fn matches_node(self, node: &MemoryNode) -> bool {
        if let Some(y) = node.event_year {
            return self.contains(y);
        }
        if let Some(span) = node.span {
            return span.overlaps(self.as_span());
        }
        matches!(node.kind, MemoryKind::CoreAnchor | MemoryKind::Biographical)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MemoryNode {
    pub schema_version: u16,
    pub id: NodeId,
    pub tenant_id: TenantId,
    pub kind: MemoryKind,
    pub provenance: Provenance,
    pub content: String,
    pub event_year: Option<i32>,
    pub span: Option<YearSpan>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    /// Effective salience at the last reinforcement.
    pub salience_anchor: f32,
    pub last_reinforced_at_ms: i64,
    pub access_count: u32,
    pub source_turn_ids: Vec<Uuid>,
}

impl MemoryNode {
    pub fn new(
        tenant_id: TenantId,
        id: NodeId,
        kind: MemoryKind,
        provenance: Provenance,
        content: impl Into<String>,
        event_year: Option<i32>,
        span: Option<YearSpan>,
        now_ms: i64,
    ) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            id,
            tenant_id,
            kind,
            provenance,
            content: content.into(),
            event_year,
            span,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
            salience_anchor: 0.0,
            last_reinforced_at_ms: now_ms,
            access_count: 0,
            source_turn_ids: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MemoryEdge {
    pub tenant_id: TenantId,
    pub from: NodeId,
    pub to: NodeId,
    pub kind: EdgeKind,
    pub weight: f32,
    pub created_at_ms: i64,
}

impl MemoryEdge {
    pub fn new(
        tenant_id: TenantId,
        from: NodeId,
        to: NodeId,
        kind: EdgeKind,
        weight: f32,
        now_ms: i64,
    ) -> Self {
        Self {
            tenant_id,
            from,
            to,
            kind,
            weight,
            created_at_ms: now_ms,
        }
    }
    pub fn other(&self, node: NodeId) -> NodeId {
        if self.from == node {
            self.to
        } else {
            self.from
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Scratchpad {
    pub tenant_id: TenantId,
    pub version: u64,
    pub sections: BTreeMap<String, String>,
    pub token_count: usize,
    pub updated_at_ms: i64,
}

impl Scratchpad {
    pub fn empty(tenant_id: TenantId) -> Self {
        Self {
            tenant_id,
            version: 0,
            sections: BTreeMap::new(),
            token_count: 0,
            updated_at_ms: 0,
        }
    }
    pub fn render(&self) -> String {
        let mut out = String::new();
        for (name, body) in &self.sections {
            out.push_str("## ");
            out.push_str(name);
            out.push('\n');
            out.push_str(body);
            if !body.ends_with('\n') {
                out.push('\n');
            }
        }
        out
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Turn {
    pub id: Uuid,
    pub role: Role,
    pub content: String,
    pub token_count: usize,
    pub tool_name: Option<String>,
    pub created_at_ms: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HotBuffer {
    pub tenant_id: TenantId,
    pub session_id: SessionId,
    pub version: u64,
    pub turns: Vec<Turn>,
    pub token_count: usize,
    pub updated_at_ms: i64,
}

impl HotBuffer {
    pub fn empty(tenant_id: TenantId, session_id: SessionId) -> Self {
        Self {
            tenant_id,
            session_id,
            version: 0,
            turns: Vec::new(),
            token_count: 0,
            updated_at_ms: 0,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct NodeFilter {
    pub kinds: Vec<MemoryKind>,
    pub provenance: Option<Provenance>,
    pub year_range: Option<YearRange>,
}

impl NodeFilter {
    pub fn matches(&self, node: &MemoryNode) -> bool {
        if !self.kinds.is_empty() && !self.kinds.contains(&node.kind) {
            return false;
        }
        if let Some(p) = self.provenance {
            if node.provenance != p {
                return false;
            }
        }
        if let Some(r) = self.year_range {
            if !r.matches_node(node) {
                return false;
            }
        }
        true
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct StoreStats {
    pub nodes: usize,
    pub edges: usize,
    pub vectors: usize,
}
