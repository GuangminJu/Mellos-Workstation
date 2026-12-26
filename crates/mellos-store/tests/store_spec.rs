use mellos_core::data::language::{BossLanguage, TranslationDirection};
use mellos_core::data::message::{Message, MessageContent, MessageDirection, MessageId};
use mellos_core::data::node::{AgentKind, NodeId};
use mellos_core::data::paths::RepoRoot;
use mellos_core::data::runtime::NodeRuntimeState;
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::data::workspace::WorkspaceId;
use mellos_core::rules::translation::{
    TRANSLATION_PROMPT_VERSION, TRANSLATOR_MODEL_ID, TranslationCacheKey, source_hash,
};
use mellos_store::db::StoreConnection;
use mellos_store::error::StoreError;
use mellos_store::inbox::{InboxMessage, InboxRepository};
use mellos_store::messages::MessageRepository;
use mellos_store::migrations::CURRENT_SCHEMA_VERSION;
use mellos_store::sessions::{SessionRecord, SessionRepository};
use mellos_store::translation_cache::{
    DEFAULT_TRANSLATION_CACHE_MAX_BYTES, TranslationCacheRepository, TranslationCacheWrite,
};
use mellos_store::workspaces::{WorkspaceRecord, WorkspaceRepository};

fn text(raw: &str) -> NonEmptyText {
    NonEmptyText::parse(raw).unwrap()
}

fn node(raw: &str) -> NodeId {
    NodeId::parse(raw).unwrap()
}

fn at(ms: u64) -> TimestampMs {
    TimestampMs::from_epoch_ms(ms)
}

fn seed_workspace(store: &StoreConnection) -> WorkspaceId {
    let id = WorkspaceId::parse("ws_gta7").unwrap();
    WorkspaceRepository::new(store.conn())
        .upsert(&WorkspaceRecord {
            id: id.clone(),
            name: text("GTA7"),
            repo_root: RepoRoot::parse("D:/GTA7").unwrap(),
            emergency_brake_active: false,
            emergency_brake_reason: None,
            created_at: at(1_000),
            updated_at: at(1_000),
        })
        .unwrap();
    id
}

fn message(id: &str, from: &str, to: &str, direction: MessageDirection, ms: u64) -> Message {
    Message::from_stored(
        node(from),
        node(to),
        direction,
        MessageContent {
            id: MessageId::parse(id).unwrap(),
            body: text(&format!("body of {id}")),
            created_at: at(ms),
        },
    )
}

#[test]
fn installed_version_3_database_keeps_workspaces_and_the_newest_session_of_each_unit() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mellos.sqlite");
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(include_str!("fixtures/schema_v3.sql"))
            .unwrap();
        conn.execute_batch(
            "INSERT INTO workspaces (id, name, repo_root, active_branch, participation_mode,
                 emergency_brake_active, emergency_brake_reason, created_at_ms, updated_at_ms,
                 boss_familiarity_percent)
             VALUES ('ws_gta7', 'GTA7', 'D:/GTA7', 'main', 'director', 0, NULL, 1000, 2000, 30);
             INSERT INTO sessions (workspace_id, branch, node_id, agent, session_id,
                 runtime_state, gate_state_kind, updated_at_ms)
             VALUES ('ws_gta7', 'main', 'root', 'claude', 'sess_old', 'Dormant', 'open', 100),
                    ('ws_gta7', 'feature', 'root', 'codex', 'sess_new', 'NeedsApproval', 'open', 200);",
        )
        .unwrap();
    }

    let store = StoreConnection::open(&path).unwrap();
    assert_eq!(store.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);

    let workspaces = WorkspaceRepository::new(store.conn()).list().unwrap();
    assert_eq!(workspaces.len(), 1);
    assert_eq!(workspaces[0].repo_root.as_str(), "D:/GTA7");

    let sessions = SessionRepository::new(store.conn())
        .list_for_workspace(&workspaces[0].id)
        .unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].agent, AgentKind::Codex);
    assert_eq!(sessions[0].session_id, Some(text("sess_new")));
    assert_eq!(sessions[0].runtime_state, NodeRuntimeState::Dormant);

    let tables: Vec<String> = store
        .conn()
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        tables,
        [
            "inbox",
            "messages",
            "schema_migrations",
            "sessions",
            "ticket_comments",
            "tickets",
            "translation_cache",
            "workspaces"
        ]
    );
}

