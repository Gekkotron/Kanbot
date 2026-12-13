`orca --json` answers for the Orca backend's tests (Orca 1.4.305).

- `status-down.json` and `error-runtime-unavailable.json` were captured from the real CLI with
  the app closed (the home path replaced by a placeholder).
- The others are built from the field names in the CLI and runtime code of the same version
  (`out/cli/**`, `packed-backend-*.js`), with placeholder paths and ids. Replace them with
  live captures once Orca runs workers.
