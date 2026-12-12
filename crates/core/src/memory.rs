//! Memory formation: explicit commits, promotion, timeline linking, hot-buffer
//! compaction, era rollups, and post-turn conversation extraction.

use crate::domain::{
    EdgeKind, HotBuffer, MemoryEdge, MemoryKind, MemoryNode, NodeFilter, Provenance, Role, Turn,
    YearSpan,
};
use crate::embed::Embedder;
use crate::ids::{NodeId, SessionId, TenantId};
use crate::salience;
use crate::store::MemoryStore;
use crate::tokenizer::TokenCounter;
use anyhow::{Result, anyhow, bail};
use std::collections::HashSet;
use uuid::Uuid;

pub fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push('…');
    out
}

#[allow(clippy::too_many_arguments)]
pub fn commit(
    store: &dyn MemoryStore,
    embedder: &dyn Embedder,
    tenant: TenantId,
    kind: MemoryKind,
    content: &str,
    event_year: Option<i32>,
    span: Option<YearSpan>,
    link_to: &[NodeId],
    provenance: Provenance,
    now_ms: i64,
) -> Result<MemoryNode> {
    if kind == MemoryKind::EraSummary {
        bail!("EraSummary nodes are produced by rollup_era, not memory_commit");
    }
    if content.trim().is_empty() {
        bail!("memory content must not be empty");
    }
    let id = NodeId::new();
    let embedding = embedder
        .embed_documents(&[content.to_string()])?
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("embedder returned no vector"))?;

    let mut node = MemoryNode::new(
        tenant, id, kind, provenance, content, event_year, span, now_ms,
    );
    node.salience_anchor = salience::initial_salience(kind, provenance);

    store.put_node(&node, Some(&embedding))?;

    let mut seen = HashSet::new();
    for target in link_to {
        if target != &id && seen.insert(*target) {
            store.put_edge(&MemoryEdge::new(
                tenant,
                id,
                *target,
                EdgeKind::Semantic,
                0.8,
                now_ms,
            ))?;
        }
    }

    if kind == MemoryKind::Episodic && event_year.is_some() {
        link_timeline(store, tenant, &node, now_ms)?;
    }

    Ok(node)
}

/// O(n) in the spike: find the immediate chronological predecessor/successor.
/// Production needs a per-tenant `(year, id)` index.
fn link_timeline(
    store: &dyn MemoryStore,
    tenant: TenantId,
    new_node: &MemoryNode,
    now_ms: i64,
) -> Result<()> {
    let filter = NodeFilter {
        kinds: vec![MemoryKind::Episodic],
        ..Default::default()
    };
    let mut episodic = store.scan_nodes(tenant, &filter, 1_000_000)?;
    episodic.sort_by_key(|n| (n.event_year.unwrap_or(i32::MAX), n.created_at_ms, n.id));
    if let Some(pos) = episodic.iter().position(|n| n.id == new_node.id) {
        if pos > 0 {
            store.put_edge(&MemoryEdge::new(
                tenant,
                episodic[pos - 1].id,
                new_node.id,
                EdgeKind::NextInTimeline,
                0.9,
                now_ms,
            ))?;
        }
        if pos + 1 < episodic.len() {
            store.put_edge(&MemoryEdge::new(
                tenant,
                new_node.id,
                episodic[pos + 1].id,
                EdgeKind::NextInTimeline,
                0.9,
                now_ms,
            ))?;
        }
    }
    Ok(())
}

pub fn promote(
    store: &dyn MemoryStore,
    tenant: TenantId,
    node_id: NodeId,
    new_kind: MemoryKind,
    now_ms: i64,
) -> Result<MemoryNode> {
    if new_kind == MemoryKind::EraSummary {
        bail!("cannot promote a node to EraSummary; use rollup_era");
    }
    let mut node = store
        .get_node(tenant, node_id)?
        .ok_or_else(|| anyhow!("node {node_id} not found"))?;
    salience::promote(&mut node, new_kind, now_ms);
    store.put_node(&node, None)?;
    Ok(node)
}