#[test]
fn a_session_keeps_its_state_and_its_reported_status() {
    let store = StoreConnection::open_in_memory().unwrap();
    let ws = seed_workspace(&store);
    let sessions = SessionRepository::new(store.conn());
    let record = SessionRecord {
        workspace_id: ws.clone(),
        node_id: node("sim"),
        agent: AgentKind::Claude,
        session_id: Some(text("sess_1")),
        runtime_state: NodeRuntimeState::Waiting,
        status_summary: Some(text("waiting for the physics plan")),
        status_at: Some(at(5_000)),
        updated_at: at(5_000),
    };
    sessions.upsert(&record).unwrap();

    assert_eq!(sessions.list_for_workspace(&ws).unwrap(), [record]);
}

#[test]
fn messages_list_newest_first() {
    let store = StoreConnection::open_in_memory().unwrap();
    let ws = seed_workspace(&store);
    let messages = MessageRepository::new(store.conn());
    let first = message("msg_1", "root", "sim", MessageDirection::Down, 10);
    let second = message("msg_2", "sim", "physics", MessageDirection::Down, 20);
    let third = message("msg_3", "sim", "root", MessageDirection::Up, 20);
    for sent in [&first, &second, &third] {
        messages.insert(&ws, sent).unwrap();
    }

    assert_eq!(
        messages.list_recent(&ws, None, 2).unwrap(),
        [third.clone(), second.clone()]
    );
    assert_eq!(
        messages.list_recent(&ws, Some(&node("root")), 50).unwrap(),
        [third, first]
    );
}

#[test]
fn a_message_waits_in_its_units_inbox_until_it_is_read() {
    let store = StoreConnection::open_in_memory().unwrap();
    let ws = seed_workspace(&store);
    let inbox = InboxRepository::new(store.conn());
    let sim = node("sim");
    let message = |from_unit: Option<&str>, rendered: &str| InboxMessage {
        from_unit: from_unit.map(node),
        waits_out_stop: from_unit.is_some(),
        rendered: rendered.to_owned(),
    };
    let plan = message(Some("root"), "plan");
    let go_on = message(None, "go on");
    let first = inbox.add(&ws, &sim, &plan).unwrap();
    inbox.add(&ws, &sim, &go_on).unwrap();
    inbox.add(&ws, &node("physics"), &go_on).unwrap();

    let waiting: Vec<InboxMessage> = inbox
        .list(&ws, &sim)
        .unwrap()
        .into_iter()
        .map(|entry| entry.message)
        .collect();
    assert_eq!(waiting, [plan, go_on]);

    inbox.remove(&[first]).unwrap();
    assert_eq!(inbox.list(&ws, &sim).unwrap().len(), 1);
    assert_eq!(inbox.recipients(&ws).unwrap().len(), 2);
}

#[test]
fn a_message_the_emergency_stop_held_in_version_5_moves_to_the_inbox() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mellos.sqlite");
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(include_str!("fixtures/schema_v5.sql"))
            .unwrap();
    }
    let store = StoreConnection::open(&path).unwrap();
    assert_eq!(store.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
    let ws = WorkspaceId::parse("ws_gta7").unwrap();
    let held = InboxRepository::new(store.conn())
        .list(&ws, &node("sim"))
        .unwrap();
    assert_eq!(held.len(), 1);
    let message = &held[0].message;
    assert_eq!(message.from_unit, Some(node("root")));
    assert!(message.waits_out_stop);
    assert!(message.rendered.ends_with("\nstop the build"));
    assert_eq!(
        TranslationCacheRepository::new(store.conn())
            .total_bytes()
            .unwrap(),
        0
    );
}

