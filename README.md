# Crabot

[![CI](https://github.com/J-F-Liu/crabot/actions/workflows/rust.yml/badge.svg)](https://github.com/J-F-Liu/crabot/actions/workflows/rust.yml)

<p align="center">
  <img src="assets/images/logo.png" alt="Crabot Logo" width="200">
</p>

A pure-Rust native GUI coding agent using [iced](https://iced.rs) and [genai](https://crates.io/crates/genai) for multi-provider LLM.


Crabot's distinguishing feature is that you define the agent yourself: the system prompt is assembled from sections you enable and pick (preamble, skills, work mode, workspace, `AGENTS.md`, date, and MCP guidance), and the tool set is a per-session combination of built-in, custom (CLI or HTTP API), and MCP tools.

Each session tab keeps its own prompt-and-tool snapshot, so the same workspace can run several agents side by side with different instructions and capabilities, while every switch stays one click away — model, work mode, tool toggles, the right pane, and the dropdowns for preamble, skills, workspace, `AGENTS.md`, sessions, and prompt recipes.

Every step stays visible instead of disappearing into a black box: each tool call is a card showing its arguments, live output, and result, the right pane lists the files the agent accessed and modified, and `Ctrl+F` searches the whole session — messages, reasoning, timestamps, tool names, arguments, and results — and jumps to the match.

<img src="doc/images/screenshot.webp" alt="screen shot" width="800">
<img src="doc/images/screenshot-zh.webp" alt="screen shot" width="800">

## Highlights

- [x] An explicit context window — every section of the system prompt (preamble, skills, work mode, workspace, `AGENTS.md`, date, MCP guidance) is visible and independently toggleable, so you always know what a request carries.
- [x] Tools you compose — built-in, custom CLI or HTTP API, and MCP tools enabled per session tab; custom and MCP tools are defined and managed in-app, and a reopened session restores the tools it last sent.
- [x] Steps you can trace — every tool call is a card showing its arguments, live output, and result; `Ctrl+F` finds any step and jumps to it.
- [x] Native, high-performance built-in tools.
- [x] Built in pure Rust — single native binary, no runtime dependency, zero GC pauses.
- [x] Each session is saved as a JSONL file in the workspace `.agent/sessions` folder, appended message by message so nothing is lost if the app closes mid-turn.
- [x] Multi-tab sessions view — switch between concurrent sessions, or let the agent delegate subtasks to new tabs.
- [x] Prompt attachments — attach text and image files to a prompt, with clickable inline previews in the conversation.
- [x] Configure through dialogs — a settings dialog with 8 tab pages (User Interface, AI Models, Prompt Recipes, Builtin Tools, Custom Tools, MCP Servers, Tool Playground, About), no need to write config files by hand.

If you know the structure of the LLM context window, you will appreciate the UI design of crabot.
<p align="center">
<img src="doc/images/Context%20Window%20Components.webp" alt="Context Window Components" width="600">
</p>

## Built-in Tools

| Tool           | Params                                                                                             | Description                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| -------------- | -------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `read`         | `path`, `offset`, `limit`                                                                          | Read any file in your workspace, with smart truncation for large files; image files are sent to the model as pictures instead of bytes, downscaled and re-encoded to the image limits                                                                                                                                                                                                                                                                                                                                              |
| `write`        | `path`, `content`                                                                                  | Create or overwrite files, creating missing parent directories automatically                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| `edit`         | `path`, `edits` [{`old_text`, `new_text`}]                                                         | Make precise text replacements in existing files, with conflict detection for overlapping edits                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| `find`         | `pattern`, `path`                                                                                  | Locate files by gitignore-style glob (bare patterns match file names at any depth, `**` recurses, a leading `!` excludes); skips ignored files (`.gitignore`) unless a whitelist glob matches, and a whitelist glob also re-includes hidden/gitignored directories (`.git` is always skipped) |
| `search`       | `pattern`, `path`, `output_mode`, `glob`, `type`, `multiline`, `offset`, `head_limit`              | Search file contents with regular expressions, skipping ignored files (`.gitignore`); `glob` (same syntax as `find`) and ripgrep `type` filters, `content`/`files_with_matches`/`count` output modes, `multiline` matching (adjacent matches merge into one entry), and `offset`/`head_limit` paging (paging — an explicit `head_limit` or `offset` — collects and sorts candidates by path so pages line up; otherwise results keep traversal order, file modes still list their page in path order, and `count` totals cover all matching files)                                             |
| `bash`         | `command`, `timeout`                                                                               | Run shell commands in your workspace via the default `bashkit` in-process interpreter (host-bash fallback), with a timeout and instant cancellation; a run that repeats one identical line or multi-line stderr block three times in a row is aborted (stdout is never guarded); every abort kills the whole tree; detach requests (`&`, `nohup`) are refused in the default build — use the `process` tool                                                                                                                                                                |
| `process`      | `action`, `command`, `pid`, `cwd`, `env`, `timeout`, `input`, `lines`, `follow`, `signal`, `title` | Manage long-running processes across tool calls — start, list, status, logs, input, wait, wait_window, stop, restart by OS `pid`                                                                                                                                                                                                                                                                                                                                                                                                   |
| `ask`          | `question`, `options`                                                                              | Pause and ask you a question when it needs your input or approval                                                                                                                                                                                                                                                                                                                                                                                                                                                                  |
| `todo`         | `items` [{`text`, `depth`, `status`}]                                                              | Track its task list, shown live in the right pane                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  |
| `task`         | `title`, `prompt`, `mode`, `difficulty`                                                            | Delegate a subtask to a separate session and continue once the final report comes back                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| `renew`        | `prompt`                                                                                           | Hand off to a fresh session seeded with a summary when the context window is nearly full                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| `fetch`        | `url`, `format`                                                                                    | Download web pages and convert them to clean Markdown                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| `screenshot`   | `action`, `monitor`, `window_id`, `filter`, `crop`                                                 | Capture the primary monitor by default or a window by `window_id` (from `action: "list"` or `process` `wait_window`), or list monitors and windows with `action: "list"` — `filter` narrows the listing by a case-insensitive title/app substring, and every window listing is capped at 40. Captures, listings, `crop`, and `send_input` share each platform's screen units (pixels on Windows and Linux, points on macOS); `crop` trims to a `[left, upper, right, lower]` rectangle in those units from the capture's top-left corner (right/lower exclusive). A capture result names the image's pixel size when it differs (Retina)                                                                                                                                                                                                                                                                                                              |
| `send_input`   | `actions` [{`type`, ...}], `window_id`                                                             | Drive the desktop with mouse and keyboard actions (click, drag, scroll, type text, press key chords, wait) in one call; pass `window_id` (from `screenshot` or `process` `wait_window`) whenever the input targets another application — it is activated first, so clicks, keys, and typed text reach that window instead of whichever one has focus. Coordinates are absolute screen units across every monitor (pixels on Windows and Linux, points on macOS, matching `screenshot`), so screenshot first. The call first frames the pointer's screen and the target window for two seconds. |
| `computer_use` | `actions` [{`type`, ...}], `window_id` | Read and operate another application's window through its accessibility tree in the background — no pointer movement, no window activation, no system keyboard or mouse (except the explicit `focus` action, which sets keyboard focus through accessibility; a few classic Win32 controls can still raise their window when the system accessibility bridge invokes them, and background input only reaches the application itself). Actions: `list_windows`, `get_tree`, `find`, `wait_for`, `get_info`, `get_value`, `set_value`, `perform_action`, `focus`, `click`, `select`, `toggle`, `expand`, `collapse`, `scroll_into_view`, `scroll`, `select_text`, `type_text`, `press_key`; each element action locates its target with a selector {`name`, `automation_id`, `control_type`, `index`}, and `find` prints a ready-to-use `target={...}` selector per match plus `screen_bounds`/`screen_center` coordinates in the units shared with `screenshot`/`send_input`. `get_info` lists raw accessibility action names with labels (usable with `perform_action`), tool verbs, and screen bounds/center; `show_diff` on `get_tree` reports added, removed, and modified elements plus focus and selected-text changes since the previous observed capture (`get_tree`/`find`/`wait_for`); `wait_for` supports `absent`, `enabled`, and `state` conditions with capture bounds and exponential backoff (100 ms to 1 s). `click` invokes the element's default accessibility action (InvokePattern / AXPress), never a mouse click; `focus` sets keyboard focus through an exposed focus action or the platform accessibility API without moving the pointer or activating the window; `toggle`, `set_value`, `expand`, `collapse`, and `focus` re-read the window and report whether the change took effect. `perform_action` accepts an optional `argument` for compatibility, but the accessibility backend does not support action arguments yet, so it must be omitted or null. Pass `window_id` (from `screenshot` or `process` `wait_window`) for every action except `list_windows`. |
| `crate_source` | `crate`                                                                                            | Resolve a crate's locked source directory from `Cargo.lock` without scanning the cache; `name@version` picks an exact or partial version, missing crates.io sources include a download URL, and a crate the lock does not list (or a project without a lock) resolves to its newest cached source directory                                                                                                                                                                                                                                                                                                                                     |

Beyond the built-ins, you can add your own **custom CLI or HTTP API tools** and connect **MCP servers** (Stdio or HTTP) to expose their tools — everything is managed in-app and toggleable per session tab.

## Custom Tools

The **Custom Tools** settings tab (or `~/.crabot/tools.ron`) defines your own tools. A custom tool is either:

- **Command** — a CLI command template such as `git log {args}`.
- **HTTP API** — a method, URL, headers, body, and optional response template. These templates use [TinyTemplate](https://docs.rs/tinytemplate/1.2.1/tinytemplate/syntax/index.html):
  - `{param}` inserts a parameter. URL values are percent-encoded; in a JSON body, the parameter keeps its JSON type whether bare (`{"query": {query}}` becomes a string, `{"count": {count}}` a number) or quoted (`{"query": "{query}"}`).
  - `{env.VAR}` inserts an environment variable, so API keys stay out of the config file.
  - Literal JSON braces are written normally. Optional fields can use `{{ if param }}…{{ endif }}`.
  - The optional response template is applied to the parsed JSON response with `{response.field}`, `{body}`, and `{status}`. Add `| json` to a value to emit it JSON-escaped (quotes and newlines included), so a template can build a valid JSON response. For example: `{{ for r in response.results }}{r.title} — {r.url}\n{r.summary}\n\n{{ endfor }}`.

## Prompt Attachments

The prompt editor's **Attachment ▾** menu adds text or image files to the next prompt (up to 20 files). Files can also be dragged from the system file manager onto the window (not supported on Wayland); images are recognized by extension and everything else is attached as text. Pasting an image from the clipboard (`Ctrl/Cmd+V`) attaches it directly, saving the picture under `.agent/attachments/`. Text files are inserted into the request up to the `read` limit and truncated with a marker; files that are neither text nor images are referenced by path only, so their bytes never enter the request; images go through the same downscaling and re-encoding pipeline as the `read` tool, and the selected model must accept image input. The chat lists every attachment with a clickable preview, while history keeps only the file path, so attachments are read again when a session is reloaded.

## Context Window & Sessions

Crabot's context window is fully explicit: every component — preamble, work mode, skills, MCP guidance, workspace, `AGENTS.md`, date — is visible and independently toggleable; with every section off, a one-line default prompt is sent instead of an empty one. The tool declarations follow the same rule: a request carries exactly the tools enabled for that tab, mixed from built-in, custom, and MCP sources. Both the prompt options and the enabled tools belong to the session tab, so switching tabs restores its own model, preamble, skills, work mode, workspace, and tool switches, and reopening a saved session restores the tools it last sent. Requests are append-only, keeping the request prefix stable across turns so the provider's server-side prompt cache is reused. The center-pane conversation view also lets you follow the model's chain of thought, which is handy for important tasks.

To keep context lean, a few habits help:

- Start a new session when the context fill ratio reaches about 20%~25%, or whenever you start a new topic.
- For the rare long task that cannot fit a single session, the `renew` tool hands off to a fresh session seeded with a summary of the progress — the task then finishes like a relay race, with the context compressed at each hand-off.
- The `task` tool is like calling a function in a program: pass a prompt and get the final report back, while the subtask runs in a separate session without polluting the parent context.

## Keyboard Shortcuts

### Global

| Shortcut              | Action                                                                                 |
| --------------------- | -------------------------------------------------------------------------------------- |
| `Ctrl+N`              | Start a new session (new tab)                                                          |
| `Ctrl+W`              | Close the current tab (disabled while the session is running)                          |
| `Ctrl+0`–`Ctrl+9`     | Switch to the Nth tab (`Ctrl+0` switches to the last tab)                              |
| `Ctrl+F`              | Toggle the search bar                                                                  |
| `Ctrl+E`              | Expand or collapse all dialogs                                                         |
| `Ctrl+C`              | Copy the selected text                                                                 |
| `Ctrl+Z` / `Ctrl+Y`   | Undo / redo in the prompt editor                                                       |
| `Ctrl+=` / `Ctrl+-`   | Zoom the font in / out                                                                 |
| `↑` / `↓`             | Scroll the message view; navigate the session list while the session picker is focused |
| `Home` / `End`        | Scroll the message view to the top / bottom                                            |
| `PageUp` / `PageDown` | Scroll the message view up / down by one page                                          |
| `Space`               | Scroll the message view down by one page                                               |
| `Esc`                 | Close the settings dialog or search bar                                                |

### Mouse

| Gesture                 | Action                                                      |
| ----------------------- | ----------------------------------------------------------- |
| Drag across a message   | Select rendered Markdown or plain text (`Ctrl+C` copies it) |
| Drag files onto the app | Attach them to the next prompt                              |
| `Ctrl+Click` a link     | Open the link in your default browser                       |

### Prompt & inputs

| Shortcut             | Action                                          |
| -------------------- | ----------------------------------------------- |
| `Enter`              | Send the prompt (or submit the ask-tool answer) |
| `Shift+Enter`        | Insert a newline in the prompt editor           |
| `Enter` (search bar) | Jump to the next search match                   |

### Dropdowns (when open)

| Shortcut              | Action                        |
| --------------------- | ----------------------------- |
| `↑` / `↓`             | Move the selection            |
| `PageUp` / `PageDown` | Jump one page                 |
| `Home` / `End`        | Jump to the first / last item |
| `Enter`               | Confirm the highlighted item  |
| `Esc`                 | Close the dropdown            |

## Installation

### Download pre-built binaries

Download the latest release from [GitHub Releases](https://github.com/J-F-Liu/crabot/releases/latest).

Choose the archive matching your platform:

- **Linux** (x86_64): `crabot-linux-x86_64.tar.gz`
- **macOS** (x86_64): `crabot-macos-x86_64.tar.gz`
- **macOS** (ARM64): `crabot-macos-aarch64.tar.gz`
- **Windows** (x86_64): `crabot-windows-x86_64.zip`

Extract and place both executable files (`crabot` and `crabot-config-check`) in your `PATH`.

### Build from source

```sh
cargo install --git https://github.com/J-F-Liu/crabot crabot
# The standalone config checker (no GUI build).
cargo install --git https://github.com/J-F-Liu/crabot crabot-config
```

`python`/`python3` use the host interpreter. To bundle CPython 3.14 (Wasm,
~45 MB larger binary) for hosts without one:

```sh
cargo install --git https://github.com/J-F-Liu/crabot crabot --features python
```

`python` needs the interpreter, so it enables the `bashkit` feature too. To drop
the embedded interpreter, build without default features; the `bash` tool then
runs the host `bash -c` (Git Bash/MSYS on Windows) in the real workspace, with
no virtual filesystem, no `bash` file-change reporting, no `.git`/`.agent/sessions`
write guard, and no detach or registry-search refusal:

```sh
cargo install --git https://github.com/J-F-Liu/crabot crabot --no-default-features
```

### Validate configuration files

`crabot-config-check` checks `settings.ron`, `models.ron`, `tools.ron`, and `mcp.ron`
in `~/.crabot/` without starting the GUI or modifying any files. It prints every
finding to stdout and exits with status `0` when the existing files load as
intended, or `1` when a file is unreadable or invalid RON, contains an unknown
field, or defines a custom tool, MCP server, or model Crabot cannot use. Files
that do not exist yet are reported as `MISSING` and do not fail the check: Crabot
seeds the bundled defaults on first launch. Findings Crabot tolerates, such as a
custom tool shadowing a built-in, are reported as `WARN`.
Pass a directory to check another configuration, and use `--help` for the full
usage; an unusable command line or explicit directory exits with status `2`.
The checker ships in the release archives; when building from source, install
it separately with `cargo install --git https://github.com/J-F-Liu/crabot crabot-config`
(it builds without the GUI stack).

```sh
cargo run --release --package crabot-config --bin crabot-config-check
```
