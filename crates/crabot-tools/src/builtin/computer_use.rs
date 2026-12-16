//! Background accessibility operations: read and act on another application's
//! window through its accessibility tree without moving the pointer or
//! changing focus.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use computer_use::{Computer, NativeBackend};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::a11y::{self, Node, NodeAction, Snapshot, TargetWindow, normalized};
use crate::{
    ActionSpec, CANCEL_REASON, MAX_CANDIDATES, Tool, action_failure, actions_schema,
    all_window_facts, await_worker, cancelled_action, count_actions, format_windows,
    parse_action_list, parse_window_id, remaining_actions, truncate_chars, truncate_output,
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
        description: "Read the window's accessibility tree: control type, name, automation_id, value, states, and supported actions.",
        required: &[],
        optional: &["max_depth", "max_nodes"],
    },
    ActionSpec {
        kind: "find",
        description: "List elements matching `selector` (0-based result numbers). `max_nodes`/`max_depth` raise the capture bounds; the following element action in the same batch reuses that capture.",
        required: &["selector"],
        optional: &["limit", "max_depth", "max_nodes"],
    },
    ActionSpec {
        kind: "get_info",
        description: "Show the useful properties and supported actions of the element matching `target`.",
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
            Self::Click { .. } => "click",
            Self::Select { .. } => "select",
            Self::Toggle { .. } => "toggle",
            Self::Expand { .. } => "expand",
            Self::Collapse { .. } => "collapse",
            Self::ScrollIntoView { .. } => "scroll_into_view",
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
        "Read and operate another application's window through its accessibility tree in the background: the tool moves no pointer, sends no input, and calls no focus APIs, though a few classic Win32 controls can still raise their window when the system accessibility bridge invokes them. Run ordered actions in one call; each element action locates its target with a selector {name, automation_id, control_type, index} resolved against the current window tree. `click` invokes the element's default accessibility action (UIA InvokePattern, else the LegacyIAccessible default action, or AXPress on macOS), never a mouse click; use toggle, select, expand, collapse, scroll_into_view, and set_value for the other patterns. Pass window_id from `screenshot` or `process` `wait_window` for every action except list_windows."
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
                let timeout = batch_timeout(actions.len());
                let progress = Arc::new(BatchProgress::default());
                let worker_progress = Arc::clone(&progress);
                let result = await_worker(
                    move || {
                        a11y::with_backend(&worker_cancel, |computer| {
                            run_actions(
                                computer,
                                &target,
                                &actions,
                                &worker_cancel,
                                &worker_progress,
                            )
                        })
                    },
                    cancel,
                    timeout,
                    "computer_use",
                    ACCESSIBILITY_HINT,
                );
                // A timed-out or cancelled batch stops before its next action.
                batch_cancel.cancel();
                result.map_err(|error| progress.attach_to_error(error))?
            }
        };
        Ok(truncate_output(output))
    }
}

