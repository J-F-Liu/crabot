//! Background accessibility backend for `computer_use`: observation and
//! accessibility patterns only (no pointer, focus, or synthetic input).

use std::sync::Mutex;
use std::time::Duration;

use computer_use::{
    CaptureOptions, Computer, Element, Error, NativeBackend, Permission, WindowInfo, WindowSelector,
};
use tokio_util::sync::CancellationToken;

use crate::{WindowFacts, lock_or_cancel};

/// Pause after a mutating action so the app can settle before the next one.
const SETTLE_DELAY: Duration = Duration::from_millis(80);
/// Longest text attribute a capture keeps; a value read back is whole up to
/// this many characters.
pub(crate) const TEXT_LIMIT: usize = 4_000;

/// Serializes accessibility calls across session tabs and sub-agents.
static BACKEND: Mutex<Option<Computer<NativeBackend>>> = Mutex::new(None);

/// Run `f` with the shared backend, creating it on first use.
pub(crate) fn with_backend<T>(
    cancel: &CancellationToken,
    f: impl FnOnce(&mut Computer<NativeBackend>) -> Result<T, String>,
) -> Result<T, String> {
    let mut guard = lock_or_cancel(&BACKEND, cancel)?;
    if guard.is_none() {
        let computer = Computer::new()
            .map_err(|error| {
                format!(
                    "Failed to initialize background accessibility: {}",
                    describe(&error)
                )
            })?
            .settle_delay(SETTLE_DELAY);
        *guard = Some(computer);
    }
    let computer = guard.as_mut().expect("backend initialized above");
    f(computer)
}

/// A window resolved to the app query and the addresses that may reach it.
pub(crate) struct TargetWindow {
    app: String,
    /// Backend window ids that may name the window; empty where platform ids differ from XCap's.
    ids: Vec<u64>,
    title: String,
}

impl TargetWindow {
    /// Address the window through its owning process, by id or by title.
    pub(crate) fn from_facts(facts: &WindowFacts) -> Result<Self, String> {
        let app = if facts.pid != 0 {
            format!("pid:{}", facts.pid)
        } else if !facts.app.is_empty() {
            facts.app.clone()
        } else {
            return Err(format!(
                "Window id {} reports no application to address.",
                facts.id
            ));
        };
        let ids = platform_ids(facts);
        if ids.is_empty() && facts.title.is_empty() {
            return Err(format!(
                "Window id {} has no title, and this platform addresses windows only by title; \
                 target a window that reports one.",
                facts.id
            ));
        }
        Ok(Self {
            app,
            ids,
            title: facts.title.clone(),
        })
    }

    pub(crate) fn app(&self) -> &str {
        &self.app
    }

    /// Capture the window's tree, trying each address and rejecting a different window.
    pub(crate) fn capture(
        &self,
        computer: &mut Computer<NativeBackend>,
        max_nodes: usize,
        max_depth: usize,
    ) -> Result<Snapshot, String> {
        let title = (!self.title.is_empty()).then(|| WindowSelector::Title(self.title.clone()));
        let selectors = self
            .ids
            .iter()
            .map(|&id| (WindowSelector::Id(id), Some(id)))
            .chain(title.map(|selector| (selector, None)));
        let mut failures = Vec::new();
        for (selector, id) in selectors {
            match self.attempt(computer, &selector, id, max_nodes, max_depth) {
                Ok(snapshot) => return Ok(snapshot),
                Err(error) => failures.push(error),
            }
        }
        Err(format!(
            "Could not capture the window: {}",
            failures.join("; ")
        ))
    }

    /// Capture through one address and reject any other window; `id` is the handle it names.
    fn attempt(
        &self,
        computer: &mut Computer<NativeBackend>,
        selector: &WindowSelector,
        id: Option<u64>,
        max_nodes: usize,
        max_depth: usize,
    ) -> Result<Snapshot, String> {
        let options = CaptureOptions::default()
            .include_tree(true)
            .include_screenshot(false)
            .include_menu_bar(false)
            .launch_if_needed(false)
            .text_limit(Some(TEXT_LIMIT))
            .max_nodes(max_nodes)
            .max_depth(max_depth)
            .window(selector.clone());
        let state = computer
            .get_app_state(&self.app, &options)
            .map_err(|error| describe(&error))?;
        if !self.is_requested(&state.window, id) {
            let found = describe_window(&state.window);
            // Drop the capture so no action can index into another window's tree.
            computer.forget(&self.app);
            return Err(format!(
                "{selector:?} resolved to {found}, not the requested window"
            ));
        }
        Ok(Snapshot {
            elements: state.elements.iter().map(Node::from).collect(),
            truncated: state.truncated,
        })
    }

    /// Whether `window` is the requested one, given `id` when the address names a handle.
    fn is_requested(&self, window: &WindowInfo, id: Option<u64>) -> bool {
        if let Some(id) = id {
            return window.id == Some(id);
        }
        // Where backend ids differ from XCap's, only an exact title proves the
        // right window: the backend also accepts substrings.
        if self.ids.is_empty() {
            return self.title_matches(window.title.as_deref());
        }
        window.id.is_some_and(|found| self.ids.contains(&found))
    }

    /// Trimmed, case-insensitive title equality.
    fn title_matches(&self, actual: Option<&str>) -> bool {
        actual
            .is_some_and(|actual| actual.trim().to_lowercase() == self.title.trim().to_lowercase())
    }
}

