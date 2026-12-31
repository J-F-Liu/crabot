# Crabot v2.0.0

- **GPUI interface** — the entire UI is rebuilt on [GPUI](https://gpui-kit.com) (`gpui-kit`) in place of iced: panes, settings pages, dialogs, and the `send_input` notice windows now use GPUI widgets, the conversation list is virtualized so long sessions stay responsive, and the iced renderer picker is retired (the legacy setting is ignored).
- **GUI-free agent core** — conversation types, JSONL sessions, prompt assembly, snapshots, HTML export, and the LLM loop move into a new `crabot-agent` crate; `crabot-config` also owns the model database and theme palette. UI and domain state are separated so agent tests run headless without GPUI.
- **Progressive Markdown streaming** — assistant Markdown renders progressively as response chunks arrive instead of waiting for the complete reply.
- **Per-model Strict Mode** — the model config panel gains a Strict Mode checkbox that overrides the provider default per model label; sessions remember their own thinking level and strict mode and restore them on tab switches and reopen.
- **Called Tools section** — a collapsible right-pane section counts tool calls per tool across the whole session.
- **Delete session** — the session header menu adds a confirmed Delete session action that removes the saved session from disk and resets the tab to an empty session.
- **Subtask failure confirmations** — a failed sub-agent asks before reporting the error to its waiting parent; confirmations queue with the subtask and parent tab names, focus the subtask so it can be resumed or retried first, and park the parent's queued spawns until answered.
- **Session and prompt controls** — the session picker jumps with arrow keys, `Home`/`End`, and `PageUp`/`PageDown` and auto-scrolls to the selection; prompt recipes can be dragged to reorder; the tool dropdown groups items under bold headers; the `ask` answer controls pin above the status bar with an input hint; finishing a run reveals the final reply's content block even after scrolling up paused follow or opening a completed background tab.
- **Fixes and polish** — response body reads after headers now time out and retry instead of hanging on a silent provider stream; Windows native title bar colors follow the active theme; Modified Files actions use compact icon buttons.
- **Dependencies & assets** — gpui-kit 1.2.0, bashkit 0.26.0 (wrapped builtins keep host-path conversion and bridged commands, and large host files read in parts), xcap 0.11.0, and pulldown-cmark 0.13.6; bundled defaults add a `ProtectGit` skill, raise the seeded renew reminder threshold to 75% fill, and refresh the model database.

**Full Changelog**: [`v1.6.0...v2.0.0`](https://github.com/J-F-Liu/crabot/compare/v1.6.0...v2.0.0)

# Crabot v1.6.0

- **Multi-model prompt fan-out** — when two or more model-config tabs have a model selected, a `Multi` / `多选` tab lets you check targets and run the same prompt in parallel sessions.
- **Per-session prompt options** — sessions remember the model, prompt sections, skills, work mode, workspace, and tools they last sent; switching tabs or reopening a session restores them and discards unsent left-pane edits.
- **TeX math rendering** — `$…$` and `$$…$$` formulas in Markdown messages and reasoning render as theme-colored SVGs in chat and HTML export, falling back to TeX source while rendering or on error.
- **Markdown source toggle & copy** — hovering a Markdown message or reasoning block reveals `</>` source-toggle and copy icons, replacing double-click to view source so double-click selects words again; `Esc` exits source views.
- **Self-contained HTML export** — image attachments and tool-result images embed as downscaled `data:` URIs so exported pages keep their pictures.
- **Session picker pagination** — the session dropdown loads the last 3 months first, with `Load earlier…` fetching 3 older months at a time without closing it.
- **AI Models settings polish** — a more compact, scroll-free provider layout, model search kept visible with a no-match hint, and a Strict Mode toggle with an inline hint.
- **bashkit 0.25.0** — lifts the 4MB cap on shell redirects and command substitutions (the 64MB live-memory budget still applies), with faster `while read` loops and compatibility fixes.

**Full Changelog**: [`v1.5.0...v1.6.0`](https://github.com/J-F-Liu/crabot/compare/v1.5.0...v1.6.0)

# Crabot v1.5.0

- **Background desktop automation (`computer_use`)** — a new built-in tool reads another window's accessibility tree and acts on its controls without moving the pointer or stealing focus: selector-based element lookup, `find`/`wait_for`, verified actions (`click`, `toggle`, `set_value`, `expand`, `collapse`), text selection, background typing and key chords, and scrolling; hung backends are retired and restarted.
- **`screenshot` targeting and cropping** — `action: "list"` lists monitors and windows (optional `filter`, capped at 40); captures use numeric `window_id` (from listings or `process wait_window`) instead of title text, report native screen units (pixels on Windows/Linux, points on macOS, matching `send_input`), and accept a `[left, upper, right, lower]` crop rectangle; untargeted `send_input` calls now report the foreground window's id.
- **Wider `search` and shared glob grammar** — `search` gains `output_mode` (`content`, `files_with_matches`, `count`), `type` and `multiline` filters, and path-sorted `offset`/`head_limit` paging; `search` and `find` share gitignore-style globs (bare names match anywhere, `**` recurses, `!` excludes, explicit globs re-include ignored files).
- **Inline Markdown everywhere** — replies stay rendered while the `Ctrl+F` bar is open, plain text renders verbatim with line breaks kept, and search matches highlight inline across text, reasoning, and code blocks.
- **Six ambient-light themes** — Midnight Graphite, Moonlit Ocean, Dusk Ember, Soft Graphite, Daylight Ocean, and Sunlit Ember, ranging from near-dark to strong daylight.
- **`bash` and path fixes** — the interpreter's live-memory budget rises to 64MB and reports the largest scanned files on exhaustion; `/tmp` resolves to the shared system temp dir across shell, redirects, bridged commands, `process`, and file tools; custom tools convert Unix-style paths to native paths on Windows.
- **Workspace split into crates** — tools and config move into `crabot-tools` and `crabot-config` for faster builds and GUI-free tests; `bashkit` becomes an optional default-on feature; `crate_source` falls back to the newest cached source for projects without a `Cargo.lock`.
- **Session and UI polish** — session tab titles show the workspace folder name (truncated to 20 chars) and the window title drops it; "Fork session" is renamed "Clone session" and Review mode unchecks Workspace tree; live `ask` turns stay in the current dialog and question text is selectable; background retrying status shows indicator, hiding Retry once stopping; the recipe dropdown sizes to its content.

**Full Changelog**: [`v1.4.0...v1.5.0`](https://github.com/J-F-Liu/crabot/compare/v1.4.0...v1.5.0)

# Crabot v1.4.0

- **Desktop automation (`send_input`)** — the agent can focus a window and drive desktop apps with ordered mouse and keyboard actions: click, double-click, right-click, move, scroll, drag, type text, press key chords, and wait. Coordinates are physical pixels across the entire virtual desktop (scaled monitors included), so `screenshot` first is the intended workflow. Before acting, the call frames the pointer's screen and the target window for two seconds, then flashes the taskbar while it runs and brings Crabot back afterwards.
- **`process` waits for a window** — the new `wait_window` action waits for a managed process or one of its children to open a visible window, optionally matching a title substring, so screenshots and automation start only once the app is ready.
- **Custom HTTP API tools** — a custom tool can be an HTTP request (method, URL, headers, body, optional response template) instead of a CLI command. `{param}` values are percent-encoded in URLs and keep their JSON types in a JSON body, `{env.VAR}` keeps keys out of the config, `{{ if }}` handles optional fields, and response templates read `{response.field}` with a `| json` filter. The bundled defaults add `web_search` (DeepSeek Search API) and `calculator` (kalker).
- **Drag-and-drop attachments** — files dragged from the file manager onto the window join the next prompt; legacy-encoded text is decoded, and files that are neither text nor images travel by path only, so their bytes never enter the request.
- **Thinking Level picker** — the per-model thinking toggle gives way to one picker with `none`, `default`, and every level the model supports.
- **Session tools restored** — sessions record the tool declarations they sent, so reopening one restores the tools it last had enabled instead of the current left-pane selection.
- **Config checker** — the new `crabot-config-check` companion binary validates `settings.ron`, `models.ron`, `tools.ron`, and `mcp.ron` without launching the GUI. It reports invalid RON, unknown fields, broken tool templates, invalid MCP servers, and dangling model references, and exits nonzero on errors; warnings cover findings Crabot tolerates, such as a shadowed built-in tool.
- **`bash` guard rails** — a run that repeats the same complete stderr line or a block of up to 32 lines three times in a row is aborted, and timeout, cancellation, and abort now kill the whole process tree. Shell builtins and redirects refuse writes to `.git` and `.agent/sessions`, including parent-directory deletes, alternate mount paths, and symlinked paths; bridged host commands and the real `bash` fallback remain outside this guard.
- **`bash` file reporting** — workspace files that `bash` prints or changes (including `sed` operands) merge into the right pane's Accessed Files and Modified Files lists.
- **Message timestamps** — user, assistant, tool, and attachment turns show their local time; timestamps are stored in the session file, survive reloads, and are searchable.
- **Native selection and copying** — drag to select rendered Markdown, conversation text, and file lists, then `Ctrl+C`; code blocks add a hover copy button, and the workspace tree fills the pane and supports selection.
- **Pinned right-pane summaries** — Context window and Token usage pin as compact headers while the pane scrolls, and the right-pane header rule lines up with the center tab bar.
- **Sessions are named by their first run** — IDs, file names, and month folders reflect when the conversation actually started, not when its tab was opened.
- **Windows console decoding** — native console tools are decoded with their OEM code page and PowerShell with its actual console code page, so localized messages no longer show replacement characters.
- **Other fixes** — tool guidance moved into the declarations, dropping the system prompt's Tools section (and sending a one-line default prompt when every section is off); text files normalize to LF so Windows release builds no longer bake CRLF into embedded assets; message and reasoning spacing, dialog layout, and HTML export are refreshed; the renderer picker now offers Auto, Wgpu, and Software.

**Full Changelog**: [`v1.3.0...v1.4.0`](https://github.com/J-F-Liu/crabot/compare/v1.3.0...v1.4.0)

# Crabot v1.3.0

- **Paste images from the clipboard** — `Ctrl/Cmd+V` in the prompt editor turns a clipboard image into an image attachment, saved as a PNG under `.agent/attachments/` and sent through the same image pipeline as other attachments; clipboard text still pastes as text.
- **Built-in `crate_source` tool** — crate lookup moves from a bundled custom command to a built-in tool: it reads `Cargo.lock` to find the local source directory of registry, git, and path dependencies without scanning the cargo cache, `name@version` picks an exact or partial locked version when several exist, and missing crates.io sources include a download URL.
- **Whole-cargo-registry searches refused** — `search` and `bash` now refuse to scan an entire cargo registry (`registry`, `registry/src`, or a registry-id directory) instead of grinding through every cached crate's source.
- **Status-bar Retry button** — a retry button in the status bar skips the LLM auto-retry countdown and resends the request immediately.
- **Delete a dialog** — hovering a dialog header reveals a delete action that removes the dialog and its turns after confirmation; on an `ask` dialog the ask call and response stay and only the turns after them are removed.
- **Auto-scroll to `ask` questions** — the conversation scrolls to a pending `ask` question and focuses its answer input when it appears or when its tab is opened.
- **New-session "+" button** — the session tab bar ends with a "+" button that creates a new session.

**Full Changelog**: [`v1.2.1...v1.3.0`](https://github.com/J-F-Liu/crabot/compare/v1.2.1...v1.3.0)

# Crabot v1.2.0

- **Built-in `screenshot` tool** — list monitors and windows or capture a chosen one with `xcap`; the shot is saved under `.agent/screenshots/` and attached to the conversation as a picture.
- **Inline picture previews** — any picture a tool attaches (screenshots included) shows a click-to-expand preview in the chat.
- **Dark-theme color styles** — pick Graphite Teal, Deep Ocean, or Warm Ember; each style consistently recolors the entire UI.
- **Current-round file highlighting** — files modified or read in the current round stand out at a glance in the right pane.
- **Skill installer skill** — a built-in skill that simplifies installing, converting, and reviewing third-party agent skills.
- **Compacting keeps `ask` exchanges** — the preamble and reasoning that led to an `ask` question are preserved when a session is compacted.
- **Smaller default binary** — the embedded Wasm CPython behind the `bash` tool is now opt-in via the `python` cargo feature; default builds use the host interpreter and ship a binary ~45 MB smaller.
- **Discard a pending prompt** — the pending-prompt bar gains a discard button, so a prompt parked behind a running reply can be taken back into the editor.
- **Other fixes** — the `ask` tool waits 3 minutes for user input; `crate_source` resolves crates written with underscores or hyphens; a failed `edit` now states that nothing was applied; the Chinese "Select new folder" label is corrected; genai and bashkit are updated.

**Full Changelog**: [`v1.1.0...v1.2.0`](https://github.com/J-F-Liu/crabot/compare/v1.1.0...v1.2.0)

# Crabot v1.1.0

- **Task queue** — `task` sub-agents beyond the configurable concurrency limit wait FIFO in a new right-pane **Task Queue** section and start as slots free up; a queued request whose parent stops waiting is failed back to it instead of hanging its stream.
- **Stopping a task asks first** — stopping a task tab asks whether to return "User cancelled this task" to its waiting parent; declining keeps the call pending so the task can be resumed.
- **Real failure reasons in the status bar** — a failed LLM request shows its actual cause instead of a generic "request failed", both during retries and after terminal errors.
- **Streaming external commands** — host commands run as streaming bashkit commands, so piped stdin, shell redirects, and live output work for `git`, `cargo`, and other bridged tools.
- **Per-MCP-server tool management** — the left pane gains bulk select/deselect, collapsible tool grids, and a clickable 1–3 column layout cycle; tool selections and connections stay stable across server reconfiguration.
- **Per-provider request extras** — provider entries can carry extra HTTP headers and an `extra_body` JSON object (with a no-auth option), merged into every request; the advanced fields collapse behind a "More/Less" toggle.
- **Background-session signals** — a tab blocked waiting for a `task` sub-agent shows an orange status dot, and taskbar flashing on failure continues until the window is focused.
- **Other improvements** — the window title shows the active workspace's folder name; clicking a modified file opens its diff in VS Code; the Tool Playground shows allowed enum values; the token-usage panel drops the redundant reasoning row; Send no longer clears the textarea history; the Date field refreshes at each local midnight; consecutive duplicate log records collapse with a suppressed count.

**Full Changelog**: [`v1.0.0...v1.1.0`](https://github.com/J-F-Liu/crabot/compare/v1.0.0...v1.1.0)

# Crabot v1.0.0

- **Prompt attachments** — attach text and image files to a prompt; text is inserted into the request, images are sent as image parts, and the chat shows every attachment with a clickable inline preview.
- **Images in `read`** — the `read` tool now returns PNG/JPEG/GIF/WebP/BMP files as pictures for the model instead of dumping bytes, and oversized images are downscaled and re-encoded to fit per-model and per-request limits.
- **Quieter tool output** — grep-style results collapse consecutive matches from one file under a single path heading, and tabs in tool output, edit diffs, and prompts render as blanks instead of box glyphs.
- **Smarter `crate_source`** — resolves crates.io, git, and path dependencies, supports `name@version`, and falls back to a cache-wide search.
- **Real host `uname`** — the `bash` tool runs the host's own `uname` (including Git Bash's on Windows), so the platform matches the machine instead of bashkit's virtual Linux sandbox.
- **Retry SSE-level failures** — transient provider errors delivered inside a 200-status event stream are now retried like other transient failures.
- **UI polish** — a tab-bar button toggles the right pane; Send is disabled while the prompt is blank; work modes are translated in Chinese; unchecked models stay visible in the provider list, and the model detail form no longer resizes.
- **Refreshed model database** — embedded model data and pricing updated from models.dev/models-cn, with `examples/update_models.rs` to regenerate it.
- **Faster builds** — reqwest now uses rustls' ring provider without aws-lc-rs, iced drops unused image codecs, and zip builds only the deflate backend.

**Full Changelog**: [`v0.9.2...v1.0.0`](https://github.com/J-F-Liu/crabot/compare/v0.9.2...v1.0.0)

# Crabot v0.9.2

- **Host commands resolve like a shell** — bridged `bash` commands, `process`, and custom tools search `PATH`+`PATHEXT` before spawning, so Windows launchers (`npx.cmd`, `npm.cmd`) start instead of failing with "program not found"; a name that resolves nowhere reports bash's `command not found` (exit 127).
- **`which`, `type`, and `$PATH` behave like Git Bash** — the interpreter exposes `$PATH` as a `:`-separated list of MSYS paths (`/c/...`), always spelled `PATH`, while bridged commands still get the native form; the tool's own `which`/`type` search that list (probing Windows `PATHEXT`), so `which cargo` finds `cargo.exe` and `type -P git` prints its path instead of "not found".
- **`/tmp` is the system temp dir** — the file tools, the in-process interpreter, and the real-`bash` fallback now agree on `/tmp`, so a script written there runs on Windows too.
- **Detach requests are refused with a hint** — `&`, `nohup`, and `setsid` in the `bash` tool now fail with a pointer to the `process` tool.
- **Shell output reaches the model as plain text** — ANSI escapes (colors, cursor moves, hyperlinks) no longer pollute tool results, error messages, or the live stream, and `\r` progress redraws collapse to the frame a terminal would leave (`10%\r50%\r100%\n` → `100%\n`).
- **Usage stays visible when the right pane is collapsed** — the center-pane status bar then shows the context fill ratio and session cost.
- **Appearance setting** — the User Interface tab can follow the system theme (default) or pin light/dark, tracking OS switches live.
- **genai 0.7.0-beta.24** — thinking signatures are kept per tool call across turns, Anthropic reports its thinking share as reasoning tokens, OpenRouter reasoning details round-trip, and Ollama maps the thinking level to its `think` parameter; bashkit is updated to 0.18.2.
- **Other fixes** — `|` inside `$…$`/`$$…$$` math spans no longer breaks Markdown table columns in the chat view or exported HTML; `fetch` failures no longer repeat the URL; "Fork Session" is translated as 克隆会话; the `session_stats` example reports per-model daily costs.

**Full Changelog**: [`v0.9.1...v0.9.2`](https://github.com/J-F-Liu/crabot/compare/v0.9.1...v0.9.2)

# Crabot v0.9.1

- **Auto-scroll pauses while you read** — scrolling up (wheel, PageUp, Home) pauses following of streamed replies, and the view resumes at the bottom (End also resumes).
- **Latest prompt in the center-pane header** — the header, Copy title, and HTML export now follow the newest prompt of the run, while a lone dialog keeps its title (e.g. the one set by the `task` tool).
- **Crash-safe, merge-friendly config writes** — settings and the other RON config files are written atomically (temp file renamed over the target, previous version kept as `.bak`); a malformed file is moved aside as `*.invalid-<timestamp>.ron` and recovered from the backup. Settings saves additionally take a short-wait advisory lock, so concurrently running instances merge their edits instead of overwriting each other.
- **Add models without fetching** — the AI Models tab gains an inline "+ Add Model" editor: type a model ID and press Enter (or Add) to check it — known IDs pull details and multi-source pricing from the embedded database, unknown IDs become bare custom models, and duplicates are rejected with "Model already exists".
- **"Refresh List" button** — the provider's model list can be refreshed manually, pressing Enter in Base URL no longer fetches, and stale fetch responses are discarded.
- **Pricing offers in the model editor** — a checked model's editor now has an offer picker; choosing a source fills in its prices (currency included), and custom prices are recognized as custom.
- **MCP failures visible and retryable** — the tool list shows why an MCP server failed (command not found, failed to launch, connection failed, tool listing failed, no tools, timed out), and re-toggling the server retries discovery with a "Reconnect..." label; superseded discoveries are discarded via an epoch counter.
- **`edit` skips no-op edits** — an edit whose `old_text` and `new_text` are identical no longer rewrites the file; the result reports which edit numbers were skipped, and an all-no-op call reports it without touching the file.
- **Other fixes** — mouse-hover effects on the recipe and session header menu items; "Max Tokens" labeled "Max Output Tokens" in model details; new Chinese translations for the added UI; bashkit updated to 0.18.0.

**Full Changelog**: [`v0.9.0...v0.9.1`](https://github.com/J-F-Liu/crabot/compare/v0.9.0...v0.9.1)

# Crabot v0.9.0

- **Agent Client Protocol (ACP) support** — crabot can now act as an ACP agent. Enable the built-in ACP HTTP server from the right pane (loopback-only, default port 8787) so ACP clients such as Zed or VS Code ACP extensions can create sessions, send prompts, and stream assistant replies. Each ACP session maps to a foreground session tab, and message-id-tagged chunks keep different turns distinguishable.
- **`crabot acp` stdio transport** — hosts can spawn crabot as a subprocess agent via the `crabot acp` command, speaking ACP over stdio with no HTTP server needed.
- **Chinese UI** — the entire interface can now be switched to Chinese from the new **User Interface** tab in the settings dialog.
- **User Interface settings tab** — a new settings page holds the language picker, a chat font-scale slider (Ctrl + / Ctrl − zoom too), and the iced renderer backend selector (auto → wgpu → tiny-skia).
- **Rules renamed to Skills, multi-selectable** — the system-prompt "Rules" section is now "Skills", and any number of skill files can be selected; their contents are combined in order into the system prompt.
- **System proxy routing** — LLM and tool HTTP requests can be routed through the system proxy, with independent toggles for LLM traffic and tool traffic.
- **AI Models search box** — filter the long model list quickly by ID or name in the AI Models settings page.
- **Relocation-proof sessions** — loading a session resolves the workspace from the session file's own `.agent/sessions` location, so sessions keep working after the project folder is moved or renamed.
- **Fork while streaming** — a session can be forked from the header menu even while a reply is still streaming.
- **Other fixes** — the user's thinking-level choice is preserved when switching provider or model; a pending user prompt can be sent while the agent is streaming its final message; tool results match the call_id of temp turns correctly; the Restart button works again on Linux; the `bash` tool rewrites host-style paths in builtin arguments to VFS form on Windows; `Tool - {name}` turn headers are now searchable; the snapshot scope resets at each new dialog; settings-dialog dropdowns are restyled; genai upgraded to 0.7.0-beta.22.

**Full Changelog**: [`v0.8.4...v0.9.0`](https://github.com/J-F-Liu/crabot/compare/v0.8.4...v0.9.0)

# Crabot v0.8.4

- **Fresh workspace file tree at send time** — the workspace files tree offered to the model is rebuilt when a message is sent, instead of relying on a stale startup snapshot.
- **Preserve token counts** — token usage recorded in the session is kept when an LLM response is missing usage data, so context tracking no longer regresses.
- **More reliable `fetch` tool** — large or slow web pages are fetched more robustly.
- **Resilient model listing** — servers that misbehave when listing models no longer break the model picker.
- **Background HTML export** — session HTML export renders and writes on a background thread, keeping the UI responsive.
- **`ask` focus fix** — switching to a tab focuses the ask input only when an ask is actually pending.
- **Playground & search bar fixes** — the playground preserves raw array item text while typing (no premature reformatting), and the search bar discards stale layout measurements.
- **Custom tool argument safety** — argument values are rendered via internal placeholders substituted after shell-splitting, preventing argv injection and preserving values containing spaces or quotes as single arguments.
- **Fix: "Dark theme" toggle button** — the toggle works again.

**Full Changelog**: [`v0.8.3...v0.8.4`](https://github.com/J-F-Liu/crabot/compare/v0.8.3...v0.8.4)

# Crabot v0.8.3

- **Right pane overhaul** — the right pane is now organized into collapsible sections, with a new **Accessed Files** list alongside file snapshots, and a **Running Processes** section showing live processes started via the `process` tool.
- **Session header popup menu** — header actions are consolidated into a "…" popup menu, which gains two new items: **Fork session** (branch the conversation into a new session) and **Compact session** (condense history to free context window).
- **`ask` tool: custom answers** — beyond picking an option, users can now type a free-form answer and submit it with an "Enter my answer" button.
- **Search bar matches headers** — search now also covers dialog and turn headers, not just message bodies.
- **Inline model parameter editor** — checked models in the AI Models settings dialog can be tuned inline (temperature, max tokens, …) without opening the per-model dialog.
- **Retry empty LLM responses** — empty assistant responses are retried like transient failures instead of ending the turn.
- **Shared `/tmp` across tools** — the `bash` tool and file tools resolve `/tmp` to the same host directory, so temp files written by one are visible to the other.
- **System prompt saved in sessions** — the system prompt is recorded into the session JSONL file for faithful reloads.
- **bashkit & genai updates** — dependency refresh.
- **DeepSeek peak-hour pricing on weekdays only** — the doubled pricing now applies Monday–Friday only.
- **Snapshot cleanup on exit** — `.agent/snapshots` are cleaned up when the app exits.

**Full Changelog**: [`v0.8.2...v0.8.3`](https://github.com/J-F-Liu/crabot/compare/v0.8.2...v0.8.3)

# Crabot v0.8.2

- **Per-message session persistence** — session files are now saved incrementally after every complete message (assistant reply, tool results, injected user prompts) instead of only when the whole turn finishes, so a crash or force-kill mid-task no longer loses the conversation recorded so far.
- **Retry covers mid-stream failures & stalls** — transient 429 / 5xx / connection errors that strike after streaming has started, and stalled streams, are now retried with an on-screen countdown (up to 5 attempts) instead of ending the turn.
- **Panic details are logged** — a crash now appends the panic message and backtrace to `~/.crabot/logs/panic.log`, keeping GUI crashes diagnosable when stderr is hidden.

- **`bash` tool: real identity & platform variables** — `whoami`/`hostname`/`uname -n` now report the actual host user and machine via bashkit's `.username()`/`.hostname()`, and `OSTYPE`/`MACHTYPE`/`HOSTTYPE` are seeded with real values (`msys`, `x86_64-pc-msys`, … on Windows), so scripts probing the platform see the true host instead of bashkit's virtual defaults.
- **`bash` tool: curl/wget with open network** — the bashkit `http_client` feature is now enabled, so `curl`/`wget`/`http` work inside the in-process interpreter with the same open policy as the `fetch` tool (any http(s) destination, private IPs included) and raised limits: 600s timeout (bashkit's cap) and a 64 MB response cap.
- **`bash` tool: host Python preferred** — `python`/`python3` now bridge to the host interpreter when one is on PATH; the embedded Monty interpreter remains the fallback.
- **MSYS2-style argument conversion for bridged commands (Windows)** — VFS absolute paths in host command arguments are now rewritten to native paths before spawning (`git -C /d/... status` works with native git), mirroring MSYS2's automatic path conversion; covers standalone paths, `--opt=/path` forms, `/tmp` mounts, and UNC `//server/share`.

- **Built-in `process` tool** — start, monitor, interact with, and stop long-running processes (servers, watchers, REPLs). Processes are addressed by their OS pid and launched directly via `shell-words` (no platform shell), mirroring the `bash` tool's host-command bridge.

- **Throttled streaming tool output** — live tool output is now coalesced into at most ~10 UI updates per second (or one per 4 KB), so a noisy process (e.g. `cargo test` linking) can no longer flood the UI thread and freeze the window; forwarded output is additionally cut at `max_output_bytes` with a truncation marker, and only the tail window is laid out while a tool is still running, bounding memory and per-frame render cost.
- **Responsive UI under load** — high-frequency cursor-move events are deduplicated, keeping the UI responsive while a heavy stream or tool output is rendering.
- **Smart-case `find` patterns** — glob matching is now case-insensitive by default (`*.rs` matches `FOO.RS`); a pattern containing an uppercase character switches to exact-case matching (`*.RS` matches only uppercase extensions).
- **`search` tool uses ripgrep's engine** — big files, non-UTF-8, and binary files are handled gracefully via streaming scans with binary detection and lossy UTF-8 fallback, instead of whole-file string reads.

- **Taskbar attention for background sessions** — a finished background session flashes the taskbar once (Windows), and an unanswered `ask` keeps flashing until the window regains focus.
- **Accurate DeepSeek pricing** — cost tracking now reflects DeepSeek pricing, which doubles during Beijing peak hours.
- **Update download progress** — the self-update flow now shows streaming download progress while fetching the new release.

**Full Changelog**: [`v0.8.1...v0.8.2`](https://github.com/J-F-Liu/crabot/compare/v0.8.1...v0.8.2)

# Crabot v0.8.1

- **Export session as HTML** — a new download icon in the session header saves the current session as a standalone HTML file and opens it in the browser. The page is script-free with a strict Content-Security-Policy.
- **Persistent logging** — the app now writes daily-rolling logs to `~/.crabot/logs` covering LLM retries/failures, tool executions, session/MCP events, and settings errors; debug builds mirror to stderr. Filter with `RUST_LOG`.
- **Instant, race-free Stop** — cancellation is now event-driven, so Stop takes effect immediately (previously polled with up to 100 ms delay).
- **Bash timeout/cancel keeps partial output** — output produced before a timeout or cancel is now kept in the error message.
- **Fix: bash panic on small max timeout** — a `bash max timeout (ms)` below 1000 no longer panics; limits are sanitized on load.
- **LLM stream stall detection** — a silent stream now fails with a clear error after a configurable timeout (Settings → Builtin Tools, 0 disables) instead of hanging forever; Anthropic heartbeats keep long thinking alive.
- **genai 0.7.0-beta.18** — new AtlasCloud / Qwen Cloud / Kimi providers, SSE heartbeat events, `ReasoningEffort::Zero`, tool prompt caching.
- **bashkit 0.16.0** — byte-native stream handling; the `yaml` builtin is removed (superseded by `yq`).
- **Wrapper-aware bash analysis** — the interpreter now sees through `timeout`/`xargs`/`find -exec` wrappers and runs the wrapped commands in-process; opaque scripts still fall back to real `bash`.
- **Windows: all drives mounted read-only in the `bash` tool** — builtins can read any drive at `/c`, `/d`, … while writes stay confined to workspace, home, and `/tmp`.

# Crabot v0.8.0

- **In-process `bash` tool** — the `bash` tool now runs inside Crabot's own embedded bash interpreter (bashkit) instead of spawning a real bash process, so shell commands work natively on Windows with no bash installed. External commands (cargo/git/…) are bridged to host executables through the sandboxed virtual filesystem, and scripts the interpreter cannot faithfully handle (parse errors, dynamic command names, `eval`/`exec`/`source`) automatically fall back to real `bash -c`.
- **Embedded Python in `bash` tool** — the `python`/`python3` commands now dispatch to bashkit's in-process Monty interpreter (enabled via the bashkit `python` feature): no host Python needed, and `open()`/`pathlib.Path` I/O is bridged to the sandboxed virtual filesystem.
- **Streaming `bash` tool output** — bash commands now stream their output into the tool message live (like LLM text chunks) instead of appearing all at once when the command finishes: the tool row shows a growing `Running…` buffer, then the final result replaces it in place. External commands (cargo/git/…) stream straight from the pipe drains; builtin-only scripts stream per command. Live output is capped at the configured `max_output_bytes` so runaway output cannot flood the UI, and `\r\n` is normalized to `\n` while streaming.
- **Parallel tool calls & background tabs** — independent tool calls from a single assistant response now execute in parallel (results arrive in completion order), and sessions spawned by the `task` tool open in background tabs so the parent session keeps the view.
- **Incremental JSONL session persistence** — sessions are now stored as `{id}.jsonl` with incremental appends instead of full rewrites. The first line holds session metadata (enabling fast session-list scanning), subsequent lines contain raw history messages, and a `Tally` record captures the cumulative usage snapshot. Legacy `.json` sessions are still loadable and migrate transparently on the next save. A new `examples/jsonl_to_json.rs` converts a session file into a whole-document JSON.
- **Per-session file snapshots** — every file modified by the agent is snapshotted per session, and the right pane gains Revert / Revert All actions that restore the original contents in the background.
- **Auto-retry transient LLM errors** — 429 / 5xx / connection failures are retried automatically with an on-screen countdown, so brief provider hiccups no longer interrupt a run.
- **Ask tool prompt improvements** — ask prompts show a live countdown with an "Extend +5 min" button, a new "None apply" button answers "None of the options apply.", and "Skip" is renamed "You decide" ("No preference. Use your best judgment.").
- **Clickable bare URLs** — URLs that appear in messages without Markdown link syntax are now rendered as clickable links, opened with Ctrl+Click.
- **Parent session tracking** — sessions spawned by the `renew`/`task` tools show their spawning parent in the header: the parent's tab label when it is still open, else the parent session id.
- **Last response time** — the right pane now shows when the last assistant response was received.
- **Configurable renew threshold** — the Builtin Tools settings tab adds a context-fill threshold that triggers the `renew` handoff, and the tool-limits layout is now two columns.
- **Faster startup** — the workspace file tree and AGENTS.md scan asynchronously on startup.
- **Update check from GitHub Releases** — version updates are now checked against GitHub releases instead of crates.io.
- **Session picker refinements** — re-selecting an already-open session resets it to the collapsed dialog overview, and pressing Enter in the search bar advances to the next match like the ▼ button.
- **Clearer edit tool errors** — the edit tool now collects all argument errors (including file-read failures) before reporting, so a failed edit produces one complete message.
- **Documentation refresh** — the README now documents every keyboard shortcut, mouse gesture, and dropdown key.
- **Fix: ask tool result lost on Stop** — clicking Stop while an `ask` tool call was pending no longer leaves the call unmatched in session history; the call is resolved with a "Cancelled by user." result that stays paired with it on save and reload.

**Full Changelog**: [`v0.7.0...v0.8.0`](https://github.com/J-F-Liu/crabot/compare/v0.7.0...v0.8.0)

# Crabot v0.7.0

- **Multi-tab session management** — run several sessions in parallel, each in its own tab. Create, close, and switch tabs freely; every session keeps its own conversation, model, and workspace.
- **Built-in `task` tool** — delegate self-contained subtasks to a new isolated agent session that works autonomously in its own tab. Pick a mode (Explore / Plan / Code / Review / Test) and a difficulty tier (Easy / Medium / Hard) that selects the configured sub-agent model; the final report comes back as the tool result. Sub-agents can even spawn further nested subtasks.
- **Built-in `renew` tool** — when the context window is nearly full, hand off to a fresh session seeded with a condensed summary of the remaining work, so long-running tasks continue seamlessly.
- **Per-session model memory** — each session tab remembers its selected model and restores it when switching tabs or loading a session.
- **Persisted context window** — the context window size from the model configuration is now persisted and displayed per session.
- **Session status indicators** — the session tab bar and headers show live status (streaming, thinking, tool executing, idle) with clearer session headers.
- **Tab keyboard shortcuts** — Ctrl+1–9 jump to the Nth conversation tab (Ctrl+0 to the last), Ctrl+N opens a new session tab, and Ctrl+W closes the current one. Duplicate session IDs are prevented.
- **Tab bar scroll arrows** — when many tabs overflow, press-and-hold arrows scroll the session tab bar.
- **Work-mode badges** — each dialog header now displays its work mode as a badge.
- **Always-visible Restart button** — the Restart button is always shown and now relaunches Crabot correctly.
- **Selectable plain-text responses** — plain-text LLM replies skip Markdown rendering, so the text can be directly selected and copied.
- **Builtin Tools settings page** — a new settings tab for the agent loop: max iterations, 12 user-configurable tool limits (command/output caps, line/byte budgets, fetch/MCP timeouts), and per-tier sub-agent models for the `task` tool.
- **Error envelope for tool failures** — failed tool executions are wrapped in a consistent `Error:` envelope, so error states survive session save/load.
- **Edit tool precision** — duplicate/overlap edit failures now report line numbers instead of byte offsets, and parameter validation errors are clearer.
- **Per-tab preamble & workspace** — the left pane shows the active session tab's selected preamble, and the workspace tree syncs to the active session when switching tabs.
- **Per-mode preambles** — the default preamble is split into per-work-mode files (`coding`, `explore`, `planning`, `review`, `testing`, `crabot`) to back the new task-tool modes.
- **Documentation refresh** — README and AGENTS.md updated to reflect the new architecture and features.

**Full Changelog**: [`v0.6.1...v0.7.0`](https://github.com/J-F-Liu/crabot/compare/v0.6.1...v0.7.0)

# Crabot v0.6.0

- **Dark theme** — a new dark color scheme, toggleable with a single button at the top of the right pane. The app now starts in the system's preferred color scheme.
- **Settings dialog overhaul** — the settings dialog now has a left sidebar with five tab pages: **AI Models**, **Prompt Recipes**, **Custom Tools**, **MCP Servers**, and **Tool Playground**. Ok/Cancel buttons make edits atomic and discardable.
- **AI Models settings page** — manage model configs entirely in-app. Embedded `models.json` (~500 models) provides context windows, pricing, and aliases. No more loading from external OMP/PI config files.
- **Tool Playground** — test any tool (built-in, custom, or MCP) with arbitrary JSON arguments directly in the settings dialog. No LLM needed — perfect for debugging tool descriptions and schemas. Todo tool results render in right pane.
- **Prompt Recipes settings page** — create, edit, and manage prompt recipe templates in-app. Recipes are per-work-mode (Plan/Code/Review) and selectable from a dropdown under user prompt inputbox.
- **Custom Tools settings page** — define and manage custom CLI tools with TinyTemplate commands and typed JSON Schema parameters, all through the GUI.
- **MCP Servers settings page** — configure MCP servers (Stdio or HTTP transport), set environment variables, and manage prompts — entirely in-app.
- **One-click self-update** — Crabot checks GitHub releases and can download and replace its own binary with a single click. Always stay current without leaving the app.
- **Session-level cost display** — the right pane now shows a cumulative breakdown: total input/output tokens, request count, and cost in your model's configured currency.
- **Sessions grouped by month** — the session picker dropdown now groups sessions by year-month, and session files are stored in `YYYY-MM` subdirectories for better organization.
- **Ctrl+E expand/collapse all** — toggle all turn dialogs in the current session with a single shortcut.
- **Keyboard scrolling shortcuts** — Home, End, PageUp, PageDown, Up, Down, and Space now scroll the conversation view.
- **Ctrl+Click to open URLs** — URLs in assistant responses can be opened directly in your browser with Ctrl+Click.
- **Atomic settings with Save/Close** — settings changes are only persisted when you click Save; Close discards all edits.
- **Session forking on model switch** — changing the model before sending or resending now forks the session, preserving the original conversation.
- **DeepSeek cross-model resend** — chat history from other models can now be resent to DeepSeek models without compatibility issues.
- **Better edit tool errors** — edit tool parameter validation now produces clearer, more actionable error messages.
- **Consistent user agent** — the `fetch` tool and update checker now use a versioned `Crabot vX.X.Z` user agent string.
- **Major internal refactoring** — the codebase has been restructured to follow iced GUI patterns more closely, with 6 domain-specific state groups and hierarchical message routing. Settings split into 5 dedicated tab modules.
- **Workspace file list in user prompt** — the workspace tree is now injected into the user prompt rather than the system prompt, improving cache hit rates when the workspace changes.
- **Model settings dialog** — configure model parameters (temperature, max tokens, thinking mode) through an in-app dialog rather than editing config files.
- **About tab** — version info, repository link, and credits are now shown in a dedicated About tab within the settings dialog.

**Full Changelog**: [`v0.5.0...v0.6.0`](https://github.com/J-F-Liu/crabot/compare/v0.5.0...v0.6.0)

# Crabot v0.5.0

- **Three new built-in tools** — `fetch` (download web pages and convert to Markdown), `ask` (interactive user prompt for agent confirmation), and `todo` (manage and display task lists). Todo items are rendered in a table in the conversation pane.
- **Prompt recipes** — quickly populate the user prompt from a dropdown of predefined recipe templates, saving time on common tasks.
- **Update notifications** — Crabot checks for new releases on startup and notifies you when an update is available.
- **Session metadata** — each session now displays its model ID and creation time for better tracking.
- **Max output tokens** — configure the maximum number of output tokens per request in model settings for finer control.
- **Anthropic cache control** — explicit cache control management in LLM interactions, taking effect in the Anthropic provider.
- **Improved context window** — the "Window used" percentage is now more accurate and shows one decimal place.
- **Enhanced TextArea** — undo now coalesces by run rather than single keystrokes, making text recovery more intuitive.
- **Smoother streaming** — markdown is no longer refreshed on every chunk event, keeping the UI responsive during fast streaming.
- **Branded app** — window and executable now include the Crabot logo and icon.
- **Early stop in LLM wait** — the Stop button now works while waiting for the LLM response to begin, not just during generation.
- **Prompt recipes and optional work modes** — work mode is now optional in system and user prompts, and prompt recipes are selectable from a dropdown.
- **Better search** — session dialog search is now case-insensitive and safer on non-ASCII text.
- **Improved error handling** — empty `old_text` is validated before search in EditTool, SearchTool and TodoTool have better error messages, and work mode extraction is more robust.
- **Normalized line endings** — user prompt, edit, and write tools now normalize line endings for cross-platform consistency.
- **Edit message numbering** — edit tool messages now use 1-based numbering for clarity.
- **Token cost accuracy** — cache write costs are now properly accounted for in token cost calculations.
- **Signal cancellation on close** — ensures proper cleanup when closing the app while a session is active.

**Full Changelog**: [`v0.4.0...v0.5.0`](https://github.com/J-F-Liu/crabot/compare/v0.4.0...v0.5.0)

# Crabot v0.4.0

- **MCP (Model Context Protocol) support** — connect to external MCP servers via Stdio or HTTP transport. Tools are auto-discovered from each server, displayed grouped by server name in the tools UI, with per-server toggle checkboxes. Configure servers in `~/.crabot/mcp.ron`.
- **MCP custom prompts** — MCP servers can inject custom prompt text directly into the system prompt, giving tools access to usage instructions.
- **MCP custom HTTP headers** — set per-server headers (e.g. API keys) directly in the MCP server config.
- **Unified ToolRegistry** — all tools (built-in, custom, MCP) are now managed by a central `ToolRegistry`, replacing the old static globals. Enables consistent tool lifecycle and toggle logic.
- **Immediate Stop** — the Stop button now cancels in-progress bash, custom, *and* MCP tool executions instantly.
- **Session search** — `Ctrl+F` opens a search bar for finding keywords in session dialogs. Navigate between matches with arrow buttons and hit counters.
- **Syntax highlighting** — both assistant responses and reasoning blocks are now rendered as full Markdown with syntax highlighting in fenced code blocks.
- **In-app modal dialogs** — replaced the external `rfd::MessageDialog` with native iced modals for workspace confirmation and other prompts, matching Crabot's visual style.
- **Collapsible tool sections** — built-in and custom tool lists are independently collapsible, giving you finer control over the left pane layout.
- **Context window precision** — the window usage percentage now shows one decimal place for more accurate tracking.
- **No console flash on Windows** — MCP Stdio servers and custom tools no longer flash a visible console window at startup.
- **PATH resolution for MCP commands** — bare command names in MCP server configs (e.g. `npx`) now resolve via the system PATH.
- **Bug fix: tool toggle enforcement** — tool enable/disable checkboxes are now correctly respected during agent tool execution.
- **Default tools.ron** — a default `~/.crabot/tools.ron` is auto-created on first boot alongside the other config files.
- **Architecture docs** — a comprehensive `AGENTS.md` now documents the codebase architecture, data flow, and conventions for contributors.

**Full Changelog**: [`v0.3.0...v0.4.0`](https://github.com/J-F-Liu/crabot/compare/v0.3.0...v0.4.0)

# Crabot v0.3.0

- User-defined **custom tools** via `~/.crabot/tools.ron` — CLI commands with TinyTemplate argument substitution and JSON Schema parameters, toggleable in the UI alongside built-in tools.
- **Model tab bar** for one-click switching between configured models — replaces the dropdown with always-visible tabs.
- **OpenAI strict mode** support for tool calling — models receive strict-mode-compatible JSON schemas when enabled in the provider config.
- Bundled **default coding rules** (`rust.md`, `web.md`) for zero-config first boot, selectable from a dropdown picker.
- **AGENTS.md auto-detection** — if an `AGENTS.md` file is present in the workspace, Crabot offers a checkbox to inject it into the system prompt.
- **Bash tool per-call timeout** — configurable timeout parameter with more reliable process-group termination.
- **Grouped tool calls** — multiple tool calls from a single assistant response now display as one collapsible turn group.
- **Interrupt & resend** — send a new prompt while the agent is streaming; the current stream cancels and the new prompt starts immediately.
- **Collapsible right pane** — drag below minimum width to hide, single-click the divider to restore. Divider handles now have hover feedback.
- **Font size shortcuts** — `Ctrl +` / `Ctrl -` adjust the chat font size. A **monospace font** family improves code display.
- **Session picker keyboard navigation** — arrow through and select sessions without the mouse.
- **Thinner vertical scrollbars** — less obtrusive in all panes.
- **Emoji shortcode fix** — `:emoji:` conversion now correctly skips inline code and fenced code blocks.
- **Workspace fallback confirmation** — Crabot prompts before defaulting to `~/.crabot` when no workspace is set.
- **Updated system preamble** with latest conventions and tool descriptions.
- **GitHub Actions release CI** — releases are auto-created when a version tag is pushed.

**Full Changelog**: [`v0.2.0...v0.3.0`](https://github.com/J-F-Liu/crabot/compare/v0.2.0...v0.3.0)

# Crabot v0.2.0

## What's New

### 🚀 Zero-Config First Boot
Crabot now ships with bundled default model configs (`assets/models.ron`) and a preamble (`assets/preamble.md`). On first launch, if no config files exist, these defaults are automatically installed — you can start chatting immediately.

### 💬 Session Management
- **Sessions dropdown** — list and switch between past sessions from a dropdown in the left pane.
- **Collapsible dialogs** — each turn group (user prompt → assistant response → tool calls) is a titled, collapsible dialog with turn counts.
- **Dialog history** — full conversation history is reconstructed from saved sessions.
- **Cumulative cost tracking** — token usage and cost are persisted per session and displayed per-dialog.

### 🛠 Enhanced Built-in Tools
- **Streaming read** — the `read` tool now streams output in chunks for large files.
- **Batch edit** — the `edit` tool can apply multiple edits in a single call.
- **Bash timeout** — shell commands time out after 120 seconds.
- **Output truncation** — long tool outputs are intelligently truncated to save context.
- **Edit diffs in UI** — when the `edit` tool runs, a visual diff is displayed inline.
- **Reduced noise** — `read` tool output is cleaner and more compact.

### 🌲 Workspace Tree
- The workspace tree is now refreshed on each new session.
- Directory scanning respects standard ignore rules: hidden files, `.gitignore`, `.ignore`, and glob-based ignore patterns.

### 📝 Modified Files Panel
- Files modified by the agent during a session are tracked and displayed in the right pane for quick review.

### 🎨 UI & UX Polish
- **Send on Enter**, newline with Shift+Enter.
- **Undo/Redo** in the prompt input (Ctrl+Z / Ctrl+Y).
- **Shift+Click** text selection in the prompt input.
- **Double-click** rendered Markdown to view raw text; press Escape to re-render.
- **Stop button** to cancel an in-progress session.
- **Auto-scroll** pauses during streaming when you scroll up manually.
- **Window position and size** are restored on restart.

### ⚙️ Configuration Improvements
- Settings and models are now saved in **RON format** (nicely structured, human-readable).
- **API keys can reference environment variables** (e.g. `OPENAI_API_KEY`), so keys never touch disk.
- **CJK font auto-detection** — system CJK fonts are automatically discovered and set as the default sans-serif family.

### 💰 Token Cost Display
- Per-response token counts and cost estimates are shown in the right pane.

### 🔍 Status Bar
- The status text now distinguishes four phases: Loading, Thinking, Tool Executing, and Idle.
- Tool call names are shown before execution starts.

### 🎭 Other Improvements
- **GitHub-style emoji** shortcodes (`:tada:`) are rendered in assistant responses.
- The preamble is always loaded fresh from the `.md` file, not from cached settings.
- Input tokens are reported as total (not uncached).

---

**Full Changelog**: [`v0.1...v0.2.0`](https://github.com/J-F-Liu/crabot/compare/v0.1...v0.2.0)

# Crabot v0.1.0

A smart and powerful coding agent with a native GUI, built entirely in Rust.

## Getting Started

```sh
cargo install crabot
```

Or from source:

```sh
cargo install --git https://github.com/J-F-Liu/crabot
```

## Highlights

- **Native GUI** — no terminal UI. A responsive three-pane layout (config / chat / details) built with `iced`, making it approachable for everyone.
- **No config files** — all configuration happens through dialogs and panels in-app. Settings persist automatically to `~/.crabot/settings.json`.
- **Multi-provider LLM support** — auto-discovers providers and models from `~/.omp/agent/models.yml` and `~/.pi/agent/models.json`. Supports custom base URLs, API keys, and adapter types via `genai`.
- **Rich system prompt** — toggle and customize preamble, workspace tree, coding rules, tool descriptions, file paths, and current date. The default preamble (`assets/preamble.md`) sets clear coding and safety rules.
- **Six built-in tools** — `read`, `write`, `edit`, `find` (glob), `search` (regex), and `bash` (shell), all individually toggleable. Tools run natively in Rust — no subprocess overhead (except bash).
- **Work modes** — `Plan`, `Code`, and `Review` modes adjust the agent's behavior.
- **Real-time streaming** — responses stream progressively via `genai`'s async chat stream, with live text, reasoning, and tool-call display.
- **Reasoning / thinking** — toggle thinking mode on supported models, with configurable reasoning effort levels.
- **Markdown rendering** — all chat messages are rendered as Markdown in the conversation pane.
- **Tool result display** — tool arguments shown in a table; results collapsed by default for cleaner conversation view.
- **Token usage** — per-response token counts displayed in the right pane.
- **Session management** — each session saved as a JSON file in `.agent/sessions/` inside your workspace. Create new sessions at any time.
- **Session header** — shows the last-sent prompt with Copy and Resend buttons.
- **Persistent state** — window layout, model selection, enabled tools, work mode, recent workspaces, and system prompt settings are restored on restart.
- **Cross-platform paths** — workspace paths and tool outputs use Unix-style representation everywhere, with automatic Windows ↔ Unix conversion.
- **Pure Rust, single binary** — zero runtime dependencies, no GC pauses, minimal footprint.

## What's Inside

| File                 | Purpose                                                     |
| -------------------- | ----------------------------------------------------------- |
| `src/main.rs`        | Application entry point, GUI layout, message handling       |
| `src/adk.rs`         | LLM client builder, streaming, tool-call loop (genai)       |
| `src/chat.rs`        | Display message types, Markdown caching                     |
| `src/model.rs`       | Provider/model config loading from OMP & PI formats         |
| `src/session.rs`     | Session create / save / load / list                         |
| `src/settings.rs`    | Persistent settings save/restore                            |
| `src/system.rs`      | System prompt panel: preamble, rules, files, workspace tree |
| `src/tool.rs`        | Dev tools toggle panel and summary                          |
| `src/user.rs`        | User prompt editor and work mode picker                     |
| `src/workspace.rs`   | Workspace directory tree scanner                            |
| `src/tools/*.rs`     | Six built-in tool implementations                           |
| `assets/preamble.md` | Default preamble with coding rules and safety guidelines    |

---

**Full Changelog**: [`initial commit...v0.1.0`](https://github.com/J-F-Liu/crabot/commits/v0.1.0)
