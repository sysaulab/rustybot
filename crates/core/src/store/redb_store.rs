use super::{
    CasOutcome, Direction, MemoryStore, NodeWrite, StoreError, StoreResult, VECTOR_HEADER_LEN,
    VectorHeader, decode_vector, edge_in_key, edge_out_key, encode_vector, hot_key, node_key,
    normalize_embedding, scratchpad_key, session_key, tenant_prefix, transcript_key,
    transcript_prefix, upper_bound, vector_key,
};
use crate::domain::{
    EdgeKind, HotBuffer, MemoryEdge, MemoryNode, NodeFilter, Scratchpad, StoreStats,
};
use crate::ids::{NodeId, SessionId, TenantId};
use crate::transcript::{SessionMeta, StoredTranscriptEntry, TranscriptEntry};
use redb::{Database, Durability, ReadableDatabase, ReadableTable, TableDefinition};
use std::path::Path;

const NODES: TableDefinition<&[u8], &[u8]> = TableDefinition::new("nodes");
const VECTORS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("vectors");
const ADJ_OUT: TableDefinition<&[u8], &[u8]> = TableDefinition::new("adj_out");
const ADJ_IN: TableDefinition<&[u8], &[u8]> = TableDefinition::new("adj_in");
const SCRATCHPADS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("scratchpads");
const HOT: TableDefinition<&[u8], &[u8]> = TableDefinition::new("hotbuffers");
const SESSIONS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("sessions");
const TRANSCRIPTS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("transcripts");

fn redb_err(e: impl std::fmt::Display) -> StoreError {
    StoreError::Backend(format!("redb: {e}"))
}

fn json_err(e: serde_json::Error) -> StoreError {
    StoreError::Decode(format!("json: {e}"))
}

pub struct RedbStore {
    db: Database,
    sync: bool,
}

impl RedbStore {
    pub fn open(path: impl AsRef<Path>) -> StoreResult<Self> {
        Self::open_with(path, true)
    }
    /// Bulk-load mode: skips fsync per write. Call `flush()` (reopen) for durability.
    pub fn open_bulk(path: impl AsRef<Path>) -> StoreResult<Self> {
        Self::open_with(path, false)
    }
    fn open_with(path: impl AsRef<Path>, sync: bool) -> StoreResult<Self> {
        let db = Database::create(path.as_ref()).map_err(redb_err)?;
        let mut w = db.begin_write().map_err(redb_err)?;
        w.set_durability(if sync {
            Durability::Immediate
        } else {
            Durability::None
        })
        .map_err(redb_err)?;
        {
            let _ = w.open_table(NODES).map_err(redb_err)?;
            let _ = w.open_table(VECTORS).map_err(redb_err)?;
            let _ = w.open_table(ADJ_OUT).map_err(redb_err)?;
            let _ = w.open_table(ADJ_IN).map_err(redb_err)?;
            let _ = w.open_table(SCRATCHPADS).map_err(redb_err)?;
            let _ = w.open_table(HOT).map_err(redb_err)?;
            let _ = w.open_table(SESSIONS).map_err(redb_err)?;
            let _ = w.open_table(TRANSCRIPTS).map_err(redb_err)?;
        }
        w.commit().map_err(redb_err)?;
        Ok(Self { db, sync })
    }

