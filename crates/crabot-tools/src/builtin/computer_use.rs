//! Background accessibility operations: read and act on another application's
//! window through its accessibility tree; only the explicit `focus` action
//! changes keyboard focus.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use computer_use::{Computer, NativeBackend, ScrollDirection, SelectionMode, TextSelection};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use crate::a11y::{self, Node, NodeAction, Snapshot, TargetWindow, normalized};
use crate::{
    ActionSpec, CANCEL_REASON, MAX_CANDIDATES, Tool, action_failure, actions_schema,
    all_window_facts, cancelled_action, count_actions, format_windows, lock, parse_action_list,
    parse_window_id, remaining_actions, sleep_or_cancel, truncate_chars, truncate_output,
    window_facts_by_id,
};

/// Most actions accepted in one call.
const MAX_ACTIONS: usize = 50;
/// Default and largest `get_tree` node budget.
const DEFAULT_MAX_NODES: usize = 300;
const MAX_TREE_NODES: usize = 2_000;
/// Default and largest `get_tree` depth.
const DEFAULT_MAX_DEPTH: usize = 10;
const MAX_TREE_DEPTH: usize = 50;
/// Default and largest `find` result count.
const DEFAULT_FIND_LIMIT: usize = 20;
const MAX_FIND_LIMIT: usize = 100;
/// Internal traversal bounds used to resolve selectors and search matches.
const RESOLVE_MAX_NODES: usize = 4_000;
const RESOLVE_MAX_DEPTH: usize = 64;
const MAX_RESOLVE_NODES: usize = 20_000;
const MAX_RESOLVE_DEPTH: usize = 128;
/// Longest selector string accepted.
const MAX_SELECTOR_CHARS: usize = 200;
/// Longest value accepted, matching the backend's text limit so a written
/// value reads back whole.
const MAX_VALUE_CHARS: usize = a11y::TEXT_LIMIT;
/// Longest `select` item text accepted.
const MAX_SELECT_CHARS: usize = 1_000;
/// Longest `type_text` text accepted.
const MAX_TYPE_CHARS: usize = 2_000;
/// Longest key chord accepted.
const MAX_KEY_CHARS: usize = 100;
/// Longest accessibility action name accepted.
const MAX_ACTION_CHARS: usize = 200;
/// Largest `scroll` distance, in pages.
const MAX_SCROLL_PAGES: f64 = 50.0;
/// Default and largest `wait_for` timeout.
const DEFAULT_WAIT_MS: u64 = 5_000;
const MAX_WAIT_MS: u64 = 30_000;
/// Initial and largest pause between `wait_for` captures.
const WAIT_POLL_MIN: Duration = Duration::from_millis(100);
const WAIT_POLL_MAX: Duration = Duration::from_millis(1_000);
/// Most windows whose latest tree capture is kept for `show_diff`.
const MAX_REMEMBERED_WINDOWS: usize = 8;
/// State labels `wait_for` can require or reject.
const WAIT_STATES: &[&str] = &[
    "focused",
    "selected",
    "disabled",
    "expanded",
    "collapsed",
    "checked",
    "settable",
    "editable",
    "offscreen",
];
/// Longest selected text shown in a tree footer.
const SELECTED_TEXT_CHARS: usize = 200;
/// Base and per-action budgets for one accessibility batch.
const BATCH_TIMEOUT: Duration = Duration::from_secs(30);
const ACTION_TIMEOUT: Duration = Duration::from_secs(5);
/// Longest detail appended to a worker timeout error for accessibility work.
const ACCESSIBILITY_HINT: &str =
    "; the target application's accessibility interface may be unresponsive";
/// Display truncation in tree and info output.
const NAME_CHARS: usize = 100;
const TREE_VALUE_CHARS: usize = 80;
const INFO_VALUE_CHARS: usize = 500;
const HELPER_CHARS: usize = 200;

/// Actions that invoke an element's default accessibility action, in order.
const CLICK_ACTIONS: &[&str] = &["invoke", "dodefaultaction", "press"];
const TOGGLE_ACTIONS: &[&str] = &["toggle"];
const SELECT_ACTIONS: &[&str] = &["select"];
const EXPAND_ACTIONS: &[&str] = &["expand"];
const COLLAPSE_ACTIONS: &[&str] = &["collapse"];
const SCROLL_ACTIONS: &[&str] = &["scrollintoview", "scrolltovisible"];
/// Roles that may expose a press-like action instead of a Toggle pattern.
const TOGGLE_ROLES: &[&str] = &[
    "checkbox",
    "checkboxmenuitem",
    "radiobutton",
    "radiomenuitem",
    "switch",
    "togglebutton",
];

/// Top-level `computer_use` arguments.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    window_id: Option<Value>,
    actions: Option<Value>,
}

const ACTIONS: &[ActionSpec] = &[
    ActionSpec {
        kind: "list_windows",
        description: "List the top-level windows with the ids used by `screenshot` and `send_input`. Needs no `window_id` and never focuses a window.",
        required: &[],
        optional: &[],
    },
    ActionSpec {
        kind: "get_tree",
        description: "Read the window's accessibility tree: control type, name, automation_id, value, states, and supported actions. `show_diff` reports additions, removals, modifications, and focus or selected-text changes since the previous observed capture (`get_tree`, `find`, or `wait_for`) of this window instead of the full tree.",
        required: &[],
        optional: &["max_depth", "max_nodes", "show_diff"],
    },
    ActionSpec {
        kind: "find",
        description: "List elements matching `selector` (0-based result numbers; each line carries a ready-to-use `target={...}` selector, plus `screen_bounds` and `screen_center` in the screen units shared with `screenshot`/`send_input`). `max_nodes`/`max_depth` raise the capture bounds; the following element action in the same batch reuses that capture.",
        required: &["selector"],
        optional: &["limit", "max_depth", "max_nodes"],
    },
    ActionSpec {
        kind: "wait_for",
        description: "Wait up to `timeout_ms` for `target` to satisfy the conditions, re-reading with exponential backoff (100 ms up to 1 s); the capture that found it is reused by the next action in the batch. Without conditions, waits until target matches an element. `absent` waits until no element matches; `enabled` waits until the matched element is enabled (true) or disabled (false); `state` waits until it has that state (prefix `!` to wait until it lacks the state). All conditions must hold.",
        required: &["target"],
        optional: &[
            "timeout_ms",
            "absent",
            "enabled",
            "state",
            "max_depth",
            "max_nodes",
        ],
    },
    ActionSpec {
        kind: "get_info",
        description: "Show the useful properties, raw accessibility action names with labels, and `screen_bounds`/`screen_center` coordinates of the element matching `target`.",
        required: &["target"],
        optional: &[],
    },
    ActionSpec {
        kind: "perform_action",
        description: "Perform one of the element's raw accessibility actions (names and labels are listed by `get_info`). `argument` is accepted for compatibility; the accessibility backend cannot pass action arguments, so omit it or pass null.",
        required: &["target", "action"],
        optional: &["argument"],
    },
    ActionSpec {
        kind: "focus",
        description: "Set keyboard focus to the element without moving the pointer or activating the window.",
        required: &["target"],
        optional: &[],
    },
    ActionSpec {
        kind: "get_value",
        description: "Read the element's value (text, number, or toggle state).",
        required: &["target"],
        optional: &[],
    },
    ActionSpec {
        kind: "set_value",
        description: "Write the element's value through its Value or RangeValue pattern; never types keys.",
        required: &["target", "value"],
        optional: &[],
    },
    ActionSpec {
        kind: "click",
        description: "Invoke the element's default accessibility action (InvokePattern, LegacyIAccessible default action, or AXPress on macOS); never simulates a mouse click.",
        required: &["target"],
        optional: &[],
    },
    ActionSpec {
        kind: "select",
        description: "Select the item named `value` (by name or value) inside `target`'s subtree through its Select action.",
        required: &["target", "value"],
        optional: &[],
    },
    ActionSpec {
        kind: "toggle",
        description: "Toggle a checkbox or other toggle control.",
        required: &["target"],
        optional: &[],
    },
    ActionSpec {
        kind: "expand",
        description: "Expand a collapsed element (combo box, menu, tree item, disclosure).",
        required: &["target"],
        optional: &[],
    },
    ActionSpec {
        kind: "collapse",
        description: "Collapse an expanded element.",
        required: &["target"],
        optional: &[],
    },
    ActionSpec {
        kind: "scroll_into_view",
        description: "Scroll the element into view through its scroll-item action; never scrolls the wheel.",
        required: &["target"],
        optional: &[],
    },
    ActionSpec {
        kind: "scroll",
        description: "Scroll inside `target` by `pages` (fractions allowed) toward `direction` through the element's scroll-by-page action, else by posting wheel events at its center; moves no pointer.",
        required: &["target", "direction", "pages"],
        optional: &[],
    },
    ActionSpec {
        kind: "select_text",
        description: "Find literal `text` in `target`'s value and select it, or place the caret before or after it; add `prefix`/`suffix` to disambiguate repeats.",
        required: &["target", "text"],
        optional: &["prefix", "suffix", "mode"],
    },
    ActionSpec {
        kind: "type_text",
        description: "Type literal text into the application's focused element through accessibility insertion or background keystrokes; focuses no window and moves no pointer.",
        required: &["text"],
        optional: &[],
    },
    ActionSpec {
        kind: "press_key",
        description: "Press one key chord in the application, e.g. \"Return\", \"Tab\", \"super+c\", or \"ctrl+shift+t\" (xdotool syntax; `super` is Command on macOS).",
        required: &["key"],
        optional: &[],
    },
];

