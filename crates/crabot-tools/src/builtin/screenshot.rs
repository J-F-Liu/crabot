//! Screenshot tool: capture a monitor or window with XCap.

use std::{fmt, path::Path, time::Duration};

use image::RgbaImage;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use xcap::{Monitor, Window};

use crate::coords::{UNIT, capture_scale, monitor_geometry};
use crate::{
    CANCEL_REASON, DISPLAY_HINT, ImageAttachment, ImageBudget, OutputSink, Tool, ToolOutput,
    WindowFacts, app_text, current_tab_number, format_windows, format_windows_matching,
    is_unset_text, make_workspace_relative, parse_u32_value, parse_window_id, position_text,
    prepare_for_request, route_images, tool_limits, unique_image_path, window_facts,
    window_list_header, window_title,
};

/// Workspace-relative folder holding captured screenshots.
const SCREENSHOT_DIR: &str = ".agent/screenshots";
/// Longest target name embedded in a screenshot filename.
const MAX_LABEL_CHARS: usize = 32;
/// Longest one list/capture worker may run before the tool gives up.
const WORKER_TIMEOUT: Duration = Duration::from_secs(30);

pub struct ScreenshotTool;

impl Tool for ScreenshotTool {
    fn name(&self) -> &str {
        "screenshot"
    }

    fn description(&self) -> &str {
        "Capture a monitor or window and attach the image, or list available capture targets. Captures the primary monitor by default; list targets first to discover monitor indexes and window IDs. Saves images to `.agent/screenshots/` and downscales them automatically for model input. Listings return at most 40 windows. Reported geometry and `crop` coordinates use pixels on Windows/Linux and points on macOS, consistent with `send_input`."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["capture", "list"],
                    "description": "\"capture\" (default) captures the selected monitor or window; \"list\" returns available monitors and windows. In list mode, only `filter` is used and capture arguments are ignored."
                },
                "monitor": {
                    "type": "string",
                    "description": "Monitor to capture: 0-based index, case-insensitive name substring, or \"primary\" (default). Ignored when `window_id` is set."
                },
                "window_id": {
                    "type": "integer",
                    "description": "Window to capture, identified by an ID from `action: \"list\"` or `process` `wait_window`."
                },
                "filter": {
                    "type": "string",
                    "description": "List-only case-insensitive substring matched against window titles and application names. Omit or pass an empty string to include all windows (up to 40)."
                },
                "crop": {
                    "type": "array",
                    "description": "Optional capture rectangle `[left, upper, right, lower]` in screen units, relative to the target's top-left corner. Left/upper are inclusive; right/lower are exclusive. The rectangle must be non-empty and within the target bounds. Applied before image downscaling; omit or pass null for no crop.",
                    "minItems": 4,
                    "maxItems": 4,
                    "items": {
                        "type": "integer",
                        "minimum": 0
                    }
                }
            },
            "additionalProperties": false
        })
    }

    fn execute_inner(
        &self,
        args: &Value,
        workspace: &Path,
        cancel: &CancellationToken,
    ) -> Result<String, String> {
        self.execute_with_outputs_inner(args, workspace, cancel, None)
            .result
    }

    fn execute_with_outputs_inner(
        &self,
        args: &Value,
        workspace: &Path,
        cancel: &CancellationToken,
        _sink: Option<&OutputSink>,
    ) -> ToolOutput {
        let request = match parse_request(args) {
            Ok(request) => request,
            Err(error) => return ToolOutput::new(Err(error)),
        };
        if !matches!(&request.target, Target::List(_))
            && let Some(reason) = vision_refusal()
        {
            return ToolOutput::new(Err(reason));
        }
        match run(request, workspace, cancel) {
            Ok((text, images)) => ToolOutput::with_images(Ok(text), images),
            Err(error) => ToolOutput::new(Err(error)),
        }
    }
}

/// What one call asked for.
#[derive(Debug)]
enum Target {
    /// List monitors and windows, keeping those matching a title/app substring.
    List(Option<String>),
    /// Capture the monitor named by index, name substring, or `"primary"`.
    Monitor(String),
    /// Capture the window with this id.
    Window(u32),
}

/// Parsed arguments: the capture target and optional crop rectangle.
#[derive(Debug)]
struct Request {
    target: Target,
    crop: Option<Crop>,
}

/// Crop rectangle in native screen units from the capture's top-left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Crop {
    left: u32,
    upper: u32,
    right: u32,
    lower: u32,
}

