-- Contract fixture board. Applied on top of a freshly created, migrated database (which
-- already holds the `default` project), by scripts/record_contract.py for the Python
-- board and by src/contract_tests for Kanbot. Only placeholders: no real data.

UPDATE projects SET created_at = '2026-01-01T00:00:00+00:00' WHERE id = 'default';

INSERT INTO projects (id, name, color, icon, sort_order, archived, path, created_at,
                      auto_merge, max_workers, description, goal, priority) VALUES
 ('alpha', 'Alpha', '#3366FF', 'AL', 1, 0, '/srv/example/alpha', '2026-01-02T00:00:00+00:00',
  0, 2, 'Example project with a repository path', 'Ship the example feature set', 'high'),
 ('beta', 'Beta', '#22AA66', 'BE', 2, 0, NULL, '2026-01-03T00:00:00+00:00',
  0, NULL, '', '', 'normal'),
 ('gamma', 'Gamma', '#AA6622', 'GA', 3, 1, NULL, '2026-01-04T00:00:00+00:00',
  0, NULL, 'Archived project', '', 'low');

INSERT INTO tasks (id, title, status, priority, size, assignee, description, acceptance,
                   external_blocker, created_at, moved_at, column_order, project_id,
                   archived_at) VALUES
 ('T-001', 'Set up the repository', 'done', 'normal', 'S', 'user', 'Create the repo.', 'Repo exists.',
  NULL, '2026-02-01T09:00:00+00:00', '2026-02-02T09:00:00+00:00', 0, 'alpha', NULL),
 ('T-002', 'Design the data model', 'in_progress', 'high', 'L', 'agent:dev', 'Tables and indexes.', 'Reviewed schema.',
  NULL, '2026-02-01T09:10:00+00:00', '2026-02-03T09:00:00+00:00', 0, 'alpha', NULL),
 ('T-003', 'Write the API', 'approved', 'high', 'M', NULL, 'REST routes.', 'All routes tested.',
  NULL, '2026-02-01T09:20:00+00:00', '2026-02-03T10:00:00+00:00', 0, 'alpha', NULL),
 ('T-004', 'Build the UI', 'testing', 'normal', 'L', 'agent:dev', 'Board and dialogs.', 'Works in a browser.',
  NULL, '2026-02-01T09:30:00+00:00', '2026-02-04T09:00:00+00:00', 0, 'alpha', NULL),
 ('T-005', 'Plan the release', 'backlog', 'low', 'S', NULL, '', '',
  NULL, '2026-02-01T09:40:00+00:00', '2026-02-01T09:40:00+00:00', 0, 'alpha', NULL),
 ('T-006', 'Ask the owner about scope', 'analyst', 'normal', 'M', 'agent:analyst', 'Open question.', '',
  NULL, '2026-02-01T09:50:00+00:00', '2026-02-04T10:00:00+00:00', 0, 'alpha', NULL),
 ('T-007', 'Wait for credentials', 'blocked', 'high', 'S', 'user', 'Needs access.', '',
  'Ops: grant example access', '2026-02-01T10:00:00+00:00', '2026-02-05T09:00:00+00:00', 0, 'alpha', NULL),
 ('T-008', 'Acceptance run', 'uat', 'normal', 'M', 'user', 'Final checks.', 'Signed off.',
  NULL, '2026-02-01T10:10:00+00:00', '2026-02-05T10:00:00+00:00', 0, 'beta', NULL),
 ('T-009', 'Drop the old importer', 'cancelled', 'low', 'S', NULL, 'No longer needed.', '',
  NULL, '2026-02-01T10:20:00+00:00', '2026-02-06T09:00:00+00:00', 0, 'beta', NULL),
 ('T-010', 'Old finished card', 'done', 'normal', 'M', 'user', 'Shipped last month.', '',
  NULL, '2026-02-01T10:30:00+00:00', '2026-02-06T10:00:00+00:00', 1, 'alpha', '2026-02-07T09:00:00+00:00'),
 ('T-011', 'Triage inbox', 'backlog', 'normal', 'M', NULL, 'Default project card.', '',
  NULL, '2026-02-01T10:40:00+00:00', '2026-02-01T10:40:00+00:00', 0, 'default', NULL),
 ('T-012', 'Second backlog card', 'backlog', 'high', 'S', NULL, '', '',
  NULL, '2026-02-01T10:50:00+00:00', '2026-02-01T10:50:00+00:00', 1, 'alpha', NULL);