/// Element locator shared by `target` and `selector`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Selector {
    name: Option<String>,
    automation_id: Option<String>,
    control_type: Option<String>,
    class_name: Option<String>,
    index: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Action {
    ListWindows,
    GetTree {
        max_depth: Option<usize>,
        max_nodes: Option<usize>,
        show_diff: Option<bool>,
    },
    Find {
        selector: Selector,
        limit: Option<usize>,
        max_depth: Option<usize>,
        max_nodes: Option<usize>,
    },
    GetInfo {
        target: Selector,
    },
    GetValue {
        target: Selector,
    },
    SetValue {
        target: Selector,
        value: String,
    },
    Click {
        target: Selector,
    },
    Select {
        target: Selector,
        value: String,
    },
    Toggle {
        target: Selector,
    },
    Expand {
        target: Selector,
    },
    Collapse {
        target: Selector,
    },
    ScrollIntoView {
        target: Selector,
    },
    WaitFor {
        target: Selector,
        timeout_ms: Option<u64>,
        absent: Option<bool>,
        enabled: Option<bool>,
        state: Option<String>,
        max_depth: Option<usize>,
        max_nodes: Option<usize>,
    },
    #[serde(rename = "perform_action")]
    Perform {
        target: Selector,
        action: String,
        argument: Option<Value>,
    },
    Focus {
        target: Selector,
    },
    Scroll {
        target: Selector,
        direction: ScrollDir,
        pages: f64,
    },
    SelectText {
        target: Selector,
        text: String,
        prefix: Option<String>,
        suffix: Option<String>,
        mode: Option<TextMode>,
    },
    TypeText {
        text: String,
    },
    PressKey {
        key: String,
    },
}

/// Direction of a `scroll` action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ScrollDir {
    Up,
    Down,
    Left,
    Right,
}

impl ScrollDir {
    fn direction(self) -> ScrollDirection {
        match self {
            Self::Up => ScrollDirection::Up,
            Self::Down => ScrollDirection::Down,
            Self::Left => ScrollDirection::Left,
            Self::Right => ScrollDirection::Right,
        }
    }
}

/// What a `select_text` match leaves selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum TextMode {
    #[default]
    Text,
    CursorBefore,
    CursorAfter,
}

impl TextMode {
    fn selection(self) -> SelectionMode {
        match self {
            Self::Text => SelectionMode::Text,
            Self::CursorBefore => SelectionMode::CursorBefore,
            Self::CursorAfter => SelectionMode::CursorAfter,
        }
    }

    fn describe(self, text: &str) -> String {
        match self {
            Self::Text => format!("selected {}", quote(text, 60)),
            Self::CursorBefore => format!("placed the cursor before {}", quote(text, 60)),
            Self::CursorAfter => format!("placed the cursor after {}", quote(text, 60)),
        }
    }
}

impl Action {
    fn kind(&self) -> &'static str {
        match self {
            Self::ListWindows => "list_windows",
            Self::GetTree { .. } => "get_tree",
            Self::Find { .. } => "find",
            Self::GetInfo { .. } => "get_info",
            Self::GetValue { .. } => "get_value",
            Self::SetValue { .. } => "set_value",
            Self::Perform { .. } => "perform_action",
            Self::Focus { .. } => "focus",
            Self::Click { .. } => "click",
            Self::Select { .. } => "select",
            Self::Toggle { .. } => "toggle",
            Self::Expand { .. } => "expand",
            Self::Collapse { .. } => "collapse",
            Self::ScrollIntoView { .. } => "scroll_into_view",
            Self::WaitFor { .. } => "wait_for",
            Self::Scroll { .. } => "scroll",
            Self::SelectText { .. } => "select_text",
            Self::TypeText { .. } => "type_text",
            Self::PressKey { .. } => "press_key",
        }
    }

    /// Whether the action can change the window state or tree.
    fn is_mutating(&self) -> bool {
        matches!(
            self,
            Self::SetValue { .. }
                | Self::Click { .. }
                | Self::Select { .. }
                | Self::Toggle { .. }
                | Self::Expand { .. }
                | Self::Collapse { .. }
                | Self::ScrollIntoView { .. }
                | Self::Scroll { .. }
                | Self::SelectText { .. }
                | Self::TypeText { .. }
                | Self::PressKey { .. }
                | Self::Perform { .. }
                | Self::Focus { .. }
        )
    }
}

pub struct ComputerUseTool;

/// Worker-reported progress retained when the outer wait stops early.
#[derive(Default)]
struct BatchProgress {
    started: AtomicUsize,
    completed: AtomicUsize,
}

impl BatchProgress {
    fn start(&self, index: usize) {
        self.started.store(index + 1, Ordering::Relaxed);
    }

    fn complete(&self, index: usize) {
        self.completed.store(index + 1, Ordering::Relaxed);
    }

    fn attach_to_error(&self, error: String) -> String {
        // Normal per-action failures already include an accurate completion count.
        if error.ends_with("remaining actions were not executed.") {
            return error;
        }
        let started = self.started.load(Ordering::Relaxed);
        let completed = self.completed.load(Ordering::Relaxed);
        let detail = if started == 0 {
            "no actions had started".to_string()
        } else {
            format!(
                "{} completed; action {started} was the last to start; an in-flight action may \
                 have completed before the batch stopped",
                count_actions(completed)
            )
        };
        format!("{error}\nWorker progress: {detail}.")
    }
}

impl Tool for ComputerUseTool {
    fn name(&self) -> &str {
        "computer_use"
    }

    fn description(&self) -> &str {
        "Read and operate another application's window through its accessibility tree in the background without moving the pointer, activating a window, or using the system keyboard and mouse; only the explicit `focus` action changes keyboard focus (a few classic Win32 controls can still raise their window when the system accessibility bridge invokes them, and background input only reaches the application itself). Run ordered actions in one call; each element action locates its target with a selector {name, automation_id, control_type, index} resolved against the current window tree, and `find` prints a ready-to-use `target={...}` selector per match. `get_info` lists raw accessibility actions with labels plus screen bounds/center; `find` also reports screen bounds/center. `click` invokes the element's default accessibility action (UIA InvokePattern, else the LegacyIAccessible default action, or AXPress on macOS), never a mouse click; use toggle, select, expand, collapse, scroll_into_view, scroll, select_text, set_value, perform_action (a raw action from get_info), and focus for the other patterns; toggle, set_value, expand, collapse, and focus re-read the window and report whether the change took effect. `get_tree` with `show_diff` reports added, removed, and modified elements plus focus/selection changes since the previous observed capture (`get_tree`, `find`, or `wait_for`); `wait_for` supports `absent`, `enabled`, and `state` conditions. `type_text` and `press_key` send background keystrokes to the application's focused element. Pass window_id from `screenshot` or `process` `wait_window` for every action except list_windows."
    }

    fn schema(&self) -> Value {
        build_schema()
    }

    fn execute_inner(
        &self,
        args: &Value,
        _workspace: &Path,
        cancel: &CancellationToken,
    ) -> Result<String, String> {
        let Prepared { window_id, actions } = prepare(args)?;
        // `prepare` leaves the id empty only for a batch of `list_windows`.
        let output = match window_id {
            None => run_list_only(&actions, cancel)?,
            Some(window_id) => {
                let facts = window_facts_by_id(window_id, cancel)?;
                let target = TargetWindow::from_facts(&facts)?;
                let batch_cancel = cancel.child_token();
                let worker_cancel = batch_cancel.clone();
                let timeout = batch_timeout(&actions);
                let progress = Arc::new(BatchProgress::default());
                let worker_progress = Arc::clone(&progress);
                let result = a11y::run(
                    &batch_cancel,
                    timeout,
                    ACCESSIBILITY_HINT,
                    move |computer| {
                        run_actions(
                            computer,
                            &target,
                            &actions,
                            &worker_cancel,
                            &worker_progress,
                        )
                    },
                );
                // A timed-out or cancelled batch stops before its next action.
                batch_cancel.cancel();
                result.map_err(|error| progress.attach_to_error(error))?
            }
        };
        Ok(truncate_output(output))
    }
}

/// Total time one accessibility batch may take, scaled by its actions and waits.
fn batch_timeout(actions: &[Action]) -> Duration {
    let waits: u64 = actions
        .iter()
        .filter_map(|action| match action {
            Action::WaitFor { timeout_ms, .. } => Some(timeout_ms.unwrap_or(DEFAULT_WAIT_MS)),
            _ => None,
        })
        .sum();
    let count = u32::try_from(actions.len()).unwrap_or(u32::MAX);
    BATCH_TIMEOUT + ACTION_TIMEOUT.saturating_mul(count) + Duration::from_millis(waits)
}

/// Run a batch whose actions are all `list_windows` without creating the backend.
fn run_list_only(actions: &[Action], cancel: &CancellationToken) -> Result<String, String> {
    let mut lines = Vec::new();
    for (index, action) in actions.iter().enumerate() {
        check_cancel(index, action, cancel)?;
        match list_windows_text(cancel) {
            Ok(text) => lines.push(format!("[{}] {text}", index + 1)),
            Err(error) => return Err(action_report(index, action, &error, cancel)),
        }
    }
    Ok(lines.join("\n"))
}

/// Run actions in order against one window, stopping at the first failure.
fn run_actions(
    computer: &mut Computer<NativeBackend>,
    target: &TargetWindow,
    actions: &[Action],
    cancel: &CancellationToken,
    progress: &BatchProgress,
) -> Result<String, String> {
    let mut lines = Vec::new();
    let mut cached: Option<Snapshot> = None;
    for (index, action) in actions.iter().enumerate() {
        check_cancel(index, action, cancel)?;
        progress.start(index);
        match step_action(computer, target, action, cancel, &mut cached) {
            Ok(text) => {
                progress.complete(index);
                lines.push(format!("[{}] {text}", index + 1));
            }
            Err(error) => return Err(action_report(index, action, &error, cancel)),
        }
    }
    Ok(lines.join("\n"))
}

/// Failure or cancel report for the action at `index` that stopped a batch.
fn action_report(index: usize, action: &Action, error: &str, cancel: &CancellationToken) -> String {
    let header = if cancel.is_cancelled() {
        cancelled_action(index, action.kind(), error)
    } else {
        action_failure(index, action.kind(), error)
    };
    format!("{header}\n{}", remaining_actions(index))
}

/// Stop the batch when the user cancelled, reporting where.
fn check_cancel(index: usize, action: &Action, cancel: &CancellationToken) -> Result<(), String> {
    if cancel.is_cancelled() {
        return Err(action_report(index, action, CANCEL_REASON, cancel));
    }
    Ok(())
}

/// One remembered tree capture reduced to what a later `show_diff` compares against.
struct RememberedSnapshot {
    window_id: u32,
    title: String,
    baseline: Arc<BaselineSnapshot>,
}

static LAST_SNAPSHOTS: Mutex<Vec<RememberedSnapshot>> = Mutex::new(Vec::new());

