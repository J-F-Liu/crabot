//! Background accessibility backend for `computer_use`: observation and
//! accessibility patterns only (no pointer or system input).

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(any(windows, target_os = "macos"))]
use computer_use::{Backend, CaptureRequest, ElementData, ElementStates, RawNode};
use computer_use::{
    CaptureOptions, Computer, Element, Error, NativeBackend, Permission, WindowInfo, WindowSelector,
};
#[cfg(target_os = "macos")]
use objc2_application_services::AXError;
#[cfg(target_os = "macos")]
use objc2_core_foundation::{CFBoolean, CFString};
use tokio_util::sync::CancellationToken;

use crate::{CANCEL_POLL, CANCEL_REASON, WindowFacts, lock};

/// Pause after a mutating action so the app can settle before the next one.
const SETTLE_DELAY: Duration = Duration::from_millis(80);
/// Longest text attribute a capture keeps; a value read back is whole up to
/// this many characters.
pub(crate) const TEXT_LIMIT: usize = 4_000;
/// Tool name used in backend errors and the backend thread's name.
const WORKER: &str = "computer_use";
/// Accessibility action names that set keyboard focus on an element.
const FOCUS_ACTIONS: &[&str] = &["focus", "grabfocus", "setfocus"];

/// Outcome of one accessibility job.
type JobResult = Result<String, String>;
/// One accessibility job run on the dedicated backend thread.
type JobFn = Box<dyn FnOnce(&mut Computer<NativeBackend>) -> JobResult + Send>;

/// Per-job flags shared with the worker so it can skip abandoned queued work.
#[derive(Default)]
struct JobState {
    /// The worker picked the job up and is running it.
    started: AtomicBool,
    /// The caller stopped waiting and no longer wants the job to run.
    abandoned: AtomicBool,
}

struct Job {
    work: JobFn,
    reply: Sender<JobResult>,
    state: Arc<JobState>,
}

/// The live backend: its generation and its job queue. Only held while
/// enqueueing work, never across a backend call.
#[derive(Clone)]
struct LiveBackend {
    id: u64,
    jobs: Sender<Job>,
    /// The job the worker is running now, when any.
    current: Arc<Mutex<Option<Arc<JobState>>>>,
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);
/// Serializes accessibility calls across session tabs and sub-agents. A call
/// whose own job stops answering is retired so later calls start a fresh backend.
static LIVE_BACKEND: Mutex<Option<LiveBackend>> = Mutex::new(None);
/// Startup threads whose caller gave up before the backend was ready. If one is
/// still alive on the next call, initialization is hung and we refuse to spawn more.
static ABANDONED_STARTUPS: Mutex<Vec<Weak<()>>> = Mutex::new(Vec::new());

/// Why waiting for a worker reply ended without one.
enum WaitEnd {
    Cancelled,
    TimedOut,
    WorkerStopped,
}

