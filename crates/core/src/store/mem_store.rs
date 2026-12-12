use super::{
    CasOutcome, Direction, MemoryStore, NodeWrite, StoreError, StoreResult, VectorHeader,
    decode_vector, edge_in_key, edge_out_key, encode_vector, hot_key, node_key,
    normalize_embedding, scratchpad_key, session_key, tenant_prefix, transcript_key,
    transcript_prefix, vector_key,
};
use crate::domain::{
    EdgeKind, HotBuffer, MemoryEdge, MemoryNode, NodeFilter, Scratchpad, StoreStats,
};
use crate::ids::{NodeId, SessionId, TenantId};
use crate::transcript::{SessionMeta, StoredTranscriptEntry, TranscriptEntry};
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard};

#[derive(Default)]
struct MemState {
    nodes: HashMap<[u8; 32], MemoryNode>,
    vectors: HashMap<[u8; 32], Vec<u8>>,
    adj_out: HashMap<[u8; 49], MemoryEdge>,
    adj_in: HashMap<[u8; 49], MemoryEdge>,
    scratchpads: HashMap<[u8; 16], Scratchpad>,
    hot: HashMap<[u8; 32], HotBuffer>,
    sessions: HashMap<[u8; 32], SessionMeta>,
    transcripts: HashMap<[u8; 40], StoredTranscriptEntry>,
}

pub struct MemStore {
    state: Mutex<MemState>,
}

impl MemStore {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(MemState::default()),
        }
    }
    fn lock(&self) -> MutexGuard<'_, MemState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn store_vector(
        state: &mut MemState,
        node: &MemoryNode,
        embedding: Option<&[f32]>,
    ) -> StoreResult<()> {
        let vkey = vector_key(node.tenant_id, node.id);
        match embedding {
            Some(data) => {
                let mut data = data.to_vec();
                normalize_embedding(&mut data);
                let header = VectorHeader::from_node(node, data.len());
                state.vectors.insert(vkey, encode_vector(&header, &data));
            }
            None => {
                if let Some(existing) = state.vectors.get(&vkey) {
                    let (_, data) = decode_vector(node.id, existing)?;
                    let header = VectorHeader::from_node(node, data.len());
                    state.vectors.insert(vkey, encode_vector(&header, &data));
                }
            }
        }
        Ok(())
    }
}

impl Default for MemStore {
    fn default() -> Self {
        Self::new()
    }
}

impl MemoryStore for MemStore {
    fn put_node(&self, node: &MemoryNode, embedding: Option<&[f32]>) -> StoreResult<()> {
        let mut st = self.lock();
        st.nodes
            .insert(node_key(node.tenant_id, node.id), node.clone());
        Self::store_vector(&mut st, node, embedding)?;
        Ok(())
    }

    fn put_nodes_bulk(&self, items: &[NodeWrite<'_>]) -> StoreResult<()> {
        let mut st = self.lock();
        for item in items {
            st.nodes.insert(
                node_key(item.node.tenant_id, item.node.id),
                item.node.clone(),
            );
            Self::store_vector(&mut st, item.node, item.embedding)?;
        }
        Ok(())
    }

    fn get_node(&self, tenant: TenantId, id: NodeId) -> StoreResult<Option<MemoryNode>> {
        let st = self.lock();
        match st.nodes.get(&node_key(tenant, id)) {
            Some(n) if n.tenant_id != tenant => Err(StoreError::TenantMismatch {
                expected: tenant,
                got: n.tenant_id,
            }),
            Some(n) => Ok(Some(n.clone())),
            None => Ok(None),
        }
    }

    fn get_nodes(&self, tenant: TenantId, ids: &[NodeId]) -> StoreResult<Vec<MemoryNode>> {
        let st = self.lock();
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(n) = st.nodes.get(&node_key(tenant, *id)) {
                if n.tenant_id != tenant {
                    return Err(StoreError::TenantMismatch {
                        expected: tenant,
                        got: n.tenant_id,
                    });
                }
                out.push(n.clone());
            }
        }
        Ok(out)
    }

    fn scan_nodes(
        &self,
        tenant: TenantId,
        filter: &NodeFilter,
        limit: usize,
    ) -> StoreResult<Vec<MemoryNode>> {
        let st = self.lock();
        let prefix = tenant_prefix(tenant);
        let mut out: Vec<MemoryNode> = st
            .nodes
            .iter()
            .filter(|(k, _)| k.starts_with(&prefix))
            .map(|(_, n)| n)
            .filter(|n| n.tenant_id == tenant && filter.matches(n))
            .cloned()
            .collect();
        out.sort_by_key(|n| (n.event_year.unwrap_or(i32::MAX), n.created_at_ms, n.id));
        out.truncate(limit);
        Ok(out)
    }

