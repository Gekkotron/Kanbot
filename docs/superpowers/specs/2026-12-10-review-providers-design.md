# Review providers: Claude, Codex, Gemini, Groq, NVIDIA (T-522)

## Intent

Every Review & merge spends the user's Claude subscription twice: once to review the PR,
once per fix round. The 5-hour window runs out. The user wants to pick who reviews (and who
fixes), including free API platforms (Groq, NVIDIA), with rate limits handled cleanly.

## Decisions (from the card)

- Reviewer: `claude` | `codex` | `gemini` | `groq` | `nvidia`, with a model field.
- When the chosen reviewer cannot review (rate or usage limit, diff too large for the model),
  the person chooses in Settings what happens:
  - `stop` (default): the run stops and the card says why. The person can then force a
    Review & merge with another reviewer from the card's Review menu.
  - `fixer`: the review continues with the fixer agent (a subscription CLI), and the card says so.

## Goals

1. Defaults keep today's behavior exactly: reviewer and fixer `claude`, `KANBAN_REVIEW_MODEL`
   honoured, same comments, same exit codes.
2. Settings dialog: reviewer, reviewer model, fixer, fixer model, fallback, Groq and NVIDIA
   API keys (write-only: the API only says whether a key is set).
3. Card Review menu: a per-run reviewer choice (people only).
4. Rate limits: a short wait (`retry-after` up to 120 s) is waited out inside the run, at most
   3 attempts. A longer limit, a too-large diff, or a CLI usage limit of a non-Claude
   reviewer follows the fallback setting.

## Non-goals

- No TLS or HTTP client crate: HTTPS goes through `curl` via `src/ext` (`Cmd`), which keeps
  the binary and the runner's memory as they are.
- No chunking of large diffs for small-context models: a diff too large is reported.
- API reviewers (Groq, NVIDIA) never fix code: they have no tools. The fixer is an agent CLI.

## Constraints found

- Groq free tier on its best models (`openai/gpt-oss-120b`, `qwen/qwen3.8-27b`): 30 RPM,
  1K RPD, 8K TPM, 200K TPD. 429 carries `retry-after` (seconds). OpenAI-compatible at
  `https://api.groq.com/openai/v1`. A request larger than the TPM answers "Request too large".
- NVIDIA hosted endpoints: OpenAI-compatible at `https://integrate.api.nvidia.com/v1`.
- Codex and Gemini CLI flags could only be partly verified, and neither CLI is installed on
  the dev Mac. So the runner does not depend on their sandbox letting them write `.git`: for
  them, the runner commits the fix round's changes itself.

## Approaches considered

1. **One provider for everything.** Simple, but Groq and NVIDIA cannot edit code, so fix
   rounds would be impossible with them. Rejected.
2. **Reviewer and fixer chosen separately (picked).** The reviewer can be any of the five;
   the fixer is one of the three agent CLIs. The fallback setting chooses what a failed
   cheap review does.
3. **A fallback chain (Groq, then NVIDIA, then Claude).** More settings, harder to explain.
   Not asked for.

## Design

### Settings (table `settings`, text values; agent-kanban ignores unknown keys)

| key | values | default |
|---|---|---|
| `review_provider` | claude, codex, gemini, groq, nvidia | claude |
| `review_model` | free text, empty = provider default | empty |
| `fix_provider` | claude, codex, gemini | claude |
| `fix_model` | free text | empty |
| `review_fallback` | stop, fixer | stop |
| `groq_api_key`, `nvidia_api_key` | secret | none (env `GROQ_API_KEY` / `NVIDIA_API_KEY` used when unset) |

Provider default models: claude and the agent CLIs use their own default (claude: env
`KANBAN_REVIEW_MODEL` when set, as today); groq `openai/gpt-oss-120b`; nvidia
`meta/llama-3.3-70b-instruct`. `/api/settings` is unchanged; new route
`GET|PATCH /api/settings/review` (BEHAVIOR.md, A.2.11).

### Job environment