    fn put_node_in_tx(
        node: &MemoryNode,
        embedding: Option<&[f32]>,
        nodes: &mut redb::Table<'_, &[u8], &[u8]>,
        vectors: &mut redb::Table<'_, &[u8], &[u8]>,
    ) -> StoreResult<()> {
        let nk = node_key(node.tenant_id, node.id);
        let json = serde_json::to_vec(node).map_err(json_err)?;
        nodes.insert(&nk[..], json.as_slice()).map_err(redb_err)?;

        let vk = vector_key(node.tenant_id, node.id);
        match embedding {
            Some(data) => {
                let mut data = data.to_vec();
                normalize_embedding(&mut data);
                let header = VectorHeader::from_node(node, data.len());
                let encoded = encode_vector(&header, &data);
                vectors
                    .insert(&vk[..], encoded.as_slice())
                    .map_err(redb_err)?;
            }
            None => {
                let existing = vectors
                    .get(&vk[..])
                    .map_err(redb_err)?
                    .map(|g| g.value().to_vec());
                if let Some(bytes) = existing {
                    let (_, data) = decode_vector(node.id, &bytes)?;
                    let header = VectorHeader::from_node(node, data.len());
                    let encoded = encode_vector(&header, &data);
                    vectors
                        .insert(&vk[..], encoded.as_slice())
                        .map_err(redb_err)?;
                }
            }
        }
        Ok(())
    }
    fn transcript_keys(&self, tenant: TenantId, session: SessionId) -> StoreResult<Vec<Vec<u8>>> {
        let r = self.db.begin_read().map_err(redb_err)?;
        let t = r.open_table(TRANSCRIPTS).map_err(redb_err)?;
        let prefix = transcript_prefix(tenant, session);
        let lo: &[u8] = &prefix[..];
        let mut keys = Vec::new();
        if let Some(hi) = upper_bound(&prefix) {
            for item in t.range(lo..hi.as_slice()).map_err(redb_err)? {
                let (key, _) = item.map_err(redb_err)?;
                keys.push(key.value().to_vec());
            }
        } else {
            for item in t.range(lo..).map_err(redb_err)? {
                let (key, _) = item.map_err(redb_err)?;
                keys.push(key.value().to_vec());
            }
        }
        Ok(keys)
    }
}

impl MemoryStore for RedbStore {
    fn put_node(&self, node: &MemoryNode, embedding: Option<&[f32]>) -> StoreResult<()> {
        let mut w = self.db.begin_write().map_err(redb_err)?;
        w.set_durability(if self.sync {
            Durability::Immediate
        } else {
            Durability::None
        })
        .map_err(redb_err)?;
        {
            let mut nodes = w.open_table(NODES).map_err(redb_err)?;
            let mut vectors = w.open_table(VECTORS).map_err(redb_err)?;
            Self::put_node_in_tx(node, embedding, &mut nodes, &mut vectors)?;
        }
        w.commit().map_err(redb_err)?;
        Ok(())
    }