/// A remembered capture without the bulky per-element text: each element keeps
/// only its identity, rendered line, and a fingerprint of the compared fields.
struct BaselineSnapshot {
    bounds: a11y::CaptureBounds,
    truncated: bool,
    focused: Option<String>,
    selected_text: Option<String>,
    elements: Vec<BaselineElement>,
}

impl BaselineSnapshot {
    fn from_snapshot(snapshot: &Snapshot) -> Self {
        Self {
            bounds: snapshot.bounds,
            truncated: snapshot.truncated,
            focused: focused_desc(snapshot),
            selected_text: snapshot.selected_text.clone(),
            elements: snapshot
                .elements
                .iter()
                .map(BaselineElement::from)
                .collect(),
        }
    }
}

/// One element of a remembered capture.
struct BaselineElement {
    key: DiffKey,
    /// The rendered `node_line`, already clipped, shown as the previous state.
    line: String,
    signature: ElementSignature,
}

impl From<&Node> for BaselineElement {
    fn from(node: &Node) -> Self {
        Self {
            key: diff_key(node),
            line: node_line(node),
            signature: ElementSignature::from(node),
        }
    }
}

/// Fingerprint of the properties a diff compares but never renders.
struct ElementSignature {
    role: String,
    actions: Vec<(String, String)>,
    description: Option<u64>,
    help: Option<u64>,
    url: Option<u64>,
}

impl From<&Node> for ElementSignature {
    fn from(node: &Node) -> Self {
        Self {
            role: node.role.clone(),
            actions: node
                .actions
                .iter()
                .map(|action| (action.name.clone(), action.label.clone()))
                .collect(),
            description: text_hash(node.description.as_deref()),
            help: text_hash(node.help.as_deref()),
            url: text_hash(node.url.as_deref()),
        }
    }
}

/// Hash of an optional long text property, so the baseline does not retain it.
fn text_hash(value: Option<&str>) -> Option<u64> {
    let text = value?;
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    Some(hasher.finish())
}

/// Keep the latest observed tree of a window for a later `show_diff`.
fn remember_snapshot(target: &TargetWindow, snapshot: &Snapshot) {
    let stored = Arc::new(BaselineSnapshot::from_snapshot(snapshot));
    let mut guard = lock(&LAST_SNAPSHOTS);
    guard.retain(|entry| entry.window_id != target.xcap_id());
    guard.push(RememberedSnapshot {
        window_id: target.xcap_id(),
        title: target.title().to_string(),
        baseline: stored,
    });
    if guard.len() > MAX_REMEMBERED_WINDOWS {
        guard.remove(0);
    }
}

/// What a `show_diff` call compares against.
enum Baseline {
    /// No earlier observation of this window is remembered.
    None,
    /// The previous observed tree under the same window id; `retitled` records a
    /// title change (the window was retitled, or its id was reused).
    Capture {
        baseline: Arc<BaselineSnapshot>,
        retitled: Option<(String, String)>,
    },
}

/// The previous observed tree of a window, noting a title change.
fn stored_snapshot(target: &TargetWindow) -> Baseline {
    let guard = lock(&LAST_SNAPSHOTS);
    let Some(entry) = guard
        .iter()
        .rev()
        .find(|entry| entry.window_id == target.xcap_id())
    else {
        return Baseline::None;
    };
    let current = target.title();
    Baseline::Capture {
        baseline: Arc::clone(&entry.baseline),
        retitled: (entry.title != current).then(|| (entry.title.clone(), current.to_string())),
    }
}

/// Run one action, reusing the latest capture while the tree is unchanged.
fn step_action(
    computer: &mut Computer<NativeBackend>,
    target: &TargetWindow,
    action: &Action,
    cancel: &CancellationToken,
    cached: &mut Option<Snapshot>,
) -> Result<String, String> {
    match action {
        Action::ListWindows => list_windows_text(cancel),
        Action::GetTree {
            max_depth,
            max_nodes,
            show_diff,
        } => {
            *cached = None;
            let snapshot = target.capture(
                computer,
                max_nodes.unwrap_or(DEFAULT_MAX_NODES),
                max_depth.unwrap_or(DEFAULT_MAX_DEPTH),
            )?;
            if cancel.is_cancelled() {
                return Err(CANCEL_REASON.into());
            }
            let baseline = show_diff.unwrap_or(false).then(|| stored_snapshot(target));
            remember_snapshot(target, &snapshot);
            Ok(match baseline {
                Some(baseline) => render_diff(&baseline, &snapshot),
                None => render_tree(&snapshot),
            })
        }
        Action::Find {
            selector,
            limit,
            max_depth,
            max_nodes,
        } => {
            *cached = None;
            let snapshot = target.capture(
                computer,
                max_nodes.unwrap_or(RESOLVE_MAX_NODES),
                max_depth.unwrap_or(RESOLVE_MAX_DEPTH),
            )?;
            if cancel.is_cancelled() {
                return Err(CANCEL_REASON.into());
            }
            remember_snapshot(target, &snapshot);
            let matches = matching(&snapshot.elements, selector);
            let output = render_matches(
                &snapshot,
                &matches,
                limit.unwrap_or(DEFAULT_FIND_LIMIT),
                selector,
            );
            *cached = Some(snapshot);
            Ok(output)
        }
        Action::WaitFor {
            target: selector,
            timeout_ms,
            absent,
            enabled,
            state,
            max_depth,
            max_nodes,
        } => {
            *cached = None;
            let spec = WaitSpec {
                selector,
                condition: WaitCondition::from_options(*absent, *enabled, state.as_deref())?,
                timeout: Duration::from_millis(timeout_ms.unwrap_or(DEFAULT_WAIT_MS)),
                max_nodes: max_nodes.unwrap_or(RESOLVE_MAX_NODES),
                max_depth: max_depth.unwrap_or(RESOLVE_MAX_DEPTH),
            };
            wait_for(computer, target, &spec, cancel, cached)
        }
        // Keystroke actions address the app's focused element and read no snapshot,
        // so they skip the capture and drop any cached tree.
        Action::TypeText { text } => {
            *cached = None;
            computer
                .type_text(target.app(), text)
                .map_err(a11y::describe)?;
            Ok(format!(
                "type_text: typed {} chars into the focused element.",
                text.chars().count()
            ))
        }
        Action::PressKey { key } => {
            *cached = None;
            computer
                .press_key(target.app(), key)
                .map_err(a11y::describe)?;
            Ok(format!("press_key: pressed {}.", quote(key, 40)))
        }
        action => {
            let snapshot = match cached.take() {
                Some(snapshot) => snapshot,
                None => target.capture(computer, RESOLVE_MAX_NODES, RESOLVE_MAX_DEPTH)?,
            };
            if cancel.is_cancelled() {
                return Err(CANCEL_REASON.into());
            }
            let base = apply_action(computer, target, &snapshot, action)?;
            if !action.is_mutating() {
                *cached = Some(snapshot);
                return Ok(base);
            }
            if action_target(action).is_none() || cancel.is_cancelled() {
                return Ok(base);
            }
            // State-changing actions re-read the window to report whether the change
            // took effect; the fresh capture also serves the next action.
            let bounds = snapshot.bounds;
            match target.capture(computer, bounds.max_nodes, bounds.max_depth) {
                Ok(fresh) => {
                    let line = verification(action, &snapshot, &fresh, base);
                    *cached = Some(fresh);
                    Ok(line)
                }
                Err(error) => Ok(format!(
                    "{base} Not verified: {}.",
                    error.trim_end_matches('.')
                )),
            }
        }
    }
}

/// Conditions one `wait_for` call waits for; all set conditions must hold.
#[derive(Debug, Default)]
struct WaitCondition {
    absent: bool,
    enabled: Option<bool>,
    state: Option<StateCondition>,
}

/// A required element state, present or absent.
#[derive(Debug)]
struct StateCondition {
    label: String,
    present: bool,
}

impl WaitCondition {
    fn from_options(
        absent: Option<bool>,
        enabled: Option<bool>,
        state: Option<&str>,
    ) -> Result<Self, String> {
        Ok(Self {
            absent: absent.unwrap_or(false),
            enabled,
            state: state
                .map(parse_wait_state)
                .transpose()?
                .map(|(label, present)| StateCondition { label, present }),
        })
    }

    fn is_plain_present(&self) -> bool {
        !self.absent && self.enabled.is_none() && self.state.is_none()
    }

    fn matches(&self, node: &Node) -> bool {
        if let Some(enabled) = self.enabled {
            let is_enabled = !node.has_state("disabled");
            if is_enabled != enabled {
                return false;
            }
        }
        if let Some(state) = &self.state
            && node.has_state(&state.label) != state.present
        {
            return false;
        }
        true
    }

    fn describe(&self) -> String {
        let mut parts = Vec::new();
        if let Some(enabled) = self.enabled {
            parts.push(if enabled { "enabled" } else { "disabled" }.to_string());
        }
        if let Some(state) = &self.state {
            parts.push(if state.present {
                format!("in state {}", state.label)
            } else {
                format!("out of state {}", state.label)
            });
        }
        parts.join(" and ")
    }
}

/// Parse a `wait_for` state condition: `label` or `!label`.
fn parse_wait_state(value: &str) -> Result<(String, bool), String> {
    let trimmed = value.trim();
    let (present, name) = match trimmed.strip_prefix('!') {
        Some(rest) => (false, rest.trim()),
        None => (true, trimmed),
    };
    let label = name.to_lowercase();
    if label.is_empty() {
        return Err("state must not be empty".into());
    }
    if !WAIT_STATES.contains(&label.as_str()) {
        return Err(format!(
            "unknown state {name:?}; expected one of: {}",
            WAIT_STATES.join(", ")
        ));
    }
    Ok((label, present))
}

/// What satisfied a `wait_for` poll.
enum WaitHit {
    Absent,
    Matched { index: usize, total: usize },
}

/// Check one capture against the selector and conditions.
fn wait_satisfied(
    snapshot: &Snapshot,
    selector: &Selector,
    condition: &WaitCondition,
) -> Option<WaitHit> {
    let matches = matching(&snapshot.elements, selector);
    if condition.absent {
        let absent = match selector.index {
            Some(index) => matches.len() <= index,
            None => matches.is_empty(),
        };
        return absent.then_some(WaitHit::Absent);
    }
    let total = matches.len();
    let candidates = match selector.index {
        Some(index) => matches.get(index).copied().into_iter().collect(),
        None => matches,
    };
    candidates
        .into_iter()
        .find(|&index| condition.matches(&snapshot.elements[index]))
        .map(|index| WaitHit::Matched { index, total })
}