/// Wait for one channel reply until `deadline`, cancel, or worker exit.
fn wait_for_reply<T>(
    receiver: &Receiver<T>,
    cancel: &CancellationToken,
    deadline: Instant,
) -> Result<T, WaitEnd> {
    loop {
        if cancel.is_cancelled() {
            return Err(WaitEnd::Cancelled);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        match receiver.recv_timeout(remaining.min(CANCEL_POLL)) {
            Ok(value) => return Ok(value),
            Err(RecvTimeoutError::Timeout) if Instant::now() >= deadline => {
                // A reply that raced the deadline still counts.
                return receiver.try_recv().map_err(|error| match error {
                    TryRecvError::Empty => WaitEnd::TimedOut,
                    TryRecvError::Disconnected => WaitEnd::WorkerStopped,
                });
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Err(WaitEnd::WorkerStopped),
        }
    }
}

/// Run `work` on the dedicated backend thread until `timeout` or cancel.
/// A hung job is abandoned with its thread so the next call starts fresh.
pub(crate) fn run(
    cancel: &CancellationToken,
    timeout: Duration,
    hint: &str,
    work: impl FnOnce(&mut Computer<NativeBackend>) -> JobResult + Send + 'static,
) -> Result<String, String> {
    if cancel.is_cancelled() {
        return Err(CANCEL_REASON.into());
    }
    let deadline = Instant::now() + timeout;
    let backend = backend(cancel, deadline, timeout, hint)?;
    let (reply, receiver) = mpsc::channel();
    let state = Arc::new(JobState::default());
    let job = Job {
        work: Box::new(work),
        reply,
        state: Arc::clone(&state),
    };
    let end = match backend.jobs.send(job) {
        Ok(()) => match wait_for_reply::<JobResult>(&receiver, cancel, deadline) {
            Ok(result) => return result,
            Err(end) => end,
        },
        // A send fails only when the worker has already exited.
        Err(_) => WaitEnd::WorkerStopped,
    };
    state.abandoned.store(true, Ordering::Release);
    Err(match end {
        // The worker stays live: a queued job is skipped and an in-flight one unwinds.
        WaitEnd::Cancelled => CANCEL_REASON.to_string(),
        WaitEnd::WorkerStopped => {
            retire(backend.id);
            format!("{WORKER} failed: the accessibility worker stopped")
        }
        WaitEnd::TimedOut => {
            let secs = timeout.as_secs();
            let running = current_job(&backend.current);
            // The worker records a job before flagging it started, so seeing our own
            // job as current already means it is running.
            let mine = state.started.load(Ordering::Acquire)
                || running.as_ref().is_some_and(|job| Arc::ptr_eq(job, &state));
            let abandoned = running
                .as_ref()
                .is_some_and(|job| job.abandoned.load(Ordering::Acquire));
            // A job that stopped answering keeps its thread; replace the backend
            // instead of queueing later calls behind it.
            if mine || abandoned {
                retire(backend.id);
            }
            let (reason, suffix) = if mine {
                ("", hint)
            } else if abandoned {
                (
                    "; an earlier accessibility call is still running after its caller gave up",
                    hint,
                )
            } else {
                ("; waiting for an earlier accessibility call to finish", "")
            };
            tracing::warn!("{WORKER} timed out after {secs}s{reason}");
            format!("{WORKER} timed out after {secs}s{reason}{suffix}")
        }
    })
}

/// The job the worker is running right now, when any.
fn current_job(current: &Mutex<Option<Arc<JobState>>>) -> Option<Arc<JobState>> {
    lock(current).clone()
}

/// Startup threads whose caller timed out and which are still alive.
fn hung_startups() -> usize {
    let mut abandoned = lock(&ABANDONED_STARTUPS);
    abandoned.retain(|alive| alive.strong_count() > 0);
    abandoned.len()
}

/// The installed backend, starting one when none is live.
fn backend(
    cancel: &CancellationToken,
    deadline: Instant,
    timeout: Duration,
    hint: &str,
) -> Result<LiveBackend, String> {
    let installed = lock(&LIVE_BACKEND).clone();
    if let Some(installed) = installed {
        return Ok(installed);
    }
    if hung_startups() > 0 {
        return Err(format!(
            "{WORKER} failed: an earlier attempt to start the accessibility backend never \
             finished; restart crabot to reset it"
        ));
    }
    let startup = start()?;
    match wait_for_reply::<Result<(), String>>(&startup.ready, cancel, deadline) {
        Ok(Ok(())) => {}
        Ok(Err(error)) => return Err(error),
        Err(end) => {
            lock(&ABANDONED_STARTUPS).push(Arc::downgrade(&startup.alive));
            return Err(match end {
                WaitEnd::Cancelled => CANCEL_REASON.into(),
                WaitEnd::WorkerStopped => {
                    format!("{WORKER} failed: the accessibility worker stopped while starting")
                }
                WaitEnd::TimedOut => {
                    let secs = timeout.as_secs();
                    tracing::warn!(
                        "{WORKER} timed out after {secs}s while starting the accessibility backend"
                    );
                    format!("{WORKER} timed out after {secs}s{hint}")
                }
            });
        }
    }
    let mut slot = lock(&LIVE_BACKEND);
    if let Some(current) = slot.as_ref() {
        // Another call installed its backend first; ours exits when `jobs` drops.
        return Ok(current.clone());
    }
    *slot = Some(startup.live.clone());
    Ok(startup.live)
}

/// A new backend thread's live handle, startup outcome, and liveness guard.
struct Startup {
    live: LiveBackend,
    ready: Receiver<Result<(), String>>,
    /// Shared with the worker thread; dropping the last clone means it exited.
    alive: Arc<()>,
}

/// Spawn the backend thread; `ready` reports once the backend has initialized.
fn start() -> Result<Startup, String> {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let (jobs, incoming) = mpsc::channel::<Job>();
    let (ready, settled) = mpsc::channel::<Result<(), String>>();
    let current: Arc<Mutex<Option<Arc<JobState>>>> = Arc::default();
    let worker_current = Arc::clone(&current);
    let alive = Arc::new(());
    let guard = Arc::clone(&alive);
    thread::Builder::new()
        .name(WORKER.into())
        .spawn(move || {
            let _alive = guard;
            let mut computer = match Computer::new() {
                Ok(computer) => computer.settle_delay(SETTLE_DELAY),
                Err(error) => {
                    let _ = ready.send(Err(format!(
                        "Failed to initialize background accessibility: {}",
                        describe(error)
                    )));
                    return;
                }
            };
            if ready.send(Ok(())).is_err() {
                return;
            }
            for job in incoming {
                if job.state.abandoned.load(Ordering::Acquire) {
                    continue;
                }
                *lock(&worker_current) = Some(Arc::clone(&job.state));
                job.state.started.store(true, Ordering::Release);
                let result = match catch_unwind(AssertUnwindSafe(|| (job.work)(&mut computer))) {
                    Ok(result) => result,
                    Err(_) => {
                        // The backend may be left inconsistent, so drop it and let the
                        // next call start a fresh one instead of reusing this one.
                        *lock(&worker_current) = None;
                        let _ = job.reply.send(Err(format!(
                            "{WORKER} failed: the accessibility worker panicked"
                        )));
                        tracing::warn!("{WORKER} panicked; replacing the accessibility backend");
                        retire(id);
                        return;
                    }
                };
                *lock(&worker_current) = None;
                // A dropped reply means the caller gave up on this job; later jobs still run.
                let _ = job.reply.send(result);
            }
        })
        .map_err(|error| {
            format!("{WORKER} failed: could not start the accessibility worker: {error}")
        })?;
    Ok(Startup {
        live: LiveBackend { id, jobs, current },
        ready: settled,
        alive,
    })
}

/// Drop the backend slot when it still names `id`, so its thread exits once it
/// finishes the abandoned job (or at once when idle).
fn retire(id: u64) {
    let mut slot = lock(&LIVE_BACKEND);
    if slot.as_ref().is_some_and(|backend| backend.id == id) {
        *slot = None;
    }
}

/// A window resolved to the app query and the addresses that may reach it.
pub(crate) struct TargetWindow {
    /// The XCap window id used to key remembered captures.
    xcap_id: u32,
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
            xcap_id: facts.id,
            app,
            ids,
            title: facts.title.clone(),
        })
    }

    pub(crate) fn xcap_id(&self) -> u32 {
        self.xcap_id
    }

    pub(crate) fn title(&self) -> &str {
        &self.title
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
            .map_err(describe)?;
        if !self.is_requested(&state.window, id) {
            let found = describe_window(&state.window);
            // Drop the capture so no action can index into another window's tree.
            computer.forget(&self.app);
            return Err(format!(
                "{selector:?} resolved to {found}, not the requested window"
            ));
        }
        let mut elements: Vec<Node> = state.elements.iter().map(Node::from).collect();
        // The state names the focused element even when the platform omits the state flag.
        if let Some(focused) = state.focused
            && let Some(node) = elements.get_mut(focused)
            && !node.has_state("focused")
        {
            node.states.insert(0, "focused");
        }
        Ok(Snapshot {
            elements,
            truncated: state.truncated,
            bounds: CaptureBounds {
                max_nodes,
                max_depth,
            },
            focused: state.focused,
            selected_text: state.selected_text.clone().filter(|text| !text.is_empty()),
            notes: state.notes.clone(),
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

/// Set keyboard focus on an element of the latest capture.
pub(crate) fn focus(
    computer: &mut Computer<NativeBackend>,
    target: &TargetWindow,
    bounds: CaptureBounds,
    index: usize,
    node: &Node,
) -> Result<(), String> {
    if let Some(action) = node.action(FOCUS_ACTIONS) {
        return computer
            .perform_secondary_action(target.app(), index, &action.name)
            .map_err(describe);
    }
    focus_native(computer, target, bounds, index, node)?;
    thread::sleep(SETTLE_DELAY);
    Ok(())
}

#[cfg(any(windows, target_os = "macos"))]
fn focus_native(
    computer: &Computer<NativeBackend>,
    target: &TargetWindow,
    bounds: CaptureBounds,
    index: usize,
    node: &Node,
) -> Result<(), String> {
    if target.ids.is_empty() {
        return Err(format!(
            "Could not focus {}: this platform addresses windows only by title",
            describe_node(node)
        ));
    }
    let info = computer.resolve_app(target.app()).map_err(describe)?;
    let backend = computer.backend();
    let mut failures = Vec::new();
    for &id in &target.ids {
        // Walk with the snapshot's own bounds so element indexes line up.
        let request = CaptureRequest::new(true, false, bounds.max_nodes, bounds.max_depth)
            .with_window(Some(id));
        match backend.capture(&info, &request) {
            Ok(capture) => {
                if !target.is_requested(&capture.window, Some(id)) {
                    failures.push(format!(
                        "window id {id} resolved to {}",
                        describe_window(&capture.window)
                    ));
                    continue;
                }
                let Some(handle) = pick_handle(kept_nodes(capture.nodes), index, node) else {
                    return Err(
                        "the accessibility tree changed before focus could be applied; re-read the window and retry"
                            .into(),
                    );
                };
                return focus_handle(backend, handle);
            }
            Err(error) => failures.push(describe(error)),
        }
    }
    Err(format!(
        "Could not focus the element: {}",
        failures.join("; ")
    ))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn focus_native(
    _computer: &Computer<NativeBackend>,
    _target: &TargetWindow,
    _bounds: CaptureBounds,
    _index: usize,
    node: &Node,
) -> Result<(), String> {
    Err(format!(
        "{} cannot be focused: the accessibility backend exposes no focus action for it on this platform",
        describe_node(node)
    ))
}

#[cfg(windows)]
fn focus_handle(
    backend: &NativeBackend,
    handle: <NativeBackend as Backend>::Handle,
) -> Result<(), String> {
    backend.perform_action(&handle, "focus").map_err(describe)
}

#[cfg(target_os = "macos")]
fn focus_handle(
    _backend: &NativeBackend,
    handle: <NativeBackend as Backend>::Handle,
) -> Result<(), String> {
    let attribute = CFString::from_str("AXFocused");
    // SAFETY: AXFocused expects a CFBoolean on a live accessibility element.
    let error = unsafe {
        handle
            .as_ax()
            .set_attribute_value(&attribute, CFBoolean::new(true))
    };
    match error {
        AXError::Success => Ok(()),
        AXError::APIDisabled => Err(
            "Accessibility permission has not been granted to this process; enable it in System Settings → Privacy & Security → Accessibility, then retry"
                .to_string(),
        ),
        other => Err(format!(
            "setting accessibility focus failed: AXError {}",
            other.0
        )),
    }
}

/// Pick the live handle for the captured node, preferring the same index.
#[cfg(any(windows, target_os = "macos"))]
fn pick_handle<H>(mut kept: Vec<(H, ElementData)>, index: usize, node: &Node) -> Option<H> {
    if kept
        .get(index)
        .is_some_and(|(_, data)| same_element(data, node))
    {
        return Some(kept.swap_remove(index).0);
    }
    let mut matches = kept
        .into_iter()
        .filter(|(_, data)| same_element(data, node))
        .map(|(handle, _)| handle);
    match (matches.next(), matches.next()) {
        (Some(handle), None) => Some(handle),
        _ => None,
    }
}

/// Elements kept by the backend tree pruning, with their live handles, in index order.
#[cfg(any(windows, target_os = "macos"))]
fn kept_nodes<H>(nodes: Vec<RawNode<H>>) -> Vec<(H, ElementData)> {
    nodes
        .into_iter()
        // Only the root and non-noise containers survive; depth and parent links
        // shape the tree but never change which nodes are kept.
        .filter(|node| node.parent.is_none() || !is_noise(&node.data))
        .map(|node| (node.handle, node.data))
        .collect()
}

/// Mirrors `computer-use-rs`'s `build_tree` + `ElementData::is_noise` pruning;
/// keep in sync when bumping the pinned dependency (the tests below catch drift).
#[cfg(any(windows, target_os = "macos"))]
fn is_noise(data: &ElementData) -> bool {
    const CONTAINER_ROLES: [&str; 8] = [
        "group",
        "unknown",
        "generic",
        "filler",
        "panel",
        "pane",
        "section",
        "layout table",
    ];
    CONTAINER_ROLES.contains(&data.role.as_str())
        && data.title.is_none()
        && data.value.is_none()
        && data.description.is_none()
        && data.identifier.is_none()
        && data.url.is_none()
        && !data.actions.iter().any(|action| !action.primary)
        && !data
            .states
            .intersects(ElementStates::FOCUSED | ElementStates::SELECTED)
}

/// Whether a fresh raw node still looks like the captured node at that index.
#[cfg(any(windows, target_os = "macos"))]
fn same_element(data: &ElementData, expected: &Node) -> bool {
    let control_type = if data.platform_role.is_empty() {
        &data.role
    } else {
        &data.platform_role
    };
    normalized(control_type) == normalized(&expected.control_type)
        && same_text(data.title.as_deref(), expected.name.as_deref())
        && same_text(
            data.identifier.as_deref(),
            expected.automation_id.as_deref(),
        )
}

#[cfg(any(windows, target_os = "macos"))]
fn same_text(raw: Option<&str>, expected: Option<&str>) -> bool {
    match (raw, expected) {
        (None, None) => true,
        (Some(raw), Some(expected)) => {
            let collapsed = collapse_text(raw);
            collapsed == expected
                || expected
                    .strip_suffix('…')
                    .is_some_and(|prefix| collapsed.starts_with(prefix.trim_end()))
        }
        _ => false,
    }
}

/// Collapse whitespace and control characters to single spaces, like a capture does.
pub(crate) fn collapse_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending_space = false;
    for ch in text.chars() {
        if ch.is_whitespace() || ch.is_control() {
            pending_space = !out.is_empty();
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        out.push(ch);
    }
    out
}

fn describe_node(node: &Node) -> String {
    match &node.name {
        Some(name) => format!("{} \"{name}\"", node.kind()),
        None => node.kind().to_string(),
    }
}

/// Make a backend failure readable, naming the macOS permission when missing.
pub(crate) fn describe(error: Error) -> String {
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
    pub placeholder: Option<String>,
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
    /// Platform control type, falling back to the humanized role, then `element`.
    pub(crate) fn kind(&self) -> &str {
        match self.control_type.as_str() {
            "" if self.role.is_empty() => "element",
            "" => &self.role,
            control_type => control_type,
        }
    }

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
    /// Limits the capture ran with, so a later raw capture walks the same tree shape.
    pub bounds: CaptureBounds,
    /// Index of the element holding keyboard focus, when the capture reports one.
    pub focused: Option<usize>,
    /// Currently selected text in the focused element, when non-empty.
    pub selected_text: Option<String>,
    /// Non-fatal problems the backend noted while capturing.
    pub notes: Vec<String>,
}

/// Limits one capture ran with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct CaptureBounds {
    pub max_nodes: usize,
    pub max_depth: usize,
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
            placeholder: element.placeholder.clone(),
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