INSERT INTO task_history (id, task_id, ts, actor, action, from_status, to_status, comment) VALUES
 (1, 'T-001', '2026-02-01T09:00:00+00:00', 'user', 'create', NULL, 'backlog', NULL),
 (2, 'T-001', '2026-02-02T09:00:00+00:00', 'user', 'move', 'backlog', 'done', 'Done at once.'),
 (3, 'T-002', '2026-02-01T09:10:00+00:00', 'user', 'create', NULL, 'backlog', NULL),
 (4, 'T-002', '2026-02-02T09:10:00+00:00', 'user', 'move', 'backlog', 'approved', NULL),
 (5, 'T-002', '2026-02-03T09:00:00+00:00', 'agent:dev', 'move', 'approved', 'in_progress', 'Starting.'),
 (6, 'T-002', '2026-02-03T09:30:00+00:00', 'agent:dev', 'comment', NULL, NULL, 'Draft schema ready.'),
 (7, 'T-003', '2026-02-01T09:20:00+00:00', 'user', 'create', NULL, 'backlog', NULL),
 (8, 'T-003', '2026-02-03T10:00:00+00:00', 'user', 'move', 'backlog', 'approved', NULL),
 (9, 'T-004', '2026-02-01T09:30:00+00:00', 'user', 'create', NULL, 'backlog', NULL),
 (10, 'T-004', '2026-02-04T09:00:00+00:00', 'agent:dev', 'move', 'in_progress', 'testing', 'PR is up.'),
 (11, 'T-004', '2026-02-04T09:05:00+00:00', 'user', 'assign', NULL, NULL, 'agent:dev'),
 (12, 'T-006', '2026-02-01T09:50:00+00:00', 'user', 'create', NULL, 'backlog', NULL),
 (13, 'T-007', '2026-02-05T09:00:00+00:00', 'user', 'update', NULL, NULL, 'external_blocker'),
 (14, 'T-010', '2026-02-07T09:00:00+00:00', 'user', 'archive', NULL, NULL, NULL);

INSERT INTO task_links (task_id, type, value) VALUES
 ('T-002', 'file', 'docs/schema.md'),
 ('T-002', 'plan', 'PLAN.md#data-model'),
 ('T-004', 'pr', 'https://github.com/example/alpha/pull/7'),
 ('T-004', 'url', 'https://example.com/ui-spec'),
 ('T-006', 'memory', 'scope-notes');

INSERT INTO task_blockers (task_id, blocker_id) VALUES
 ('T-003', 'T-002'),
 ('T-004', 'T-001');

INSERT INTO task_attachments (id, task_id, filename, mime, size, created_at, actor) VALUES
 ('a1b2c3d4e5f60718', 'T-003', 'mockup.png', 'image/png', 1024, '2026-02-03T10:05:00+00:00', 'user');

INSERT INTO task_agent_status (task_id, state, detail, worktree, pr_url, pr_number, ci, source,
                               updated_at) VALUES
 ('T-004', 'working', 'Running the test suite', 'alpha-ui', 'https://github.com/example/alpha/pull/7',
  7, 'pending', 'agent:kanban-sync', '2026-02-04T09:10:00+00:00'),
 ('T-006', 'question', 'Which scope do you want?', NULL, NULL, NULL, 'none', 'agent:kanban-sync',
  '2026-02-04T10:10:00+00:00');

INSERT INTO project_sources (project_id, type, config, last_sync_at, created_at) VALUES
 ('alpha', 'plan_md', '{"file": "PLAN.md"}', '2026-02-03T08:00:00+00:00', '2026-02-02T08:00:00+00:00');

INSERT OR REPLACE INTO settings (key, value) VALUES
 ('autopilot_enabled', '0'),
 ('automation_paused', '1'),
 ('max_workers_total', '3'),
 ('max_workers_per_project', '2');

UPDATE meta SET value = '13' WHERE key = 'next_id';