/// One `wait_for` request: its target selector, conditions, deadline, and capture bounds.
struct WaitSpec<'a> {
    selector: &'a Selector,
    condition: WaitCondition,
    timeout: Duration,
    max_nodes: usize,
    max_depth: usize,
}

/// Wait for `spec` to be satisfied, caching the capture that did.
fn wait_for(
    computer: &mut Computer<NativeBackend>,
    target: &TargetWindow,
    spec: &WaitSpec<'_>,
    cancel: &CancellationToken,
    cached: &mut Option<Snapshot>,
) -> Result<String, String> {
    let selector = spec.selector;
    let condition = &spec.condition;
    let deadline = Instant::now() + spec.timeout;
    let mut poll = WAIT_POLL_MIN;
    let mut waited = false;
    let mut captured = false;
    let mut truncated = false;
    let mut last_capture_error: Option<String>;
    loop {
        // A transient capture failure (e.g. the window is being re-created) keeps waiting.
        match target.capture(computer, spec.max_nodes, spec.max_depth) {
            Ok(snapshot) => {
                if cancel.is_cancelled() {
                    return Err(CANCEL_REASON.into());
                }
                captured = true;
                last_capture_error = None;
                truncated = snapshot.truncated;
                if let Some(hit) = wait_satisfied(&snapshot, selector, condition) {
                    let output = render_wait_hit(selector, &snapshot, condition, hit, waited);
                    remember_snapshot(target, &snapshot);
                    *cached = Some(snapshot);
                    return Ok(output);
                }
            }
            Err(error) => {
                if cancel.is_cancelled() {
                    return Err(CANCEL_REASON.into());
                }
                last_capture_error = Some(error);
            }
        }
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        sleep_or_cancel(remaining.min(poll), cancel)?;
        waited = true;
        poll = (poll * 2).min(WAIT_POLL_MAX);
    }
    if !captured {
        let error = last_capture_error.unwrap_or_else(|| "the window was not captured".into());
        return Err(format!(
            "wait_for {} timed out after {} ms; the window could not be captured: {}",
            selector.describe(),
            spec.timeout.as_millis(),
            error.trim_end_matches('.')
        ));
    }
    let requirement = if condition.absent {
        format!(
            "an element matching {} was still present",
            selector.describe()
        )
    } else if condition.is_plain_present() {
        format!("no element matched {}", selector.describe())
    } else {
        format!(
            "no element matching {} was {}",
            selector.describe(),
            condition.describe()
        )
    };
    let capture_failure = last_capture_error
        .map(|error| format!("; the last capture failed: {}", error.trim_end_matches('.')))
        .unwrap_or_default();
    Err(format!(
        "{requirement} within {} ms{}{capture_failure}; call `find` or `get_tree` to inspect the window",
        spec.timeout.as_millis(),
        truncated_hint(truncated, "raise `max_nodes`/`max_depth`")
    ))
}

/// Report what satisfied a `wait_for` call.
fn render_wait_hit(
    selector: &Selector,
    snapshot: &Snapshot,
    condition: &WaitCondition,
    hit: WaitHit,
    waited: bool,
) -> String {
    match hit {
        WaitHit::Absent => {
            let at_index = selector
                .index
                .map(|index| format!(" at index {index}"))
                .unwrap_or_default();
            let mut output = format!(
                "wait_for {}: no matching element{at_index} is present.",
                selector.describe()
            );
            output.push_str(&truncated_hint(
                snapshot.truncated,
                "raise `max_nodes`/`max_depth` if the element may be beyond the limit",
            ));
            output
        }
        WaitHit::Matched { index, total } => {
            let line = match_line(&snapshot.elements[index]);
            if condition.is_plain_present() {
                if total == 1 || selector.index.is_some() {
                    let found = if waited { "appeared" } else { "is present" };
                    format!("wait_for {}: {} {found}.", selector.describe(), line)
                } else {
                    format!(
                        "wait_for {}: {total} elements match now; first: {line}; add `index` or narrower fields to pick one.",
                        selector.describe()
                    )
                }
            } else {
                format!(
                    "wait_for {}: {line} is now {}.",
                    selector.describe(),
                    condition.describe()
                )
            }
        }
    }
}

/// Resolve `action`'s target in `snapshot` and perform it.
fn apply_action(
    computer: &mut Computer<NativeBackend>,
    target: &TargetWindow,
    snapshot: &Snapshot,
    action: &Action,
) -> Result<String, String> {
    match action {
        Action::GetInfo { target: selector } => {
            let (_, node) = resolve_target(snapshot, selector)?;
            Ok(render_info(node))
        }
        Action::GetValue { target: selector } => {
            let (_, node) = resolve_target(snapshot, selector)?;
            render_value(node)
        }
        Action::Perform {
            target: selector,
            action: name,
            argument: _,
        } => {
            let (index, node) = resolve_target(snapshot, selector)?;
            let Some(found) = node.action(&[name.as_str()]) else {
                return Err(unsupported(
                    node,
                    &format!("has no accessibility action {name:?}"),
                ));
            };
            computer
                .perform_secondary_action(target.app(), index, &found.name)
                .map_err(a11y::describe)?;
            Ok(format!(
                "perform_action {}: performed {}.",
                node_desc(node),
                describe_action(found)
            ))
        }
        Action::Focus { target: selector } => {
            let (index, node) = resolve_target(snapshot, selector)?;
            a11y::focus(computer, target, snapshot.bounds, index, node)?;
            Ok(format!(
                "focus {}: accessibility focus action dispatched.",
                node_desc(node)
            ))
        }
        Action::SetValue {
            target: selector,
            value,
        } => {
            let (index, node) = resolve_target(snapshot, selector)?;
            computer
                .set_value(target.app(), index, value)
                .map_err(a11y::describe)?;
            Ok(format!("set_value {}: value written.", node_desc(node)))
        }
        Action::Click { target: selector } => {
            let (index, node) = resolve_target(snapshot, selector)?;
            let Some(found) = click_action(node) else {
                return Err(format!(
                    "{}; use toggle, select, expand, or collapse for those patterns",
                    unsupported(node, "has no Invoke or default accessibility action")
                ));
            };
            computer
                .perform_secondary_action(target.app(), index, &found.name)
                .map_err(a11y::describe)?;
            Ok(format!(
                "click {}: invoked {}.",
                node_desc(node),
                found.label
            ))
        }
        Action::Select {
            target: selector,
            value,
        } => {
            let (index, node) = resolve_target(snapshot, selector)?;
            let candidates = selectable_candidates(snapshot, index, node.depth);
            if candidates.is_empty() {
                return Err(unsupported(
                    node,
                    "has no selectable items (no element in its subtree exposes a Select action)",
                ));
            }
            let chosen = pick_candidate(&snapshot.elements, &candidates, value, node)?;
            let item = &snapshot.elements[chosen];
            let found = item
                .action(SELECT_ACTIONS)
                .expect("candidate has a Select action");
            computer
                .perform_secondary_action(target.app(), chosen, &found.name)
                .map_err(a11y::describe)?;
            Ok(format!(
                "select {} → {}: selected.",
                node_desc(node),
                node_desc(item)
            ))
        }
        Action::Toggle { target: selector } => {
            let (index, node) = resolve_target(snapshot, selector)?;
            let Some(found) = toggle_action(node) else {
                return Err(unsupported(node, "cannot be toggled"));
            };
            computer
                .perform_secondary_action(target.app(), index, &found.name)
                .map_err(a11y::describe)?;
            Ok(format!(
                "toggle {}: accessibility action dispatched.",
                node_desc(node)
            ))
        }
        Action::Expand { target: selector } => {
            expand_or_collapse(computer, target, snapshot, selector, true)
        }
        Action::Collapse { target: selector } => {
            expand_or_collapse(computer, target, snapshot, selector, false)
        }
        Action::ScrollIntoView { target: selector } => {
            let (index, node) = resolve_target(snapshot, selector)?;
            let Some(found) = node.action(SCROLL_ACTIONS) else {
                return Err(unsupported(node, "cannot be scrolled into view"));
            };
            computer
                .perform_secondary_action(target.app(), index, &found.name)
                .map_err(a11y::describe)?;
            Ok(format!(
                "scroll_into_view {}: scrolled into view.",
                node_desc(node)
            ))
        }
        Action::Scroll {
            target: selector,
            direction,
            pages,
        } => {
            let (index, node) = resolve_target(snapshot, selector)?;
            let dir = direction.direction();
            computer
                .scroll(target.app(), index, dir, *pages)
                .map_err(a11y::describe)?;
            Ok(format!(
                "scroll {}: scrolled {} {}.",
                node_desc(node),
                dir.as_str(),
                pages_text(*pages)
            ))
        }
        Action::SelectText {
            target: selector,
            text,
            prefix,
            suffix,
            mode,
        } => {
            let (index, node) = resolve_target(snapshot, selector)?;
            let mode = mode.unwrap_or_default();
            let selection = TextSelection {
                text: text.clone(),
                prefix: prefix.clone(),
                suffix: suffix.clone(),
                mode: mode.selection(),
            };
            computer
                .select_text(target.app(), index, &selection)
                .map_err(a11y::describe)?;
            Ok(format!(
                "select_text {}: {}.",
                node_desc(node),
                mode.describe(text)
            ))
        }
        Action::ListWindows
        | Action::GetTree { .. }
        | Action::Find { .. }
        | Action::WaitFor { .. }
        | Action::TypeText { .. }
        | Action::PressKey { .. } => {
            unreachable!("handled by step_action")
        }
    }
}

/// Expand or collapse a resolved element, treating a reached state as a no-op.
fn expand_or_collapse(
    computer: &mut Computer<NativeBackend>,
    target: &TargetWindow,
    snapshot: &Snapshot,
    selector: &Selector,
    expand: bool,
) -> Result<String, String> {
    let (index, node) = resolve_target(snapshot, selector)?;
    let (verb, state, queries) = if expand {
        ("expand", "expanded", EXPAND_ACTIONS)
    } else {
        ("collapse", "collapsed", COLLAPSE_ACTIONS)
    };
    if node.has_state(state) {
        return Ok(format!(
            "{verb} {}: already {state} (no action needed).",
            node_desc(node)
        ));
    }
    let Some(found) = node.action(queries) else {
        return Err(unsupported(node, &format!("does not support {verb}")));
    };
    computer
        .perform_secondary_action(target.app(), index, &found.name)
        .map_err(a11y::describe)?;
    Ok(format!(
        "{verb} {}: accessibility action dispatched.",
        node_desc(node)
    ))
}

