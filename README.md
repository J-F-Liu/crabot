# Crabot

[![Crates.io](https://img.shields.io/crates/v/crabot.svg)](https://crates.io/crates/crabot)
[![Downloads](https://img.shields.io/crates/d/crabot.svg)](https://crates.io/crates/crabot)
[![CI](https://github.com/J-F-Liu/crabot/actions/workflows/rust.yml/badge.svg)](https://github.com/J-F-Liu/crabot/actions/workflows/rust.yml)

<p align="center">
  <img src="assets/images/logo.png" alt="Crabot Logo" width="200">
</p>

A pure-Rust native GUI coding agent using [iced](https://iced.rs) and [genai](https://crates.io/crates/genai) for multi-provider LLM.

Crabot is a coding agent with a carefully designed GUI that is easier and more efficient to operate: switch the AI model, toggle the work mode, turn tools on/off, and show/hide the right pane with one click, with dropdown menus for preamble, skills, workspaces, AGENTS.md, session list, and prompt recipes.

<img src="doc/images/screenshot.webp" alt="screen shot" width="800">
<img src="doc/images/screenshot-zh.webp" alt="screen shot" width="800">

## Highlights

- [x] No TUI — just a GUI, easy for everyone to use.
- [x] Multi-tab sessions view — switch between concurrent sessions, or let the agent delegate subtasks to new tabs.
- [x] Prompt attachments — attach text and image files to a prompt, with clickable inline previews in the conversation.
- [x] Configure through dialogs — a settings dialog with 8 tab pages (User Interface, AI Models, Prompt Recipes, Builtin Tools, Custom Tools, MCP Servers, Tool Playground, About), no need to write config files by hand.
- [x] An explicit context window, with every detail customizable.
- [x] Native, high-performance built-in tools.
- [x] Custom CLI or HTTP API tools and MCP server tools, defined and managed in-app.
- [x] Built in pure Rust — single native binary, no runtime dependency, zero GC pauses.
- [x] Each session is saved as a JSONL file in the workspace `.agent/sessions` folder, appended message by message so nothing is lost if the app closes mid-turn.

If you know the structure of the LLM context window, you will appreciate the UI design of crabot.
<p align="center">
<img src="doc/images/Context%20Window%20Components.webp" alt="Context Window Components" width="600">
</p>

## Built-in Tools

| Tool           | Params                                                                                             | Description                                                                                                                                                                                           |
| -------------- | -------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `read`         | `path`, `offset`, `limit`                                                                          | Read any file in your workspace, with smart truncation for large files; image files are sent to the model as pictures instead of bytes, downscaled and re-encoded to the image limits                 |
| `write`        | `path`, `content`                                                                                  | Create or overwrite files, creating missing parent directories automatically                                                                                                                          |
| `edit`         | `path`, `edits` [{`old_text`, `new_text`}]                                                         | Make precise text replacements in existing files, with conflict detection for overlapping edits                                                                                                       |
| `find`         | `pattern`, `path`                                                                                  | Locate files by name pattern, skipping ignored files (`.gitignore`)                                                                                                                                   |
| `search`       | `pattern`, `path`                                                                                  | Search file contents with regular expressions, skipping ignored files (`.gitignore`)                                                                                                                  |
| `bash`         | `command`, `timeout`                                                                               | Run shell commands in your workspace via an in-process interpreter (host-bash fallback), with a timeout and instant cancellation; a run that repeats one identical line or multi-line stderr block three times in a row is aborted (stdout is never guarded); every abort kills the whole tree; detach requests (`&`, `nohup`) are refused — use the `process` tool |
| `process`      | `action`, `command`, `pid`, `cwd`, `env`, `timeout`, `input`, `lines`, `follow`, `signal`, `title` | Manage long-running processes across tool calls — start, list, status, logs, input, wait, wait_window, stop, restart by OS `pid`                                                                      |
| `ask`          | `question`, `options`                                                                              | Pause and ask you a question when it needs your input or approval                                                                                                                                     |
| `todo`         | `items` [{`text`, `depth`, `status`}]                                                              | Track its task list, shown live in the right pane                                                                                                                                                     |
| `task`         | `title`, `prompt`, `mode`, `difficulty`                                                            | Delegate a subtask to a separate session and continue once the final report comes back                                                                                                                |
| `renew`        | `prompt`                                                                                           | Hand off to a fresh session seeded with a summary when the context window is nearly full                                                                                                              |
| `fetch`        | `url`, `format`                                                                                    | Download web pages and convert them to clean Markdown                                                                                                                                                 |
| `screenshot`   | `monitor`, `window`                                                                                | Capture a monitor or window as a picture attached to the conversation; omit both targets to list monitors and windows                                                                                 |
| `send_input`   | `actions` [{`type`, ...}], `window_id`                                                             | Drive the desktop with mouse and keyboard actions (click, drag, scroll, type text, press key chords, wait) in one call; pass `window_id` (from `screenshot` or `process` `wait_window`) whenever the input targets another application — it is activated first, so clicks, keys, and typed text reach that window instead of whichever one has focus. Coordinates are absolute physical screen pixels across every monitor, so screenshot first. The call first frames the pointer's screen and the target window for two seconds. |
| `crate_source` | `crate`                                                                                            | Resolve a crate's locked source directory from `Cargo.lock` without scanning the cache; `name@version` picks an exact or partial version, and missing crates.io sources include a download URL        |

Beyond the built-ins, you can add your own **custom CLI or HTTP API tools** and connect **MCP servers** (Stdio or HTTP) to expose their tools — everything is managed in-app and toggleable per session tab.

The in-process interpreter refuses writes to `.git` and `.agent/sessions` from shell builtins and redirects — including parent-directory deletes and ancestor replacement, alternate VFS spellings such as `/tmp/<workspace>`, and paths through symlinked parents. This is a guard against accidental damage, not a sandbox boundary: bridged host commands, the real `bash -c` fallback, and the file tools run outside that VFS and can still write those directories.

The `screenshot` tool is backed by [XCap](https://crates.io/crates/xcap). On Linux, building Crabot needs `pkg-config libclang-dev libxcb1-dev libxrandr-dev libdbus-1-dev libpipewire-0.3-dev libwayland-dev libegl-dev libgbm-dev`, and the binary needs the PipeWire, XCB, XRandR, and GBM runtime libraries. On macOS, grant Crabot Screen Recording permission.

Before it acts, `send_input` frames the pointer's screen and the target window for two seconds with always-on-top overlays, closes them when the actions start, flashes the taskbar while they run, and brings Crabot back when they end. A native Wayland surface cannot place such windows, so it skips the frame; under XWayland the frame still works.

The `send_input` tool is backed by [enigo](https://crates.io/crates/enigo). Coordinates are physical pixels of the whole virtual desktop, so a window on a scaled second monitor is addressed by its real position and size. On macOS, grant Crabot Accessibility permission; on Linux, a running X11 server or XWayland display is required. Pass `window_id` to activate the target window before any input; on Windows and X11 it is brought to the foreground, while on macOS only the owning application is activated, so a multi-window app may show another window.

Grep-style tool output is normalized before it enters the conversation: a run of lines that share a file path (`path:12:text`, plus `path-12-text` context lines from `-A/-B/-C`) collapses into a `path:` heading followed by the original line numbers and text, so no repetition is paid for twice. What you read in the UI, in the session file, and in the HTML export is exactly what was sent to the model; the live stream stays raw.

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

Crabot's most distinctive feature is the explicit context window: every component — preamble, skills, workspace, rules, date — is visible and independently toggleable; with every section off, a one-line default prompt is sent instead of an empty one. Requests are append-only, keeping the request prefix stable across turns so the provider's server-side prompt cache is reused. The center-pane conversation view also lets you follow the model's chain of thought, which is handy for important tasks.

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

| Gesture                  | Action                                                      |
| ------------------------ | ----------------------------------------------------------- |
| Drag across a message    | Select rendered Markdown or plain text (`Ctrl+C` copies it) |
| Drag files onto the app  | Attach them to the next prompt                              |
| `Ctrl+Click` a link      | Open the link in your default browser                       |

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

Extract and place the binary in your `PATH`.

### From crates.io

```sh
cargo install crabot --locked
```

### From latest source

```sh
cargo install --git https://github.com/J-F-Liu/crabot
```

`python`/`python3` use the host interpreter. To bundle CPython 3.14 (Wasm,
~45 MB larger binary) for hosts without one:

```sh
cargo install --git https://github.com/J-F-Liu/crabot --features python
```