impl fmt::Display for Crop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "({}, {}, {}, {})",
            self.left, self.upper, self.right, self.lower
        )
    }
}

impl Crop {
    fn parse(value: Option<&Value>) -> Result<Option<Self>, String> {
        let Some(value) = value.filter(|value| !value.is_null()) else {
            return Ok(None);
        };
        let invalid = || {
            format!(
                "Invalid crop {value}: expected [left, upper, right, lower] non-negative integers."
            )
        };
        // Strict-mode models stringify arrays and send "null" for an unset field.
        let decoded = match value {
            Value::String(text) if is_unset_text(text) => return Ok(None),
            Value::String(text) => serde_json::from_str::<Value>(text).map_err(|_| invalid())?,
            _ => value.clone(),
        };
        let items = decoded
            .as_array()
            .filter(|items| items.len() == 4)
            .ok_or_else(invalid)?;
        let mut coords = [0_u32; 4];
        for (slot, item) in coords.iter_mut().zip(items) {
            *slot = parse_u32_value(item).ok_or_else(invalid)?;
        }
        let [left, upper, right, lower] = coords;
        let crop = Self {
            left,
            upper,
            right,
            lower,
        };
        if left >= right || upper >= lower {
            return Err(format!(
                "Invalid crop {crop}: expected left < right and upper < lower."
            ));
        }
        Ok(Some(crop))
    }

    /// Reject a crop outside the capture, tolerating a one-unit rounding gap at
    /// the far edges when X11 scale recovery may have reported the size short.
    fn check_bounds(self, (width, height): (u32, u32), rounding_gap: bool) -> Result<(), String> {
        let slack = u32::from(rounding_gap);
        let fits = self.left < width
            && self.upper < height
            && self.right <= width.saturating_add(slack)
            && self.lower <= height.saturating_add(slack);
        if fits {
            return Ok(());
        }
        Err(format!(
            "Crop {self} is outside the {width}x{height} {UNIT} capture (coordinates are screen units from the capture's top-left corner, not image pixels). Retry without `crop` to capture the full image."
        ))
    }

    fn apply(
        self,
        image: RgbaImage,
        native: (u32, u32),
        rounding_gap: bool,
    ) -> Result<RgbaImage, String> {
        self.check_bounds(native, rounding_gap)?;
        let (x, y, width, height) = self.pixel_rect(native, image.dimensions());
        Ok(image::imageops::crop_imm(&image, x, y, width, height).to_image())
    }

    /// The crop's rectangle in capture pixels; crop units differ from pixels on
    /// scaled displays.
    fn pixel_rect(self, native: (u32, u32), pixels: (u32, u32)) -> (u32, u32, u32, u32) {
        let (scale_x, scale_y) = capture_scale(native, pixels);
        let (width, height) = (pixels.0.max(1), pixels.1.max(1));
        let scaled = |value: u32, scale: f64| (f64::from(value) * scale).round() as u32;
        let left = scaled(self.left, scale_x).min(width - 1);
        let upper = scaled(self.upper, scale_y).min(height - 1);
        let right = scaled(self.right, scale_x).clamp(left + 1, width);
        let lower = scaled(self.lower, scale_y).clamp(upper + 1, height);
        (left, upper, right - left, lower - upper)
    }
}

/// A monitor's facts, used to select and describe it without the XCap handle.
struct MonitorFacts {
    name: String,
    friendly: String,
    /// Dimensions and position in native screen units.
    width: u32,
    height: u32,
    position: Option<(i32, i32)>,
    scale: Option<f32>,
    primary: bool,
    /// X11 scale reconstruction can leave the size one unit short.
    rounding_gap: bool,
}

/// One captured picture plus its description and filename label.
struct Capture {
    image: RgbaImage,
    /// The captured target's size in native screen units.
    native: (u32, u32),
    /// Whether `native` can be one unit short from X11 scale truncation.
    rounding_gap: bool,
    target: String,
    label: String,
}

/// A capture's size in native screen units, naming the image pixels when they differ.
fn capture_size_text(native: (u32, u32), pixels: (u32, u32)) -> String {
    let (width, height) = native;
    if native == pixels {
        format!("{width}x{height} {UNIT}")
    } else {
        format!(
            "{width}x{height} {UNIT} captured as {}x{} px",
            pixels.0, pixels.1
        )
    }
}

