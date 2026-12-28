# Repository Guidelines

Crabot is a pure-Rust native GUI coding agent built on [GPUI via gpui-kit](https://gpui-kit.com) and [genai](https://crates.io/crates/genai). It ships 16 built-in tools — `bash` runs on the in-process [bashkit](https://crates.io/crates/bashkit) interpreter by default (without the `bashkit` feature it runs the host `bash`) — plus custom CLI/HTTP tools, MCP tools, prompt attachments, and multi-tab sessions. Everything configurable should be visible and toggleable in the UI.

The workspace has three crates: `crabot-tools` (tool infrastructure), `crabot-config` (settings/model schema, i18n, RON validation), and `crabot` (GUI app), which re-exports the others as `crabot::tools`, `crabot::config`, `crabot::model`, `crabot::settings`, and `crabot::i18n` so legacy `crate::*` paths work. Neither support crate depends on GPUI, so `cargo test -p crabot-tools` and `cargo test -p crabot-config` skip the GUI build.

## Architecture

- **UI:** root GPUI view `AppView` (`src/app_view.rs`) hosts three panes with builders in `src/views/` — left (`left_pane.rs`: model, prompt sections, sessions, prompt editor, tools), center (`center_pane.rs`: header, ask controls, search, virtualized conversation list, status), right (`right_pane.rs`: ACP, token/context stats, called-tool counts, todos, processes, task queue, files with Revert/diff, restart).
- **Data flow:** `AppView` owns domain `App` and drives `App::boot` / `App::update` (handlers in `src/app/`). `App::update` returns `AppTask` trees (`src/app/task.rs`) that `AppView` executes; widget callbacks dispatch domain `Message`s through `AppView::dispatch_batch`.
- **Widget & per-tab state:** persistent GPUI `InputState`/`TextareaState`/`SelectState` entities and subscriptions are reconciled outside render in `src/app_view/bindings.rs`; `Settings` inputs map via `src/views/settings/fields.rs`. Conversation lists are per-tab GPUI `ListState`s in `src/app_view/list.rs` (`FollowMode::Tail` owns tail-follow). Each `SessionTab` owns streaming/search state and its `Session` records last-sent left-pane options in `Meta` (`SessionOptions` in `src/session.rs`). `App.prompt`/`App.tools` mirror the viewing tab; switching tabs restores recorded options. Prompt drafts and attachments are shared; MCP connections are process-wide; Multi checked models are global.
- **Agent loop:** `llm::send_stream` sends system prompt + tool declarations + history, streams chunks, executes tool calls (independent ones in parallel; interactive or file-mutating ones serial), and repeats until the model stops. It handles cancellation, retries (honoring `retry-after`/`x-should-retry`), header stall timeouts, and stalled streams.
- **Sub-agents:** `task` calls run at most `task_max_concurrency` (default 5); the rest queue FIFO in `ConversationState.task_queue` (right-pane Task Queue). A sub-agent blocked on its own subtask frees its slot to prevent deadlock.
- **Persistence:** RON config in `~/.crabot/` (settings, models, tools, mcp); sessions as append-only JSONL under `.agent/sessions/YYYY-MM/`, with ids assigned on first run. Attachments are stored as path markers and materialized per request; provider `headers` and `extra_body` merge into every request.
- **Snapshots & file tracking:** `write`/`edit` targets are pre-imaged into `.agent/snapshots/` for Revert and `code --diff`. Accessed/Modified lists track files that reached the model or changed, keyed by `tools::workspace_key`; bash writes have no pre-image and cannot be reverted.
- **Assets:** app assets are embedded with `include_dir!` and seeded to `~/.crabot/` on first boot; tool defaults live in `crates/crabot-tools/assets/`.
- **Extras:** MCP via `rmcp` (stdio/HTTP); optional ACP bridge (`src/acp.rs`); `CRABOT_TRACE_RAW_FRAMES=1` logs raw provider frames.

## Where things live

| Path | Role |
| --- | --- |
| `src/main.rs`, `src/app.rs` | GPUI entry/window options; root domain `App` state, messages, `boot`/`update` |
| `src/app/` | Domain handlers (`conversation`, `prompt`, `settings`, `session_state`, …) and `task.rs` (`AppTask` runner) |
| `src/app_view.rs`, `src/app_view/` | Root GPUI `AppView`, input/select bindings, virtual list, `OverlayCoordinator` |
| `src/notice.rs`, `src/app/notice.rs` | Multi-window `NoticeController` for `send_input` and native window shaping/click-through |
| `src/system.rs` | System prompt assembly, section names, prompt file options |
| `src/views/` | GPUI pane/settings view builders, settings domain state, HTML export, self-update |
| `src/widgets/` | `SelectOption` and deferred `Message` callback helpers |
| `src/llm/` | Agent loop, retries, tool-call execution, attachments/images |
| `src/chat.rs`, `src/session.rs` | Conversation types; history, JSONL persistence, todos |
| `crates/crabot-tools/src/` | Tool trait, registry, built-ins, custom/MCP tools, config I/O |
| `crates/crabot-config/src/` | Settings/model schema, i18n, RON validation, config checker |
| `src/user.rs` | Work modes, user prompt, attachments |
| `assets/`, `examples/` | Default preambles/skills/config; model DB generator, stats tools |
| `tests/`, `crates/*/tests/` | Integration tests (session/chat, tools, config) |

## Tool System

Tools implement one trait (name, description, JSON schema, entry point `execute_with_outputs` returning text + images + touched files), via `execute_inner`, `execute_streaming_inner`, or `execute_with_outputs_inner`. The registry builds declarations for built-in, custom, and per-MCP-server tools; tools are enableable per session.

| Category | Source | Notes |
| --- | --- | --- |
| Built-in (16) | `crates/crabot-tools/src/builtin/` | File I/O, search, shell, process, interaction, web, capture, GUI input, accessibility, delegation |
| Custom | `~/.crabot/tools.ron` | CLI or templated HTTP tools |
| MCP | `~/.crabot/mcp.ron` | Tools from stdio/HTTP servers, discovered on startup |

Key tools: `read`/`write`/`edit` (pagination, truncation, images); `find`/`search` (gitignore-aware glob/regex, paging, types, multiline); `crate_source` (resolves a locked crate's local source via `Cargo.lock`); `bash` (interpreter-backed or host bash, timeouts, cancellation, runaway-stderr guard, 64MB live budget; optional Wasm Python); `process` (long-running processes); `ask`, `todo`, `task`, `renew` (interaction, shared todos, delegation, session handoff); `fetch` (web → Markdown); `screenshot`, `send_input`, `computer_use` (capture, GUI input, background accessibility — see README and tool schemas for parameters).

## Conventions

- **Errors:** plain `Result<_, String>` or `Result<_, Box<dyn Error>>`; no `anyhow`/`thiserror`; missing or malformed config falls back to defaults.
- **Logging:** `tracing` + `tracing-subscriber`, daily files in `~/.crabot/logs`; panic hook mirrors to a panic log.
- **Async:** `main` builds a multi-thread Tokio runtime and registers its handle (`app::task::set_tokio_handle`); domain futures run on Tokio while `AppTask` trees execute on GPUI's executor (`src/app/task.rs`); cancellation via `CancellationToken`; interactive tools talk to the UI over channels.
- **State & UI:** domain `App` holds grouped state and handles a hierarchical `Message` enum without touching GPUI widgets directly; persistent GPUI widget entities are reconciled from domain state in `AppView` (`bindings.rs`, `list.rs`), and domain flags drive `Dialog`s via `OverlayCoordinator` (`src/app_view/overlay.rs`). Keep dialog open/close callbacks synced with domain flags so programmatic or keyboard closes cannot desync them.
- **Windows:** one main GPUI window (root `AppView`); `NoticeController` (`src/notice.rs`) owns transient `send_input` frame windows (created hidden and shown after shaping), and non-main closes are routed by `WindowId`.
- **Streaming UX:** placeholders are pushed per turn and updated in place; `bash`/`process` forward coalesced live output. Streaming follow uses the list's `FollowMode::Tail` (`src/app_view/list.rs`) rather than per-chunk scroll tasks.
- **Runaway commands:** `OutputGuard` aborts a `bash` run when a block of up to 32 stderr lines repeats three times; stdout never trips it. Cancels and timeouts kill the process tree (`SIGTERM`/`taskkill /T`, then `SIGKILL`/job object).
- **Tool output normalization:** repeated grep-style paths collapse into a `path:` heading once in `build_tool_result`; the live stream stays raw.
- **Images & attachments:** history stores path markers; request building bounds text attachments, encodes images under a per-request budget, and degrades overflow to notices.
- **Model database:** `assets/models.json` is generated by `cargo run --example update_models`; don't hand-edit it.
- **Crate boundary:** `crabot-tools` must not depend on the GUI crate; `crabot-config` depends only on `crabot-tools` plus GUI-free libraries. Inject app-only facts as parameters instead of importing them; matching re-exports keep legacy paths working.
- **Style:** short, purposeful comments; small functions and meaningful names; run `cargo fmt` and `cargo clippy` before finishing.

## Repository

- **Commands:** `cargo build --release --workspace --bins`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --all`, `cargo test --workspace`; `just` lists shortcuts.
- **Tests:** `-p crabot-tools` is the fast tool loop (`--no-default-features` for host bash); `-p crabot-config` for config; `-p crabot` for app integration tests (`tests/`). Bash suites need a real `bash` on `PATH` (Git Bash on Windows).
- **CI:** `.github/workflows/rust.yml` runs build + clippy (workspace, plus tools `--no-default-features`); `release.yml` publishes on `v*` tags.
- **Ignored:** `/target`, `/tmp`, `/.agent`, and local tooling files/dirs (`justfile`, `.codegraph`, etc.).
- Root `AGENTS.md` is auto-detected by crabot and can be injected into the system prompt — keep it accurate and concise.
