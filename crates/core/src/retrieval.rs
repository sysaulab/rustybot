//! Hop-and-jump retrieval.
//!
//! Focused: a vector leaf jump to seeds, then bounded Semantic/NextInTimeline
//! expansion. Biography: EraSummary seeding, Summarizes expansion, and a
//! bounded NextInTimeline walk, returned in chronological order.

use crate::domain::{EdgeKind, MemoryKind, MemoryNode, NodeFilter, YearRange};
use crate::embed::{Embedder, dot, normalized};
use crate::ids::{NodeId, TenantId};
use crate::salience::{effective_salience, reinforce};
use crate::store::{Direction, MemoryStore, VectorHeader};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "via", rename_all = "snake_case")]
pub enum Via {
    LeafJump {
        similarity: f32,
    },
    EraSeed {
        similarity: f32,
    },
    Edge {
        kind: EdgeKind,
        from: NodeId,
        hops: u8,
    },
}

#[derive(Clone, Debug, Serialize)]
pub struct RecalledNode {
    pub node: MemoryNode,
    pub via: Vec<Via>,
    pub score: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecallMode {
    Focused,
    Biography,
}

impl RecallMode {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.to_ascii_lowercase().as_str() {
            "focused" | "focus" | "lookup" => RecallMode::Focused,
            "biography" | "biographical" | "deep" => RecallMode::Biography,
            _ => return None,
        })
    }
    pub fn as_str(self) -> &'static str {
        match self {
            RecallMode::Focused => "focused",
            RecallMode::Biography => "biography",
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RecallStats {
    pub scanned_vectors: usize,
    pub seed_candidates: usize,
    pub seeds: usize,
    pub expanded: usize,
    pub dropped_by_year: usize,
    pub truncated: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct RecallResponse {
    pub mode: RecallMode,
    pub query: String,
    pub year_range: Option<YearRange>,
    pub era_seeds: Vec<NodeId>,
    pub results: Vec<RecalledNode>,
    pub stats: RecallStats,
    pub truncated: bool,
}

#[derive(Clone, Debug)]
pub struct RetrievalConfig {
    // Focused
    pub seed_candidates: usize,
    pub focused_seed_k: usize,
    pub focused_expand_seeds: usize,
    pub focused_max_hops: u8,
    pub focused_max_nodes: usize,
    pub per_node_edge_limit: usize,
    pub hop_decay: [f32; 3],
    pub salience_weight: f32,
    pub edge_weight_scale: f32,
    pub focused_default_limit: usize,
    pub focused_max_limit: usize,
    // Biography
    pub era_seed_k: usize,
    pub biography_max_hops: u8,
    pub biography_max_nodes: usize,
    pub biography_default_limit: usize,
    pub biography_max_limit: usize,
    // Shared
    pub reinforce_on_recall: bool,
    pub result_content_chars: usize,
    pub max_result_tokens: usize,
    // Ablations
    pub enable_expansion: bool,
    pub apply_year_filter: bool,
}

impl Default for RetrievalConfig {
    fn default() -> Self {
        Self {
            seed_candidates: 48,
            focused_seed_k: 12,
            focused_expand_seeds: 4,
            focused_max_hops: 2,
            focused_max_nodes: 32,
            per_node_edge_limit: 6,
            hop_decay: [1.0, 0.72, 0.52],
            // Salience is a tiebreaker (the final sort uses it), not a similarity
            // additive: at 0.10 it swamped the E5 similarity signal (MRR 0.245 vs
            // 0.811 with 0.0 on the synthetic harness).
            salience_weight: 0.0,
            edge_weight_scale: 0.15,
            focused_default_limit: 8,
            focused_max_limit: 25,
            era_seed_k: 3,
            biography_max_hops: 8,
            biography_max_nodes: 64,
            biography_default_limit: 30,
            biography_max_limit: 50,
            reinforce_on_recall: false,
            result_content_chars: 600,
            max_result_tokens: 1500,
            enable_expansion: true,
            apply_year_filter: true,
        }
    }
}

#[derive(Clone, Debug)]
pub struct CacheEntry {
    pub header: VectorHeader,
    pub data: Vec<f32>,
}

#[derive(Clone, Debug)]
pub struct VectorCache {
    pub entries: Vec<CacheEntry>,
}

impl VectorCache {
    pub fn build(store: &dyn MemoryStore, tenant: TenantId) -> Result<Self> {
        let mut entries = Vec::new();
        store.for_each_vector(tenant, &mut |header, data| {
            let dim = header.dim as usize;
            if data.len() < dim * 4 {
                return Ok(());
            }
            let data = data[..dim * 4]
                .chunks_exact(4)
                .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                .collect();
            entries.push(CacheEntry { header, data });
            Ok(())
        })?;
        Ok(Self { entries })
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn top_k(
        &self,
        qv: &[f32],
        k: usize,
        year_range: Option<YearRange>,
        apply_year_filter: bool,
    ) -> (Vec<(f32, &CacheEntry)>, usize) {
        let mut dropped = 0usize;
        let mut scored: Vec<(f32, &CacheEntry)> = Vec::with_capacity(self.entries.len());
        for entry in &self.entries {
            if apply_year_filter {
                if let Some(range) = year_range {
                    if !header_matches_year(&entry.header, range) {
                        dropped += 1;
                        continue;
                    }
                }
            }
            scored.push((dot(qv, &entry.data), entry));
        }
        scored.sort_by(|a, b| b.0.total_cmp(&a.0));
        scored.truncate(k);
        (scored, dropped)
    }
}

fn header_matches_year(header: &VectorHeader, range: YearRange) -> bool {
    if let Some(y) = header.event_year {
        return range.contains(y);
    }
    if let Some(span) = header.span {
        return span.overlaps(range.as_span());
    }
    matches!(
        header.kind,
        MemoryKind::CoreAnchor | MemoryKind::Biographical
    )
}

#[allow(clippy::too_many_arguments)]
pub fn recall_focused(
    store: &dyn MemoryStore,
    cache: &VectorCache,
    embedder: &dyn Embedder,
    tenant: TenantId,
    query: &str,
    year_range: Option<YearRange>,
    limit: Option<usize>,
    cfg: &RetrievalConfig,
    now_ms: i64,
) -> Result<RecallResponse> {
    let qv = normalized(embedder.embed_query(query)?);
    let (candidates, dropped_by_year) =
        cache.top_k(&qv, cfg.seed_candidates, year_range, cfg.apply_year_filter);

    let ids: Vec<NodeId> = candidates.iter().map(|(_, e)| e.header.node_id).collect();
    let nodes = store.get_nodes(tenant, &ids)?;
    let node_map: HashMap<NodeId, MemoryNode> = nodes.into_iter().map(|n| (n.id, n)).collect();

    let mut ranked: Vec<(f32, f32, NodeId)> = candidates
        .iter()
        .filter_map(|(sim, entry)| {
            let node = node_map.get(&entry.header.node_id)?;
            let sal = effective_salience(node, now_ms);
            Some((sim + cfg.salience_weight * sal, *sim, node.id))
        })
        .collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
    ranked.truncate(cfg.focused_seed_k);

    let mut hits: HashMap<NodeId, RecalledNode> = HashMap::new();
    for (score, sim, id) in &ranked {
        if let Some(node) = node_map.get(id) {
            add_hit(
                &mut hits,
                node.clone(),
                Via::LeafJump { similarity: *sim },
                *score,
            );
        }
    }

    let mut visited: HashSet<NodeId> = hits.keys().copied().collect();
    let mut expanded = 0usize;
    let mut dropped_expansion = 0usize;

    if cfg.enable_expansion {
        let mut frontier: Vec<(NodeId, f32)> = ranked
            .iter()
            .take(cfg.focused_expand_seeds)
            .map(|(score, _, id)| (*id, *score))
            .collect();

        for depth in 1..=cfg.focused_max_hops {
            if frontier.is_empty() || hits.len() >= cfg.focused_max_nodes {
                break;
            }
            let mut next: Vec<(NodeId, f32)> = Vec::new();
            let decay = cfg
                .hop_decay
                .get(depth as usize)
                .copied()
                .unwrap_or(*cfg.hop_decay.last().unwrap_or(&0.5));

            'frontier: for (from_id, from_score) in &frontier {
                for kind in [EdgeKind::Semantic, EdgeKind::NextInTimeline] {
                    let edges = store.neighbors(
                        tenant,
                        *from_id,
                        Direction::Both,
                        &[kind],
                        cfg.per_node_edge_limit,
                    )?;
                    for edge in edges {
                        let other = edge.other(*from_id);
                        if !visited.insert(other) {
                            continue;
                        }
                        let Some(node) = store.get_node(tenant, other)? else {
                            continue;
                        };
                        if cfg.apply_year_filter {
                            if let Some(range) = year_range {
                                if !range.matches_node(&node) {
                                    dropped_expansion += 1;
                                    continue;
                                }
                            }
                        }
                        let sal = effective_salience(&node, now_ms);
                        let score =
                            from_score * decay + cfg.edge_weight_scale * edge.weight + 0.05 * sal;
                        add_hit(
                            &mut hits,
                            node,
                            Via::Edge {
                                kind,
                                from: *from_id,
                                hops: depth as u8,
                            },
                            score,
                        );
                        next.push((other, score));
                        expanded += 1;
                        if hits.len() >= cfg.focused_max_nodes {
                            break 'frontier;
                        }
                    }
                }
            }
            frontier = next;
        }
    }

    let limit = limit
        .unwrap_or(cfg.focused_default_limit)
        .min(cfg.focused_max_limit);
    let mut results: Vec<RecalledNode> = hits.into_values().collect();
    let truncated = results.len() > limit;
    results.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| {
                effective_salience(&b.node, now_ms).total_cmp(&effective_salience(&a.node, now_ms))
            })
            .then_with(|| b.node.created_at_ms.cmp(&a.node.created_at_ms))
    });
    results.truncate(limit);

    if cfg.reinforce_on_recall {
        for r in &mut results {
            reinforce(&mut r.node, now_ms);
            store.put_node(&r.node, None)?;
        }
    }

    Ok(RecallResponse {
        mode: RecallMode::Focused,
        query: query.to_string(),
        year_range,
        era_seeds: Vec::new(),
        results,
        truncated,
        stats: RecallStats {
            scanned_vectors: cache.len(),
            seed_candidates: candidates.len(),
            seeds: ranked.len(),
            expanded,
            dropped_by_year: dropped_by_year + dropped_expansion,
            truncated,
        },
    })
}

