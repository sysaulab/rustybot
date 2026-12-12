use rustybot_core::ids::{SessionId, TenantId};
use rustybot_core::store::{MemStore, MemoryStore, RedbStore};
use rustybot_core::transcript::TranscriptEntry;
use tempfile::TempDir;
use uuid::Uuid;

fn user(i: i64) -> TranscriptEntry {
    TranscriptEntry::User {
        id: Uuid::new_v4(),
        content: format!("message {i}"),
        token_count: 2,
        created_at_ms: i,
    }
}

fn assistant(i: i64) -> TranscriptEntry {
    TranscriptEntry::Assistant {
        id: Uuid::new_v4(),
        content: format!("answer {i}"),
        reasoning: Some("because".to_string()),
        token_count: 3,
        finish_reason: None,
        model: Some("test-model".to_string()),
        cancelled: false,
        usage: None,
        created_at_ms: i,
    }
}

fn transcript_roundtrip(store: &dyn MemoryStore) {
    let tenant = TenantId::fixed(1);
    let session = SessionId::fixed(1);

    assert!(store.get_session(tenant, session).unwrap().is_none());
    let first = store.append_transcript(tenant, session, &user(1)).unwrap();
    assert_eq!(first.seq, 1);
    store
        .append_transcript(tenant, session, &assistant(2))
        .unwrap();
    store.append_transcript(tenant, session, &user(3)).unwrap();

    let meta = store.get_session(tenant, session).unwrap().unwrap();
    assert_eq!(meta.entry_count, 3);
    assert_eq!(meta.next_seq, 4);
    assert_eq!(meta.last_preview.as_deref(), Some("message 3"));

    let all = store.transcript(tenant, session, 10, None).unwrap();
    assert_eq!(all.len(), 3);
    assert_eq!(all[1].seq, 2);

    let page = store.transcript(tenant, session, 2, None).unwrap();
    assert_eq!(page.len(), 2);
    assert_eq!(page[0].seq, 2);
    assert_eq!(page[1].seq, 3);

    let older = store.transcript(tenant, session, 10, Some(3)).unwrap();
    assert_eq!(older.len(), 2);
    assert_eq!(older[1].seq, 2);

    store.clear_transcript(tenant, session).unwrap();
    let meta = store.get_session(tenant, session).unwrap().unwrap();
    assert_eq!(meta.entry_count, 0);
    assert!(
        store
            .transcript(tenant, session, 10, None)
            .unwrap()
            .is_empty()
    );
    let after_clear = store.append_transcript(tenant, session, &user(4)).unwrap();
    assert_eq!(after_clear.seq, 1);

    store.delete_session(tenant, session).unwrap();
    assert!(store.get_session(tenant, session).unwrap().is_none());
    assert!(
        store
            .transcript(tenant, session, 10, None)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn transcript_roundtrips_on_mem() {
    let store = MemStore::new();
    transcript_roundtrip(&store);
}

#[test]
fn transcript_roundtrips_on_redb() {
    let dir = TempDir::new().unwrap();
    let store = RedbStore::open(dir.path().join("db.redb")).unwrap();
    transcript_roundtrip(&store);
}