    fn put_edge(&self, edge: &MemoryEdge) -> StoreResult<()> {
        let mut st = self.lock();
        st.adj_out.insert(
            edge_out_key(edge.tenant_id, edge.from, edge.kind, edge.to),
            edge.clone(),
        );
        st.adj_in.insert(
            edge_in_key(edge.tenant_id, edge.to, edge.kind, edge.from),
            edge.clone(),
        );
        Ok(())
    }

    fn delete_edge(
        &self,
        tenant: TenantId,
        from: NodeId,
        to: NodeId,
        kind: EdgeKind,
    ) -> StoreResult<()> {
        let mut st = self.lock();
        st.adj_out.remove(&edge_out_key(tenant, from, kind, to));
        st.adj_in.remove(&edge_in_key(tenant, to, kind, from));
        Ok(())
    }

    fn delete_edges_of_kind(&self, tenant: TenantId, kind: EdgeKind) -> StoreResult<usize> {
        let mut st = self.lock();
        let prefix = tenant_prefix(tenant);
        let kind_byte = kind.as_u8();
        let out_keys: Vec<[u8; 49]> = st
            .adj_out
            .keys()
            .filter(|key| key.starts_with(&prefix) && key[32] == kind_byte)
            .copied()
            .collect();
        let in_keys: Vec<[u8; 49]> = st
            .adj_in
            .keys()
            .filter(|key| key.starts_with(&prefix) && key[32] == kind_byte)
            .copied()
            .collect();
        for key in &out_keys {
            st.adj_out.remove(key);
        }
        for key in &in_keys {
            st.adj_in.remove(key);
        }
        Ok(out_keys.len())
    }

    fn neighbors(
        &self,
        tenant: TenantId,
        node: NodeId,
        dir: Direction,
        kinds: &[EdgeKind],
        limit: usize,
    ) -> StoreResult<Vec<MemoryEdge>> {
        let st = self.lock();
        let mut prefix = [0u8; 32];
        prefix[..16].copy_from_slice(tenant.as_bytes());
        prefix[16..].copy_from_slice(node.as_bytes());
        let mut seen: HashSet<[u8; 49]> = HashSet::new();
        let mut out = Vec::new();
        let kind_ok = |kind: EdgeKind| kinds.is_empty() || kinds.contains(&kind);

        let mut push = |key: [u8; 49], edge: &MemoryEdge| {
            if kind_ok(edge.kind) && seen.insert(key) && out.len() < limit {
                out.push(edge.clone());
            }
        };
        if matches!(dir, Direction::Out | Direction::Both) {
            for (k, e) in st.adj_out.iter() {
                if k.starts_with(&prefix) {
                    push(*k, e);
                }
            }
        }
        if matches!(dir, Direction::In | Direction::Both) {
            for (k, e) in st.adj_in.iter() {
                if k.starts_with(&prefix) {
                    push(*k, e);
                }
            }
        }
        Ok(out)
    }

    fn get_vector(&self, tenant: TenantId, id: NodeId) -> StoreResult<Option<Vec<f32>>> {
        let st = self.lock();
        match st.vectors.get(&vector_key(tenant, id)) {
            Some(bytes) => Ok(Some(decode_vector(id, bytes)?.1)),
            None => Ok(None),
        }
    }

    fn for_each_vector(
        &self,
        tenant: TenantId,
        visitor: &mut dyn FnMut(VectorHeader, &[u8]) -> StoreResult<()>,
    ) -> StoreResult<()> {
        let st = self.lock();
        let prefix = tenant_prefix(tenant);
        for (key, bytes) in st.vectors.iter() {
            if !key.starts_with(&prefix) {
                continue;
            }
            let id = NodeId::from_bytes(&key[16..32])
                .ok_or_else(|| StoreError::Decode("bad node id in vector key".into()))?;
            let (header, _) = decode_vector(id, bytes)?;
            visitor(header, &bytes[super::VECTOR_HEADER_LEN..])?;
        }
        Ok(())
    }

    fn get_scratchpad(&self, tenant: TenantId) -> StoreResult<Option<Scratchpad>> {
        Ok(self
            .lock()
            .scratchpads
            .get(&scratchpad_key(tenant))
            .cloned())
    }

    fn cas_scratchpad(
        &self,
        tenant: TenantId,
        expected: Option<u64>,
        next: &Scratchpad,
    ) -> StoreResult<CasOutcome> {
        if next.tenant_id != tenant {
            return Err(StoreError::TenantMismatch {
                expected: tenant,
                got: next.tenant_id,
            });
        }
        let mut st = self.lock();
        let key = scratchpad_key(tenant);
        let current = st.scratchpads.get(&key).map(|s| s.version).unwrap_or(0);
        if let Some(exp) = expected {
            if exp != current {
                return Ok(CasOutcome::Conflict {
                    current_version: current,
                });
            }
        }
        st.scratchpads.insert(key, next.clone());
        Ok(CasOutcome::Ok)
    }

    fn get_hot_buffer(
        &self,
        tenant: TenantId,
        session: SessionId,
    ) -> StoreResult<Option<HotBuffer>> {
        Ok(self.lock().hot.get(&hot_key(tenant, session)).cloned())
    }