#[derive(Clone, Debug)]
pub struct ModifyOutcome {
    pub node: MemoryNode,
    pub changed: bool,
    pub year_changed: bool,
    pub timeline_rebuilt: bool,
}

/// Correct an existing node in place. A correction is not a reinforcement:
/// kind, provenance, span, and salience are preserved, while the content (and
/// optionally the event year) and the embedding are updated.
pub fn modify(
    store: &dyn MemoryStore,
    embedder: &dyn Embedder,
    tenant: TenantId,
    node_id: NodeId,
    content: &str,
    event_year: Option<i32>,
    now_ms: i64,
) -> Result<ModifyOutcome> {
    if content.trim().is_empty() {
        bail!("memory content must not be empty");
    }
    let mut node = store
        .get_node(tenant, node_id)?
        .ok_or_else(|| anyhow!("node {node_id} not found"))?;
    if node.kind == MemoryKind::EraSummary {
        bail!("EraSummary nodes are produced by rollup_era and cannot be modified");
    }

    let content_changed = node.content != content;
    let year_changed = event_year.is_some_and(|year| node.event_year != Some(year));
    if !content_changed && !year_changed {
        return Ok(ModifyOutcome {
            node,
            changed: false,
            year_changed: false,
            timeline_rebuilt: false,
        });
    }

    // A year-only correction preserves the existing vector data and lets
    // `put_node` rewrite only its header from the updated node.
    let embedding = if content_changed {
        Some(
            embedder
                .embed_documents(&[content.to_string()])?
                .into_iter()
                .next()
                .ok_or_else(|| anyhow!("embedder returned no vector"))?,
        )
    } else {
        None
    };

    node.content = content.to_string();
    if let Some(year) = event_year {
        node.event_year = Some(year);
    }
    node.updated_at_ms = now_ms;

    store.put_node(&node, embedding.as_deref())?;

    let timeline_rebuilt = year_changed && node.kind == MemoryKind::Episodic;
    if timeline_rebuilt {
        rebuild_timeline(store, tenant, now_ms)?;
    }

    Ok(ModifyOutcome {
        node,
        changed: true,
        year_changed,
        timeline_rebuilt,
    })
}

/// Rebuild the tenant's `NextInTimeline` chain from scratch. Only Episodic
/// nodes participate; undated ones sort last, mirroring `link_timeline`.
fn rebuild_timeline(store: &dyn MemoryStore, tenant: TenantId, now_ms: i64) -> Result<()> {
    store.delete_edges_of_kind(tenant, EdgeKind::NextInTimeline)?;
    let filter = NodeFilter {
        kinds: vec![MemoryKind::Episodic],
        ..Default::default()
    };
    let mut episodic = store.scan_nodes(tenant, &filter, usize::MAX)?;
    episodic.sort_by_key(|n| (n.event_year.unwrap_or(i32::MAX), n.created_at_ms, n.id));
    let edges: Vec<MemoryEdge> = episodic
        .windows(2)
        .map(|pair| {
            MemoryEdge::new(
                tenant,
                pair[0].id,
                pair[1].id,
                EdgeKind::NextInTimeline,
                0.9,
                now_ms,
            )
        })
        .collect();
    store.put_edges_bulk(&edges)?;
    Ok(())
}

pub fn rollup_era(
    store: &dyn MemoryStore,
    embedder: &dyn Embedder,
    tenant: TenantId,
    span: YearSpan,
    content: &str,
    member_ids: &[NodeId],
    now_ms: i64,
) -> Result<MemoryNode> {
    let id = NodeId::new();
    let embedding = embedder
        .embed_documents(&[content.to_string()])?
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("embedder returned no vector"))?;
    let mut node = MemoryNode::new(
        tenant,
        id,
        MemoryKind::EraSummary,
        Provenance::Compaction,
        content,
        None,
        Some(span),
        now_ms,
    );
    node.salience_anchor =
        salience::initial_salience(MemoryKind::EraSummary, Provenance::Compaction);
    store.put_node(&node, Some(&embedding))?;
    for member in member_ids {
        store.put_edge(&MemoryEdge::new(
            tenant,
            id,
            *member,
            EdgeKind::Summarizes,
            1.0,
            now_ms,
        ))?;
    }
    Ok(node)
}

