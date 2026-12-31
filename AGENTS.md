# Repository Guidelines

Crabot is a pure-Rust native GUI coding agent built on [GPUI via gpui-kit](https://gpui-kit.com) and [genai](https://crates.io/crates/genai). It ships 16 built-in tools — `bash` runs on the in-process [bashkit](https://crates.io/crates/bashkit) interpreter by default (without the `bashkit` feature it runs the host `bash`) — plus custom CLI/HTTP tools, MCP tools, prompt attachments, and multi-tab sessions. Everything configurable should be visible and toggleable in the UI.

The workspace has four crates: `crabot-tools` (tool infrastructure), `crabot-config` (settings/model schema, model database, theme palette, i18n, RON validation), `crabot-agent` (GUI-free agent core: conversation model, session JSONL persistence, prompt assembly, snapshots, HTML export, LLM loop), and `crabot` (GUI app), which re-exports the others as `crabot::tools`, `crabot::config`, `crabot::model`, `crabot::settings`, `crabot::i18n`, `crabot::chat`, `crabot::session`, `crabot::llm`, etc. so legacy module paths work. None of the support crates depend on GPUI, so `cargo test -p crabot-tools`, `cargo test -p crabot-config`, and `cargo test -p crabot-agent` skip the GUI build.

## Architecture

- **UI:** view builders and widget bindings live in `src/ui/` (plus GPUI window setup in `src/main.rs` and GPUI image/window glue in some `src/app/` modules). Root view `AppView` (`src/ui/app_view.rs`) hosts three panes with builders in `src/ui/panes/` — left (`left_pane.rs` + `left_pane/`: model, prompt panel in `prompt.rs`, sessions, tools), center (`center_pane.rs` + `center_pane/`: header, ask controls, search, virtualized conversation list, tool messages, status), right (`right_pane.rs`: ACP, token/context stats, called-tool counts, todos, processes, task queue, files with Revert/diff, restart). Settings live in `src/ui/settings.rs` + `src/ui/settings/` (layout builders, field bridge, 8 tab pages); notice windows in `src/ui/notice.rs` + `src/ui/notice/`; theme/icons/modal/update banner/widgets at `src/ui/`.
- **Data flow:** `AppView` owns domain `App` and drives `App::boot` / `App::update` (handlers in `src/app/`). `App::update` returns `AppTask` trees (`src/app/task.rs`) that `AppView` executes; widget callbacks route domain `Message`s through `AppView` (deferred `dispatch_batch` for Settings text edits so they flush after the widget callback; composer/search/ask/date text edits update domain fields directly).
- **Widget & per-tab state:** persistent GPUI `InputState`/`TextareaState`/`SelectState` entities and subscriptions are reconciled outside render in `src/ui/app_view/bindings.rs`; `Settings` inputs map via `src/ui/settings/field_bridge.rs`. Conversation lists are per-tab GPUI `ListState`s in `src/ui/app_view/list.rs` (`FollowMode::Tail` owns tail-follow). Each `SessionTab` owns streaming/search state and its `Session` records last-sent left-pane options in `Meta` (`SessionOptions` in `crates/crabot-agent/src/session.rs`), including its model choice (label, thinking level, strict mode; `ModelChoice` in `crates/crabot-config/src/model.rs`). `App.prompt`/`App.tools` mirror the viewing tab; switching tabs restores recorded options. Prompt drafts and attachments are shared; MCP connections are process-wide; Multi checked models are global.
- **Agent loop:** `llm::send_stream` sends system prompt + tool declarations + history, streams chunks, executes tool calls (independent ones in parallel; interactive or file-mutating ones serial), and repeats until the model stops. It handles cancellation, retries (honoring `retry-after`/`x-should-retry`), stream header and body-read timeouts, and stalled streams.
- **Sub-agents:** `task` calls run at most `task_max_concurrency` (default 5); the rest queue FIFO in `ConversationState.task_queue` (right-pane Task Queue). A sub-agent blocked on its own subtask frees its slot to prevent deadlock.
- **Persistence:** RON config in `~/.crabot/` (settings, models, tools, mcp); sessions as append-only JSONL under `.agent/sessions/YYYY-MM/`, with ids assigned on first run. Attachments are stored as path markers and materialized per request; provider `headers` and `extra_body` merge into every request.
- **Snapshots & file tracking:** `write`/`edit` targets are pre-imaged into `.agent/snapshots/` for Revert and `code --diff`. Accessed/Modified lists track files that reached the model or changed, keyed by `tools::workspace_key`; bash writes have no pre-image and cannot be reverted.
- **Assets:** app assets are embedded with `include_dir!` and seeded to `~/.crabot/` on first boot; tool defaults live in `crates/crabot-tools/assets/`, model data in `crates/crabot-config/assets/` (theme palette colors live in `crates/crabot-config/src/palette.rs`), and `workmode.md` in `crates/crabot-agent/assets/`.
- **Extras:** MCP via `rmcp` (stdio/HTTP); optional ACP bridge (`src/acp.rs`); `CRABOT_TRACE_RAW_FRAMES=1` logs raw provider frames.

## Where things live

| Path | Role |
| --- | --- |
| `src/main.rs`, `src/app.rs` | GPUI entry/window options; root domain `App` state, messages, `boot`/`update` |
| `src/app/` | Domain handlers and state; GPUI-free state modules include `search`, `model_config`, `session_list`, `tool_list`, `update`, and `settings/{state,types,<tab>}` (row-UID maps encapsulated in `RowUidMap`), plus `conversation` and `prompt` (prompt events, system-prompt assembly glue, workspace scans), and `task.rs` (`AppTask` runner) |
| `src/ui/app_view.rs`, `src/ui/app_view/` | Root GPUI `AppView`, input/select bindings, virtual list, `OverlayCoordinator` |
| `src/ui/panes/` | Left/center/right pane builders and their section views (`left_pane/`, `center_pane/`); left-pane system/user prompt views live together in `left_pane/prompt.rs` |
| `src/ui/settings.rs`, `src/ui/settings/` | Settings dialog content, shared layout builders, field bridge, 8 tab pages |
| `src/ui/notice.rs`, `src/ui/notice/` | Multi-window `NoticeController` for `send_input`, notice frame view, native window shaping/click-through |
| `src/ui/{theme,icons,modal,update_banner,widgets}.rs` | Theme presets, assets/icons, modal specs, update banner view, `SelectOption` and deferred `Message` callback helpers |
| `crates/crabot-agent/src/llm/` | Agent loop, retries, tool-call execution, attachments/images |
| `crates/crabot-agent/src/{chat,session,prompt,system,snapshot,export,tool_view,event}.rs` | Conversation types, history/JSONL persistence, overall prompt assembly (`prompt`), system-prompt sections and picker options (`system`), snapshot store, HTML export, renderer-agnostic tool args, engine events |
| `src/app/snapshot.rs`, `src/app/diff.rs` | App glue for Revert/Revert All and VS Code diff on top of the snapshot store |
| `crates/crabot-tools/src/` | Tool trait, registry, built-ins, custom/MCP tools, config I/O |
| `crates/crabot-config/src/` | Settings/model schema, model database, theme palette, i18n, RON validation, config checker |
| `crates/crabot-agent/src/user.rs` | Work modes, user prompt, attachments |
| `assets/` | Default preambles/skills/config seeded by the app |
| `crates/crabot-agent/examples/`, `crates/crabot-config/examples/` | Session stats/JSONL tools; model DB generator |
| `crates/*/tests/` | Integration tests (session/chat in agent, tools, config) |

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
- **State & UI:** domain `App` holds grouped state and handles a hierarchical `Message` enum without touching GPUI widgets directly; persistent GPUI widget entities are reconciled from domain state in `AppView` (`bindings.rs`, `list.rs`), and domain flags drive `Dialog`s via `OverlayCoordinator` (`src/ui/app_view/overlay.rs`). Keep dialog open/close callbacks synced with domain flags so programmatic or keyboard closes cannot desync them. Layering: `src/ui/` depends on `src/app/`; domain modules must not import `crate::ui` (`app/task.rs` is the only exception, referencing `AppView` as the task executor).
- **Windows:** one main GPUI window (root `AppView`); `NoticeController` (`src/ui/notice.rs`) owns transient `send_input` frame windows (created hidden and shown after shaping), and non-main closes are routed by `WindowId`.
- **Streaming UX:** placeholders are pushed per turn and updated in place; `bash`/`process` forward coalesced live output. Streaming follow uses the list's `FollowMode::Tail` (`src/ui/app_view/list.rs`) rather than per-chunk scroll tasks.
- **Runaway commands:** `OutputGuard` aborts a `bash` run when a block of up to 32 stderr lines repeats three times; stdout never trips it. Cancels and timeouts kill the process tree (`SIGTERM`/`taskkill /T`, then `SIGKILL`/job object).
- **Tool output normalization:** repeated grep-style paths collapse into a `path:` heading once in `build_tool_result`; the live stream stays raw.
- **Images & attachments:** history stores path markers; request building bounds text attachments, encodes images under a per-request budget, and degrades overflow to notices.
- **Model database:** `crates/crabot-config/assets/models.json` is generated by `cargo run -p crabot-config --example update_models`; don't hand-edit it.
- **Crate boundary:** `crabot-tools`, `crabot-config`, and `crabot-agent` must stay free of GPUI/`rfd`/`open`; `crabot-config` depends only on `crabot-tools` plus GUI-free libraries; `crabot-agent` depends on `crabot-config`/`crabot-tools`. Inject app-only facts as parameters instead of importing them; matching re-exports in the root `crabot` lib keep legacy paths working.
- **Style:** short, purposeful comments; small functions and meaningful names; run `cargo fmt` and `cargo clippy` before finishing.

## Repository

- **Commands:** `cargo build --release --workspace --bins`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --all`, `cargo test --workspace`; `just` lists shortcuts.
- **Tests:** `cargo test -p crabot --bin crabot` for root domain unit tests; `-p crabot-tools` is the fast tool loop (`--no-default-features` for host bash); `-p crabot-config` for config/model data; `-p crabot-agent` for chat/session/snapshot tests (`--all-features` for math/export). Bash suites need a real `bash` on `PATH` (Git Bash on Windows).
- **CI:** `.github/workflows/rust.yml` runs build + clippy (workspace, plus tools `--no-default-features`), GUI-free crate tests plus `cargo test -p crabot --bin crabot`, and a `cargo tree` boundary check; `release.yml` publishes on `v*` tags.
- **Ignored:** `/target`, `/tmp`, `/.agent`, and local tooling files/dirs (`justfile`, `.codegraph`, etc.).
- Root `AGENTS.md` is auto-detected by crabot and can be injected into the system prompt — keep it accurate and concise.