/// Run a screenshot call: list targets, or capture one and attach it.
fn run(
    request: Request,
    workspace: &Path,
    cancel: &CancellationToken,
) -> Result<(String, Vec<ImageAttachment>), String> {
    let Request { target, crop } = request;
    match target {
        Target::List(filter) => await_worker(
            move |cancel| list_targets(cancel, filter.as_deref()),
            cancel,
            "Screenshot listing",
        )
        .map(|text| (text, Vec::new())),
        Target::Monitor(query) => capture_and_save(
            move |cancel| capture_monitor(&query, cancel),
            crop,
            workspace,
            cancel,
        ),
        Target::Window(id) => capture_and_save(
            move |cancel| capture_window(id, cancel),
            crop,
            workspace,
            cancel,
        ),
    }
}

fn capture_and_save(
    task: impl FnOnce(&CancellationToken) -> Result<Capture, String> + Send + 'static,
    crop: Option<Crop>,
    workspace: &Path,
    cancel: &CancellationToken,
) -> Result<(String, Vec<ImageAttachment>), String> {
    let capture = await_worker(task, cancel, "Screenshot capture")?;
    save_capture(capture, crop, workspace, cancel)
}

/// Run one blocking list/capture task on a worker thread, returning early on
/// cancel or timeout; a timed-out task is detached and cannot be interrupted.
fn await_worker<T: Send + 'static>(
    task: impl FnOnce(&CancellationToken) -> Result<T, String> + Send + 'static,
    cancel: &CancellationToken,
    what: &str,
) -> Result<T, String> {
    let worker_cancel = cancel.clone();
    crate::await_worker(
        move || task(&worker_cancel),
        cancel,
        WORKER_TIMEOUT,
        what,
        DISPLAY_HINT,
    )
}

/// What the call should do: capture one target or list monitors and windows.
enum Action {
    Capture,
    List,
}

impl Action {
    /// Parse `action`; absent, blank, and strict-mode `"null"` mean a capture.
    fn parse(args: &Value) -> Result<Self, String> {
        let Some(value) = args.get("action").filter(|value| !value.is_null()) else {
            return Ok(Self::Capture);
        };
        let text = value.as_str();
        if text.is_some_and(is_unset_text) {
            return Ok(Self::Capture);
        }
        match text.map(str::trim) {
            Some(action) if action.eq_ignore_ascii_case("capture") => Ok(Self::Capture),
            Some(action) if action.eq_ignore_ascii_case("list") => Ok(Self::List),
            _ => Err(format!(
                "Invalid action {value}: expected \"capture\" or \"list\"."
            )),
        }
    }
}

fn parse_request(args: &Value) -> Result<Request, String> {
    if !args.is_object() {
        return Err("Invalid screenshot arguments: expected a JSON object.".into());
    }
    for (legacy, hint) in [
        ("window", "pass the numeric window id as `window_id`"),
        ("list", "pass action=\"list\" (optionally with `filter`)"),
    ] {
        if args.get(legacy).is_some_and(|value| !value.is_null()) {
            return Err(format!("`{legacy}` is not supported; {hint}."));
        }
    }
    match Action::parse(args)? {
        // A listing ignores every capture argument.
        Action::List => Ok(Request {
            target: Target::List(arg_text(args, "filter")),
            crop: None,
        }),
        Action::Capture => {
            let crop = Crop::parse(args.get("crop"))?;
            // `window_id` wins over the default or an explicit `monitor`.
            let target = match parse_window_id(args.get("window_id"))? {
                Some(id) => Target::Window(id),
                None => Target::Monitor(
                    arg_text(args, "monitor").unwrap_or_else(|| "primary".to_string()),
                ),
            };
            Ok(Request { target, crop })
        }
    }
}

/// An optional string target; blanks and strict-mode `"null"` mean absent.
fn arg_text(args: &Value, key: &str) -> Option<String> {
    match args.get(key)? {
        Value::String(text) => (!is_unset_text(text)).then(|| text.trim().to_string()),
        Value::Number(id) => Some(id.to_string()),
        _ => None,
    }
}

/// Refuse a capture for a model that cannot consume pictures; listing stays allowed.
fn vision_refusal() -> Option<String> {
    let route = current_tab_number().and_then(route_images)?;
    (!route.vision).then(|| {
        format!(
            "Cannot take a screenshot: model \"{}\" does not accept image input; switch to an image-capable model",
            route.model_id
        )
    })
}