#[allow(clippy::too_many_arguments)]
pub fn recall_biography(
    store: &dyn MemoryStore,
    embedder: &dyn Embedder,
    tenant: TenantId,
    query: &str,
    year_range: Option<YearRange>,
    limit: Option<usize>,
    cfg: &RetrievalConfig,
    now_ms: i64,
) -> Result<RecallResponse> {
    let qv = normalized(embedder.embed_query(query)?);
    let filter = NodeFilter {
        kinds: vec![MemoryKind::EraSummary],
        year_range: if cfg.apply_year_filter {
            year_range
        } else {
            None
        },
        ..Default::default()
    };
    let eras = store.scan_nodes(tenant, &filter, 64)?;
    if eras.is_empty() {
        return recall_focused(
            store,
            &VectorCache::build(store, tenant)?,
            embedder,
            tenant,
            query,
            year_range,
            limit,
            cfg,
            now_ms,
        );
    }

    let texts: Vec<String> = eras.iter().map(|e| e.content.clone()).collect();
    let embeddings = embedder.embed_documents(&texts)?;

    let mut ranked: Vec<(f32, f32, MemoryNode)> = eras
        .into_iter()
        .zip(embeddings)
        .map(|(era, emb)| {
            let emb = normalized(emb);
            let sim = dot(&qv, &emb);
            let overlap = match (year_range, era.span) {
                (Some(range), Some(span)) => span.overlap_ratio(range.as_span()),
                _ => 1.0,
            };
            let sal = effective_salience(&era, now_ms);
            let score = 0.55 * sim + 0.30 * overlap + 0.15 * sal;
            (score, sim, era)
        })
        .collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
    ranked.truncate(cfg.era_seed_k);
    let era_seeds: Vec<NodeId> = ranked.iter().map(|(_, _, era)| era.id).collect();

    let hits_seed_count = ranked.len();
    let mut hits: HashMap<NodeId, RecalledNode> = HashMap::new();
    let mut era_members: HashMap<NodeId, Vec<NodeId>> = HashMap::new();
    let mut visited: HashSet<NodeId> = HashSet::new();
    let mut expanded = 0usize;
    let mut dropped_by_year = 0usize;

    for (score, sim, era) in &ranked {
        visited.insert(era.id);
        add_hit(
            &mut hits,
            era.clone(),
            Via::EraSeed { similarity: *sim },
            *score,
        );
    }

    for (era_score, _, era) in &ranked {
        let members = store.neighbors(
            tenant,
            era.id,
            Direction::Out,
            &[EdgeKind::Summarizes],
            cfg.biography_max_nodes,
        )?;
        let mut queue: VecDeque<(NodeId, u8)> = VecDeque::new();
        for edge in members {
            let member_id = edge.to;
            if !visited.insert(member_id) {
                continue;
            }
            let Some(member) = store.get_node(tenant, member_id)? else {
                continue;
            };
            if cfg.apply_year_filter {
                if let Some(range) = year_range {
                    if !range.matches_node(&member) {
                        dropped_by_year += 1;
                        continue;
                    }
                }
            }
            let sal = effective_salience(&member, now_ms);
            era_members.entry(era.id).or_default().push(member_id);
            add_hit(
                &mut hits,
                member,
                Via::Edge {
                    kind: EdgeKind::Summarizes,
                    from: era.id,
                    hops: 1,
                },
                era_score * 0.8 + 0.05 * sal,
            );
            expanded += 1;
            queue.push_back((member_id, 0));
        }

        while let Some((id, hops)) = queue.pop_front() {
            if hops >= cfg.biography_max_hops || hits.len() >= cfg.biography_max_nodes {
                break;
            }
            let edges = store.neighbors(
                tenant,
                id,
                Direction::Both,
                &[EdgeKind::NextInTimeline],
                cfg.per_node_edge_limit,
            )?;
            let parent_score = hits.get(&id).map(|r| r.score).unwrap_or(ranked[0].0);
            for edge in edges {
                let other = edge.other(id);
                if !visited.insert(other) {
                    continue;
                }
                let Some(node) = store.get_node(tenant, other)? else {
                    continue;
                };
                if cfg.apply_year_filter {
                    if let Some(range) = year_range {
                        if !range.matches_node(&node) {
                            dropped_by_year += 1;
                            continue;
                        }
                    }
                }
                let sal = effective_salience(&node, now_ms);
                add_hit(
                    &mut hits,
                    node,
                    Via::Edge {
                        kind: EdgeKind::NextInTimeline,
                        from: id,
                        hops: hops + 1,
                    },
                    parent_score * 0.72 + 0.05 * sal,
                );
                expanded += 1;
                queue.push_back((other, hops + 1));
            }
        }
    }

    let limit = limit
        .unwrap_or(cfg.biography_default_limit)
        .min(cfg.biography_max_limit);

    // Coverage-aware selection: each seeded era contributes up to `quota` events
    // before the remaining slots are filled chronologically. This prevents a
    // global chronological window from crowding out the era the query targeted.
    // Presentation is still strictly chronological.
    let quota = (limit / ranked.len().max(1)).max(1);
    let mut selected: Vec<NodeId> = Vec::new();
    let mut selected_set: HashSet<NodeId> = HashSet::new();
    for (_, _, era) in &ranked {
        if selected.len() >= limit {
            break;
        }
        if selected_set.insert(era.id) {
            selected.push(era.id);
        }
    }
    for (_, _, era) in &ranked {
        if selected.len() >= limit {
            break;
        }
        let mut members = era_members.get(&era.id).cloned().unwrap_or_default();
        members.retain(|id| hits.contains_key(id));
        members.sort_by_key(|id| chrono_key(&hits[id].node));
        for id in members.into_iter().take(quota) {
            if selected.len() >= limit {
                break;
            }
            if selected_set.insert(id) {
                selected.push(id);
            }
        }
    }
    let mut all: Vec<&RecalledNode> = hits.values().collect();
    all.sort_by_key(|r| chrono_key(&r.node));
    for r in all {
        if selected.len() >= limit {
            break;
        }
        if selected_set.insert(r.node.id) {
            selected.push(r.node.id);
        }
    }

    let truncated = hits.len() > selected.len();
    let mut results: Vec<RecalledNode> = selected
        .into_iter()
        .filter_map(|id| hits.get(&id).cloned())
        .collect();
    results.sort_by_key(|r| chrono_key(&r.node));

    if cfg.reinforce_on_recall {
        for r in &mut results {
            reinforce(&mut r.node, now_ms);
            store.put_node(&r.node, None)?;
        }
    }

    Ok(RecallResponse {
        mode: RecallMode::Biography,
        query: query.to_string(),
        year_range,
        era_seeds,
        results,
        truncated,
        stats: RecallStats {
            scanned_vectors: hits_seed_count,
            seed_candidates: hits_seed_count,
            seeds: hits_seed_count,
            expanded,
            dropped_by_year,
            truncated,
        },
    })
}

