use rustybot_core::domain::{
    EdgeKind, MemoryKind, MemoryNode, NodeFilter, Provenance, Scratchpad, YearRange, YearSpan,
};
use rustybot_core::ids::{NodeId, SessionId, TenantId};
use rustybot_core::store::{CasOutcome, Direction, MemStore, MemoryStore, RedbStore};
use std::path::Path;
use tempfile::TempDir;

fn node(
    tenant: TenantId,
    id: NodeId,
    kind: MemoryKind,
    year: Option<i32>,
    span: Option<YearSpan>,
    content: &str,
) -> MemoryNode {
    let mut n = MemoryNode::new(
        tenant,
        id,
        kind,
        Provenance::Conversation,
        content,
        year,
        span,
        1_000,
    );
    n.salience_anchor = 0.5;
    n
}

fn conformance(store: &dyn MemoryStore, dir: &Path) {
    let t1 = TenantId::fixed(1);
    let t2 = TenantId::fixed(2);
    let s1 = SessionId::fixed(1);
    let a = NodeId::fixed(1);
    let b = NodeId::fixed(2);
    let c = NodeId::fixed(3);

    // Node + vector round trip.
    let na = node(
        t1,
        a,
        MemoryKind::Episodic,
        Some(1990),
        None,
        "grew up in Lyon",
    );
    store.put_node(&na, Some(&[0.6, 0.8])).unwrap();
    let got = store.get_node(t1, a).unwrap().expect("node a");
    assert_eq!(got.content, "grew up in Lyon");
    assert_eq!(store.get_vector(t1, a).unwrap().unwrap(), vec![0.6, 0.8]);

    // Tenant isolation.
    assert!(store.get_node(t2, a).unwrap().is_none());
    assert!(store.get_vector(t2, a).unwrap().is_none());

    // Batch get and scan/filter.
    let nb = node(
        t1,
        b,
        MemoryKind::Biographical,
        None,
        None,
        "loves languages",
    );
    let nc = node(
        t1,
        c,
        MemoryKind::EraSummary,
        None,
        Some(YearSpan::new(1985, 1995)),
        "childhood",
    );
    store.put_node(&nb, Some(&[1.0, 0.0])).unwrap();
    store.put_node(&nc, Some(&[0.0, 1.0])).unwrap();
    assert_eq!(store.get_nodes(t1, &[a, b, c]).unwrap().len(), 3);

    let only_bio = NodeFilter {
        kinds: vec![MemoryKind::Biographical],
        ..Default::default()
    };
    let found = store.scan_nodes(t1, &only_bio, 10).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, b);

    let in_range = NodeFilter {
        year_range: Some(YearRange::new(1988, 1992)),
        ..Default::default()
    };
    let found = store.scan_nodes(t1, &in_range, 10).unwrap();
    assert!(found.iter().any(|n| n.id == a));
    assert!(found.iter().any(|n| n.id == c), "span overlaps the range");

    // Edges and traversal.
    let e1 = rustybot_core::domain::MemoryEdge::new(t1, a, b, EdgeKind::Semantic, 0.8, 1_001);
    let e2 = rustybot_core::domain::MemoryEdge::new(t1, a, c, EdgeKind::NextInTimeline, 0.9, 1_002);
    store.put_edge(&e1).unwrap();
    store.put_edge(&e2).unwrap();
    let out = store.neighbors(t1, a, Direction::Out, &[], 10).unwrap();
    assert_eq!(out.len(), 2);
    let sem = store
        .neighbors(t1, a, Direction::Out, &[EdgeKind::Semantic], 10)
        .unwrap();
    assert_eq!(sem.len(), 1);
    assert_eq!(sem[0].to, b);
    let incoming = store.neighbors(t1, b, Direction::In, &[], 10).unwrap();
    assert_eq!(incoming.len(), 1);
    assert_eq!(incoming[0].from, a);

    // Edge deletion removes both adjacency directions and is idempotent.
    store.delete_edge(t1, a, b, EdgeKind::Semantic).unwrap();
    assert!(
        store
            .neighbors(t1, a, Direction::Out, &[EdgeKind::Semantic], 10)
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .neighbors(t1, b, Direction::In, &[], 10)
            .unwrap()
            .is_empty()
    );
    store.delete_edge(t1, a, b, EdgeKind::Semantic).unwrap();

    // Tenant isolation: deleting in t2 never touches t1.
    store
        .delete_edge(t2, a, c, EdgeKind::NextInTimeline)
        .unwrap();
    assert_eq!(
        store
            .neighbors(t1, a, Direction::Out, &[EdgeKind::NextInTimeline], 10)
            .unwrap()
            .len(),
        1
    );
    store.put_edge(&e1).unwrap();

    // Bulk kind deletion removes only that kind, in both directions.
    let e3 = rustybot_core::domain::MemoryEdge::new(t1, b, c, EdgeKind::NextInTimeline, 0.9, 1_003);
    store.put_edge(&e3).unwrap();
    assert_eq!(
        store
            .delete_edges_of_kind(t1, EdgeKind::NextInTimeline)
            .unwrap(),
        2
    );
    assert!(
        store
            .neighbors(t1, a, Direction::Out, &[EdgeKind::NextInTimeline], 10)
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .neighbors(t1, c, Direction::In, &[EdgeKind::NextInTimeline], 10)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store
            .neighbors(t1, a, Direction::Out, &[EdgeKind::Semantic], 10)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        store
            .delete_edges_of_kind(t2, EdgeKind::NextInTimeline)
            .unwrap(),
        0
    );
    store.put_edge(&e2).unwrap();

    // Vector iteration (header + raw data).
    let mut seen = 0;
    store
        .for_each_vector(t1, &mut |header, data| {
            seen += 1;
            assert_eq!(data.len(), header.dim as usize * 4);
            Ok(())
        })
        .unwrap();
    assert_eq!(seen, 3);

    // Metadata update without re-embedding preserves the vector.
    let mut promoted = na.clone();
    promoted.kind = MemoryKind::Biographical;
    store.put_node(&promoted, None).unwrap();
    assert_eq!(store.get_vector(t1, a).unwrap().unwrap(), vec![0.6, 0.8]);

    // A year-only write preserves vector data but rewrites the header.
    let mut redated = promoted.clone();
    redated.event_year = Some(1991);
    store.put_node(&redated, None).unwrap();
    assert_eq!(store.get_vector(t1, a).unwrap().unwrap(), vec![0.6, 0.8]);
    let mut header_year = None;
    store
        .for_each_vector(t1, &mut |header, _| {
            if header.node_id == a {
                header_year = header.event_year;
            }
            Ok(())
        })
        .unwrap();
    assert_eq!(header_year, Some(1991));

    // Scratchpad CAS.
    let mut sp = Scratchpad::empty(t1);
    sp.version = 1;
    sp.sections.insert("plan".into(), "first".into());
    sp.token_count = 3;
    assert_eq!(
        store.cas_scratchpad(t1, Some(0), &sp).unwrap(),
        CasOutcome::Ok
    );
    let stale = store.cas_scratchpad(t1, Some(0), &sp).unwrap();
    assert_eq!(stale, CasOutcome::Conflict { current_version: 1 });
    assert_eq!(
        store.get_scratchpad(t1).unwrap().unwrap().sections["plan"],
        "first"
    );
    assert!(store.get_scratchpad(t2).unwrap().is_none());

    // Hot buffer CAS.
    let mut hb = rustybot_core::domain::HotBuffer::empty(t1, s1);
    hb.version = 1;
    assert_eq!(
        store.cas_hot_buffer(t1, s1, Some(0), &hb).unwrap(),
        CasOutcome::Ok
    );
    assert_eq!(
        store.cas_hot_buffer(t1, s1, Some(0), &hb).unwrap(),
        CasOutcome::Conflict { current_version: 1 }
    );
    assert!(store.get_hot_buffer(t1, s1).unwrap().is_some());

    // Stats.
    let stats = store.stats(t1).unwrap();
    assert_eq!(stats.nodes, 3);
    assert_eq!(stats.vectors, 3);
    assert_eq!(stats.edges, 2);
    let other = store.stats(t2).unwrap();
    assert_eq!(other.nodes, 0);

    let _ = dir;
}

#[test]
fn mem_store_conforms() {
    let dir = TempDir::new().unwrap();
    conformance(&MemStore::new(), dir.path());
}

#[test]
fn redb_store_conforms() {
    let dir = TempDir::new().unwrap();
    let store = RedbStore::open(dir.path().join("db.redb")).unwrap();
    conformance(&store, dir.path());
}
