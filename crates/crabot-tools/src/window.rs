//! Shared XCap window facts and screen rectangles.

use std::time::Duration;

use tokio_util::sync::CancellationToken;
use xcap::Window;

use crate::coords::UNIT;
use crate::{DISPLAY_HINT, await_worker, focused_window_id};

/// A screen rectangle in pixels; callers name the coordinate space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// A rectangle from XCap's integer window or monitor geometry.
    pub fn from_geometry(x: i32, y: i32, width: u32, height: u32) -> Self {
        Self::new(x as f32, y as f32, width as f32, height as f32)
    }

    pub fn center(self) -> (f32, f32) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }

    /// Whether the point lies inside this rectangle.
    pub fn contains(self, (x, y): (f32, f32)) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.width && y < self.y + self.height
    }

    /// Whether the rectangle is finite and big enough to place a window at.
    pub fn is_usable(self) -> bool {
        self.width >= 1.0
            && self.height >= 1.0
            && self.x.is_finite()
            && self.y.is_finite()
            && self.width.is_finite()
            && self.height.is_finite()
    }

    /// Grow the rectangle by `by` on every side.
    pub fn expand(self, by: f32) -> Self {
        Self::new(
            self.x - by,
            self.y - by,
            self.width + 2.0 * by,
            self.height + 2.0 * by,
        )
    }

    /// Scale the rectangle's position and size.
    pub fn scaled(self, factor: f32) -> Self {
        Self::new(
            self.x * factor,
            self.y * factor,
            self.width * factor,
            self.height * factor,
        )
    }
}

/// A window's facts, extracted so the XCap handle can stay on the worker.
pub(crate) struct WindowFacts {
    /// Owning process id, or 0 when the platform does not report one.
    pub pid: u32,
    pub id: u32,
    pub title: String,
    pub app: String,
    /// Size and position in native screen units.
    pub width: u32,
    pub height: u32,
    pub position: Option<(i32, i32)>,
    /// `None` when the platform failed to report the state.
    pub minimized: Option<bool>,
}

impl WindowFacts {
    /// Whether the window is known to be minimized.
    pub(crate) fn is_minimized(&self) -> bool {
        self.minimized.unwrap_or(false)
    }

    /// The window's rectangle in native screen units.
    pub(crate) fn rect(&self) -> Option<Rect> {
        let (x, y) = self.position?;
        let rect = Rect::from_geometry(x, y, self.width, self.height);
        rect.is_usable().then_some(rect)
    }
}

/// Longest one window enumeration may run before the tool gives up.
const WINDOW_TIMEOUT: Duration = Duration::from_secs(30);

/// Enumerate every window's facts on a bounded worker.
pub(crate) fn all_window_facts(cancel: &CancellationToken) -> Result<Vec<WindowFacts>, String> {
    await_worker(
        || {
            let windows =
                Window::all().map_err(|error| format!("Failed to enumerate windows: {error}"))?;
            Ok(windows.iter().map(window_facts).collect())
        },
        cancel,
        WINDOW_TIMEOUT,
        "Window listing",
        DISPLAY_HINT,
    )
}

/// Find one window's facts by its XCap id without focusing it.
pub(crate) fn window_facts_by_id(
    id: u32,
    cancel: &CancellationToken,
) -> Result<WindowFacts, String> {
    all_window_facts(cancel)?
        .into_iter()
        .find(|facts| facts.id == id)
        .ok_or_else(|| {
            format!(
                "No window with id {id}; take a screenshot or run `process` `wait_window` to list \
                 the current windows."
            )
        })
}

/// Extract `window`'s facts.
pub(crate) fn window_facts(window: &Window) -> WindowFacts {
    WindowFacts {
        pid: window.pid().unwrap_or_default(),
        id: window.id().unwrap_or_default(),
        title: window.title().unwrap_or_default(),
        app: window.app_name().unwrap_or_default(),
        width: window.width().unwrap_or_default(),
        height: window.height().unwrap_or_default(),
        position: window.x().ok().zip(window.y().ok()),
        minimized: window.is_minimized().ok(),
    }
}

