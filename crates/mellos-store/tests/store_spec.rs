use mellos_core::data::message::{Message, MessageContent, MessageDirection, MessageId};
use mellos_core::data::node::{AgentKind, NodeId};
use mellos_core::data::paths::RepoRoot;
use mellos_core::data::runtime::NodeRuntimeState;
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::timestamp::TimestampMs;
use mellos_store::db::StoreConnection;
use mellos_store::inbox::{InboxMessage, InboxRepository};
use mellos_store::messages::MessageRepository;
use mellos_store::migrations::CURRENT_SCHEMA_VERSION;
use mellos_store::sessions::{SessionRecord, SessionRepository};
use mellos_store::workspaces::{WorkspaceId, WorkspaceRecord, WorkspaceRepository};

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
    let ws = WorkspaceId::parse("ws_gta7").unwrap();
    let held = InboxRepository::new(store.conn())
        .list(&ws, &node("sim"))
        .unwrap();
    assert_eq!(held.len(), 1);
    let message = &held[0].message;
    assert_eq!(message.from_unit, Some(node("root")));
    assert!(message.waits_out_stop);
    assert!(message.rendered.ends_with("\nstop the build"));
}