fn monitor_facts(monitor: &Monitor) -> MonitorFacts {
    let geometry = monitor_geometry(monitor);
    MonitorFacts {
        name: monitor.name().unwrap_or_default(),
        friendly: monitor.friendly_name().unwrap_or_default(),
        width: geometry.width,
        height: geometry.height,
        position: geometry.position,
        scale: geometry.scale,
        primary: monitor.is_primary().unwrap_or(false),
        rounding_gap: geometry.rounding_gap,
    }
}

fn monitor_name(facts: &MonitorFacts) -> &str {
    if !facts.friendly.is_empty() {
        &facts.friendly
    } else if !facts.name.is_empty() {
        &facts.name
    } else {
        "unknown monitor"
    }
}

/// List all monitors and windows (optionally filtered by window name).
fn list_targets(cancel: &CancellationToken, window_filter: Option<&str>) -> Result<String, String> {
    if cancel.is_cancelled() {
        return Err(CANCEL_REASON.into());
    }
    let monitors =
        Monitor::all().map_err(|error| format!("Failed to enumerate monitors: {error}"))?;
    if cancel.is_cancelled() {
        return Err(CANCEL_REASON.into());
    }
    let monitor_facts: Vec<MonitorFacts> = monitors.iter().map(monitor_facts).collect();
    let windows = match Window::all() {
        Ok(windows) => {
            let facts: Vec<WindowFacts> = windows.iter().map(window_facts).collect();
            match window_filter {
                Some(filter) => format_windows_matching(&facts, filter, cancel),
                None => format_windows(&facts, cancel),
            }
        }
        Err(error) => format!(
            "{}:\n  (failed to enumerate: {error})",
            window_list_header(window_filter)
        ),
    };
    Ok(format!("{}\n\n{windows}", format_monitors(&monitor_facts)))
}

fn format_monitors(facts: &[MonitorFacts]) -> String {
    if facts.is_empty() {
        return "Monitors:\n  (none found)".into();
    }
    let mut lines = vec!["Monitors:".to_string()];
    lines.extend(
        facts
            .iter()
            .enumerate()
            .map(|(index, facts)| monitor_line(index, facts)),
    );
    lines.join("\n")
}

fn monitor_line(index: usize, facts: &MonitorFacts) -> String {
    let mut line = format!(
        "  [{index}] \"{}\" {}x{} {UNIT}",
        monitor_name(facts),
        facts.width,
        facts.height
    );
    line.push_str(&position_text(facts.position));
    if let Some(scale) = facts.scale {
        line.push_str(&format!(", scale {scale:.2}"));
    }
    if facts.primary {
        line.push_str(", primary");
    }
    line
}

fn capture_monitor(query: &str, cancel: &CancellationToken) -> Result<Capture, String> {
    if cancel.is_cancelled() {
        return Err(CANCEL_REASON.into());
    }
    let monitors =
        Monitor::all().map_err(|error| format!("Failed to enumerate monitors: {error}"))?;
    if monitors.is_empty() {
        return Err("No monitors found.".into());
    }
    let facts: Vec<MonitorFacts> = monitors.iter().map(monitor_facts).collect();
    let index = select_monitor(&facts, query)?;
    if cancel.is_cancelled() {
        return Err(CANCEL_REASON.into());
    }
    let selected = &facts[index];
    let image = monitors[index].capture_image().map_err(|error| {
        format!(
            "Failed to capture monitor {index} \"{}\": {error}",
            monitor_name(selected)
        )
    })?;
    check_image(&image)?;
    let native = (selected.width, selected.height);
    Ok(Capture {
        label: format!("monitor-{index}"),
        target: format!(
            "monitor {index} \"{}\"{}, {}",
            monitor_name(selected),
            position_text(selected.position),
            capture_size_text(native, image.dimensions())
        ),
        native,
        rounding_gap: selected.rounding_gap,
        image,
    })
}

fn capture_window(id: u32, cancel: &CancellationToken) -> Result<Capture, String> {
    if cancel.is_cancelled() {
        return Err(CANCEL_REASON.into());
    }
    let windows = Window::all().map_err(|error| format!("Failed to enumerate windows: {error}"))?;
    let facts: Vec<WindowFacts> = windows.iter().map(window_facts).collect();
    let index = select_window(&facts, id, cancel)?;
    if cancel.is_cancelled() {
        return Err(CANCEL_REASON.into());
    }
    let selected = &facts[index];
    let image = windows[index].capture_image().map_err(|error| {
        format!(
            "Failed to capture window \"{}\": {error}",
            window_title(selected)
        )
    })?;
    check_image(&image)?;
    let native = (selected.width, selected.height);
    Ok(Capture {
        label: format!("window-{}", sanitize_label(window_title(selected))),
        target: format!(
            "window \"{}\" (id {}{}){}, {}",
            window_title(selected),
            selected.id,
            app_text(selected),
            position_text(selected.position),
            capture_size_text(native, image.dimensions())
        ),
        native,
        rounding_gap: false,
        image,
    })
}