/// "1 page" / "0.5 pages".
fn pages_text(pages: f64) -> String {
    if pages.fract() == 0.0 {
        let count = pages as u64;
        if count == 1 {
            "1 page".to_string()
        } else {
            format!("{count} pages")
        }
    } else {
        format!("{pages} pages")
    }
}

/// The selector of a state-changing action whose effect a fresh capture can verify.
fn action_target(action: &Action) -> Option<&Selector> {
    match action {
        Action::SetValue { target, .. }
        | Action::Toggle { target }
        | Action::Expand { target }
        | Action::Collapse { target }
        | Action::Focus { target } => Some(target),
        _ => None,
    }
}

/// Resolve `selector` in a capture for verification, folding failures into a reason.
fn lookup<'a>(snapshot: &'a Snapshot, selector: &Selector) -> Result<&'a Node, String> {
    let matches = matching(&snapshot.elements, selector);
    if matches.is_empty() {
        return Err("the element is no longer present".to_string());
    }
    let pick = match selector.index {
        Some(index) => index,
        None if matches.len() == 1 => 0,
        None => {
            return Err(format!(
                "the selector now matches {} elements",
                matches.len()
            ));
        }
    };
    let index = matches
        .get(pick)
        .ok_or_else(|| format!("only {} element(s) match now", matches.len()))?;
    Ok(&snapshot.elements[*index])
}

/// Amend a state-changing action's report with the state a fresh capture shows.
fn verification(action: &Action, before: &Snapshot, after: &Snapshot, base: String) -> String {
    let Some(selector) = action_target(action) else {
        return base;
    };
    let Ok(pre) = lookup(before, selector) else {
        return base;
    };
    let node = match lookup(after, selector) {
        Ok(node) => node,
        Err(reason) => return format!("{base} Not verified: {reason}."),
    };
    let label = node_desc(pre);
    match action {
        Action::SetValue { value, .. } => match node.value.as_deref() {
            // Captures collapse whitespace and control characters before storing.
            Some(read) if read == a11y::collapse_text(value) => {
                format!("set_value {label}: value set and verified.")
            }
            Some(read) => format!(
                "set_value {label}: value written, but it now reads {} (not verified).",
                quote(read, TREE_VALUE_CHARS)
            ),
            None => format!(
                "set_value {label}: value written; the element exposes no readable value to verify."
            ),
        },
        Action::Toggle { .. } => {
            let was = pre.has_state("checked");
            let now = node.has_state("checked");
            if was == now {
                format!(
                    "toggle {label}: accessibility action dispatched, but it still reads {} (change not observed).",
                    checked_label(now)
                )
            } else {
                format!(
                    "toggle {label}: was {}, now {}.",
                    checked_label(was),
                    checked_label(now)
                )
            }
        }
        Action::Expand { .. } | Action::Collapse { .. } => {
            let (verb, state, opposite) = if matches!(action, Action::Expand { .. }) {
                ("expand", "expanded", "collapsed")
            } else {
                ("collapse", "collapsed", "expanded")
            };
            if pre.has_state(state) {
                // The action found the target state reached and already reported it.
                return base;
            }
            if node.has_state(state) {
                format!("{verb} {label}: {state}.")
            } else if node.has_state(opposite) {
                format!(
                    "{verb} {label}: accessibility action dispatched, but it still reads {opposite} (change not observed)."
                )
            } else {
                format!(
                    "{verb} {label}: accessibility action dispatched; the platform exposes no {state} state to verify."
                )
            }
        }
        Action::Focus { .. } => {
            if node.has_state("focused") {
                format!("focus {label}: now focused.")
            } else {
                format!(
                    "focus {label}: accessibility focus action dispatched, but the element does not report focused."
                )
            }
        }
        _ => base,
    }
}

fn checked_label(checked: bool) -> &'static str {
    if checked { "checked" } else { "unchecked" }
}

/// Enumerate windows through XCap, keeping its ids comparable with `screenshot`.
fn list_windows_text(cancel: &CancellationToken) -> Result<String, String> {
    Ok(format_windows(&all_window_facts(cancel)?, cancel))
}

/// Resolve a selector to one element of `snapshot`.
fn resolve_target<'a>(
    snapshot: &'a Snapshot,
    selector: &Selector,
) -> Result<(usize, &'a Node), String> {
    let matches = matching(&snapshot.elements, selector);
    if matches.is_empty() {
        let mut message = format!("no element matches {}", selector.describe());
        message.push_str(&truncated_hint(
            snapshot.truncated,
            "run `find` with higher `max_nodes`/`max_depth` before this action",
        ));
        message.push_str("; call `find` or `get_tree` to inspect the window");
        return Err(message);
    }
    let pick = match selector.index {
        Some(index) => {
            if index >= matches.len() {
                return Err(format!(
                    "{} matched {} element(s); index {index} is out of range",
                    selector.describe(),
                    matches.len()
                ));
            }
            index
        }
        None if matches.len() == 1 => 0,
        None => {
            return Err(format!(
                "{} matched {} elements; add `index` (0-{}) or more selector fields: {}",
                selector.describe(),
                matches.len(),
                matches.len() - 1,
                describe_limited(
                    matches.iter().map(|&index| &snapshot.elements[index]),
                    matches.len(),
                )
            ));
        }
    };
    let element = matches[pick];
    Ok((element, &snapshot.elements[element]))
}

/// Hint naming the capture limits when a truncated tree may hide the answer.
fn truncated_hint(truncated: bool, detail: &str) -> String {
    if truncated {
        format!(" (the accessibility tree was truncated; {detail})")
    } else {
        String::new()
    }
}

/// Indices of the elements matching every provided selector field, in tree order.
fn matching(elements: &[Node], selector: &Selector) -> Vec<usize> {
    elements
        .iter()
        .enumerate()
        .filter(|(_, node)| selector.matches(node))
        .map(|(index, _)| index)
        .collect()
}

impl Selector {
    fn matches(&self, node: &Node) -> bool {
        if let Some(name) = &self.name {
            let wanted = name.trim().to_lowercase();
            let Some(actual) = &node.name else {
                return false;
            };
            if actual.trim().to_lowercase() != wanted {
                return false;
            }
        }
        if let Some(id) = &self.automation_id
            && node.automation_id.as_deref() != Some(id.trim())
        {
            return false;
        }
        if let Some(kind) = &self.control_type
            && !control_type_matches(node, kind)
        {
            return false;
        }
        true
    }

    /// The locating fields that are set, in display order.
    fn fields(&self) -> impl Iterator<Item = (&'static str, &str)> {
        [
            ("name", self.name.as_deref()),
            ("automation_id", self.automation_id.as_deref()),
            ("control_type", self.control_type.as_deref()),
        ]
        .into_iter()
        .filter_map(|(key, value)| value.map(|value| (key, value)))
    }

    fn describe(&self) -> String {
        let mut parts: Vec<String> = self
            .fields()
            .map(|(key, value)| format!("{key}={value:?}"))
            .collect();
        if let Some(index) = self.index {
            parts.push(format!("index={index}"));
        }
        if parts.is_empty() {
            "{}".to_string()
        } else {
            format!("{{{}}}", parts.join(", "))
        }
    }

    /// A `target` selector that picks one match: the same fields plus `index`.
    fn pick(&self, index: usize) -> Value {
        let mut map: Map<String, Value> = self
            .fields()
            .map(|(key, value)| (key.to_string(), Value::String(value.to_string())))
            .collect();
        map.insert("index".into(), Value::from(index));
        Value::Object(map)
    }
}

/// Normalized control-type keys, bridging UIA and AX naming.
fn control_type_keys(kind: &str) -> Vec<String> {
    let key = normalized(kind);
    let mut keys = vec![key.clone()];
    let family: &[&str] = match key.as_str() {
        "edit" | "textfield" | "textbox" | "textarea" | "textentry" => {
            &["edit", "textfield", "textbox", "textarea"]
        }
        "text" | "statictext" | "label" => &["text", "statictext", "label"],
        "link" | "hyperlink" => &["link", "hyperlink"],
        "combobox" | "popupbutton" => &["combobox", "popupbutton"],
        "checkbox" | "check" => &["checkbox"],
        _ => &[],
    };
    for alias in family {
        if !keys.iter().any(|existing| existing == alias) {
            keys.push((*alias).to_string());
        }
    }
    keys
}

fn control_type_matches(node: &Node, kind: &str) -> bool {
    let wanted = control_type_keys(kind);
    let actual = [normalized(&node.control_type), normalized(&node.role)];
    actual.iter().any(|key| {
        wanted
            .iter()
            .any(|wanted| !wanted.is_empty() && wanted == key)
    })
}

/// The platform default action, with a fallback for older backend metadata.
fn click_action(node: &Node) -> Option<&NodeAction> {
    node.primary_action().or_else(|| node.action(CLICK_ACTIONS))
}

fn has_toggle_role(node: &Node) -> bool {
    TOGGLE_ROLES.contains(&normalized(&node.control_type).as_str())
        || TOGGLE_ROLES.contains(&normalized(&node.role).as_str())
}

fn is_toggle(node: &Node) -> bool {
    has_toggle_role(node) || node.action(TOGGLE_ACTIONS).is_some()
}

/// The action that toggles `node`, including press-only platform toggles.
fn toggle_action(node: &Node) -> Option<&NodeAction> {
    if let Some(action) = node.action(TOGGLE_ACTIONS) {
        return Some(action);
    }
    if has_toggle_role(node) {
        node.action(&["check", "uncheck", "click", "press"])
    } else {
        None
    }
}

/// Tool verbs this element currently supports.
fn verbs(node: &Node) -> Vec<&'static str> {
    [
        (click_action(node).is_some(), "click"),
        (toggle_action(node).is_some(), "toggle"),
        (node.action(SELECT_ACTIONS).is_some(), "select"),
        (node.action(EXPAND_ACTIONS).is_some(), "expand"),
        (node.action(COLLAPSE_ACTIONS).is_some(), "collapse"),
        (node.action(SCROLL_ACTIONS).is_some(), "scroll_into_view"),
        (has_value(node), "value"),
    ]
    .into_iter()
    .filter_map(|(present, verb)| present.then_some(verb))
    .collect()
}

