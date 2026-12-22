# BURO build plan: pass Ollama and Bionic

The base is branch `feat/superar-concorrencia` at 7298c03. I checked the hot spots in the code. Statements about rivals come from the findings you gave me.

## Corrections from reading the code
Builders should follow these over the findings.

1. **TurnGuard:** `agent::run` and `run_delegated` are called at `chat.rs:2461/2479`, before the chat guard starts at 2625. They can start their own guard, so nothing needs passing in. Only `ToolChat` uses the outer token.
2. **Context window:** put it on the `Llm` trait as `fn context_window(&self) -> Option<u32> { None }`. A new `AgentContext` field would break about 15 construction sites.
3. **Broken tool arguments:** add `call_errors: Vec<(usize, String)>` to `ToolChatOutcome`, which has `Default`. Leave `ToolCall` alone, because it is built in many files.
4. **Timings:** `ChatOutcome` derives `Eq`, so store integers (tokens and microseconds), not floats.
5. **Task recovery needs no migration:** use status `na fila` before `MODEL_TASKS.acquire()` and `executando` after it. The two are then distinguishable at startup.
6. **FTS5** is compiled in (`libsqlite3-sys-0.37.0/build.rs:132`).
7. **File lock:** std `File::try_lock` needs Rust 1.89. CI uses stable and this PC has 1.99, so raise `rust-version` to 1.89 instead of adding `fs4`.
8. **Shell exit code:** `powershell -Command` normally reduces a native exit code to 0 or 1. Test this. If confirmed, append `exit $LASTEXITCODE` where it is safe.

## Ranking (impact per effort)

| # | Package | Kind | Effort | Wave |
|---|---|---|---|---|
| F0 | Shared contracts | enabler | S | 0 |
| P1 | Startup, database and task safety | data loss | M | 1 |
| P4 | Agent wiring: right tools, turn ownership, sampling | bug | M | 1 |
| P2 | Agent loop: guards, context, repair | bug | L | 1 |
| P3 | Agent tools: read, edit, shell, atomic write | bug, data loss | L | 1 |
| P5 | API correctness | bug | L | 1 |
| P7 | Settings, drafts, visible errors | bug, privacy | M | 1 |
| P8 | Honest answers: cut-off notice, real speed, links, smooth stream | bug, UX | M | 1 |
| P6 | Engine memory and cache correctness | bug | M | 1 |
| P10 | Downloads and relay | bug | M | 1 |
| P11 | Answer versions | data loss | L | 2 |
| P12 | `project_check` and "Verificado" | parity | M | 2 |
| P9 | Search, indexes, palette | parity | M | 2 |
| P14 | API model management and `buro` CLI | parity | L | 2 |
| P13 | SKILL.md | parity | M | 2 |
| P15 | History tools and `explore` | parity | M | 2 |
| P16 | Highlighting, math, accessibility | parity | M | 2 |
| P17 | Audio over the API | parity | M | 3 |
| P18 | Keep-alive, parallel slots, n-gram experiment | performance | L | 3 |
| P19 | MCP OAuth | parity | M | 3 |
| P20 | Folder trigger for tasks | advantage | M | 3 |

If only five ship, take P1, P4, P2, P3 and P5.

---

## Wave 0: F0, shared contracts (S, alone, merge first)
- **Files:** `crates/runtime/src/adapter.rs`, `crates/agent/src/{lib,tools}.rs` (types only), all construction sites, and the TS step type.
- **Behaviour:** none changes. The types added are:
  - `EngineTimings`.
  - `ToolChatOutcome { finish_reason, timings, call_errors }` and `ChatOutcome.timings`.
  - `Llm::context_window`.
  - `exit_code: Option<i32>` on `ToolOutput` and `StepRecord`.
  - `run_agent -> Result<AgentRun, AgentFailure { error, steps }>`. A typed error forces every caller to handle the steps.
- **Tests:** old stored steps and executions still deserialise; all existing tests pass.

## Wave 1: nine packages in parallel