/// Windows shown in one listing before the rest are summarized.
const MAX_LISTED_WINDOWS: usize = 40;

/// A window's title, falling back to its application name.
pub(crate) fn window_title(facts: &WindowFacts) -> &str {
    if facts.title.is_empty() {
        &facts.app
    } else {
        &facts.title
    }
}

/// App-name suffix, omitted when the app is already shown as the title.
pub(crate) fn app_text(facts: &WindowFacts) -> String {
    if facts.app.is_empty() || facts.app == window_title(facts) {
        String::new()
    } else {
        format!(", app \"{}\"", facts.app)
    }
}

/// Position suffix for window labels.
pub(crate) fn position_text(position: Option<(i32, i32)>) -> String {
    position
        .map(|(x, y)| format!(" at ({x},{y})"))
        .unwrap_or_default()
}

/// One `id … "title"` line for window listings, marking `focused`.
fn window_line(facts: &WindowFacts, focused: Option<u32>) -> String {
    let mut line = format!(
        "  id {} \"{}\"{}",
        facts.id,
        window_title(facts),
        app_text(facts)
    );
    line.push_str(&position_text(facts.position));
    line.push_str(&format!(", {}x{} {UNIT}", facts.width, facts.height));
    if facts.is_minimized() {
        line.push_str(", minimized");
    }
    if focused == Some(facts.id) {
        line.push_str(", focused");
    }
    line
}

/// Header for a window listing, optionally narrowed by a filter.
pub(crate) fn window_list_header(filter: Option<&str>) -> String {
    match filter {
        Some(filter) => format!("Windows matching \"{filter}\""),
        None => "Windows".to_string(),
    }
}

/// Human-readable window listing: header plus up to `MAX_LISTED_WINDOWS` lines.
pub(crate) fn format_windows(facts: &[WindowFacts], cancel: &CancellationToken) -> String {
    format_window_listing(facts, None, focused_window_id(cancel))
}

/// Window listing filtered by a case-insensitive title/app substring.
pub(crate) fn format_windows_matching(
    facts: &[WindowFacts],
    filter: &str,
    cancel: &CancellationToken,
) -> String {
    format_window_listing(facts, Some(filter), focused_window_id(cancel))
}

fn format_window_listing(
    facts: &[WindowFacts],
    filter: Option<&str>,
    focused: Option<u32>,
) -> String {
    let needle = filter.map(str::to_lowercase);
    let listed = listed_windows(facts, needle.as_deref());
    let empty_note = if filter.is_some() && facts.iter().any(has_window_name) {
        "(no window matched; use an empty `filter` or try a broader substring)"
    } else {
        "(none found; on macOS, grant Screen Recording permission)"
    };
    format_window_list(&listed, &window_list_header(filter), empty_note, focused)
}

fn listed_windows<'a>(facts: &'a [WindowFacts], needle: Option<&str>) -> Vec<&'a WindowFacts> {
    facts
        .iter()
        .filter(|facts| has_window_name(facts))
        .filter(|facts| match needle {
            Some(needle) => {
                facts.title.to_lowercase().contains(needle)
                    || facts.app.to_lowercase().contains(needle)
            }
            None => true,
        })
        .collect()
}

fn has_window_name(facts: &WindowFacts) -> bool {
    !facts.title.is_empty() || !facts.app.is_empty()
}

fn format_window_list(
    listed: &[&WindowFacts],
    header: &str,
    empty_note: &str,
    focused: Option<u32>,
) -> String {
    if listed.is_empty() {
        return format!("{header}:\n  {empty_note}");
    }
    let mut lines = vec![format!("{header} ({}):", listed.len())];
    lines.extend(
        listed
            .iter()
            .take(MAX_LISTED_WINDOWS)
            .map(|facts| window_line(facts, focused)),
    );
    if listed.len() > MAX_LISTED_WINDOWS {
        lines.push(format!(
            "  … {} more windows",
            listed.len() - MAX_LISTED_WINDOWS
        ));
    }
    lines.join("\n")
}
