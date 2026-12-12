use rustybot_core::domain::{EdgeKind, MemoryEdge, MemoryKind, MemoryNode, Provenance};
use rustybot_core::embed::{Embedder, HashEmbedder};
use rustybot_core::ids::{NodeId, TenantId};
use rustybot_core::memory;
use rustybot_core::store::{Direction, MemStore, MemoryStore};

fn insert(store: &MemStore, node: &MemoryNode, embedder: &HashEmbedder) {
    let vector = embedder
        .embed_documents(std::slice::from_ref(&node.content))
        .unwrap()
        .remove(0);
    store.put_node(node, Some(&vector)).unwrap();
}

fn episodic(tenant: TenantId, id: NodeId, year: i32, content: &str) -> MemoryNode {
    let mut node = MemoryNode::new(
        tenant,
        id,
        MemoryKind::Episodic,
        Provenance::Conversation,
        content,
        Some(year),
        None,
        1_000,
    );
    node.salience_anchor = 0.5;
    node.access_count = 3;
    node
}

#[test]
fn content_correction_reembeds_and_preserves_identity() {
    let store = MemStore::new();
    let embedder = HashEmbedder::new(64);
    let tenant = TenantId::fixed(1);
    let node = episodic(tenant, NodeId::fixed(1), 1990, "grew up in Lyon");
    insert(&store, &node, &embedder);
    let old_vector = store.get_vector(tenant, node.id).unwrap().unwrap();

    let outcome = memory::modify(
        &store,
        &embedder,
        tenant,
        node.id,
        "grew up in Lyon, France",
        None,
        2_000,
    )
    .unwrap();

    assert!(outcome.changed);
    assert!(!outcome.year_changed);
    assert!(!outcome.timeline_rebuilt);
    let stored = store.get_node(tenant, node.id).unwrap().unwrap();
    assert_eq!(stored.content, "grew up in Lyon, France");
    assert_eq!(stored.event_year, Some(1990));
    assert_eq!(stored.updated_at_ms, 2_000);
    assert_eq!(stored.created_at_ms, node.created_at_ms);
    assert_eq!(stored.kind, node.kind);
    assert_eq!(stored.provenance, node.provenance);
    assert_eq!(stored.salience_anchor, node.salience_anchor);
    assert_eq!(stored.last_reinforced_at_ms, node.last_reinforced_at_ms);
    assert_eq!(stored.access_count, node.access_count);
    assert_ne!(
        store.get_vector(tenant, node.id).unwrap().unwrap(),
        old_vector
    );
}

#[test]
fn year_correction_preserves_vector_and_rebuilds_timeline() {
    let store = MemStore::new();
    let embedder = HashEmbedder::new(64);
    let tenant = TenantId::fixed(1);
    let node = episodic(tenant, NodeId::fixed(1), 1990, "grew up in Lyon");
    insert(&store, &node, &embedder);
    let old_vector = store.get_vector(tenant, node.id).unwrap().unwrap();

    let outcome = memory::modify(
        &store,
        &embedder,
        tenant,
        node.id,
        "grew up in Lyon",
        Some(2010),
        2_000,
    )
    .unwrap();

    assert!(outcome.changed);
    assert!(outcome.year_changed);
    assert!(outcome.timeline_rebuilt);
    assert_eq!(
        store.get_vector(tenant, node.id).unwrap().unwrap(),
        old_vector,
        "a year-only correction must not re-embed"
    );

    let mut header_year = None;
    store
        .for_each_vector(tenant, &mut |header, _| {
            if header.node_id == node.id {
                header_year = header.event_year;
            }
            Ok(())
        })
        .unwrap();
    assert_eq!(header_year, Some(2010));
}