fn chrono_key(n: &MemoryNode) -> (i32, i32, i64, NodeId) {
    let primary = n.span.map(|s| s.start).or(n.event_year).unwrap_or(i32::MAX);
    let secondary = n
        .event_year
        .unwrap_or_else(|| n.span.map(|s| s.start).unwrap_or(i32::MIN));
    (primary, secondary, n.created_at_ms, n.id)
}

fn add_hit(hits: &mut HashMap<NodeId, RecalledNode>, node: MemoryNode, via: Via, score: f32) {
    match hits.get_mut(&node.id) {
        Some(existing) => {
            if !existing.via.contains(&via) {
                existing.via.push(via);
            }
            if score > existing.score {
                existing.score = score;
            }
        }
        None => {
            hits.insert(
                node.id,
                RecalledNode {
                    node,
                    via: vec![via],
                    score,
                },
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn memory_expand(
    store: &dyn MemoryStore,
    tenant: TenantId,
    node_id: NodeId,
    direction: Option<Direction>,
    kinds: &[EdgeKind],
    limit: Option<usize>,
    year_range: Option<YearRange>,
    apply_year_filter: bool,
    now_ms: i64,
) -> Result<Vec<RecalledNode>> {
    let limit = limit.unwrap_or(12).min(32);
    let edges = store.neighbors(
        tenant,
        node_id,
        direction.unwrap_or(Direction::Both),
        kinds,
        limit,
    )?;
    let mut out = Vec::new();
    for edge in edges {
        let other = edge.other(node_id);
        let Some(node) = store.get_node(tenant, other)? else {
            continue;
        };
        if apply_year_filter {
            if let Some(range) = year_range {
                if !range.matches_node(&node) {
                    continue;
                }
            }
        }
        let score = edge.weight + 0.05 * effective_salience(&node, now_ms);
        out.push(RecalledNode {
            node,
            via: vec![Via::Edge {
                kind: edge.kind,
                from: node_id,
                hops: 1,
            }],
            score,
        });
    }
    out.sort_by(|a, b| b.score.total_cmp(&a.score));
    out.truncate(limit);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{MemoryEdge, MemoryNode, Provenance, YearSpan};
    use crate::embed::HashEmbedder;
    use crate::store::MemStore;

    #[test]
    fn focused_finds_expected_node_and_annotates_leaf_jump() {
        let store = MemStore::new();
        let t = TenantId::fixed(1);
        let emb = HashEmbedder::new(64);
        let mut nodes = Vec::new();
        for (i, text) in [
            "kyoto university linguistics dorm",
            "kyoto temple visit spring",
            "childhood lyon school",
        ]
        .iter()
        .enumerate()
        {
            let n = MemoryNode::new(
                t,
                NodeId::fixed(i as u64 + 1),
                MemoryKind::Episodic,
                Provenance::Conversation,
                *text,
                Some(2003 + i as i32),
                None,
                1,
            );
            let v = emb.embed_documents(&[text.to_string()]).unwrap().remove(0);
            store.put_node(&n, Some(&v)).unwrap();
            nodes.push(n);
        }
        let cache = VectorCache::build(&store, t).unwrap();
        let resp = recall_focused(
            &store,
            &cache,
            &emb,
            t,
            "kyoto linguistics",
            None,
            Some(5),
            &RetrievalConfig::default(),
            10,
        )
        .unwrap();
        assert!(!resp.results.is_empty());
        assert!(
            resp.results
                .iter()
                .any(|r| r.node.id == nodes[0].id || r.node.id == nodes[1].id)
        );
        assert!(
            resp.results
                .iter()
                .any(|r| matches!(r.via[0], Via::LeafJump { .. }))
        );
    }

    #[test]
    fn biography_is_chronological_and_uses_era_seed() {
        let store = MemStore::new();
        let t = TenantId::fixed(1);
        let emb = HashEmbedder::new(64);

        let era_id = NodeId::fixed(100);
        let era = MemoryNode::new(
            t,
            era_id,
            MemoryKind::EraSummary,
            Provenance::Compaction,
            "university years kyoto linguistics",
            None,
            Some(YearSpan::new(2003, 2008)),
            1,
        );
        let ev1 = MemoryNode::new(
            t,
            NodeId::fixed(101),
            MemoryKind::Episodic,
            Provenance::Conversation,
            "started university",
            Some(2003),
            None,
            1,
        );
        let ev2 = MemoryNode::new(
            t,
            NodeId::fixed(102),
            MemoryKind::Episodic,
            Provenance::Conversation,
            "graduated university",
            Some(2008),
            None,
            1,
        );
        for n in [&era, &ev1, &ev2] {
            let v = emb.embed_documents(&[n.content.clone()]).unwrap().remove(0);
            store.put_node(n, Some(&v)).unwrap();
        }
        store
            .put_edge(&MemoryEdge::new(
                t,
                era_id,
                ev1.id,
                EdgeKind::Summarizes,
                1.0,
                1,
            ))
            .unwrap();
        store
            .put_edge(&MemoryEdge::new(
                t,
                era_id,
                ev2.id,
                EdgeKind::Summarizes,
                1.0,
                1,
            ))
            .unwrap();
        store
            .put_edge(&MemoryEdge::new(
                t,
                ev1.id,
                ev2.id,
                EdgeKind::NextInTimeline,
                1.0,
                1,
            ))
            .unwrap();
        let resp = recall_biography(
            &store,
            &emb,
            t,
            "university kyoto",
            None,
            Some(10),
            &RetrievalConfig::default(),
            10,
        )
        .unwrap();
        let years: Vec<i32> = resp
            .results
            .iter()
            .filter_map(|r| r.node.event_year)
            .collect();
        let mut sorted = years.clone();
        sorted.sort_unstable();
        assert_eq!(years, sorted);
        assert!(
            resp.results
                .iter()
                .any(|r| matches!(r.via[0], Via::EraSeed { .. }))
        );
    }
}