    fn cas_hot_buffer(
        &self,
        tenant: TenantId,
        session: SessionId,
        expected: Option<u64>,
        next: &HotBuffer,
    ) -> StoreResult<CasOutcome> {
        if next.tenant_id != tenant || next.session_id != session {
            return Err(StoreError::TenantMismatch {
                expected: tenant,
                got: next.tenant_id,
            });
        }
        let mut st = self.lock();
        let key = hot_key(tenant, session);
        let current = st.hot.get(&key).map(|h| h.version).unwrap_or(0);
        if let Some(exp) = expected {
            if exp != current {
                return Ok(CasOutcome::Conflict {
                    current_version: current,
                });
            }
        }
        st.hot.insert(key, next.clone());
        Ok(CasOutcome::Ok)
    }

    fn get_session(
        &self,
        tenant: TenantId,
        session: SessionId,
    ) -> StoreResult<Option<SessionMeta>> {
        Ok(self
            .lock()
            .sessions
            .get(&session_key(tenant, session))
            .cloned())
    }

    fn put_session(&self, meta: &SessionMeta) -> StoreResult<()> {
        self.lock()
            .sessions
            .insert(session_key(meta.tenant_id, meta.session_id), meta.clone());
        Ok(())
    }

    fn list_sessions(&self, tenant: TenantId, limit: usize) -> StoreResult<Vec<SessionMeta>> {
        let st = self.lock();
        let prefix = tenant_prefix(tenant);
        let mut out: Vec<SessionMeta> = st
            .sessions
            .iter()
            .filter(|(key, _)| key.starts_with(&prefix))
            .map(|(_, meta)| meta.clone())
            .collect();
        out.sort_by_key(|meta| std::cmp::Reverse(meta.updated_at_ms));
        out.truncate(limit);
        Ok(out)
    }

    fn append_transcript(
        &self,
        tenant: TenantId,
        session: SessionId,
        entry: &TranscriptEntry,
    ) -> StoreResult<StoredTranscriptEntry> {
        let mut st = self.lock();
        let key = session_key(tenant, session);
        let now = entry.created_at_ms();
        let seq = {
            let meta = st
                .sessions
                .entry(key)
                .or_insert_with(|| SessionMeta::new(tenant, session, now));
            let seq = meta.next_seq;
            meta.next_seq += 1;
            meta.entry_count += 1;
            meta.updated_at_ms = now;
            meta.last_preview = Some(entry.preview());
            seq
        };
        let stored = StoredTranscriptEntry {
            seq,
            entry: entry.clone(),
        };
        st.transcripts
            .insert(transcript_key(tenant, session, seq), stored.clone());
        Ok(stored)
    }

    fn transcript(
        &self,
        tenant: TenantId,
        session: SessionId,
        limit: usize,
        before_seq: Option<u64>,
    ) -> StoreResult<Vec<StoredTranscriptEntry>> {
        let st = self.lock();
        let prefix = transcript_prefix(tenant, session);
        let mut out: Vec<StoredTranscriptEntry> = st
            .transcripts
            .iter()
            .filter(|(key, _)| key.starts_with(&prefix))
            .map(|(_, entry)| entry.clone())
            .collect();
        out.sort_by_key(|entry| entry.seq);
        if let Some(before) = before_seq {
            out.retain(|entry| entry.seq < before);
        }
        if out.len() > limit {
            let start = out.len() - limit;
            out = out.split_off(start);
        }
        Ok(out)
    }

    fn clear_transcript(&self, tenant: TenantId, session: SessionId) -> StoreResult<()> {
        let mut st = self.lock();
        let prefix = transcript_prefix(tenant, session);
        st.transcripts.retain(|key, _| !key.starts_with(&prefix));
        if let Some(meta) = st.sessions.get_mut(&session_key(tenant, session)) {
            meta.next_seq = 1;
            meta.entry_count = 0;
            meta.last_preview = None;
            meta.updated_at_ms = crate::agent::now_ms();
        }
        Ok(())
    }

    fn delete_session(&self, tenant: TenantId, session: SessionId) -> StoreResult<()> {
        let mut st = self.lock();
        let prefix = transcript_prefix(tenant, session);
        st.transcripts.retain(|key, _| !key.starts_with(&prefix));
        st.sessions.remove(&session_key(tenant, session));
        Ok(())
    }

    fn stats(&self, tenant: TenantId) -> StoreResult<StoreStats> {
        let st = self.lock();
        let prefix = tenant_prefix(tenant);
        let nodes = st.nodes.keys().filter(|k| k.starts_with(&prefix)).count();
        let vectors = st.vectors.keys().filter(|k| k.starts_with(&prefix)).count();
        let edges = st.adj_out.keys().filter(|k| k.starts_with(&prefix)).count();
        Ok(StoreStats {
            nodes,
            edges,
            vectors,
        })
    }

    fn flush(&self) -> StoreResult<()> {
        Ok(())
    }
}