#[test]
fn peer_messages_with_across_direction_round_trip() {
    let store = StoreConnection::open_in_memory().unwrap();
    let ws = seed_workspace(&store);
    let messages = MessageRepository::new(store.conn());
    let peer = message(
        "msg_peer",
        "physics",
        "rendering",
        MessageDirection::Across,
        30,
    );
    messages.insert(&ws, &peer).unwrap();

    assert_eq!(
        messages
            .list_recent(&ws, Some(&node("rendering")), 10)
            .unwrap(),
        [peer]
    );
}

#[test]
fn removing_inbox_messages_is_atomic_when_a_delete_fails_mid_batch() {
    let store = StoreConnection::open_in_memory().unwrap();
    let ws = seed_workspace(&store);
    let inbox = InboxRepository::new(store.conn());
    let sim = node("sim");
    let first = inbox
        .add(
            &ws,
            &sim,
            &InboxMessage {
                from_unit: Some(node("root")),
                waits_out_stop: true,
                rendered: "first".to_owned(),
            },
        )
        .unwrap();
    let second = inbox
        .add(
            &ws,
            &sim,
            &InboxMessage {
                from_unit: Some(node("root")),
                waits_out_stop: true,
                rendered: "second".to_owned(),
            },
        )
        .unwrap();

    inbox.remove(&[]).unwrap();
    assert_eq!(inbox.list(&ws, &sim).unwrap().len(), 2);

    store
        .conn()
        .execute_batch(
            "CREATE TEMP TRIGGER fail_second_delete
             BEFORE DELETE ON inbox
             WHEN OLD.rendered = 'second'
             BEGIN
                 SELECT RAISE(ABORT, 'simulated delete failure');
             END;",
        )
        .unwrap();

    assert!(inbox.remove(&[first, second]).is_err());
    let remaining: Vec<String> = inbox
        .list(&ws, &sim)
        .unwrap()
        .into_iter()
        .map(|entry| entry.message.rendered)
        .collect();
    assert_eq!(remaining, ["first", "second"]);

    store
        .conn()
        .execute_batch("DROP TRIGGER temp.fail_second_delete;")
        .unwrap();
    store
        .atomically(|s| InboxRepository::new(s.conn()).remove(&[first, second]))
        .unwrap();
    assert_eq!(inbox.list(&ws, &sim).unwrap(), []);
}

#[test]
fn atomically_rolls_back_on_error_and_supports_nested_savepoints() {
    let store = StoreConnection::open_in_memory().unwrap();
    let ws = seed_workspace(&store);
    let sim = node("sim");
    let item = |label: &str| InboxMessage {
        from_unit: None,
        waits_out_stop: false,
        rendered: label.to_owned(),
    };

    // Top-level rollback discards partial writes.
    let err: Result<(), StoreError> = store.atomically(|s| {
        InboxRepository::new(s.conn()).add(&ws, &sim, &item("rolled_back"))?;
        Err(StoreError::NotFound { table: "inbox" })
    });
    assert!(matches!(err, Err(StoreError::NotFound { table: "inbox" })));
    assert_eq!(
        InboxRepository::new(store.conn()).list(&ws, &sim).unwrap(),
        []
    );

    // Nested inner rollback leaves outer writes intact so outer can commit.
    store
        .atomically(|outer| {
            InboxRepository::new(outer.conn()).add(&ws, &sim, &item("outer_kept"))?;
            let inner: Result<(), StoreError> = outer.atomically(|inner| {
                InboxRepository::new(inner.conn()).add(&ws, &sim, &item("inner_rolled_back"))?;
                Err(StoreError::NotFound { table: "inbox" })
            });
            assert!(inner.is_err());
            InboxRepository::new(outer.conn()).add(&ws, &sim, &item("outer_after"))?;
            Ok(())
        })
        .unwrap();
    let rendered: Vec<String> = InboxRepository::new(store.conn())
        .list(&ws, &sim)
        .unwrap()
        .into_iter()
        .map(|entry| entry.message.rendered)
        .collect();
    assert_eq!(rendered, ["outer_kept", "outer_after"]);

    // Outer rollback also discards an already-released nested savepoint.
    let outer_err: Result<(), StoreError> = store.atomically(|outer| {
        outer.atomically(|inner| {
            InboxRepository::new(inner.conn()).add(&ws, &sim, &item("inner_committed"))?;
            Ok(())
        })?;
        Err(StoreError::NotFound { table: "inbox" })
    });
    assert!(outer_err.is_err());
    let after: Vec<String> = InboxRepository::new(store.conn())
        .list(&ws, &sim)
        .unwrap()
        .into_iter()
        .map(|entry| entry.message.rendered)
        .collect();
    assert_eq!(after, ["outer_kept", "outer_after"]);
}