fn readable_value(node: &Node) -> Option<&str> {
    node.value.as_deref().or_else(|| {
        is_toggle(node).then_some(if node.has_state("checked") {
            "checked"
        } else {
            "unchecked"
        })
    })
}

fn has_value(node: &Node) -> bool {
    readable_value(node).is_some() || node.has_state("settable") || node.has_state("editable")
}

/// Raw action labels this element exposes, minus the excluded context menu.
fn available_actions(node: &Node) -> String {
    let labels: Vec<String> = node
        .actions
        .iter()
        .filter(|action| !action.matches("show menu"))
        .map(|action| action.label.clone())
        .collect();
    if labels.is_empty() {
        "(none)".to_string()
    } else {
        labels.join(", ")
    }
}

/// Indices of the subtree rooted at `index`, including the root itself.
fn subtree_end(elements: &[Node], index: usize, depth: usize) -> usize {
    elements[index + 1..]
        .iter()
        .position(|node| node.depth <= depth)
        .map_or(elements.len(), |offset| index + 1 + offset)
}

/// Elements under `index` that expose a Select action.
fn selectable_candidates(snapshot: &Snapshot, index: usize, depth: usize) -> Vec<usize> {
    let end = subtree_end(&snapshot.elements, index, depth);
    (index..end)
        .filter(|&index| snapshot.elements[index].action(SELECT_ACTIONS).is_some())
        .collect()
}

/// Pick the one selectable item matching `value` by name or value.
fn pick_candidate(
    elements: &[Node],
    candidates: &[usize],
    value: &str,
    parent: &Node,
) -> Result<usize, String> {
    let wanted = value.trim().to_lowercase();
    let exact: Vec<usize> = candidates
        .iter()
        .copied()
        .filter(|&index| matches_value(&elements[index], &wanted, true))
        .collect();
    let pool = if exact.is_empty() {
        candidates
            .iter()
            .copied()
            .filter(|&index| matches_value(&elements[index], &wanted, false))
            .collect()
    } else {
        exact
    };
    match pool.as_slice() {
        [only] => Ok(*only),
        [] => Err(format!(
            "no selectable item matches {} in {}; candidates: {}",
            quote(value, 60),
            node_desc(parent),
            candidate_list(elements, candidates)
        )),
        many => Err(format!(
            "{} selectable items match {} in {}; narrow the target: {}",
            many.len(),
            quote(value, 60),
            node_desc(parent),
            candidate_list(elements, many)
        )),
    }
}

fn matches_value(node: &Node, wanted: &str, exact: bool) -> bool {
    let matched = |text: Option<&str>| {
        text.is_some_and(|text| {
            let text = text.trim().to_lowercase();
            if exact {
                text == wanted
            } else {
                text.contains(wanted)
            }
        })
    };
    matched(node.name.as_deref()) || matched(node.value.as_deref())
}

/// Join up to `MAX_CANDIDATES` element descriptions, summarizing the rest.
fn describe_limited<'a>(nodes: impl Iterator<Item = &'a Node>, total: usize) -> String {
    let shown: Vec<String> = nodes.take(MAX_CANDIDATES).map(node_desc).collect();
    let more = total.saturating_sub(shown.len());
    if more > 0 {
        format!("{}; … {more} more", shown.join("; "))
    } else {
        shown.join("; ")
    }
}

fn candidate_list(elements: &[Node], candidates: &[usize]) -> String {
    if candidates.is_empty() {
        return "(none)".to_string();
    }
    describe_limited(
        candidates.iter().map(|&index| &elements[index]),
        candidates.len(),
    )
}

/// Identity of a node across captures: depth, control type, and an ID or name.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct DiffKey {
    depth: usize,
    kind: String,
    id: String,
    name: String,
}

fn diff_key(node: &Node) -> DiffKey {
    let id = node.automation_id.clone().unwrap_or_default();
    let name = if id.is_empty() {
        node.name
            .as_deref()
            .map(|name| name.trim().to_lowercase())
            .unwrap_or_default()
    } else {
        String::new()
    };
    DiffKey {
        depth: node.depth,
        kind: normalized(node.kind()),
        id,
        name,
    }
}

fn same_actions(old: &[(String, String)], new: &[NodeAction]) -> bool {
    old.len() == new.len()
        && old
            .iter()
            .zip(new)
            .all(|((name, label), new)| *name == new.name && *label == new.label)
}

/// Fields that differ between paired nodes beyond the rendered line.
fn changed_fields(old: &ElementSignature, new: &Node) -> Vec<&'static str> {
    let mut changed = Vec::new();
    if old.role != new.role {
        changed.push("role");
    }
    if !same_actions(&old.actions, &new.actions) {
        changed.push("actions");
    }
    for (name, differs) in [
        (
            "description",
            old.description != text_hash(new.description.as_deref()),
        ),
        ("help", old.help != text_hash(new.help.as_deref())),
        ("url", old.url != text_hash(new.url.as_deref())),
    ] {
        if differs {
            changed.push(name);
        }
    }
    changed
}

/// Whether paired nodes differ in any reported property.
fn nodes_modified(old: &BaselineElement, new: &Node) -> bool {
    old.line != node_line(new) || !changed_fields(&old.signature, new).is_empty()
}

fn describe_modification(old: &BaselineElement, new: &Node) -> String {
    let indent = "  ".repeat(new.depth);
    let new_line = node_line(new);
    if old.line != new_line {
        return format!("~ {indent}{new_line} (was: {})", old.line);
    }
    let fields = changed_fields(&old.signature, new);
    let changed = if fields.is_empty() {
        "details".to_string()
    } else {
        fields.join(", ")
    };
    format!("~ {indent}{new_line} (changed: {changed})")
}

fn focused_desc(snapshot: &Snapshot) -> Option<String> {
    snapshot
        .focused
        .and_then(|index| snapshot.elements.get(index))
        .map(node_desc)
}

/// Render what changed since the previous observed capture, or the full tree when none.
fn render_diff(baseline: &Baseline, current: &Snapshot) -> String {
    let (previous, retitled) = match baseline {
        Baseline::None => {
            return format!(
                "diff: no previous capture of this window; showing the full tree.\n{}",
                render_tree(current)
            );
        }
        Baseline::Capture { baseline, retitled } => (baseline.as_ref(), retitled.as_ref()),
    };
    let mut old_by_key: HashMap<DiffKey, VecDeque<usize>> = HashMap::new();
    for (index, element) in previous.elements.iter().enumerate() {
        old_by_key
            .entry(element.key.clone())
            .or_default()
            .push_back(index);
    }
    let mut added: Vec<&Node> = Vec::new();
    let mut modified: Vec<(&BaselineElement, &Node)> = Vec::new();
    for node in &current.elements {
        let key = diff_key(node);
        if let Some(queue) = old_by_key.get_mut(&key)
            && let Some(old_index) = queue.pop_front()
        {
            let old = &previous.elements[old_index];
            if nodes_modified(old, node) {
                modified.push((old, node));
            }
        } else {
            added.push(node);
        }
    }
    let mut removed_indices: Vec<usize> = old_by_key.into_values().flatten().collect();
    removed_indices.sort_unstable();
    let removed: Vec<&BaselineElement> = removed_indices
        .into_iter()
        .map(|index| &previous.elements[index])
        .collect();
    let mut notes = Vec::new();
    if let Some((old, new)) = retitled {
        notes.push(format!(
            "note: window title changed from {old:?} to {new:?} since the previous capture"
        ));
    }
    if previous.bounds != current.bounds {
        notes.push(format!(
            "note: capture bounds changed (max_nodes {} -> {}, max_depth {} -> {}); added/removed \
             counts may reflect the different limits",
            previous.bounds.max_nodes,
            current.bounds.max_nodes,
            previous.bounds.max_depth,
            current.bounds.max_depth
        ));
    }
    if previous.truncated {
        notes.push(
            "note: the previous capture was truncated; some added elements may predate it".into(),
        );
    }
    if current.truncated {
        notes.push(
            "note: this capture is truncated; raise `max_nodes`/`max_depth` for a complete diff"
                .into(),
        );
    }
    let old_focus = previous.focused.clone();
    let new_focus = focused_desc(current);
    let focus_changed = old_focus != new_focus;
    let selection_changed = previous.selected_text != current.selected_text;
    if added.is_empty()
        && removed.is_empty()
        && modified.is_empty()
        && !focus_changed
        && !selection_changed
    {
        notes.push("no changes since the previous capture.".to_string());
        notes.extend(note_lines(&current.notes));
        return notes.join("\n");
    }
    let mut lines = vec![format!(
        "diff vs previous capture: +{} added, -{} removed, ~{} modified",
        added.len(),
        removed.len(),
        modified.len()
    )];
    lines.extend(notes);
    if focus_changed {
        lines.push(format!(
            "focus: {} -> {}",
            old_focus.as_deref().unwrap_or("(none)"),
            new_focus.as_deref().unwrap_or("(none)")
        ));
    }
    if selection_changed {
        lines.push(format!(
            "selected text: {} -> {}",
            optional_quote(previous.selected_text.as_deref(), SELECTED_TEXT_CHARS),
            optional_quote(current.selected_text.as_deref(), SELECTED_TEXT_CHARS)
        ));
    }
    for node in removed {
        lines.push(format!("- {}{}", "  ".repeat(node.key.depth), node.line));
    }
    for node in added {
        lines.push(format!("+ {}{}", "  ".repeat(node.depth), node_line(node)));
    }
    for (old, new) in modified {
        lines.push(describe_modification(old, new));
    }
    lines.extend(note_lines(&current.notes));
    lines.join("\n")
}