### P1. Startup, database and task safety (M)
- **Files:** `crates/conversations/**`, new `backup.rs`, desktop `lib.rs`, new `instance_lock.rs`, `tasks.rs`.
- **Behaviour:**
  1. Take an exclusive lock on `<data_dir>/buro.lock` before `Store::open`. If it is held, exit without touching the database. Add the single-instance plugin first in the chain to focus the open window, and skip it when `BURO_DATA_DIR` is set.
  2. Copy the database before any migration, then run `quick_check` on the copy. Later in the package, add a daily copy (keep 5), 14 log files, and archiving of old audit rows.
  3. On a start failure, show a native dialog inside `setup`, because `panic=abort` kills the app otherwise. Offer to restore and state the backup's date. Never restore silently, and move damaged files aside instead of deleting them.
  4. Tasks: wait up to 30 minutes for a busy conversation instead of cancelling its answer. If it is still busy, use a "Tarefas" conversation.
  5. On restart, a one-shot that was `na fila` is queued again. One that was `executando` becomes `interrompida` with "Rodar agora". Every early return sets a final status, and pause or delete cancels a running task.
  6. A branch copies `project_folder` along with `local_only`.
- **Tests:**
  - A second lock on the same folder fails; another folder works.
  - A garbage file, a truncated file and a future schema each give the right outcome.
  - A failed migration leaves the backup intact.
  - A busy conversation is not cancelled.
  - Both restart cases behave as above.
  - A branch keeps its folder, with and without local-only.
- **Conflicts:** owns `migrations.rs` and desktop `lib.rs`. Others only append command registrations.

### P2. Agent loop (L, three PRs)
- **Files:** `crates/agent/src/lib.rs`, new `loop_guard.rs`, `context.rs`, `repair.rs`, `tests.rs`, `crates/permissions/src/lib.rs`.
- **PR 1, guards (S):**
  - A call is a repeat only if name, arguments and epoch match.
  - The epoch advances after a successful call that can change something: any write, `ShellExecute` or a browser click. A web search does not advance it.
  - `shell_run` and `browser_read` may run twice in one epoch. Stop only on identical output.
  - `repeats` means "in a row" in every mode.
  - A step with `exit_code` set counts as evidence, not failure, for both the "all tools failed" rule and the failures counter.
  - At 3 real failures, give one corrective note. Stop at 6.
- **PR 2, context (M):**
  - Before each step, estimate messages plus tool schemas, corrected by the last `prompt_tokens`.
  - Above 75%, replace the oldest results with stubs, keeping the last 5 and any error. If that is not enough, add a deterministic digest built from the steps.
  - Never touch the system prompt, the request, project notes or call/result pairs.
  - Keep the untrusted taint, and clear guard entries for removed results.
  - On an engine context error, trim hard and retry once. Match both "exceeds the available context size" and "Context size has been exceeded".
- **PR 3, repair (M):**
  - Fix syntax only, map known aliases, and coerce simple types. The approval card shows the final arguments.
  - Never run arguments cut by length; tell the model instead.
  - Unknown tools list the valid names. A registered tool that was not offered is added for the next step. Keep the hidden rest inside `ToolRegistry`, so no signature changes.
- **Tests:**
  - Read, edit, re-read returns the new text.
  - Test, edit, test runs twice.
  - A red test followed by an explanation keeps the explanation; the invented-page test still passes.
  - 200 steps of 12k results stay within budget with valid pairs.
  - An overflow recovers once.
  - A truncated `fs_write` never executes.
- **Conflicts:** none after F0.

### P3. Agent tools (L, four PRs)
- **Files:** `crates/agent/src/tools.rs`, `tests_files.rs`, `crates/agent/Cargo.toml`, `project.rs`, new `read.rs`, `edit.rs`, `shell.rs`, `atomic.rs`. The first commit is a pure move out of `tools.rs`.
- **PR 1, atomic writes (S):** temp file in the same folder, `sync_all`, then rename. Use it for write, edit and restore. Report non-UTF-8 originals honestly. `fs_edit` refuses a file that changed since it was read.
- **PR 2, reading and editing (M):**
  - `start_line` and `max_lines` (default 250), with line numbers and a header giving the total and the next line.
  - The tool's own limit is honoured instead of the second cut at 12,000.
  - The edit matcher tries exact, then trailing whitespace, then uniform indentation, and only applies a unique match. Exclude Python and YAML from the indentation tier when the shift is not uniform.
  - A miss returns the closest blocks with line numbers.
  - Copied line-number prefixes are stripped. This must ship together with the numbering.
- **PR 3, shell (M):**
  - Keep the head and tail, with a reserved share for stderr.
  - A timeout returns the partial output. `timeout_s` goes up to 1800.
  - Use a kill-on-close Job Object (`win32job` is already in the workspace) and a process group on Unix.
  - "Command not found", detected by `CommandNotFoundException`, a timeout or a block is a failure with no `exit_code`.
