-- Base schema, run on every open. Every statement is idempotent (IF NOT EXISTS,
-- INSERT OR IGNORE) so an existing agent-kanban database (v13) opens in place.
-- Columns added after v1 come from the migrations in migrate.rs, never from here,
-- except on tables created fresh (see docs/BEHAVIOR.md, B.1.1 and B.1.2).

CREATE TABLE IF NOT EXISTS projects (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL,
    color       TEXT NOT NULL DEFAULT '#F10D30',
    icon        TEXT NOT NULL DEFAULT '',
    sort_order  INTEGER NOT NULL DEFAULT 0,
    archived    INTEGER NOT NULL DEFAULT 0,
    path        TEXT,
    created_at  TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS tasks (
    id               TEXT PRIMARY KEY,
    title            TEXT NOT NULL,
    status           TEXT NOT NULL DEFAULT 'backlog',
    priority         TEXT NOT NULL DEFAULT 'normal',
    size             TEXT NOT NULL DEFAULT 'M',
    assignee         TEXT,
    description      TEXT NOT NULL DEFAULT '',
    acceptance       TEXT NOT NULL DEFAULT '',
    external_blocker TEXT,
    created_at       TEXT NOT NULL,
    moved_at         TEXT NOT NULL,
    column_order     INTEGER NOT NULL DEFAULT 0,
    project_id       TEXT NOT NULL DEFAULT 'default',
    archived_at      TEXT
);

CREATE INDEX IF NOT EXISTS idx_tasks_status ON tasks(status, column_order);
CREATE INDEX IF NOT EXISTS idx_tasks_assignee ON tasks(assignee);

CREATE TABLE IF NOT EXISTS task_links (
    task_id  TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    type     TEXT NOT NULL,
    value    TEXT NOT NULL,
    PRIMARY KEY (task_id, type, value)
);

CREATE TABLE IF NOT EXISTS task_attachments (
    id          TEXT PRIMARY KEY,
    task_id     TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    filename    TEXT NOT NULL,
    mime        TEXT NOT NULL,
    size        INTEGER NOT NULL,
    created_at  TEXT NOT NULL,
    actor       TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_attachments_task ON task_attachments(task_id, created_at);

CREATE TABLE IF NOT EXISTS task_history (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id      TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    ts           TEXT NOT NULL,
    actor        TEXT NOT NULL,
    action       TEXT NOT NULL,
    from_status  TEXT,
    to_status    TEXT,
    comment      TEXT
);

CREATE INDEX IF NOT EXISTS idx_history_task ON task_history(task_id, ts);

CREATE TABLE IF NOT EXISTS task_blockers (
    task_id     TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    blocker_id  TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    PRIMARY KEY (task_id, blocker_id),
    CHECK (task_id != blocker_id)
);

CREATE TABLE IF NOT EXISTS project_sources (
    project_id    TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    type          TEXT NOT NULL,
    config        TEXT NOT NULL,
    last_sync_at  TEXT,
    created_at    TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS rule_firings (
    rule_key  TEXT NOT NULL,
    task_id   TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    anchor    TEXT NOT NULL,
    fired_at  TEXT NOT NULL,
    PRIMARY KEY (rule_key, task_id, anchor)
);

CREATE TABLE IF NOT EXISTS command_runs (
    rule_key         TEXT NOT NULL,
    task_id          TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    runs             INTEGER NOT NULL DEFAULT 0,
    last_started_at  TEXT,
    last_rc          INTEGER,
    PRIMARY KEY (rule_key, task_id)
);

CREATE TABLE IF NOT EXISTS command_jobs (
    rule_key    TEXT NOT NULL,
    task_id     TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    state       TEXT NOT NULL,
    rule_name   TEXT NOT NULL,
    ctx         TEXT NOT NULL,
    pid         INTEGER,
    proc_start  TEXT,
    queued_at   TEXT NOT NULL,
    started_at  TEXT,
    PRIMARY KEY (rule_key, task_id)
);

CREATE TABLE IF NOT EXISTS task_agent_status (
    task_id     TEXT PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
    state       TEXT NOT NULL,
    detail      TEXT,
    worktree    TEXT,
    pr_url      TEXT,
    pr_number   INTEGER,
    ci          TEXT,
    source      TEXT NOT NULL,
    updated_at  TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

INSERT OR IGNORE INTO meta(key, value) VALUES ('schema_version', '4');
INSERT OR IGNORE INTO meta(key, value) VALUES ('next_id', '1');
