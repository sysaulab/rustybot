use rustybot_core::agent::{AgentConfig, run_agent};
use rustybot_core::domain::{EdgeKind, MemoryEdge, MemoryKind, MemoryNode, Provenance, YearSpan};
use rustybot_core::embed::{Embedder, HashEmbedder};
use rustybot_core::fake_llm::{ScriptedLlm, ScriptedStep, call};
use rustybot_core::ids::{NodeId, SessionId, TenantId};
use rustybot_core::llm::ChatMessage;
use rustybot_core::store::{MemStore, MemoryStore};
use rustybot_core::tokenizer::CharEstimator;
use serde_json::json;

fn insert(store: &MemStore, node: &MemoryNode, embedder: &HashEmbedder) {
    let vector = embedder
        .embed_documents(&[node.content.clone()])
        .unwrap()
        .remove(0);
    store.put_node(node, Some(&vector)).unwrap();
}

#[tokio::test]
async fn scripted_agent_loop_proves_contracts() {
    let store = MemStore::new();
    let embedder = HashEmbedder::new(64);
    let counter = CharEstimator;
    let tenant = TenantId::fixed(1);
    let session = SessionId::fixed(1);
    let now = 1_000_000;

    let lyon = MemoryNode::new(
        tenant,
        NodeId::fixed(1),
        MemoryKind::Episodic,
        Provenance::Conversation,
        "grew up in Lyon with my family",
        Some(1990),
        None,
        now,
    );
    let school = MemoryNode::new(
        tenant,
        NodeId::fixed(2),
        MemoryKind::Episodic,
        Provenance::Conversation,
        "attended school in Lyon",
        Some(1992),
        None,
        now,
    );
    let kyoto = MemoryNode::new(
        tenant,
        NodeId::fixed(3),
        MemoryKind::Episodic,
        Provenance::Conversation,
        "moved to Kyoto for university",
        Some(2004),
        None,
        now,
    );
    let era = MemoryNode::new(
        tenant,
        NodeId::fixed(4),
        MemoryKind::EraSummary,
        Provenance::Compaction,
        "childhood in Lyon",
        None,
        Some(YearSpan::new(1985, 1995)),
        now,
    );
    for node in [&lyon, &school, &kyoto, &era] {
        insert(&store, node, &embedder);
    }
    store
        .put_edge(&MemoryEdge::new(
            tenant,
            lyon.id,
            school.id,
            EdgeKind::Semantic,
            0.9,
            now,
        ))
        .unwrap();
    store
        .put_edge(&MemoryEdge::new(
            tenant,
            lyon.id,
            school.id,
            EdgeKind::NextInTimeline,
            0.9,
            now,
        ))
        .unwrap();

    let oversized = "word ".repeat(2000);
    let steps = vec![
        ScriptedStep::calls(vec![call(
            "c1",
            "memory_recall",
            json!({"query": "Where did I grow up?", "mode": "focused", "year_range": [1985, 1995], "limit": 5}),
        )]),
        ScriptedStep::calls(vec![call(
            "c2",
            "memory_expand",
            json!({"node_id": "$tool[0].results[0].node_id", "direction": "out"}),
        )]),
        ScriptedStep::calls(vec![call(
            "c3",
            "scratchpad_edit",
            json!({"operation": "replace", "section": "plan", "content": "recall childhood memories", "expected_version": 0}),
        )]),
        ScriptedStep::calls(vec![call(
            "c4",
            "memory_commit",
            json!({"kind": "biographical", "content": "Grew up in Lyon", "event_year": 1990, "link_to_node_ids": ["$tool[0].results[0].node_id"]}),
        )]),
        ScriptedStep::calls(vec![call(
            "c5",
            "scratchpad_edit",
            json!({"operation": "append", "section": "notes", "content": oversized, "expected_version": 1}),
        )]),
        ScriptedStep::calls(vec![call(
            "c6",
            "scratchpad_edit",
            json!({"operation": "replace", "section": "notes", "content": "short note", "expected_version": 1}),
        )]),
        ScriptedStep::calls(vec![call(
            "c7",
            "scratchpad_edit",
            json!({"operation": "append", "section": "plan", "content": "x", "expected_version": 0}),
        )]),
        ScriptedStep::calls(vec![call(
            "c8",
            "scratchpad_edit",
            json!({"operation": "append", "section": "plan", "content": "y", "expected_version": 2}),
        )]),
        ScriptedStep::calls(vec![call(
            "c9",
            "memory_promote",
            json!({"node_id": "$tool[3].node_id", "new_kind": "biographical"}),
        )]),
        ScriptedStep::final_answer("You grew up in Lyon."),
    ];
    let llm = ScriptedLlm::new(steps);
    let cfg = AgentConfig {
        debug_tools: true,
        hot_max_tokens: 8,
        hot_keep_tokens: 2,
        // This test exercises the tool contract, not the context policy; the
        // scripted oversized append would otherwise compact older tool results.
        context_window: 1_000_000,
        ..Default::default()
    };

    let outcome = run_agent(
        &store,
        &embedder,
        &counter,
        &llm,
        tenant,
        session,
        "Where did I grow up?",
        &cfg,
    )
    .await
    .unwrap();

    assert_eq!(outcome.tool_calls, 9);
    assert_eq!(outcome.recall_calls, 1);
    assert_eq!(outcome.expand_calls, 1);
    assert_eq!(outcome.scratchpad_edits, 3);
    assert_eq!(outcome.overflow_errors, 1);
    assert_eq!(outcome.conflicts, 1);
    assert_eq!(outcome.promotions, 1);
    assert_eq!(llm.remaining(), 0);
    assert_eq!(
        outcome.final_answer.as_deref(),
        Some("You grew up in Lyon.")
    );

    // Reasoning commit outranks the post-turn conversation memory.
    assert_eq!(outcome.reasoning_commits.len(), 1);
    let reasoning = &outcome.reasoning_commits[0];
    assert_eq!(reasoning.provenance, Provenance::Reasoning);
    assert!((reasoning.salience_anchor - 1.0).abs() < 1e-6);
    assert_eq!(outcome.conversation_commits.len(), 1);
    let conversation = &outcome.conversation_commits[0];
    assert_eq!(conversation.provenance, Provenance::Conversation);
    assert!(conversation.salience_anchor < reasoning.salience_anchor);

    // Scratchpad versions: 1, 1 (overflow), 2, 2 (conflict), 3.
    let sp = store.get_scratchpad(tenant).unwrap().unwrap();
    assert_eq!(sp.version, 3);
    assert!(sp.sections.contains_key("plan"));
    assert!(sp.sections.contains_key("notes"));

    // Promotion mutated the stored commit.
    let promoted = store
        .get_node(tenant, reasoning.id)
        .unwrap()
        .expect("promoted node");
    assert_eq!(promoted.provenance, Provenance::Promotion);
    assert_eq!(promoted.kind, MemoryKind::Biographical);

    // Compaction ran.
    assert!(outcome.compaction.is_some());

    // The first tool result respected the year filter.
    let last_request = llm.requests().pop().expect("at least one request");
    let first_tool = last_request
        .messages
        .iter()
        .find_map(|m| match m {
            ChatMessage::Tool { content, .. } => Some(content.clone()),
            _ => None,
        })
        .expect("recall tool result");
    let recall: serde_json::Value = serde_json::from_str(&first_tool).unwrap();
    for result in recall["results"].as_array().unwrap() {
        if let Some(year) = result["event_year"].as_i64() {
            assert!(
                (1985..=1995).contains(&year),
                "year {year} escaped the filter"
            );
        }
    }
}