/// Total time one accessibility batch may take, scaled by its action count.
fn batch_timeout(actions: usize) -> Duration {
    BATCH_TIMEOUT + ACTION_TIMEOUT.saturating_mul(u32::try_from(actions).unwrap_or(u32::MAX))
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
            Ok(render_tree(&snapshot))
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
        action => {
            let snapshot = match cached.take() {
                Some(snapshot) => snapshot,
                None => target.capture(computer, RESOLVE_MAX_NODES, RESOLVE_MAX_DEPTH)?,
            };
            if cancel.is_cancelled() {
                return Err(CANCEL_REASON.into());
            }
            let output = apply_action(computer, target, &snapshot, action);
            if output.is_ok() && !action.is_mutating() {
                *cached = Some(snapshot);
            }
            output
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
        Action::SetValue {
            target: selector,
            value,
        } => {
            let (index, node) = resolve_target(snapshot, selector)?;
            a11y::set_value(computer, target.app(), index, value)?;
            Ok(format!("set_value {}: value set.", node_desc(node)))
        }
        Action::Click { target: selector } => {
            let (index, node) = resolve_target(snapshot, selector)?;
            let Some(found) = click_action(node) else {
                return Err(format!(
                    "{}; use toggle, select, expand, or collapse for those patterns",
                    unsupported(node, "has no Invoke or default accessibility action")
                ));
            };
            a11y::perform(computer, target.app(), index, &found.name)?;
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
            a11y::perform(computer, target.app(), chosen, &found.name)?;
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
            let was = if node.has_state("checked") {
                "checked"
            } else {
                "unchecked"
            };
            a11y::perform(computer, target.app(), index, &found.name)?;
            Ok(format!("toggle {}: toggled (was {was}).", node_desc(node)))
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
            a11y::perform(computer, target.app(), index, &found.name)?;
            Ok(format!(
                "scroll_into_view {}: scrolled into view.",
                node_desc(node)
            ))
        }
        Action::ListWindows | Action::GetTree { .. } | Action::Find { .. } => {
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
    a11y::perform(computer, target.app(), index, &found.name)?;
    Ok(format!("{verb} {}: {state}.", node_desc(node)))
}

/// Enumerate windows through XCap, keeping its ids comparable with `screenshot`.
fn list_windows_text(cancel: &CancellationToken) -> Result<String, String> {
    Ok(format_windows(&all_window_facts(cancel)?))
}

/// Resolve a selector to one element of `snapshot`.
fn resolve_target<'a>(
    snapshot: &'a Snapshot,
    selector: &Selector,
) -> Result<(usize, &'a Node), String> {
    let matches = matching(&snapshot.elements, selector);
    if matches.is_empty() {
        let mut message = format!("no element matches {}", selector.describe());
        if snapshot.truncated {
            message.push_str(
                " (the accessibility tree was truncated; run `find` with higher \
                 `max_nodes`/`max_depth` before this action)",
            );
        }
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

    fn describe(&self) -> String {
        let mut parts = Vec::new();
        if let Some(name) = &self.name {
            parts.push(format!("name={name:?}"));
        }
        if let Some(id) = &self.automation_id {
            parts.push(format!("automation_id={id:?}"));
        }
        if let Some(kind) = &self.control_type {
            parts.push(format!("control_type={kind:?}"));
        }
        if let Some(index) = self.index {
            parts.push(format!("index={index}"));
        }
        if parts.is_empty() {
            "{}".to_string()
        } else {
            format!("{{{}}}", parts.join(", "))
        }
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
    lines.push(footer);
    lines.join("\n")
}

/// Control type, quoted name, and quoted automation_id.
fn node_header(node: &Node, name_limit: usize) -> String {
    let mut line = kind(node).to_string();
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
    if let Some(value) = readable_value(node)
        && node.name.as_deref() != Some(value)
    {
        line.push_str(&format!(" value={}", quote(value, TREE_VALUE_CHARS)));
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

/// Render `find` results with their 0-based pick index.
fn render_matches(
    snapshot: &Snapshot,
    matches: &[usize],
    limit: usize,
    selector: &Selector,
) -> String {
    if matches.is_empty() {
        let mut message = format!("no elements match {}", selector.describe());
        if snapshot.truncated {
            message
                .push_str(" (the accessibility tree was truncated; raise `max_nodes`/`max_depth`)");
        }
        return message;
    }
    let mut lines: Vec<String> = matches
        .iter()
        .take(limit)
        .enumerate()
        .map(|(position, &index)| format!("{position}: {}", match_line(&snapshot.elements[index])))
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
    if let Some(bounds) = bounds_text(node.frame) {
        line.push_str(&format!(" bounds={bounds}"));
    }
    line
}

/// Render the useful properties of one element as `key: value` lines.
fn render_info(node: &Node) -> String {
    let mut lines = vec![format!("control_type: {}", kind(node))];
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
    lines.push(format!("states: {}", list_or_none(&node.states)));
    let verbs = verbs(node);
    lines.push(format!("actions: {}", list_or_none(&verbs)));
    let bounds = bounds_text(node.frame).unwrap_or_else(|| "(none)".to_string());
    lines.push(format!("bounds: {bounds}"));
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
        None => Err(format!("{} has no readable value", node_desc(node))),
    }
}

fn bounds_text(frame: Option<(f64, f64, f64, f64)>) -> Option<String> {
    let (x, y, width, height) = frame?;
    Some(format!("{x:.0},{y:.0},{width:.0},{height:.0}"))
}

/// Platform control type, falling back to the humanized role.
fn kind(node: &Node) -> &str {
    match node.control_type.as_str() {
        "" if node.role.is_empty() => "element",
        "" => &node.role,
        control_type => control_type,
    }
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
        | Action::ScrollIntoView { target } => validate_selector(at, "target", target, true),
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
    for (name, value) in [
        ("name", &selector.name),
        ("automation_id", &selector.automation_id),
        ("control_type", &selector.control_type),
    ] {
        if let Some(text) = value {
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
    let finding = spec.kind == "find";
    match field {
        "max_depth" => {
            let (maximum, default) = if finding {
                (MAX_RESOLVE_DEPTH, RESOLVE_MAX_DEPTH)
            } else {
                (MAX_TREE_DEPTH, DEFAULT_MAX_DEPTH)
            };
            json!({
                "type": "integer",
                "minimum": 1,
                "maximum": maximum,
                "description": format!("Deepest nesting level captured; defaults to {default}.")
            })
        }
        "max_nodes" => {
            let (maximum, default) = if finding {
                (MAX_RESOLVE_NODES, RESOLVE_MAX_NODES)
            } else {
                (MAX_TREE_NODES, DEFAULT_MAX_NODES)
            };
            json!({
                "type": "integer",
                "minimum": 1,
                "maximum": maximum,
                "description": format!("Most accessibility nodes captured; defaults to {default}.")
            })
        }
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
