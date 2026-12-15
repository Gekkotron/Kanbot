`orca --json` answers for the Orca backend's tests (Orca 1.4.305).

Every file here is a live capture of the real CLI, taken on 2026-12-14 against a scratch git
repo (`orca repo add`, `worktree create`, a chat and a terminal `agent launch`, `agent
list/read/send`, `terminal close`, `worktree rm`). Home and scratch paths were replaced by
`/srv/...` placeholders; the ids are the ones Orca generated.

- `status-down.json` and `error-runtime-unavailable.json` were captured with the app closed.
- `error-agent-unknown.json` is the answer for a well-formed id (a UUID) Orca does not know;
  a malformed id such as `nope` answers `agent_invalid_id` instead.
- `agent-read-user-last.json` was read right after a launch, before the agent answered.

Answers a live run did not give are inline in the tests, marked as built from Orca's runtime
code: `worktree rm` with `removing: true` or a kept checkout, and an agent without a session id.
To refresh: start Orca, repeat the commands above, then replace the paths.