// Backend window ids for a window, where this platform's ids match XCap's.
#[cfg(windows)]
fn platform_ids(facts: &WindowFacts) -> Vec<u64> {
    // XCap truncates HWNDs to u32; the handle is sign- or zero-extended.
    let sign = (facts.id as i32 as isize) as usize as u64;
    let zero = u64::from(facts.id);
    if sign == zero {
        vec![zero]
    } else {
        vec![sign, zero]
    }
}

#[cfg(target_os = "macos")]
fn platform_ids(facts: &WindowFacts) -> Vec<u64> {
    // XCap's macOS id is the CGWindowID the backend accepts directly.
    vec![u64::from(facts.id)]
}

#[cfg(not(any(windows, target_os = "macos")))]
fn platform_ids(_facts: &WindowFacts) -> Vec<u64> {
    // Linux ids are accessibility objects unrelated to XCap's window ids.
    Vec::new()
}

/// `window id 7 titled "Doc"` for capture-mismatch errors.
fn describe_window(window: &WindowInfo) -> String {
    let id = window
        .id
        .map_or_else(|| "none".to_string(), |id| id.to_string());
    match window.title.as_deref().filter(|title| !title.is_empty()) {
        Some(title) => format!("window id {id} titled {title:?}"),
        None => format!("window id {id}"),
    }
}

/// Perform one accessibility action on an element of the latest capture.
pub(crate) fn perform(
    computer: &mut Computer<NativeBackend>,
    app: &str,
    index: usize,
    action: &str,
) -> Result<(), String> {
    computer
        .perform_secondary_action(app, index, action)
        .map_err(|error| describe(&error))
}

/// Write an element's value through its Value or RangeValue pattern.
pub(crate) fn set_value(
    computer: &mut Computer<NativeBackend>,
    app: &str,
    index: usize,
    value: &str,
) -> Result<(), String> {
    computer
        .set_value(app, index, value)
        .map_err(|error| describe(&error))
}

/// Make a backend failure readable, naming the macOS permission when missing.
pub(crate) fn describe(error: &Error) -> String {
    match error {
        Error::PermissionDenied(Permission::Accessibility) => {
            "Accessibility permission has not been granted to this process; enable it in System \
             Settings → Privacy & Security → Accessibility, then retry"
                .to_string()
        }
        other => other.to_string(),
    }
}

/// One accessibility action an element exposes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NodeAction {
    pub name: String,
    pub label: String,
    pub primary: bool,
}

impl NodeAction {
    /// Match a normalized raw name or label, like the backend's own lookup.
    pub(crate) fn matches(&self, query: &str) -> bool {
        let query = normalized(query);
        !query.is_empty() && (normalized(&self.name) == query || normalized(&self.label) == query)
    }
}

/// Normalize an action or control-type name: alphanumerics only, lowercase,
/// with a leading platform `AX` prefix dropped.
pub(crate) fn normalized(value: &str) -> String {
    let lowered: String = value
        .chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    lowered
        .strip_prefix("ax")
        .map(str::to_owned)
        .unwrap_or(lowered)
}

/// One element of a captured accessibility tree.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Node {
    pub depth: usize,
    /// Platform control type (UIA `ControlType` name or macOS `AX` role).
    pub control_type: String,
    /// Humanized role reported by the backend.
    pub role: String,
    pub name: Option<String>,
    pub value: Option<String>,
    pub automation_id: Option<String>,
    pub description: Option<String>,
    pub help: Option<String>,
    pub url: Option<String>,
    pub states: Vec<&'static str>,
    pub actions: Vec<NodeAction>,
    /// Bounds as `(x, y, width, height)`.
    pub frame: Option<(f64, f64, f64, f64)>,
}

impl Node {
    pub(crate) fn has_state(&self, state: &str) -> bool {
        self.states.contains(&state)
    }

    /// The platform-designated default action.
    pub(crate) fn primary_action(&self) -> Option<&NodeAction> {
        self.actions.iter().find(|action| action.primary)
    }

    /// First exposed action matching any query in order.
    pub(crate) fn action(&self, queries: &[&str]) -> Option<&NodeAction> {
        queries
            .iter()
            .find_map(|query| self.actions.iter().find(|action| action.matches(query)))
    }
}

/// One window capture: its elements in depth-first order plus metadata.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Snapshot {
    pub elements: Vec<Node>,
    pub truncated: bool,
}

impl From<&Element> for Node {
    fn from(element: &Element) -> Self {
        Self {
            depth: element.depth,
            control_type: if element.platform_role.is_empty() {
                element.role.clone()
            } else {
                element.platform_role.clone()
            },
            role: element.role.clone(),
            name: element.title.clone(),
            value: element.value.clone(),
            automation_id: element.identifier.clone(),
            description: element.description.clone(),
            help: element.help.clone(),
            url: element.url.clone(),
            states: element.states.labels(),
            actions: element
                .actions
                .iter()
                .map(|action| NodeAction {
                    name: action.name.clone(),
                    label: action.label.clone(),
                    primary: action.primary,
                })
                .collect(),
            frame: element.frame.map(|rect| {
                (
                    rect.origin.x,
                    rect.origin.y,
                    rect.size.width,
                    rect.size.height,
                )
            }),
        }
    }
}