pub fn make_turn(
    role: Role,
    content: &str,
    counter: &dyn TokenCounter,
    tool_name: Option<String>,
    now_ms: i64,
) -> Turn {
    Turn {
        id: Uuid::new_v4(),
        role,
        content: content.to_string(),
        token_count: counter.count(content),
        tool_name,
        created_at_ms: now_ms,
    }
}

#[derive(Clone, Debug)]
pub struct AppendOutcome {
    pub buffer: HotBuffer,
    pub compacted: Option<MemoryNode>,
    pub rolled_off: usize,
    pub rolled_tokens: usize,
}

#[allow(clippy::too_many_arguments)]
pub fn append_turn(
    store: &dyn MemoryStore,
    embedder: &dyn Embedder,
    tenant: TenantId,
    session: SessionId,
    turn: Turn,
    max_tokens: usize,
    keep_tokens: usize,
    now_ms: i64,
) -> Result<AppendOutcome> {
    for _ in 0..3 {
        let current = store
            .get_hot_buffer(tenant, session)?
            .unwrap_or_else(|| HotBuffer::empty(tenant, session));
        let mut next = current.clone();
        next.token_count += turn.token_count;
        next.turns.push(turn.clone());
        next.version = current.version + 1;
        next.updated_at_ms = now_ms;

        let mut rolled: Vec<Turn> = Vec::new();
        if next.token_count > max_tokens {
            while next.token_count > keep_tokens && !next.turns.is_empty() {
                let dropped = next.turns.remove(0);
                next.token_count = next.token_count.saturating_sub(dropped.token_count);
                rolled.push(dropped);
            }
        }

        match store.cas_hot_buffer(tenant, session, Some(current.version), &next)? {
            crate::store::CasOutcome::Ok => {
                let compacted = if rolled.is_empty() {
                    None
                } else {
                    Some(compaction_node(store, embedder, tenant, &rolled, now_ms)?)
                };
                return Ok(AppendOutcome {
                    buffer: next,
                    compacted,
                    rolled_off: rolled.len(),
                    rolled_tokens: rolled.iter().map(|turn| turn.token_count).sum(),
                });
            }
            crate::store::CasOutcome::Conflict { .. } => continue,
        }
    }
    bail!("hot-buffer CAS contention")
}

#[derive(Clone, Debug)]
pub struct CompactionOutcome {
    pub node: MemoryNode,
    pub rolled_off: usize,
    pub tokens_before: usize,
    pub tokens_after: usize,
}

/// Context-policy compaction: roll off oldest turns until the buffer is at or
/// below `target_tokens`, persist one `Compaction` node from the removed turns,
/// and CAS the buffer. Keeps at least the most recent turn.
pub fn compact_hot_buffer(
    store: &dyn MemoryStore,
    embedder: &dyn Embedder,
    tenant: TenantId,
    session: SessionId,
    target_tokens: usize,
    now_ms: i64,
) -> Result<Option<CompactionOutcome>> {
    for _ in 0..3 {
        let current = match store.get_hot_buffer(tenant, session)? {
            Some(buffer) => buffer,
            None => return Ok(None),
        };
        if current.token_count <= target_tokens {
            return Ok(None);
        }
        let tokens_before = current.token_count;
        let mut next = current.clone();
        let mut rolled = Vec::new();
        while next.token_count > target_tokens && next.turns.len() > 1 {
            let dropped = next.turns.remove(0);
            next.token_count = next.token_count.saturating_sub(dropped.token_count);
            rolled.push(dropped);
        }
        if rolled.is_empty() {
            return Ok(None);
        }
        let tokens_after = next.token_count;
        next.version = current.version + 1;
        next.updated_at_ms = now_ms;
        match store.cas_hot_buffer(tenant, session, Some(current.version), &next)? {
            crate::store::CasOutcome::Ok => {
                let node = compaction_node(store, embedder, tenant, &rolled, now_ms)?;
                return Ok(Some(CompactionOutcome {
                    node,
                    rolled_off: rolled.len(),
                    tokens_before,
                    tokens_after,
                }));
            }
            crate::store::CasOutcome::Conflict { .. } => continue,
        }
    }
    bail!("hot-buffer compaction CAS contention")
}