#[test]
fn mark_dormant_updates_timestamp_and_mark_running_dormant_preserves_terminal_states() {
    let store = StoreConnection::open_in_memory().unwrap();
    let ws = seed_workspace(&store);
    let sessions = SessionRepository::new(store.conn());

    let seed = |unit: &str, state: NodeRuntimeState, updated: u64| {
        sessions
            .upsert(&SessionRecord {
                workspace_id: ws.clone(),
                node_id: node(unit),
                agent: AgentKind::Agy,
                session_id: None,
                runtime_state: state,
                status_summary: None,
                status_at: None,
                updated_at: at(updated),
            })
            .unwrap();
    };
    seed("u_removed", NodeRuntimeState::Working, 100);
    seed("u_working", NodeRuntimeState::Working, 100);
    seed("u_waiting", NodeRuntimeState::Waiting, 100);
    seed("u_blocked", NodeRuntimeState::Blocked, 100);
    seed("u_failed", NodeRuntimeState::Failed, 100);
    seed("u_crashed", NodeRuntimeState::Crashed, 100);
    seed("u_dormant", NodeRuntimeState::Dormant, 100);

    sessions
        .mark_dormant(&ws, &node("u_removed"), at(200))
        .unwrap();
    let affected = sessions.mark_running_dormant(at(300)).unwrap();
    assert_eq!(affected, 4);

    let by_unit: std::collections::BTreeMap<String, (NodeRuntimeState, TimestampMs)> = sessions
        .list_for_workspace(&ws)
        .unwrap()
        .into_iter()
        .map(|s| {
            (
                s.node_id.as_str().to_owned(),
                (s.runtime_state, s.updated_at),
            )
        })
        .collect();
    assert_eq!(by_unit["u_removed"], (NodeRuntimeState::Dormant, at(200)));
    assert_eq!(by_unit["u_working"], (NodeRuntimeState::Dormant, at(300)));
    assert_eq!(by_unit["u_waiting"], (NodeRuntimeState::Dormant, at(300)));
    assert_eq!(by_unit["u_blocked"], (NodeRuntimeState::Dormant, at(300)));
    assert_eq!(by_unit["u_failed"], (NodeRuntimeState::Dormant, at(300)));
    assert_eq!(by_unit["u_crashed"], (NodeRuntimeState::Crashed, at(100)));
    assert_eq!(by_unit["u_dormant"], (NodeRuntimeState::Dormant, at(100)));
}