- **PR 4 (M):** history for files outside a project, with size limits; regex, glob, context lines and `.gitignore` in `fs_grep`.
- **Tests:**
  - A 2,000-line file is read to its end.
  - The last line and stderr survive a 50k-line output.
  - A grandchild process is dead after cancel.
  - A failed write leaves the original bytes intact.
  - A table of edit-match cases passes.
- **Conflicts:** only through F0 types.

### P4. Agent wiring (M)
- **Files:** desktop `agent.rs`, `delegate.rs`, `projects.rs`, `image.rs` (lines 1027-1049), `cloud_image.rs`, new `turn.rs`, `crates/capability-router/src/tools.rs`, and the tool-step parts of `crates/runtime/src/{llamacpp,cloud}.rs`.
- **Behaviour:**
  1. A Code profile applies when the Code agent is chosen or the conversation has a project. It always reserves `fs_read`, `fs_edit`, `fs_write`, `fs_grep`, `fs_search`, `fs_list` and `shell_run`. The automatic fallback always includes `shell_run`.
  2. The project prompt names only the tools actually offered.
  3. `TurnGuard` removes the token and grants only if they are still its own. A failed start marks the message as an error, so "Regenerar" works again.
  4. A failed run stores its steps.
  5. `stream_tools` sends temperature, sampling and effort. Use 0.2 when unset, keep reasoning off when unset, and do not apply the chat's `max_tokens`. Report `finish_reason` and `call_errors`, never `{}`.
  6. A call written as text gets one retry with `tool_choice: "required"`, only when the run is not tainted.
- **Tests:**
  - With the real `default_tools()`, the five coding sentences from the finding offer `fs_edit` and `shell_run` in both modes.
  - Turn A ending leaves turn B's token and grants alone.
  - A mock server sees the right request body.
  - A failed run keeps its steps.
- **Conflicts:** `llamacpp.rs` with P8. P4 owns `stream_tools`; P8 owns `stream_chat` and `SseChunk`.

### P5. API correctness (L, five PRs)
- **Files:** `crates/api-server/**`, desktop `coding_tools.rs`, `api_server.rs`. The first commit moves handlers out of `lib.rs`.
- **Behaviour, in order:**
  1. **Endings (S):** separate normal, upstream failure and client gone. A failure sends the protocol's own error, never a success ending. Accept EOF after a `finish_reason`, or after `stop:true` on `/infill`. Write the audit record at the end. Bad tool arguments are an error. `previous_response_id` and `conversation` return 400.
  2. **Client limits (S):** raise the idle and API timeouts BURO sets when it launches Claude Code and Codex.
  3. **Fields (M):** pass `encoding_format` on `/v1/embeddings` only, accept `think` levels, use unique tool ids, report real capabilities, add `/v1/models/{*id}`, and return JSON 404s.
  4. **Context overflow (M):** recognisable error shapes for OpenAI, Anthropic and Responses. Then trim the oldest turns on `/api/chat` before sending any byte, with a retry cap.
  5. **Stream pump (M):** one shared loop with real protocol events as keep-alive, plus forwarded reasoning.
- **Tests:**
  - A socket closed mid-answer never yields `done:true`, `message_stop` or `response.completed`.
  - A base64 embedding round trip is correct.
  - A two-turn tool conversation keeps its ids.
  - Trimming keeps tool pairs together.
  - Pings arrive under paused time.
- **Conflicts:** none in wave 1.

### P6. Engine memory and cache correctness (M)
- **Files:** `crates/llama/src/engine.rs`, `crates/runtime/src/llamacpp.rs::slot_file`, desktop `memory.rs`, `image.rs::wait_for_vram`.
- **Behaviour:**
  1. Budget the VRAM of the single device `pick_device` chooses.
  2. Always pass `--cache-ram` and scaled `--ctx-checkpoints` when supported. Count them in the plan, and remove them in the `conservative()` retry.
  3. Save the conversation cache if dirty before shutdown, unload or model change, within the 5 s exit limit, using a temp name then rename. Also save after about 60 s idle.
  4. Allow slot save for vision models on official builds at or above b12007, with the projector's identity in the key. Keep `--cache-reuse` off for them.