/// Recomputes every hot-buffer turn's token count with `counter` and CASes the
/// buffer. Used after a tokenizer/model-family switch so the context policy
/// and the context gauge stay accurate. Returns the unchanged buffer when the
/// counts already match (no version bump).
pub fn recount_hot_buffer(
    store: &dyn MemoryStore,
    tenant: TenantId,
    session: SessionId,
    counter: &dyn TokenCounter,
    now_ms: i64,
) -> Result<Option<HotBuffer>> {
    for _ in 0..5 {
        let current = match store.get_hot_buffer(tenant, session)? {
            Some(buffer) => buffer,
            None => return Ok(None),
        };
        let mut next = current.clone();
        let mut total = 0usize;
        let mut changed = false;
        for turn in &mut next.turns {
            let count = counter.count(&turn.content);
            if count != turn.token_count {
                turn.token_count = count;
                changed = true;
            }
            total += count;
        }
        if total != next.token_count {
            next.token_count = total;
            changed = true;
        }
        if !changed {
            return Ok(Some(next));
        }
        next.version = current.version + 1;
        next.updated_at_ms = now_ms;
        match store.cas_hot_buffer(tenant, session, Some(current.version), &next)? {
            crate::store::CasOutcome::Ok => return Ok(Some(next)),
            crate::store::CasOutcome::Conflict { .. } => continue,
        }
    }
    bail!("hot-buffer recount CAS contention")
}

fn compaction_node(
    store: &dyn MemoryStore,
    embedder: &dyn Embedder,
    tenant: TenantId,
    rolled: &[Turn],
    now_ms: i64,
) -> Result<MemoryNode> {
    let mut text = String::new();
    for turn in rolled {
        text.push_str(&format!("{:?}: {}\n", turn.role, turn.content));
    }
    let content = truncate_chars(&text, 1000);
    let embedding = embedder
        .embed_documents(&[content.clone()])?
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("embedder returned no vector"))?;
    let mut node = MemoryNode::new(
        tenant,
        NodeId::new(),
        MemoryKind::Episodic,
        Provenance::Compaction,
        content,
        None,
        None,
        now_ms,
    );
    node.salience_anchor = salience::initial_salience(MemoryKind::Episodic, Provenance::Compaction);
    store.put_node(&node, Some(&embedding))?;
    Ok(node)
}

/// Post-turn auto-extraction. Reads the last user turn from the hot buffer and
/// pairs it with the final assistant answer. Always `Provenance::Conversation`,
/// so it ranks below anything the model committed during reasoning.
pub fn extract_conversation(
    store: &dyn MemoryStore,
    embedder: &dyn Embedder,
    tenant: TenantId,
    session: SessionId,
    assistant_content: Option<&str>,
    now_ms: i64,
) -> Result<Option<MemoryNode>> {
    let buffer = store.get_hot_buffer(tenant, session)?;
    let user = buffer
        .as_ref()
        .and_then(|b| b.turns.iter().rev().find(|t| t.role == Role::User))
        .cloned();
    if user.is_none() && assistant_content.is_none() {
        return Ok(None);
    }
    let mut content = String::new();
    if let Some(u) = &user {
        content.push_str("User: ");
        content.push_str(&u.content);
        content.push('\n');
    }
    if let Some(a) = assistant_content {
        content.push_str("Assistant: ");
        content.push_str(a);
    }
    let content = truncate_chars(&content, 800);
    let embedding = embedder
        .embed_documents(&[content.clone()])?
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("embedder returned no vector"))?;
    let mut node = MemoryNode::new(
        tenant,
        NodeId::new(),
        MemoryKind::Episodic,
        Provenance::Conversation,
        content,
        None,
        None,
        now_ms,
    );
    node.salience_anchor =
        salience::initial_salience(MemoryKind::Episodic, Provenance::Conversation);
    node.source_turn_ids = user.map(|u| vec![u.id]).unwrap_or_default();
    store.put_node(&node, Some(&embedding))?;
    Ok(Some(node))
}