#[test]
fn emergency_brake_updates_workspace_and_rejects_missing_id() {
    let store = StoreConnection::open_in_memory().unwrap();
    let ws = seed_workspace(&store);
    let workspaces = WorkspaceRepository::new(store.conn());

    let reason = text("boss stopped work");
    workspaces
        .update_emergency_brake(&ws, true, Some(&reason), at(9_000))
        .unwrap();
    let updated = workspaces.get(&ws).unwrap().unwrap();
    assert!(updated.emergency_brake_active);
    assert_eq!(updated.emergency_brake_reason, Some(reason));
    assert_eq!(updated.updated_at, at(9_000));

    let missing = WorkspaceId::parse("ws_missing").unwrap();
    assert!(workspaces.get(&missing).unwrap().is_none());
    assert!(matches!(
        workspaces.update_emergency_brake(&missing, false, None, at(9_500)),
        Err(StoreError::NotFound {
            table: "workspaces"
        })
    ));
}

#[test]
fn unsupported_schema_versions_are_rejected_on_open() {
    for bad_version in [2_u32, 99_u32] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mellos.sqlite");
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch(&format!(
                "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at_ms INTEGER NOT NULL);
                 INSERT INTO schema_migrations VALUES ({bad_version}, 0);"
            ))
            .unwrap();
        }
        let err = StoreConnection::open(&path).unwrap_err();
        assert!(matches!(
            err,
            StoreError::UnsupportedSchemaVersion {
                found,
                oldest: 3,
                current: CURRENT_SCHEMA_VERSION
            } if found == bad_version
        ));
    }
}

fn cache_key_for(direction: TranslationDirection, source: &str) -> TranslationCacheKey {
    TranslationCacheKey::compute(
        direction,
        source,
        TRANSLATOR_MODEL_ID,
        TRANSLATION_PROMPT_VERSION,
        "glossary_v1",
    )
}