#[test]
fn year_correction_rebuilds_chronology_and_purges_stale_edges() {
    let store = MemStore::new();
    let embedder = HashEmbedder::new(64);
    let tenant = TenantId::fixed(1);
    let a = episodic(tenant, NodeId::fixed(1), 1990, "childhood");
    let b = episodic(tenant, NodeId::fixed(2), 1992, "school");
    let c = episodic(tenant, NodeId::fixed(3), 2004, "university");
    for node in [&a, &b, &c] {
        insert(&store, node, &embedder);
    }
    store
        .put_edge(&MemoryEdge::new(
            tenant,
            a.id,
            b.id,
            EdgeKind::NextInTimeline,
            0.9,
            1_000,
        ))
        .unwrap();
    store
        .put_edge(&MemoryEdge::new(
            tenant,
            b.id,
            c.id,
            EdgeKind::NextInTimeline,
            0.9,
            1_000,
        ))
        .unwrap();
    // A stale skip edge, as the incremental linker can leave behind.
    store
        .put_edge(&MemoryEdge::new(
            tenant,
            a.id,
            c.id,
            EdgeKind::NextInTimeline,
            0.9,
            1_000,
        ))
        .unwrap();

    memory::modify(
        &store,
        &embedder,
        tenant,
        a.id,
        "childhood",
        Some(2010),
        2_000,
    )
    .unwrap();

    // Reordered chain: school (1992) -> university (2004) -> childhood (2010).
    let b_out = store
        .neighbors(
            tenant,
            b.id,
            Direction::Out,
            &[EdgeKind::NextInTimeline],
            10,
        )
        .unwrap();
    assert_eq!(b_out.len(), 1);
    assert_eq!(b_out[0].to, c.id);
    let c_out = store
        .neighbors(
            tenant,
            c.id,
            Direction::Out,
            &[EdgeKind::NextInTimeline],
            10,
        )
        .unwrap();
    assert_eq!(c_out.len(), 1);
    assert_eq!(c_out[0].to, a.id);
    let a_out = store
        .neighbors(
            tenant,
            a.id,
            Direction::Out,
            &[EdgeKind::NextInTimeline],
            10,
        )
        .unwrap();
    assert!(a_out.is_empty(), "stale a -> b or a -> c edge survived");
    let a_in = store
        .neighbors(tenant, a.id, Direction::In, &[EdgeKind::NextInTimeline], 10)
        .unwrap();
    assert_eq!(a_in.len(), 1);
    assert_eq!(a_in[0].from, c.id);
}

#[test]
fn modify_rejects_missing_blank_and_era_nodes() {
    let store = MemStore::new();
    let embedder = HashEmbedder::new(64);
    let tenant = TenantId::fixed(1);

    let missing = memory::modify(
        &store,
        &embedder,
        tenant,
        NodeId::fixed(9),
        "anything",
        None,
        2_000,
    );
    assert!(missing.is_err());

    let node = episodic(tenant, NodeId::fixed(1), 1990, "grew up in Lyon");
    insert(&store, &node, &embedder);
    let blank = memory::modify(&store, &embedder, tenant, node.id, "   ", None, 2_000);
    assert!(blank.is_err());

    let era = MemoryNode::new(
        tenant,
        NodeId::fixed(2),
        MemoryKind::EraSummary,
        Provenance::Compaction,
        "childhood",
        None,
        None,
        1_000,
    );
    insert(&store, &era, &embedder);
    let rejected = memory::modify(&store, &embedder, tenant, era.id, "new era", None, 2_000);
    assert!(rejected.is_err());
}

#[test]
fn identical_modify_is_a_noop() {
    let store = MemStore::new();
    let embedder = HashEmbedder::new(64);
    let tenant = TenantId::fixed(1);
    let node = episodic(tenant, NodeId::fixed(1), 1990, "grew up in Lyon");
    insert(&store, &node, &embedder);
    let vector = store.get_vector(tenant, node.id).unwrap().unwrap();

    let outcome = memory::modify(
        &store,
        &embedder,
        tenant,
        node.id,
        "grew up in Lyon",
        Some(1990),
        2_000,
    )
    .unwrap();

    assert!(!outcome.changed);
    let stored = store.get_node(tenant, node.id).unwrap().unwrap();
    assert_eq!(stored.updated_at_ms, node.updated_at_ms);
    assert_eq!(store.get_vector(tenant, node.id).unwrap().unwrap(), vector);
}