/// Render the tree compactly: useful properties and supported tool verbs only.
fn render_tree(snapshot: &Snapshot) -> String {
    let mut lines: Vec<String> = snapshot
        .elements
        .iter()
        .map(|node| format!("{}{}", "  ".repeat(node.depth), node_line(node)))
        .collect();
    let count = snapshot.elements.len();
    let mut footer = format!("({count} node{})", if count == 1 { "" } else { "s" });
    if snapshot.truncated {
        footer.push_str("; truncated by max_nodes or max_depth — raise the limit for more");
    }
    if let Some(focused) = snapshot
        .focused
        .and_then(|index| snapshot.elements.get(index))
    {
        footer.push_str(&format!("; focused element: {}", node_desc(focused)));
    }
    lines.push(footer);
    if let Some(selected) = snapshot.selected_text.as_deref() {
        lines.push(format!(
            "selected text: {}",
            quote(selected, SELECTED_TEXT_CHARS)
        ));
    }
    lines.extend(note_lines(&snapshot.notes));
    lines.join("\n")
}

/// `note: …` lines shown after a tree or diff rendering.
fn note_lines(notes: &[String]) -> impl Iterator<Item = String> + '_ {
    notes.iter().map(|note| format!("note: {note}"))
}

/// Control type, quoted name, and quoted automation_id.
fn node_header(node: &Node, name_limit: usize) -> String {
    let mut line = node.kind().to_string();
    if let Some(name) = &node.name {
        line.push(' ');
        line.push_str(&quote(name, name_limit));
    }
    if let Some(id) = &node.automation_id {
        line.push_str(&format!(" automation_id={}", quote(id, name_limit)));
    }
    line
}

fn node_line(node: &Node) -> String {
    let mut line = node_header(node, NAME_CHARS);
    match readable_value(node) {
        Some(value) if node.name.as_deref() != Some(value) => {
            line.push_str(&format!(" value={}", quote(value, TREE_VALUE_CHARS)));
        }
        Some(_) => {}
        None => {
            if let Some(placeholder) = node.placeholder.as_deref() {
                line.push_str(&format!(
                    " placeholder={}",
                    quote(placeholder, TREE_VALUE_CHARS)
                ));
            }
        }
    }
    if !node.states.is_empty() {
        line.push_str(&format!(" [{}]", node.states.join(", ")));
    }
    let verbs = verbs(node);
    if !verbs.is_empty() {
        line.push_str(&format!(" {{{}}}", verbs.join(", ")));
    }
    line
}

/// Render `find` results with the selector that picks each match.
fn render_matches(
    snapshot: &Snapshot,
    matches: &[usize],
    limit: usize,
    selector: &Selector,
) -> String {
    if matches.is_empty() {
        let mut message = format!("no elements match {}", selector.describe());
        message.push_str(&truncated_hint(
            snapshot.truncated,
            "raise `max_nodes`/`max_depth`",
        ));
        return message;
    }
    let mut lines: Vec<String> = matches
        .iter()
        .take(limit)
        .enumerate()
        .map(|(position, &index)| {
            format!(
                "{position}: {} target={}",
                match_line(&snapshot.elements[index]),
                selector.pick(position)
            )
        })
        .collect();
    if matches.len() > limit {
        lines.push(format!(
            "… {} more matches (raise limit)",
            matches.len() - limit
        ));
    }
    lines.join("\n")
}

fn match_line(node: &Node) -> String {
    let mut line = node_line(node);
    if let Some((bounds, center)) = frame_text(node.frame) {
        line.push_str(&format!(" screen_bounds={bounds} screen_center={center}"));
    }
    line
}

/// Format one raw accessibility action as `name (label)` when the label adds words.
fn describe_action(action: &NodeAction) -> String {
    let clean = |text: &str| {
        let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
        truncate_chars(&collapsed, HELPER_CHARS)
    };
    let name = clean(&action.name);
    let label = clean(&action.label);
    if label.is_empty() || label == name {
        name
    } else {
        format!("{name} ({label})")
    }
}

fn raw_actions_text(node: &Node) -> String {
    if node.actions.is_empty() {
        "(none)".to_string()
    } else {
        node.actions
            .iter()
            .map(describe_action)
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// Render the useful properties of one element as `key: value` lines.
fn render_info(node: &Node) -> String {
    let mut lines = vec![format!("control_type: {}", node.kind())];
    if !node.role.is_empty() && normalized(&node.role) != normalized(&node.control_type) {
        lines.push(format!("role: {}", node.role));
    }
    lines.push(format!(
        "name: {}",
        optional_quote(node.name.as_deref(), HELPER_CHARS)
    ));
    lines.push(format!(
        "automation_id: {}",
        optional_quote(node.automation_id.as_deref(), HELPER_CHARS)
    ));
    lines.push(format!(
        "value: {}",
        optional_quote(readable_value(node), INFO_VALUE_CHARS)
    ));
    if let Some(placeholder) = &node.placeholder {
        lines.push(format!("placeholder: {}", quote(placeholder, HELPER_CHARS)));
    }
    lines.push(format!("states: {}", list_or_none(&node.states)));
    let verbs = verbs(node);
    lines.push(format!("tool_verbs: {}", list_or_none(&verbs)));
    lines.push(format!("actions: {}", raw_actions_text(node)));
    let (bounds, center) =
        frame_text(node.frame).unwrap_or_else(|| ("(none)".to_string(), "(none)".to_string()));
    lines.push(format!("screen_bounds: {bounds}"));
    lines.push(format!("screen_center: {center}"));
    for (label, text) in [("description", &node.description), ("help", &node.help)] {
        if let Some(text) = text {
            lines.push(format!("{label}: {}", quote(text, HELPER_CHARS)));
        }
    }
    if let Some(url) = &node.url {
        lines.push(format!("url: {}", truncate_chars(url, HELPER_CHARS)));
    }
    lines.join("\n")
}

/// Quoted text, or `(none)` when absent.
fn optional_quote(value: Option<&str>, limit: usize) -> String {
    value.map_or_else(|| "(none)".to_string(), |text| quote(text, limit))
}

fn list_or_none(items: &[&str]) -> String {
    if items.is_empty() {
        "(none)".to_string()
    } else {
        items.join(", ")
    }
}

fn render_value(node: &Node) -> Result<String, String> {
    match readable_value(node) {
        Some(value) => Ok(format!("value: {}", quote(value, MAX_VALUE_CHARS))),
        None => Err(match node.placeholder.as_deref() {
            Some(placeholder) => format!(
                "{} has no readable value (placeholder {})",
                node_desc(node),
                quote(placeholder, HELPER_CHARS)
            ),
            None => format!("{} has no readable value", node_desc(node)),
        }),
    }
}

/// Screen bounds and center as `x,y,width,height` and `x,y`.
fn frame_text(frame: Option<(f64, f64, f64, f64)>) -> Option<(String, String)> {
    let (x, y, width, height) = frame?;
    let bounds = format!("{x:.0},{y:.0},{width:.0},{height:.0}");
    let center = format!("{:.0},{:.0}", x + width / 2.0, y + height / 2.0);
    Some((bounds, center))
}

fn node_desc(node: &Node) -> String {
    node_header(node, 60)
}

/// "{element} {problem}; available actions: …" for unsupported operations.
fn unsupported(node: &Node, problem: &str) -> String {
    format!(
        "{} {problem}; available actions: {}",
        node_desc(node),
        available_actions(node)
    )
}

fn quote(text: &str, limit: usize) -> String {
    let escaped = truncate_chars(text, limit)
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    format!("\"{escaped}\"")
}

/// One validated call: the target window (absent for `list_windows` batches) and actions.
#[derive(Debug)]
struct Prepared {
    window_id: Option<u32>,
    actions: Vec<Action>,
}

/// Parse and validate the arguments before any OS or accessibility call.
fn prepare(args: &Value) -> Result<Prepared, String> {
    let args = Args::deserialize(args)
        .map_err(|error| format!("Invalid computer_use arguments: {error}"))?;
    let actions: Vec<Action> = parse_action_list(ACTIONS, args.actions.as_ref())?;
    if actions.is_empty() {
        return Err("`actions` requires at least one action.".into());
    }
    if actions.len() > MAX_ACTIONS {
        return Err(format!(
            "`actions` has {} items; the limit is {MAX_ACTIONS}.",
            actions.len()
        ));
    }
    // A batch of only `list_windows` addresses no window.
    let list_only = actions
        .iter()
        .all(|action| matches!(action, Action::ListWindows));
    let window_id = if list_only {
        None
    } else {
        let id = parse_window_id(args.window_id.as_ref())?.ok_or_else(|| {
            "Provide `window_id` (from `screenshot` or `process` `wait_window`) for actions \
             other than `list_windows`."
                .to_string()
        })?;
        Some(id)
    };
    for (index, action) in actions.iter().enumerate() {
        validate_action(index, action)?;
    }
    Ok(Prepared { window_id, actions })
}

/// Validate one parsed action's semantics, naming the action by its 1-based index.
fn validate_action(index: usize, action: &Action) -> Result<(), String> {
    let at = index + 1;
    match action {
        Action::ListWindows => Ok(()),
        Action::GetTree {
            max_depth,
            max_nodes,
            show_diff: _,
        } => {
            check_range(at, "max_depth", *max_depth, 1, MAX_TREE_DEPTH)?;
            check_range(at, "max_nodes", *max_nodes, 1, MAX_TREE_NODES)
        }
        Action::Find {
            selector,
            limit,
            max_depth,
            max_nodes,
        } => {
            validate_selector(at, "selector", selector, false)?;
            check_range(at, "limit", *limit, 1, MAX_FIND_LIMIT)?;
            check_range(at, "max_depth", *max_depth, 1, MAX_RESOLVE_DEPTH)?;
            check_range(at, "max_nodes", *max_nodes, 1, MAX_RESOLVE_NODES)
        }
        Action::GetInfo { target }
        | Action::GetValue { target }
        | Action::Click { target }
        | Action::Toggle { target }
        | Action::Expand { target }
        | Action::Collapse { target }
        | Action::ScrollIntoView { target }
        | Action::Focus { target } => validate_selector(at, "target", target, true),
        Action::Perform {
            target,
            action: name,
            argument,
        } => {
            validate_selector(at, "target", target, true)?;
            if name.trim().is_empty() {
                return Err(format!("Action {at} `action` must not be empty."));
            }
            check_text_len(at, "action", name, MAX_ACTION_CHARS)?;
            if argument.as_ref().is_some_and(|value| !value.is_null()) {
                return Err(format!(
                    "Action {at} `argument` is not supported by the accessibility backend; omit it or pass null."
                ));
            }
            Ok(())
        }
        Action::SetValue { target, value } => {
            validate_selector(at, "target", target, true)?;
            check_text_len(at, "value", value, MAX_VALUE_CHARS)
        }
        Action::Select { target, value } => {
            validate_selector(at, "target", target, true)?;
            if value.trim().is_empty() {
                return Err(format!("Action {at} `select.value` must not be empty."));
            }
            check_text_len(at, "value", value, MAX_SELECT_CHARS)
        }
        Action::WaitFor {
            target,
            timeout_ms,
            absent,
            enabled,
            state,
            max_depth,
            max_nodes,
        } => {
            validate_selector(at, "target", target, true)?;
            if let Some(ms) = timeout_ms
                && !(1..=MAX_WAIT_MS).contains(ms)
            {
                return Err(format!(
                    "Action {at} `timeout_ms` is {ms}; expected 1-{MAX_WAIT_MS}."
                ));
            }
            if absent.unwrap_or(false) && (enabled.is_some() || state.is_some()) {
                return Err(format!(
                    "Action {at} `absent` cannot be combined with `enabled` or `state`."
                ));
            }
            if let Some(state) = state {
                parse_wait_state(state)
                    .map_err(|error| format!("Action {at} `state`: {error}."))?;
            }
            check_range(at, "max_depth", *max_depth, 1, MAX_RESOLVE_DEPTH)?;
            check_range(at, "max_nodes", *max_nodes, 1, MAX_RESOLVE_NODES)
        }
        Action::Scroll { target, pages, .. } => {
            validate_selector(at, "target", target, true)?;
            if !pages.is_finite() || *pages <= 0.0 || *pages > MAX_SCROLL_PAGES {
                return Err(format!(
                    "Action {at} `pages` is {pages}; expected a number greater than 0 and at most \
                     {MAX_SCROLL_PAGES}."
                ));
            }
            Ok(())
        }
        Action::SelectText {
            target,
            text,
            prefix,
            suffix,
            ..
        } => {
            validate_selector(at, "target", target, true)?;
            if text.is_empty() {
                return Err(format!("Action {at} `text` must not be empty."));
            }
            check_text_len(at, "text", text, MAX_VALUE_CHARS)?;
            for (name, value) in [("prefix", prefix), ("suffix", suffix)] {
                if let Some(value) = value {
                    check_text_len(at, name, value, MAX_VALUE_CHARS)?;
                }
            }
            Ok(())
        }
        Action::TypeText { text } => {
            if text.is_empty() {
                return Err(format!("Action {at} `text` must not be empty."));
            }
            if text.contains('\0') {
                return Err(format!("Action {at} `text` cannot contain NUL characters."));
            }
            check_text_len(at, "text", text, MAX_TYPE_CHARS)
        }
        Action::PressKey { key } => {
            if key.trim().is_empty() {
                return Err(format!("Action {at} `key` must not be empty."));
            }
            check_text_len(at, "key", key, MAX_KEY_CHARS)
        }
    }
}

fn validate_selector(
    at: usize,
    field: &str,
    selector: &Selector,
    allow_index: bool,
) -> Result<(), String> {
    // A blank value counts as absent: strict schemas force the field to be
    // present, and models fill an unsupported string field with "".
    if selector
        .class_name
        .as_deref()
        .is_some_and(|name| !name.trim().is_empty())
    {
        return Err(format!(
            "Action {at} `{field}.class_name` is not supported by the accessibility backend; \
             select by name, automation_id, or control_type."
        ));
    }
    if !allow_index && selector.index.is_some() {
        return Err(format!(
            "Action {at} `{field}.index` is not allowed in `find`; pass the returned index in a \
             target instead."
        ));
    }
    let mut locating = false;
    for (name, text) in selector.fields() {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err(format!(
                "Action {at} `{field}.{name}` must not be empty; omit it instead."
            ));
        }
        let chars = trimmed.chars().count();
        if chars > MAX_SELECTOR_CHARS {
            return Err(format!(
                "Action {at} `{field}.{name}` has {chars} characters; the limit is \
                 {MAX_SELECTOR_CHARS}."
            ));
        }
        locating = true;
    }
    if !locating {
        return Err(format!(
            "Action {at} `{field}` needs at least one of name, automation_id, or control_type."
        ));
    }
    Ok(())
}

fn check_range(
    at: usize,
    field: &str,
    value: Option<usize>,
    min: usize,
    max: usize,
) -> Result<(), String> {
    if let Some(value) = value
        && !(min..=max).contains(&value)
    {
        return Err(format!(
            "Action {at} `{field}` is {value}; expected {min}-{max}."
        ));
    }
    Ok(())
}

fn check_text_len(at: usize, field: &str, value: &str, max: usize) -> Result<(), String> {
    let chars = value.chars().count();
    if chars > max {
        return Err(format!(
            "Action {at} `{field}` has {chars} characters; the limit is {max}."
        ));
    }
    Ok(())
}

fn build_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "window_id": {
                "type": "integer",
                "description": "Target window id from `screenshot` or `process` `wait_window`; accepts a number or numeric string. Required for every action except `list_windows`."
            },
            "actions": actions_schema(
                ACTIONS,
                "Ordered actions against the window; each has `type` and only its own fields, and the batch stops at the first failure.",
                Some(1),
                MAX_ACTIONS,
                field_schema,
            )
        },
        "required": ["actions"],
        "additionalProperties": false
    })
}