#[test]
fn version_6_database_migrates_to_version_7_with_translation_cache_and_keeps_existing_data() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mellos.sqlite");
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(include_str!("fixtures/schema_v6.sql"))
            .unwrap();
    }

    let store = StoreConnection::open(&path).unwrap();
    assert_eq!(store.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);

    let ws = WorkspaceId::parse("ws_gta7").unwrap();
    assert_eq!(
        WorkspaceRepository::new(store.conn()).list().unwrap().len(),
        1
    );
    assert_eq!(
        SessionRepository::new(store.conn())
            .list_for_workspace(&ws)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        MessageRepository::new(store.conn())
            .list_recent(&ws, None, 10)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        InboxRepository::new(store.conn())
            .list(&ws, &node("sim"))
            .unwrap()
            .len(),
        1
    );

    let lru_index: String = store
        .conn()
        .query_row(
            "SELECT name FROM sqlite_master WHERE type = 'index' AND name = 'idx_translation_cache_lru'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(lru_index, "idx_translation_cache_lru");

    let cache = TranslationCacheRepository::new(store.conn());
    let direction = TranslationDirection::ToBoss(BossLanguage::SimplifiedChinese);
    let key = cache_key_for(direction, "build passed");
    let hash = source_hash("build passed");
    cache
        .put(
            &TranslationCacheWrite {
                cache_key: &key,
                source_hash: &hash,
                direction,
                model_id: TRANSLATOR_MODEL_ID,
                prompt_version: TRANSLATION_PROMPT_VERSION,
                glossary_fingerprint: "glossary_v1",
                translated_text: "构建通过",
                now: at(5_000),
            },
            DEFAULT_TRANSLATION_CACHE_MAX_BYTES,
        )
        .unwrap();
    assert_eq!(
        cache.get(&key, at(6_000)).unwrap().as_deref(),
        Some("构建通过")
    );

    drop(store);
    let reopened = StoreConnection::open(&path).unwrap();
    assert_eq!(reopened.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
    assert_eq!(
        TranslationCacheRepository::new(reopened.conn())
            .get(&key, at(7_000))
            .unwrap()
            .as_deref(),
        Some("构建通过")
    );
}

#[test]
fn translation_cache_get_refreshes_lru_and_put_evicts_oldest_entries() {
    assert_eq!(DEFAULT_TRANSLATION_CACHE_MAX_BYTES, 64 * 1024 * 1024);

    let store = StoreConnection::open_in_memory().unwrap();
    let cache = TranslationCacheRepository::new(store.conn());
    let direction = TranslationDirection::ToEnglish;

    let write_entry = |src: &str, translated: &str, now_ms: u64, cap: usize| {
        let key = cache_key_for(direction, src);
        let hash = source_hash(src);
        cache
            .put(
                &TranslationCacheWrite {
                    cache_key: &key,
                    source_hash: &hash,
                    direction,
                    model_id: TRANSLATOR_MODEL_ID,
                    prompt_version: TRANSLATION_PROMPT_VERSION,
                    glossary_fingerprint: "glossary_v1",
                    translated_text: translated,
                    now: at(now_ms),
                },
                cap,
            )
            .unwrap();
        key
    };

    let missing = cache_key_for(direction, "never stored");
    assert_eq!(cache.get(&missing, at(10)).unwrap(), None);
    assert_eq!(cache.total_bytes().unwrap(), 0);

    // Budget = 15 bytes: insert three 5-byte entries (total 15).
    let k1 = write_entry("s1", "11111", 100, 15);
    let k2 = write_entry("s2", "22222", 200, 15);
    let k3 = write_entry("s3", "33333", 300, 15);
    assert_eq!(cache.total_bytes().unwrap(), 15);

    // Reading k1 refreshes its last_used_at_ms to 400, making k2 (200) the oldest.
    assert_eq!(cache.get(&k1, at(400)).unwrap().as_deref(), Some("11111"));

    // Inserting a 6-byte entry (total would be 21 > 15) must evict k2 (200) and k3 (300),
    // leaving k1 (400, 5 bytes) and k4 (500, 6 bytes) for 11 <= 15 bytes.
    let k4 = write_entry("s4", "444444", 500, 15);
    assert_eq!(cache.total_bytes().unwrap(), 11);
    assert_eq!(cache.get(&k2, at(501)).unwrap(), None);
    assert_eq!(cache.get(&k3, at(502)).unwrap(), None);
    assert_eq!(cache.get(&k1, at(503)).unwrap().as_deref(), Some("11111"));
    assert_eq!(cache.get(&k4, at(504)).unwrap().as_deref(), Some("444444"));

    // Upserting k1 with a new translation updates both value and total_bytes cleanly.
    write_entry("s1", "11", 600, 15);
    assert_eq!(cache.total_bytes().unwrap(), 8);
    assert_eq!(cache.get(&k1, at(601)).unwrap().as_deref(), Some("11"));
}

#[test]
fn translation_cache_handles_oversized_entry_without_looping_or_wiping_cache() {
    let store = StoreConnection::open_in_memory().unwrap();
    let cache = TranslationCacheRepository::new(store.conn());
    let direction = TranslationDirection::ToBoss(BossLanguage::SimplifiedChinese);

    let keep_key = cache_key_for(direction, "small");
    let keep_hash = source_hash("small");
    cache
        .put(
            &TranslationCacheWrite {
                cache_key: &keep_key,
                source_hash: &keep_hash,
                direction,
                model_id: TRANSLATOR_MODEL_ID,
                prompt_version: TRANSLATION_PROMPT_VERSION,
                glossary_fingerprint: "glossary_v1",
                translated_text: "小",
                now: at(100),
            },
            10,
        )
        .unwrap();
    assert_eq!(cache.total_bytes().unwrap(), 3);

    // Writing a 20-byte translation under a 10-byte cap does not loop or wipe existing cache.
    let big_key = cache_key_for(direction, "huge");
    let big_hash = source_hash("huge");
    cache
        .put(
            &TranslationCacheWrite {
                cache_key: &big_key,
                source_hash: &big_hash,
                direction,
                model_id: TRANSLATOR_MODEL_ID,
                prompt_version: TRANSLATION_PROMPT_VERSION,
                glossary_fingerprint: "glossary_v1",
                translated_text: "01234567890123456789",
                now: at(200),
            },
            10,
        )
        .unwrap();
    assert_eq!(cache.get(&big_key, at(201)).unwrap(), None);
    assert_eq!(
        cache.get(&keep_key, at(202)).unwrap().as_deref(),
        Some("小")
    );
    assert_eq!(cache.total_bytes().unwrap(), 3);

    // Overwriting an existing key with an oversized value removes the stale entry too.
    cache
        .put(
            &TranslationCacheWrite {
                cache_key: &keep_key,
                source_hash: &keep_hash,
                direction,
                model_id: TRANSLATOR_MODEL_ID,
                prompt_version: TRANSLATION_PROMPT_VERSION,
                glossary_fingerprint: "glossary_v1",
                translated_text: "01234567890123456789",
                now: at(300),
            },
            10,
        )
        .unwrap();
    assert_eq!(cache.get(&keep_key, at(301)).unwrap(), None);
    assert_eq!(cache.total_bytes().unwrap(), 0);
}

#[test]
fn version_7_database_migrates_to_version_8_with_tickets_and_keeps_existing_data() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mellos.db");
    {
        let raw = rusqlite::Connection::open(&path).unwrap();
        raw.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at_ms INTEGER NOT NULL);
             INSERT INTO schema_migrations (version, applied_at_ms) VALUES (7, 1000);
             CREATE TABLE workspaces (
                 id TEXT PRIMARY KEY, name TEXT NOT NULL, repo_root TEXT NOT NULL UNIQUE,
                 emergency_brake_active INTEGER NOT NULL DEFAULT 0, emergency_brake_reason TEXT,
                 created_at_ms INTEGER NOT NULL, updated_at_ms INTEGER NOT NULL
             );
             CREATE TABLE sessions (
                 workspace_id TEXT NOT NULL, node_id TEXT NOT NULL, agent TEXT NOT NULL,
                 session_id TEXT, runtime_state TEXT NOT NULL, status_summary TEXT,
                 status_at_ms INTEGER, updated_at_ms INTEGER NOT NULL,
                 PRIMARY KEY (workspace_id, node_id)
             );
             CREATE TABLE messages (
                 seq INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT NOT NULL UNIQUE,
                 workspace_id TEXT NOT NULL, from_node TEXT NOT NULL, to_node TEXT NOT NULL,
                 direction TEXT NOT NULL, body TEXT NOT NULL, created_at_ms INTEGER NOT NULL
             );
             CREATE TABLE inbox (
                 seq INTEGER PRIMARY KEY AUTOINCREMENT, workspace_id TEXT NOT NULL,
                 node_id TEXT NOT NULL, from_unit TEXT, waits_out_stop INTEGER NOT NULL,
                 rendered TEXT NOT NULL
             );
             CREATE TABLE translation_cache (
                 cache_key TEXT PRIMARY KEY, source_hash TEXT NOT NULL, direction TEXT NOT NULL,
                 target_lang TEXT NOT NULL, model_id TEXT NOT NULL, prompt_version INTEGER NOT NULL,
                 glossary_fingerprint TEXT NOT NULL, translated_text TEXT NOT NULL,
                 byte_len INTEGER NOT NULL, last_used_at_ms INTEGER NOT NULL
             );
             INSERT INTO workspaces VALUES ('ws_v7', 'V7Proj', 'C:/Projects/V7', 0, NULL, 100, 100);",
        )
        .unwrap();
    }

    let store = StoreConnection::open(&path).unwrap();
    assert_eq!(store.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
    let workspaces = WorkspaceRepository::new(store.conn()).list().unwrap();
    assert_eq!(workspaces.len(), 1);
    assert_eq!(workspaces[0].id.as_str(), "ws_v7");

    let repo = mellos_store::tickets::TicketRepository::new(store.conn());
    assert_eq!(repo.next_number(&workspaces[0].id).unwrap(), 1);
}
