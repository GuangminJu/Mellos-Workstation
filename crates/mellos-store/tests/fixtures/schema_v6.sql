CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at_ms INTEGER NOT NULL);
INSERT INTO schema_migrations VALUES (6, 1000);
CREATE TABLE workspaces (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    repo_root TEXT NOT NULL UNIQUE,
    emergency_brake_active INTEGER NOT NULL DEFAULT 0,
    emergency_brake_reason TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE TABLE sessions (
    workspace_id TEXT NOT NULL,
    node_id TEXT NOT NULL,
    agent TEXT NOT NULL,
    session_id TEXT,
    runtime_state TEXT NOT NULL,
    status_summary TEXT,
    status_at_ms INTEGER,
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (workspace_id, node_id),
    FOREIGN KEY (workspace_id) REFERENCES workspaces(id) ON DELETE CASCADE
);
CREATE TABLE messages (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    workspace_id TEXT NOT NULL,
    from_node TEXT NOT NULL,
    to_node TEXT NOT NULL,
    direction TEXT NOT NULL,
    body TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    FOREIGN KEY (workspace_id) REFERENCES workspaces(id) ON DELETE CASCADE
);
CREATE INDEX idx_messages_workspace ON messages (workspace_id, seq);
CREATE TABLE inbox (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    workspace_id TEXT NOT NULL,
    node_id TEXT NOT NULL,
    from_unit TEXT,
    waits_out_stop INTEGER NOT NULL,
    rendered TEXT NOT NULL,
    FOREIGN KEY (workspace_id) REFERENCES workspaces(id) ON DELETE CASCADE
);
CREATE INDEX idx_inbox_node ON inbox (workspace_id, node_id, seq);
INSERT INTO workspaces VALUES ('ws_gta7', 'GTA7', 'D:/GTA7', 0, NULL, 1000, 2000);
INSERT INTO sessions VALUES ('ws_gta7', 'root', 'agy', 'sess_6', 'Waiting', 'ready', 1500, 2000);
INSERT INTO messages (id, workspace_id, from_node, to_node, direction, body, created_at_ms)
VALUES ('msg_6', 'ws_gta7', 'root', 'sim', 'down', 'keep going', 1800);
INSERT INTO inbox (workspace_id, node_id, from_unit, waits_out_stop, rendered)
VALUES ('ws_gta7', 'sim', 'root', 1, 'pending in v6');