fn field_schema(spec: &ActionSpec, field: &str) -> Value {
    let resolving = matches!(spec.kind, "find" | "wait_for");
    let (max_depth, default_depth) = if resolving {
        (MAX_RESOLVE_DEPTH, RESOLVE_MAX_DEPTH)
    } else {
        (MAX_TREE_DEPTH, DEFAULT_MAX_DEPTH)
    };
    let (max_nodes, default_nodes) = if resolving {
        (MAX_RESOLVE_NODES, RESOLVE_MAX_NODES)
    } else {
        (MAX_TREE_NODES, DEFAULT_MAX_NODES)
    };
    match field {
        "max_depth" => json!({
            "type": "integer",
            "minimum": 1,
            "maximum": max_depth,
            "description": format!("Deepest nesting level captured; defaults to {default_depth}.")
        }),
        "max_nodes" => json!({
            "type": "integer",
            "minimum": 1,
            "maximum": max_nodes,
            "description": format!("Most accessibility nodes captured; defaults to {default_nodes}.")
        }),
        "limit" => json!({
            "type": "integer",
            "minimum": 1,
            "maximum": MAX_FIND_LIMIT,
            "description": format!("Most matches listed; defaults to {DEFAULT_FIND_LIMIT}.")
        }),
        "selector" | "target" => selector_schema(),
        "value" => json!({
            "type": "string",
            "description": "Text: the replacement value for `set_value`, or the item text for `select`."
        }),
        "text" => json!({
            "type": "string",
            "description": "Literal text: the text to type for `type_text`, or the text to find for `select_text`."
        }),
        "key" => json!({
            "type": "string",
            "description": "One key chord in xdotool syntax, e.g. \"Return\", \"Tab\", \"super+c\", or \"ctrl+shift+t\" (`super` is Command on macOS, the Windows key on Windows)."
        }),
        "direction" => json!({
            "type": "string",
            "enum": ["up", "down", "left", "right"],
            "description": "Direction to scroll toward."
        }),
        "pages" => json!({
            "type": "number",
            "exclusiveMinimum": 0,
            "maximum": MAX_SCROLL_PAGES,
            "description": format!(
                "Number of pages to scroll, greater than 0 and at most {MAX_SCROLL_PAGES}; fractions are allowed."
            )
        }),
        "timeout_ms" => json!({
            "type": "integer",
            "minimum": 1,
            "maximum": MAX_WAIT_MS,
            "description": format!("Longest wait in milliseconds; defaults to {DEFAULT_WAIT_MS}.")
        }),
        "mode" => json!({
            "type": "string",
            "enum": ["text", "cursor_before", "cursor_after"],
            "default": "text",
            "description": "Select the matched text, or place the caret before or after it. Defaults to \"text\"."
        }),
        "prefix" | "suffix" => json!({
            "type": "string",
            "description": "Literal text that must appear immediately before (prefix) or after (suffix) the match, to disambiguate repeats."
        }),
        "show_diff" => json!({
            "type": "boolean",
            "description": "Report additions, removals, modifications, focus, and selected-text changes since the previous observed capture (`get_tree`, `find`, or `wait_for`) of this window instead of the full tree."
        }),
        "absent" => json!({
            "type": "boolean",
            "description": "Wait until no element matches `target` instead of waiting for a match."
        }),
        "enabled" => json!({
            "type": "boolean",
            "description": "Wait until the matched element is enabled (true) or disabled (false)."
        }),
        "state" => json!({
            "type": "string",
            "description": format!(
                "Wait until the matched element has this state label, or lacks it when prefixed with `!`; valid labels: {}.",
                WAIT_STATES.join(", ")
            )
        }),
        "action" => json!({
            "type": "string",
            "description": "Raw accessibility action name or label listed by `get_info`."
        }),
        "argument" => json!({
            "type": ["object", "array", "string", "number", "boolean", "null"],
            "description": "Optional action argument; the accessibility backend cannot pass action arguments, so omit it or pass null."
        }),
        _ => unreachable!("missing schema for action field `{field}`"),
    }
}

fn selector_schema() -> Value {
    json!({
        "type": "object",
        "description": "Locates an element in the window's accessibility tree; every provided field must match and `index` picks among several matches.",
        "properties": {
            "name": {
                "type": "string",
                "description": "Element display name (UIA Name / AXTitle); trimmed, case-insensitive exact match."
            },
            "automation_id": {
                "type": "string",
                "description": "UIA AutomationId / AXIdentifier; exact match."
            },
            "control_type": {
                "type": "string",
                "description": "Control type such as Button, Edit, ComboBox, CheckBox, ListItem, TabItem, MenuItem, TreeItem, Text, Document, or Window; case-insensitive, spaces and underscores ignored, AX prefix optional."
            },
            "class_name": {
                "type": "string",
                "description": "Not supported by the accessibility backend; pass null or omit."
            },
            "index": {
                "type": "integer",
                "minimum": 0,
                "description": "0-based pick among matches; required when the selector matches more than one element, not allowed in `find`."
            }
        },
        "additionalProperties": false
    })
}