The queue reads the review settings when it spawns `kanbot review <card> <mode>` and sets
`KANBAN_REVIEWER`, `KANBAN_REVIEWER_MODEL`, `KANBAN_FIXER`, `KANBAN_FIXER_MODEL`,
`KANBAN_REVIEW_FALLBACK`, and the API keys stored in the DB. A per-run reviewer (from the card)
is kept in the job's `ctx` (`"reviewer"`) so a requeue after a restart keeps it, and replaces
`KANBAN_REVIEWER`. The runner reads these in `ReviewConfig`.

### Runner

`Tools.claude: &Claude` becomes `reviewer: &dyn Agent` and `fixer: &dyn Agent`. `Agent`
(in `src/ext/agent.rs`) returns the same normalised output as today's `ClaudeOut`
(`is_error`, `result`, `structured_output`) so `parse_verdict` is unchanged. Implementations:

- `Claude`: unchanged.
- `Codex` (`codex exec`): review `--sandbox read-only --output-schema <file> -o <file>`; fix
  `--sandbox workspace-write -c sandbox_workspace_write.network_access=true`; the runner commits.
- `Gemini` (`gemini -p … --output-format json`): review `--approval-mode default`; fix
  `--approval-mode yolo`; the runner commits. The JSON verdict is read from `response`.
- `ChatApi` (Groq, NVIDIA) via `curl`: one chat completion with the review instructions, the
  repo's CLAUDE.md (first 4000 chars) and the diff (`git diff` against the base, already in
  `ReviewGit::pr_diff`), `response_format: json_object`. The key goes in a 0600 curl config
  file in the run dir, deleted after the call: never in argv.

Codex, Gemini and the APIs never get `GH_TOKEN`: they cannot push or merge. Agent CLIs read
the diff from `<run dir>/review-N.diff`.

Outcomes besides a verdict: `AgentError::Limited(why)` (429 beyond the wait, a CLI usage
limit of a non-Claude agent), `AgentError::TooLarge(why)` (413, "Request too large", context
length), `AgentError::Rejected(why)` (401/403: bad key; blocks with
`review: <Name> rejected the API key (HTTP 401)`). 5xx and curl network failures are network
errors (the A.2.8 transient retry).

Limited / TooLarge on the review step:
- fallback `fixer` and the fixer is another provider: comment
  `review: <Name> could not review (<why>); reviewing with <Fixer> instead`, run the fixer's review.
- otherwise: Block (on demand: comment) with
  `review: <Name> could not review: <why>. Pick another reviewer in the Review & merge menu to review it now.`

A Claude reviewer keeps today's usage-limit path (exit 75 and its comment). A non-Claude
fixer that hits its limit gets the same path with its name:
`review: <Name> usage limit reached, click Review & merge to retry`.

### UI

- Settings dialog, "Reviewer" fieldset: reviewer select, model input (datalist of
  suggestions), fixer select, fixer model, fallback select ("Stop and say why" / "Review with
  the fixer"), Groq and NVIDIA key password inputs ("saved" placeholder, a Clear button).
- Card Review ▾ menu: "Reviewer" select (Default (<name>), then the five). A non-default
  choice is sent as `reviewer` in the review body.

### API (people only for `reviewer`)

`POST /api/tasks/{id}/review` takes an optional `reviewer`. Unknown -> 400
`reviewer must be claude, codex, gemini, groq or nvidia`. From a machine actor -> 403
`only a person can choose the reviewer`. A request with a reviewer is not a plain click.

## Acceptance

1. With default settings every existing test passes unchanged.
2. `GET /api/settings/review` never returns a key; PATCH validates every field (400s).
3. Groq/NVIDIA review: request built through a fake `Cmd`; verdict parsed; a short 429 is
   waited out; a long 429 and a 413 follow the fallback; a 401 blocks with its reason.
4. Codex/Gemini review and fix invocations checked through the fake; the runner commits a
   fixer's working-tree changes with the co-author line.
5. The Review menu's reviewer reaches the job (ctx and env), survives a requeue.
6. Settings and Review menu UI, with `node --test` coverage of the pure helpers.
7. BEHAVIOR.md (A.2.4, A.2.10, new A.2.11) and ARCHITECTURE.md module list updated.

## Left to the builder

Exact datalist suggestions; log wording; file split to stay under ~400 lines each.