- **Tests:** planner tables for 1 GPU, iGPU plus dGPU, and 2x24 GB; RAM tables for 8 to 64 GB; `server_args` cases; one save per stop; nothing saved when clean.
- **Conflicts:** `image.rs` with P4, in separate regions.

### P7. Settings, drafts, visible errors (M)
- **Files:** `commands/system.rs`, `state.rs`, Rust read-modify-write sites, `ChatView.tsx`, `Composer.tsx`, `Sidebar.tsx`, `Settings*.tsx`, `App.tsx`, `main.tsx`, `store/ui.ts` (attachments), new `lib/settings.ts`, `store/drafts.ts`, `ErrorBoundary.tsx`.
- **Behaviour:**
  1. `patch_settings` merges under one lock, rejects unknown keys and emits `buro://settings-changed`. The UI never shows a looser permission or internet level before the backend confirms it.
  2. Drafts, attachments and modes belong to a conversation. A late file or dictation goes to the conversation where it started. Drafts of local-only chats stay in memory.
  3. Separate loading, error and empty states, with retry. Error boundaries at the root, each panel and each message.
- **Tests:**
  - Two interleaved patches keep both fields.
  - Deleting the model and then toggling internet leaves the model empty.
  - Typing in A, moving to B and returning works.
  - A failed load shows an error, not the welcome screen.
- **Conflicts:** `ipc.ts` (append only). P8 converts the three `updateSettings` calls in `MessageItem.tsx`. Remove the old function after both merge.

### P8. Honest answers (M)
- **Files:** `commands/chat.rs`, `commands/outputs.rs`, `llamacpp.rs::stream_chat`, `MessageItem.tsx`, `Markdown.tsx`, `lib/chat.ts`, new `lib/stats.ts`, `ExternalLink.tsx`.
- **Behaviour:**
  1. "A resposta foi cortada pelo limite de tamanho" with a "Continuar" button.
  2. Real generation speed from the engine's timings. Old rows divide by latency minus first token. Hide speed when neither exists.
  3. Prompt-reading progress as a percentage.
  4. Deltas are batched in Rust: first token at once, then about every 30 ms, and always before any other event.
  5. Links and sources open through a validated Rust command (http and https only), with a confirmation showing the host. Audit the host only.
- **Tests:** a `length` fixture, stats cases, batch order and final flush, a refused-URL table, no opening before confirmation.
- **Conflicts:** `MessageItem` and `ChatView` memoisation waits until P7 merges, then lands as a small follow-up with a render-count test.

### P10. Downloads and relay (M)
- **Files:** `crates/model-manager/**`, desktop `remote/host.rs`.
- **Behaviour:** attempts reset when bytes grew; cancellable hashing with a visible phase; idle timeout; `sync_all` before rename. The relay resets its backoff on `Ready`, finishes uploads off the main loop in order, and drops a silent connection.
- **Tests:** a silent server times out and resumes; six drops with progress still complete; cancel during hashing is prompt; the relay delay after a healthy drop is the first step.
- **Conflicts:** none.

## Wave 2

- **P11. Answer versions (L, first in this wave).** Migration 11, `message_versions`.
  - **Behaviour:** archive the old turn in one transaction before regenerating or editing. Restore it automatically if the new one fails empty. Show a "‹ 2/3 ›" switcher.
  - **Watch out:** attachment and asset rows cascade when a message is deleted, so snapshot them too and keep the files.
  - **Files:** `conversations/history.rs`, `commands/history.rs`, `MessageItem.tsx`, `lib/chat.ts`.
  - **Tests:** restore on failure; prompts, search and the phone ignore archived versions.
- **P12. `project_check` (M).** Needs P2, P3 and P4.
  - **Behaviour:** detect Cargo, npm, Python and Go checks and run them with `ShellExecute` permission. Give one reminder after unverified edits, and label the card "Verificado" or "Não verificado". Add in-process checks for JSON and TOML.
  - **Files:** new `crates/agent/src/check.rs`, `agent/lib.rs`, `Activity.tsx`.
  - **Tests:** one detection case per manifest; exactly one reminder.
- **P9. Search (M).** Migration 12, after P11.
  - **Behaviour:** missing indexes, single-row `get_message`, and an ordinary FTS5 table with accents removed, written when a message is final. Show snippets and jump to the message. Then Ctrl+K and shortcuts.
  - **Files:** `conversations/lib.rs`, `Sidebar.tsx`, new `CommandPalette.tsx`, `lib/commands.ts`.
  - **Tests:** "acao" finds "AÇÃO"; special characters never error; query plans use the indexes; an upgrade from v10 keeps data.