    fn put_nodes_bulk(&self, items: &[NodeWrite<'_>]) -> StoreResult<()> {
        let mut w = self.db.begin_write().map_err(redb_err)?;
        w.set_durability(if self.sync {
            Durability::Immediate
        } else {
            Durability::None
        })
        .map_err(redb_err)?;
        {
            let mut nodes = w.open_table(NODES).map_err(redb_err)?;
            let mut vectors = w.open_table(VECTORS).map_err(redb_err)?;
            for item in items {
                Self::put_node_in_tx(item.node, item.embedding, &mut nodes, &mut vectors)?;
            }
        }
        w.commit().map_err(redb_err)?;
        Ok(())
    }

    fn get_node(&self, tenant: TenantId, id: NodeId) -> StoreResult<Option<MemoryNode>> {
        let r = self.db.begin_read().map_err(redb_err)?;
        let t = r.open_table(NODES).map_err(redb_err)?;
        let k = node_key(tenant, id);
        match t.get(&k[..]).map_err(redb_err)? {
            Some(v) => {
                let n: MemoryNode = serde_json::from_slice(v.value()).map_err(json_err)?;
                if n.tenant_id != tenant {
                    return Err(StoreError::TenantMismatch {
                        expected: tenant,
                        got: n.tenant_id,
                    });
                }
                Ok(Some(n))
            }
            None => Ok(None),
        }
    }

    fn get_nodes(&self, tenant: TenantId, ids: &[NodeId]) -> StoreResult<Vec<MemoryNode>> {
        let r = self.db.begin_read().map_err(redb_err)?;
        let t = r.open_table(NODES).map_err(redb_err)?;
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            let k = node_key(tenant, *id);
            if let Some(v) = t.get(&k[..]).map_err(redb_err)? {
                let n: MemoryNode = serde_json::from_slice(v.value()).map_err(json_err)?;
                if n.tenant_id != tenant {
                    return Err(StoreError::TenantMismatch {
                        expected: tenant,
                        got: n.tenant_id,
                    });
                }
                out.push(n);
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
        let r = self.db.begin_read().map_err(redb_err)?;
        let t = r.open_table(NODES).map_err(redb_err)?;
        let prefix = tenant_prefix(tenant);
        let lo: &[u8] = &prefix[..];
        let mut out = Vec::new();
        if let Some(hi) = upper_bound(&prefix) {
            for item in t.range(lo..hi.as_slice()).map_err(redb_err)? {
                let (k, v) = item.map_err(redb_err)?;
                if !k.value().starts_with(&prefix) {
                    break;
                }
                let n: MemoryNode = serde_json::from_slice(v.value()).map_err(json_err)?;
                if filter.matches(&n) {
                    out.push(n);
                }
            }
        } else {
            for item in t.range(lo..).map_err(redb_err)? {
                let (k, v) = item.map_err(redb_err)?;
                if !k.value().starts_with(&prefix) {
                    break;
                }
                let n: MemoryNode = serde_json::from_slice(v.value()).map_err(json_err)?;
                if filter.matches(&n) {
                    out.push(n);
                }
            }
        }
        out.sort_by_key(|n| (n.event_year.unwrap_or(i32::MAX), n.created_at_ms, n.id));
        out.truncate(limit);
        Ok(out)
    }

    fn put_edge(&self, edge: &MemoryEdge) -> StoreResult<()> {
        self.put_edges_bulk(std::slice::from_ref(edge))
    }

    fn put_edges_bulk(&self, edges: &[MemoryEdge]) -> StoreResult<()> {
        let mut w = self.db.begin_write().map_err(redb_err)?;
        w.set_durability(if self.sync {
            Durability::Immediate
        } else {
            Durability::None
        })
        .map_err(redb_err)?;
        {
            let mut out = w.open_table(ADJ_OUT).map_err(redb_err)?;
            let mut inn = w.open_table(ADJ_IN).map_err(redb_err)?;
            for edge in edges {
                let json = serde_json::to_vec(edge).map_err(json_err)?;
                let ok = edge_out_key(edge.tenant_id, edge.from, edge.kind, edge.to);
                let ik = edge_in_key(edge.tenant_id, edge.to, edge.kind, edge.from);
                out.insert(&ok[..], json.as_slice()).map_err(redb_err)?;
                inn.insert(&ik[..], json.as_slice()).map_err(redb_err)?;
            }
        }
        w.commit().map_err(redb_err)?;
        Ok(())
    }

    fn delete_edge(
        &self,
        tenant: TenantId,
        from: NodeId,
        to: NodeId,
        kind: EdgeKind,
    ) -> StoreResult<()> {
        let mut w = self.db.begin_write().map_err(redb_err)?;
        w.set_durability(if self.sync {
            Durability::Immediate
        } else {
            Durability::None
        })
        .map_err(redb_err)?;
        {
            let mut out = w.open_table(ADJ_OUT).map_err(redb_err)?;
            let mut inn = w.open_table(ADJ_IN).map_err(redb_err)?;
            let ok = edge_out_key(tenant, from, kind, to);
            let ik = edge_in_key(tenant, to, kind, from);
            out.remove(&ok[..]).map_err(redb_err)?;
            inn.remove(&ik[..]).map_err(redb_err)?;
        }
        w.commit().map_err(redb_err)?;
        Ok(())
    }

    fn delete_edges_of_kind(&self, tenant: TenantId, kind: EdgeKind) -> StoreResult<usize> {
        let mut w = self.db.begin_write().map_err(redb_err)?;
        w.set_durability(if self.sync {
            Durability::Immediate
        } else {
            Durability::None
        })
        .map_err(redb_err)?;
        let removed;
        {
            let mut out = w.open_table(ADJ_OUT).map_err(redb_err)?;
            let mut inn = w.open_table(ADJ_IN).map_err(redb_err)?;
            let prefix = tenant_prefix(tenant);
            let lo: &[u8] = &prefix[..];
            let hi = upper_bound(&prefix);
            let kind_byte = kind.as_u8();
            let mut out_keys: Vec<Vec<u8>> = Vec::new();
            let mut in_keys: Vec<Vec<u8>> = Vec::new();

            if let Some(hi) = &hi {
                for item in out.range(lo..hi.as_slice()).map_err(redb_err)? {
                    let (key, _) = item.map_err(redb_err)?;
                    let key = key.value();
                    if key.starts_with(&prefix) && key[32] == kind_byte {
                        out_keys.push(key.to_vec());
                    }
                }
                for item in inn.range(lo..hi.as_slice()).map_err(redb_err)? {
                    let (key, _) = item.map_err(redb_err)?;
                    let key = key.value();
                    if key.starts_with(&prefix) && key[32] == kind_byte {
                        in_keys.push(key.to_vec());
                    }
                }
            } else {
                for item in out.range(lo..).map_err(redb_err)? {
                    let (key, _) = item.map_err(redb_err)?;
                    let key = key.value();
                    if key.starts_with(&prefix) && key[32] == kind_byte {
                        out_keys.push(key.to_vec());
                    }
                }
                for item in inn.range(lo..).map_err(redb_err)? {
                    let (key, _) = item.map_err(redb_err)?;
                    let key = key.value();
                    if key.starts_with(&prefix) && key[32] == kind_byte {
                        in_keys.push(key.to_vec());
                    }
                }
            }

            for key in &out_keys {
                out.remove(key.as_slice()).map_err(redb_err)?;
            }
            for key in &in_keys {
                inn.remove(key.as_slice()).map_err(redb_err)?;
            }
            removed = out_keys.len();
        }
        w.commit().map_err(redb_err)?;
        Ok(removed)
    }

    fn neighbors(
        &self,
        tenant: TenantId,
        node: NodeId,
        dir: Direction,
        kinds: &[EdgeKind],
        limit: usize,
    ) -> StoreResult<Vec<MemoryEdge>> {
        let r = self.db.begin_read().map_err(redb_err)?;
        let mut prefix = [0u8; 32];
        prefix[..16].copy_from_slice(tenant.as_bytes());
        prefix[16..].copy_from_slice(node.as_bytes());
        let lo: &[u8] = &prefix[..];
        let hi = upper_bound(&prefix);
        let mut out = Vec::new();
        let kind_ok =
            |b: u8| EdgeKind::from_u8(b).is_some_and(|k| kinds.is_empty() || kinds.contains(&k));

        let scan = |table: &redb::ReadOnlyTable<&[u8], &[u8]>,
                    out: &mut Vec<MemoryEdge>|
         -> StoreResult<()> {
            if let Some(hi) = &hi {
                for item in table.range(lo..hi.as_slice()).map_err(redb_err)? {
                    let (k, v) = item.map_err(redb_err)?;
                    if !k.value().starts_with(&prefix) || out.len() >= limit {
                        break;
                    }
                    if kind_ok(k.value()[32]) {
                        out.push(serde_json::from_slice(v.value()).map_err(json_err)?);
                    }
                }
            } else {
                for item in table.range(lo..).map_err(redb_err)? {
                    let (k, v) = item.map_err(redb_err)?;
                    if !k.value().starts_with(&prefix) || out.len() >= limit {
                        break;
                    }
                    if kind_ok(k.value()[32]) {
                        out.push(serde_json::from_slice(v.value()).map_err(json_err)?);
                    }
                }
            }
            Ok(())
        };

        if matches!(dir, Direction::Out | Direction::Both) {
            let t = r.open_table(ADJ_OUT).map_err(redb_err)?;
            scan(&t, &mut out)?;
        }
        if matches!(dir, Direction::In | Direction::Both) && out.len() < limit {
            let t = r.open_table(ADJ_IN).map_err(redb_err)?;
            scan(&t, &mut out)?;
        }
        Ok(out)
    }

    fn get_vector(&self, tenant: TenantId, id: NodeId) -> StoreResult<Option<Vec<f32>>> {
        let r = self.db.begin_read().map_err(redb_err)?;
        let t = r.open_table(VECTORS).map_err(redb_err)?;
        let k = vector_key(tenant, id);
        match t.get(&k[..]).map_err(redb_err)? {
            Some(v) => Ok(Some(decode_vector(id, v.value())?.1)),
            None => Ok(None),
        }
    }

    fn for_each_vector(
        &self,
        tenant: TenantId,
        visitor: &mut dyn FnMut(VectorHeader, &[u8]) -> StoreResult<()>,
    ) -> StoreResult<()> {
        let r = self.db.begin_read().map_err(redb_err)?;
        let t = r.open_table(VECTORS).map_err(redb_err)?;
        let prefix = tenant_prefix(tenant);
        let lo: &[u8] = &prefix[..];
        let mut visit = |k: &[u8], v: &[u8]| -> StoreResult<()> {
            let id = NodeId::from_bytes(&k[16..32])
                .ok_or_else(|| StoreError::Decode("bad node id in vector key".into()))?;
            let (header, _) = decode_vector(id, v)?;
            visitor(header, &v[VECTOR_HEADER_LEN..])
        };
        if let Some(hi) = upper_bound(&prefix) {
            for item in t.range(lo..hi.as_slice()).map_err(redb_err)? {
                let (k, v) = item.map_err(redb_err)?;
                if !k.value().starts_with(&prefix) {
                    break;
                }
                visit(k.value(), v.value())?;
            }
        } else {
            for item in t.range(lo..).map_err(redb_err)? {
                let (k, v) = item.map_err(redb_err)?;
                if !k.value().starts_with(&prefix) {
                    break;
                }
                visit(k.value(), v.value())?;
            }
        }
        Ok(())
    }

    fn get_scratchpad(&self, tenant: TenantId) -> StoreResult<Option<Scratchpad>> {
        let r = self.db.begin_read().map_err(redb_err)?;
        let t = r.open_table(SCRATCHPADS).map_err(redb_err)?;
        let k = scratchpad_key(tenant);
        match t.get(&k[..]).map_err(redb_err)? {
            Some(v) => Ok(Some(serde_json::from_slice(v.value()).map_err(json_err)?)),
            None => Ok(None),
        }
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
        let mut w = self.db.begin_write().map_err(redb_err)?;
        w.set_durability(if self.sync {
            Durability::Immediate
        } else {
            Durability::None
        })
        .map_err(redb_err)?;
        {
            let mut t = w.open_table(SCRATCHPADS).map_err(redb_err)?;
            let k = scratchpad_key(tenant);
            let current = t
                .get(&k[..])
                .map_err(redb_err)?
                .map(|g| serde_json::from_slice::<Scratchpad>(g.value()))
                .transpose()
                .map_err(json_err)?;
            let cur_ver = current.map(|s| s.version).unwrap_or(0);
            if let Some(exp) = expected {
                if exp != cur_ver {
                    return Ok(CasOutcome::Conflict {
                        current_version: cur_ver,
                    });
                }
            }
            let json = serde_json::to_vec(next).map_err(json_err)?;
            t.insert(&k[..], json.as_slice()).map_err(redb_err)?;
        }
        w.commit().map_err(redb_err)?;
        Ok(CasOutcome::Ok)
    }

    fn get_hot_buffer(
        &self,
        tenant: TenantId,
        session: SessionId,
    ) -> StoreResult<Option<HotBuffer>> {
        let r = self.db.begin_read().map_err(redb_err)?;
        let t = r.open_table(HOT).map_err(redb_err)?;
        let k = hot_key(tenant, session);
        match t.get(&k[..]).map_err(redb_err)? {
            Some(v) => Ok(Some(serde_json::from_slice(v.value()).map_err(json_err)?)),
            None => Ok(None),
        }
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
        let mut w = self.db.begin_write().map_err(redb_err)?;
        w.set_durability(if self.sync {
            Durability::Immediate
        } else {
            Durability::None
        })
        .map_err(redb_err)?;
        {
            let mut t = w.open_table(HOT).map_err(redb_err)?;
            let k = hot_key(tenant, session);
            let cur_ver = t
                .get(&k[..])
                .map_err(redb_err)?
                .map(|g| serde_json::from_slice::<HotBuffer>(g.value()))
                .transpose()
                .map_err(json_err)?
                .map(|h| h.version)
                .unwrap_or(0);
            if let Some(exp) = expected {
                if exp != cur_ver {
                    return Ok(CasOutcome::Conflict {
                        current_version: cur_ver,
                    });
                }
            }
            let json = serde_json::to_vec(next).map_err(json_err)?;
            t.insert(&k[..], json.as_slice()).map_err(redb_err)?;
        }
        w.commit().map_err(redb_err)?;
        Ok(CasOutcome::Ok)
    }

    fn get_session(
        &self,
        tenant: TenantId,
        session: SessionId,
    ) -> StoreResult<Option<SessionMeta>> {
        let r = self.db.begin_read().map_err(redb_err)?;
        let t = r.open_table(SESSIONS).map_err(redb_err)?;
        let key = session_key(tenant, session);
        match t.get(&key[..]).map_err(redb_err)? {
            Some(guard) => Ok(Some(
                serde_json::from_slice(guard.value()).map_err(json_err)?,
            )),
            None => Ok(None),
        }
    }

    fn put_session(&self, meta: &SessionMeta) -> StoreResult<()> {
        let mut w = self.db.begin_write().map_err(redb_err)?;
        w.set_durability(if self.sync {
            Durability::Immediate
        } else {
            Durability::None
        })
        .map_err(redb_err)?;
        {
            let mut sessions = w.open_table(SESSIONS).map_err(redb_err)?;
            let key = session_key(meta.tenant_id, meta.session_id);
            let json = serde_json::to_vec(meta).map_err(json_err)?;
            sessions
                .insert(&key[..], json.as_slice())
                .map_err(redb_err)?;
        }
        w.commit().map_err(redb_err)?;
        Ok(())
    }

    fn list_sessions(&self, tenant: TenantId, limit: usize) -> StoreResult<Vec<SessionMeta>> {
        let r = self.db.begin_read().map_err(redb_err)?;
        let t = r.open_table(SESSIONS).map_err(redb_err)?;
        let prefix = tenant_prefix(tenant);
        let lo: &[u8] = &prefix[..];
        let mut out = Vec::new();
        if let Some(hi) = upper_bound(&prefix) {
            for item in t.range(lo..hi.as_slice()).map_err(redb_err)? {
                let (_, value) = item.map_err(redb_err)?;
                out.push(serde_json::from_slice(value.value()).map_err(json_err)?);
            }
        } else {
            for item in t.range(lo..).map_err(redb_err)? {
                let (_, value) = item.map_err(redb_err)?;
                out.push(serde_json::from_slice(value.value()).map_err(json_err)?);
            }
        }
        out.sort_by_key(|meta: &SessionMeta| std::cmp::Reverse(meta.updated_at_ms));
        out.truncate(limit);
        Ok(out)
    }

    fn append_transcript(
        &self,
        tenant: TenantId,
        session: SessionId,
        entry: &TranscriptEntry,
    ) -> StoreResult<StoredTranscriptEntry> {
        let mut w = self.db.begin_write().map_err(redb_err)?;
        w.set_durability(if self.sync {
            Durability::Immediate
        } else {
            Durability::None
        })
        .map_err(redb_err)?;
        let seq = {
            let mut sessions = w.open_table(SESSIONS).map_err(redb_err)?;
            let mut transcripts = w.open_table(TRANSCRIPTS).map_err(redb_err)?;
            let key = session_key(tenant, session);
            let now = entry.created_at_ms();
            let mut meta = sessions
                .get(&key[..])
                .map_err(redb_err)?
                .map(|guard| serde_json::from_slice::<SessionMeta>(guard.value()))
                .transpose()
                .map_err(json_err)?
                .unwrap_or_else(|| SessionMeta::new(tenant, session, now));
            let seq = meta.next_seq;
            let stored = StoredTranscriptEntry {
                seq,
                entry: entry.clone(),
            };
            let tkey = transcript_key(tenant, session, seq);
            let json = serde_json::to_vec(&stored).map_err(json_err)?;
            transcripts
                .insert(&tkey[..], json.as_slice())
                .map_err(redb_err)?;
            meta.next_seq += 1;
            meta.entry_count += 1;
            meta.updated_at_ms = now;
            meta.last_preview = Some(entry.preview());
            let meta_json = serde_json::to_vec(&meta).map_err(json_err)?;
            sessions
                .insert(&key[..], meta_json.as_slice())
                .map_err(redb_err)?;
            seq
        };
        w.commit().map_err(redb_err)?;
        Ok(StoredTranscriptEntry {
            seq,
            entry: entry.clone(),
        })
    }

    fn transcript(
        &self,
        tenant: TenantId,
        session: SessionId,
        limit: usize,
        before_seq: Option<u64>,
    ) -> StoreResult<Vec<StoredTranscriptEntry>> {
        let r = self.db.begin_read().map_err(redb_err)?;
        let t = r.open_table(TRANSCRIPTS).map_err(redb_err)?;
        let prefix = transcript_prefix(tenant, session);
        let lo: &[u8] = &prefix[..];
        let mut out: Vec<StoredTranscriptEntry> = Vec::new();
        if let Some(hi) = upper_bound(&prefix) {
            for item in t.range(lo..hi.as_slice()).map_err(redb_err)? {
                let (_, value) = item.map_err(redb_err)?;
                out.push(serde_json::from_slice(value.value()).map_err(json_err)?);
            }
        } else {
            for item in t.range(lo..).map_err(redb_err)? {
                let (_, value) = item.map_err(redb_err)?;
                out.push(serde_json::from_slice(value.value()).map_err(json_err)?);
            }
        }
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
        let keys = self.transcript_keys(tenant, session)?;
        let mut w = self.db.begin_write().map_err(redb_err)?;
        w.set_durability(if self.sync {
            Durability::Immediate
        } else {
            Durability::None
        })
        .map_err(redb_err)?;
        {
            let mut transcripts = w.open_table(TRANSCRIPTS).map_err(redb_err)?;
            for key in &keys {
                let _ = transcripts.remove(key.as_slice()).map_err(redb_err)?;
            }
        }
        {
            let mut sessions = w.open_table(SESSIONS).map_err(redb_err)?;
            let key = session_key(tenant, session);
            let meta = sessions
                .get(&key[..])
                .map_err(redb_err)?
                .map(|guard| serde_json::from_slice::<SessionMeta>(guard.value()))
                .transpose()
                .map_err(json_err)?;
            if let Some(mut meta) = meta {
                meta.next_seq = 1;
                meta.entry_count = 0;
                meta.last_preview = None;
                meta.updated_at_ms = crate::agent::now_ms();
                let json = serde_json::to_vec(&meta).map_err(json_err)?;
                sessions
                    .insert(&key[..], json.as_slice())
                    .map_err(redb_err)?;
            }
        }
        w.commit().map_err(redb_err)?;
        Ok(())
    }

    fn delete_session(&self, tenant: TenantId, session: SessionId) -> StoreResult<()> {
        let keys = self.transcript_keys(tenant, session)?;
        let mut w = self.db.begin_write().map_err(redb_err)?;
        w.set_durability(if self.sync {
            Durability::Immediate
        } else {
            Durability::None
        })
        .map_err(redb_err)?;
        {
            let mut transcripts = w.open_table(TRANSCRIPTS).map_err(redb_err)?;
            for key in &keys {
                let _ = transcripts.remove(key.as_slice()).map_err(redb_err)?;
            }
        }
        {
            let mut sessions = w.open_table(SESSIONS).map_err(redb_err)?;
            let key = session_key(tenant, session);
            let _ = sessions.remove(&key[..]).map_err(redb_err)?;
        }
        w.commit().map_err(redb_err)?;
        Ok(())
    }

    fn stats(&self, tenant: TenantId) -> StoreResult<StoreStats> {
        let r = self.db.begin_read().map_err(redb_err)?;
        let prefix = tenant_prefix(tenant);
        let count = |t: &redb::ReadOnlyTable<&[u8], &[u8]>| -> StoreResult<usize> {
            let lo: &[u8] = &prefix[..];
            let mut n = 0usize;
            if let Some(hi) = upper_bound(&prefix) {
                for item in t.range(lo..hi.as_slice()).map_err(redb_err)? {
                    let (k, _) = item.map_err(redb_err)?;
                    if !k.value().starts_with(&prefix) {
                        break;
                    }
                    n += 1;
                }
            } else {
                for item in t.range(lo..).map_err(redb_err)? {
                    let (k, _) = item.map_err(redb_err)?;
                    if !k.value().starts_with(&prefix) {
                        break;
                    }
                    n += 1;
                }
            }
            Ok(n)
        };
        let nodes = count(&r.open_table(NODES).map_err(redb_err)?)?;
        let vectors = count(&r.open_table(VECTORS).map_err(redb_err)?)?;
        let edges = count(&r.open_table(ADJ_OUT).map_err(redb_err)?)?;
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

// Keep the byte helpers reachable for tests that construct raw records.
#[allow(dead_code)]
fn _header_len() -> usize {
    VECTOR_HEADER_LEN
}
