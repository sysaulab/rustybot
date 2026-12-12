use crate::domain::{
    EdgeKind, HotBuffer, MemoryEdge, MemoryKind, MemoryNode, NodeFilter, Scratchpad, StoreStats,
    YearSpan,
};
use crate::embed::normalize;
use crate::ids::{NodeId, SessionId, TenantId};
use crate::transcript::{SessionMeta, StoredTranscriptEntry, TranscriptEntry};
use serde::{Deserialize, Serialize};

pub mod mem_store;
pub mod redb_store;

pub use mem_store::MemStore;
pub use redb_store::RedbStore;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("backend error: {0}")]
    Backend(String),
    #[error("decode error: {0}")]
    Decode(String),
    #[error("tenant mismatch: expected {expected}, got {got}")]
    TenantMismatch { expected: TenantId, got: TenantId },
    #[error("node not found: {0}")]
    NotFound(NodeId),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

pub type StoreResult<T> = Result<T, StoreError>;

pub struct NodeWrite<'a> {
    pub node: &'a MemoryNode,
    pub embedding: Option<&'a [f32]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Out,
    In,
    Both,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CasOutcome {
    Ok,
    Conflict { current_version: u64 },
}

#[derive(Clone, Debug)]
pub struct VectorHeader {
    pub node_id: NodeId,
    pub kind: MemoryKind,
    pub event_year: Option<i32>,
    pub span: Option<YearSpan>,
    pub dim: u16,
}

impl VectorHeader {
    pub fn from_node(node: &MemoryNode, dim: usize) -> Self {
        Self {
            node_id: node.id,
            kind: node.kind,
            event_year: node.event_year,
            span: node.span,
            dim: dim as u16,
        }
    }
}

pub const VECTOR_HEADER_LEN: usize = 16;

pub fn encode_vector(header: &VectorHeader, data: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(VECTOR_HEADER_LEN + data.len() * 4);
    out.extend_from_slice(&header.dim.to_le_bytes());
    out.push(header.kind.as_u8());
    let mut flags = 0u8;
    if header.event_year.is_some() {
        flags |= 1;
    }
    if header.span.is_some() {
        flags |= 2;
    }
    out.push(flags);
    out.extend_from_slice(&header.event_year.unwrap_or(0).to_le_bytes());
    let (ss, se) = header.span.map(|s| (s.start, s.end)).unwrap_or((0, 0));
    out.extend_from_slice(&ss.to_le_bytes());
    out.extend_from_slice(&se.to_le_bytes());
    for f in data {
        out.extend_from_slice(&f.to_le_bytes());
    }
    out
}

pub fn decode_vector(node_id: NodeId, bytes: &[u8]) -> StoreResult<(VectorHeader, Vec<f32>)> {
    if bytes.len() < VECTOR_HEADER_LEN {
        return Err(StoreError::Decode("vector header too short".into()));
    }
    let dim = u16::from_le_bytes([bytes[0], bytes[1]]) as usize;
    let kind = MemoryKind::from_u8(bytes[2])
        .ok_or_else(|| StoreError::Decode(format!("bad kind byte {}", bytes[2])))?;
    let flags = bytes[3];
    let event_year = i32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    let span_start = i32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    let span_end = i32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
    let expected = VECTOR_HEADER_LEN + dim * 4;
    if bytes.len() < expected {
        return Err(StoreError::Decode(format!(
            "vector data too short: {} < {}",
            bytes.len(),
            expected
        )));
    }
    let data = bytes[VECTOR_HEADER_LEN..expected]
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect();
    Ok((
        VectorHeader {
            node_id,
            kind,
            event_year: (flags & 1 != 0).then_some(event_year),
            span: (flags & 2 != 0).then_some(YearSpan::new(span_start, span_end)),
            dim: dim as u16,
        },
        data,
    ))
}

pub fn normalize_embedding(data: &mut [f32]) {
    normalize(data);
}

pub fn tenant_prefix(t: TenantId) -> [u8; 16] {
    t.to_bytes()
}

pub fn node_key(t: TenantId, id: NodeId) -> [u8; 32] {
    let mut k = [0u8; 32];
    k[..16].copy_from_slice(t.as_bytes());
    k[16..].copy_from_slice(id.as_bytes());
    k
}

pub fn vector_key(t: TenantId, id: NodeId) -> [u8; 32] {
    node_key(t, id)
}

pub fn scratchpad_key(t: TenantId) -> [u8; 16] {
    t.to_bytes()
}

pub fn hot_key(t: TenantId, s: SessionId) -> [u8; 32] {
    let mut k = [0u8; 32];
    k[..16].copy_from_slice(t.as_bytes());
    k[16..].copy_from_slice(s.as_bytes());
    k
}

pub fn session_key(t: TenantId, s: SessionId) -> [u8; 32] {
    hot_key(t, s)
}

pub fn transcript_prefix(t: TenantId, s: SessionId) -> [u8; 32] {
    hot_key(t, s)
}

pub fn transcript_key(t: TenantId, s: SessionId, seq: u64) -> [u8; 40] {
    let mut k = [0u8; 40];
    k[..16].copy_from_slice(t.as_bytes());
    k[16..32].copy_from_slice(s.as_bytes());
    k[32..].copy_from_slice(&seq.to_be_bytes());
    k
}

pub fn edge_out_key(t: TenantId, from: NodeId, kind: EdgeKind, to: NodeId) -> [u8; 49] {
    let mut k = [0u8; 49];
    k[..16].copy_from_slice(t.as_bytes());
    k[16..32].copy_from_slice(from.as_bytes());
    k[32] = kind.as_u8();
    k[33..].copy_from_slice(to.as_bytes());
    k
}