fn check_image(image: &RgbaImage) -> Result<(), String> {
    if image.width() == 0 || image.height() == 0 {
        return Err(
            "The screen capture is empty (0x0); the display may be locked or unavailable.".into(),
        );
    }
    Ok(())
}

fn select_monitor(facts: &[MonitorFacts], query: &str) -> Result<usize, String> {
    if let Ok(index) = query.parse::<usize>() {
        return if index < facts.len() {
            Ok(index)
        } else {
            Err(format!(
                "Monitor index {index} is out of range (0..={}).\n{}",
                facts.len().saturating_sub(1),
                format_monitors(facts)
            ))
        };
    }
    if query.eq_ignore_ascii_case("primary") {
        return Ok(facts.iter().position(|facts| facts.primary).unwrap_or(0));
    }
    let lower = query.to_lowercase();
    let matches: Vec<usize> = facts
        .iter()
        .enumerate()
        .filter(|(_, facts)| {
            facts.friendly.to_lowercase().contains(&lower)
                || facts.name.to_lowercase().contains(&lower)
        })
        .map(|(index, _)| index)
        .collect();
    match matches.as_slice() {
        [only] => Ok(*only),
        [] => Err(format!(
            "No monitor matched \"{query}\".\n{}",
            format_monitors(facts)
        )),
        _ => {
            let candidates: Vec<String> = matches
                .iter()
                .map(|&index| monitor_line(index, &facts[index]))
                .collect();
            Err(format!(
                "Multiple monitors match \"{query}\":\n{}\nPass the 0-based index instead.",
                candidates.join("\n")
            ))
        }
    }
}

fn select_window(
    facts: &[WindowFacts],
    id: u32,
    cancel: &CancellationToken,
) -> Result<usize, String> {
    let Some(index) = facts.iter().position(|facts| facts.id == id) else {
        return Err(format!(
            "No window with id {id}; current windows:\n{}",
            format_windows(facts, cancel)
        ));
    };
    let window = &facts[index];
    if window.is_minimized() {
        return Err(format!(
            "Window \"{}\" (id {}) is minimized; restore it before capturing.",
            window_title(window),
            window.id
        ));
    }
    Ok(index)
}

fn save_capture(
    capture: Capture,
    crop: Option<Crop>,
    workspace: &Path,
    cancel: &CancellationToken,
) -> Result<(String, Vec<ImageAttachment>), String> {
    if cancel.is_cancelled() {
        return Err(CANCEL_REASON.into());
    }
    let Capture {
        mut image,
        native,
        rounding_gap,
        mut target,
        label,
    } = capture;
    if let Some(crop) = crop {
        image = crop.apply(image, native, rounding_gap)?;
        let (width, height) = (crop.right - crop.left, crop.lower - crop.upper);
        target.push_str(&format!(", cropped to {crop} ({width}x{height} {UNIT})"));
    }
    let dir = workspace.join(SCREENSHOT_DIR);
    std::fs::create_dir_all(&dir)
        .map_err(|error| format!("Failed to create {}: {error}", dir.display()))?;
    let path = unique_image_path(&dir, &label);
    image
        .save(&path)
        .map_err(|error| format!("Failed to save screenshot to {}: {error}", path.display()))?;

    let display = make_workspace_relative(&path, workspace);
    let budget = current_tab_number()
        .and_then(route_images)
        .map(|route| route.budget)
        .unwrap_or_else(|| ImageBudget::from_limits(&tool_limits()));
    let prepared = prepare_for_request(&path, &display, &budget)?;
    let attachment = ImageAttachment::from_prepared(display, prepared);
    let text = format!("{}\nCaptured {target}.", attachment.result_text());
    Ok((text, vec![attachment]))
}

/// A filename-safe, length-bounded version of a window title or app name.
fn sanitize_label(raw: &str) -> String {
    let label: String = raw
        .chars()
        .take(MAX_LABEL_CHARS)
        .map(|ch| {
            if ch.is_alphanumeric() || matches!(ch, '-' | '_') {
                ch
            } else {
                '-'
            }
        })
        .collect();
    let label = label
        .split('-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if label.is_empty() {
        "screenshot".to_string()
    } else {
        label
    }
}