- **P14. API model management and `buro` CLI (L).** After P5.
  - **Behaviour:** `/api/pull` behind a setting that is off by default. `/api/delete` asks in the app every time and never touches linked files. Then load and unload. `crates/cli` is a pure HTTP client with `list`, `ps`, `show`, `run`, `stop`, `embed`, `status` and `--json`. If BURO is off, it says so and exits with its own code. `pull` and `rm` appear only once the API has them.
  - **Tests:** exact NDJSON lines; 403 when off; CLI against the in-process router.
- **P13. SKILL.md (M).** After P4.
  - **Behaviour:** parse and discover skills. Ones found in a project start disabled and untrusted. `skill_read` uses a tool slot only when a skill is enabled.
  - **Files:** `crates/skills`, desktop `skills.rs`, `SkillsSettings.tsx`.
  - **Tests:** path traversal and symlink escape refused; malformed files.
- **P15. History tools and `explore` (M).** After P9 and P2.
  - **Behaviour:** `chat_search` and `chat_read` need permission for other conversations, are never offered to guests, and never send local-only content to the cloud. `explore` is a read-only sub-run with depth 1 and taint passed up.
  - **Tests:** the child cannot write; its reads never enter the parent's context.
- **P16. Rendering and accessibility (M).** After P7 and P8.
  - **Behaviour:** lazy highlighting on closed fences only, then KaTeX. "R$ 10 e R$ 20" must stay text. One shared Menu component and a native `<dialog>` for Settings.
  - **Tests:** escaped `<script>`, keyboard flows, axe checks.

## Wave 3
- **P17:** `/v1/audio/transcriptions` and `/v1/audio/speech` (WAV). Unsupported formats get a clear 400. Images come later, behind a setting.
- **P18:** apply `keep_alive`, with the person's setting as the upper limit. Parallel slots are opt-in, default 1, and must handle `--cache-idle-slots` clearing the chat's slot. N-gram speculation is only plumbing plus an ignored benchmark, off by default.
- **P19:** MCP OAuth, proven only against a fake server. Say so in STATUS.md.
- **P20:** a folder trigger inside the existing tasks. Reuse the `crates/agents` parser and delete what stays unused.

## Rules for running in parallel
- One worktree and one `CARGO_TARGET_DIR` (`G:\dev\cargo-target\buro-<task>`) per package. G: has 629 GB free. Four Rust packages at once is a sensible limit.
- **Merge order in wave 1:** P1, P4, P2, P3, P5, P6, P10, P7, P8.
- Single owners: `migrations.rs` P1 then P11 then P9; `chat.rs` P8; `engine.rs` P6; `agent/lib.rs` P2.
- Builders do not edit `docs/STATUS.md`. The integrator updates it once per merge, to avoid constant conflicts.
- Each merge passes the full command set in `CLAUDE.md`. Nobody opens the app or starts an engine.

## Left out, and why
- **Several chat models loaded at once:** large, and helps only when both fit in memory. Do the cheap part in P18: return 503 with Retry-After instead of a 10-minute wait.
- **One model spread over several GPUs:** cannot be tested here. P6 fixes the wrong budget.
- **`buro serve` without a window:** needs a Tauri-free core extracted first. It is its own project after P1.
- **Decision endpoint:** few users, and a normal model gives uncalibrated numbers.
- **Search by meaning:** needs an embedding model and a measured gain. Do it after P9.
- **tree-sitter checks, background processes, side-by-side comparison, `plan_update`, stored Responses, copy/create, LM Studio's own routes:** useful, but each builds on work above.
- **Block-by-block Markdown:** only if a render count still shows a problem after P8.
- **Poisoned-lock recovery:** release builds abort on panic, so it cannot happen there. Making heavy commands async is worth a small follow-up after P1.

## What this plan can and cannot prove
- After waves 1 and 2, tests will show that the agent can edit, test and finish long tasks, that the API does not report false success, and that the listed ways of losing data are closed.
- They cannot show that BURO is **faster** than Ollama or LM Studio, or that multi-GPU, real OAuth servers and parallel slots work. Those need a measured run on real hardware, which the "do not open the app" rule excludes. Mark them "não medido" in STATUS.md and claim no speed win until then.