pub fn edge_in_key(t: TenantId, to: NodeId, kind: EdgeKind, from: NodeId) -> [u8; 49] {
    let mut k = [0u8; 49];
    k[..16].copy_from_slice(t.as_bytes());
    k[16..32].copy_from_slice(to.as_bytes());
    k[32] = kind.as_u8();
    k[33..].copy_from_slice(from.as_bytes());
    k
}

/// Smallest byte string greater than every string with `prefix`.
/// `None` means the prefix can be followed by any bytes (no upper bound).
pub fn upper_bound(prefix: &[u8]) -> Option<Vec<u8>> {
    let mut end = prefix.to_vec();
    for i in (0..end.len()).rev() {
        if end[i] != 0xFF {
            end[i] += 1;
            end.truncate(i + 1);
            return Some(end);
        }
    }
    None
}

/// Core persistence contract. Every method is scoped to one tenant.
pub trait MemoryStore: Send + Sync {
    fn put_node(&self, node: &MemoryNode, embedding: Option<&[f32]>) -> StoreResult<()>;
    fn put_nodes_bulk(&self, items: &[NodeWrite<'_>]) -> StoreResult<()> {
        for item in items {
            self.put_node(item.node, item.embedding)?;
        }
        Ok(())
    }
    fn get_node(&self, tenant: TenantId, id: NodeId) -> StoreResult<Option<MemoryNode>>;
    fn get_nodes(&self, tenant: TenantId, ids: &[NodeId]) -> StoreResult<Vec<MemoryNode>>;
    fn scan_nodes(
        &self,
        tenant: TenantId,
        filter: &NodeFilter,
        limit: usize,
    ) -> StoreResult<Vec<MemoryNode>>;

    fn put_edge(&self, edge: &MemoryEdge) -> StoreResult<()>;
    fn put_edges_bulk(&self, edges: &[MemoryEdge]) -> StoreResult<()> {
        for edge in edges {
            self.put_edge(edge)?;
        }
        Ok(())
    }
    /// Remove one directed edge. Idempotent: a missing edge is not an error.
    fn delete_edge(
        &self,
        tenant: TenantId,
        from: NodeId,
        to: NodeId,
        kind: EdgeKind,
    ) -> StoreResult<()>;
    /// Remove every edge of `kind` for `tenant` in both adjacency directions.
    /// The default is a portable fallback; backends override it so the purge
    /// happens in one transaction.
    fn delete_edges_of_kind(&self, tenant: TenantId, kind: EdgeKind) -> StoreResult<usize> {
        let nodes = self.scan_nodes(tenant, &NodeFilter::default(), usize::MAX)?;
        let mut removed = 0;
        for node in nodes {
            for edge in self.neighbors(tenant, node.id, Direction::Out, &[kind], usize::MAX)? {
                self.delete_edge(tenant, edge.from, edge.to, kind)?;
                removed += 1;
            }
        }
        Ok(removed)
    }
    fn neighbors(
        &self,
        tenant: TenantId,
        node: NodeId,
        dir: Direction,
        kinds: &[EdgeKind],
        limit: usize,
    ) -> StoreResult<Vec<MemoryEdge>>;

    fn get_vector(&self, tenant: TenantId, id: NodeId) -> StoreResult<Option<Vec<f32>>>;
    fn for_each_vector(
        &self,
        tenant: TenantId,
        visitor: &mut dyn FnMut(VectorHeader, &[u8]) -> StoreResult<()>,
    ) -> StoreResult<()>;

    fn get_scratchpad(&self, tenant: TenantId) -> StoreResult<Option<Scratchpad>>;
    fn cas_scratchpad(
        &self,
        tenant: TenantId,
        expected: Option<u64>,
        next: &Scratchpad,
    ) -> StoreResult<CasOutcome>;
    fn get_hot_buffer(
        &self,
        tenant: TenantId,
        session: SessionId,
    ) -> StoreResult<Option<HotBuffer>>;
    fn cas_hot_buffer(
        &self,
        tenant: TenantId,
        session: SessionId,
        expected: Option<u64>,
        next: &HotBuffer,
    ) -> StoreResult<CasOutcome>;

    fn get_session(&self, tenant: TenantId, session: SessionId)
    -> StoreResult<Option<SessionMeta>>;
    fn put_session(&self, meta: &SessionMeta) -> StoreResult<()>;
    fn list_sessions(&self, tenant: TenantId, limit: usize) -> StoreResult<Vec<SessionMeta>>;
    fn append_transcript(
        &self,
        tenant: TenantId,
        session: SessionId,
        entry: &TranscriptEntry,
    ) -> StoreResult<StoredTranscriptEntry>;
    fn transcript(
        &self,
        tenant: TenantId,
        session: SessionId,
        limit: usize,
        before_seq: Option<u64>,
    ) -> StoreResult<Vec<StoredTranscriptEntry>>;
    fn clear_transcript(&self, tenant: TenantId, session: SessionId) -> StoreResult<()>;
    fn delete_session(&self, tenant: TenantId, session: SessionId) -> StoreResult<()>;

    fn stats(&self, tenant: TenantId) -> StoreResult<StoreStats>;
    fn flush(&self) -> StoreResult<()>;

    fn node_count(&self, tenant: TenantId) -> StoreResult<usize> {
        Ok(self.stats(tenant)?.nodes)
    }
}
