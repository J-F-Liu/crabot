//! Send GUI mouse and keyboard input with enigo.

use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use enigo::{Axis, Button, Direction, Enigo, Key, Keyboard, Mouse, Settings};
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::focus::resolve_window;
use crate::notice;
use crate::{
    ActionSpec, CANCEL_REASON, Tool, action_failure, actions_schema, cancelled_action,
    count_actions, focused_window_id, lock_or_cancel, move_pointer, parse_action_list,
    parse_window_id, pointer_location, remaining_actions, sleep_or_cancel,
};

/// Most actions accepted in one call.
const MAX_ACTIONS: usize = 200;
/// Longest single wait.
const MAX_WAIT_MS: u64 = 30_000;
/// Longest cumulative wait in one call.
const MAX_TOTAL_WAIT_MS: u64 = 120_000;
/// Longest text typed in one call.
const MAX_TEXT_CHARS: usize = 2_000;
/// Most keys held together in one chord.
const MAX_CHORD_KEYS: usize = 8;
/// Largest single scroll distance, in wheel notches.
const MAX_SCROLL: u32 = 100;
/// Pause after moving so hover effects settle before a click or drag press.
const MOVE_SETTLE: Duration = Duration::from_millis(10);
/// Settle after raising a window; apps like VS Code drop the click that activates them.
const RAISE_SETTLE: Duration = Duration::from_millis(150);
/// Gap between the two clicks of a double-click.
const DOUBLE_CLICK_GAP: Duration = Duration::from_millis(40);
/// Gesture time before the travel-dependent term.
const DRAG_BASE_MS: f64 = 120.0;
/// Extra gesture time per pixel of travel.
const DRAG_MS_PER_PX: f64 = 0.6;
/// Shortest drag gesture; a faster one reads as a click.
const DRAG_MIN_MS: f64 = 180.0;
/// Longest drag gesture, so a long drag stays responsive.
const DRAG_MAX_MS: f64 = 900.0;
/// Target pause between interpolated drag steps.
const DRAG_STEP_MS: u64 = 8;
/// Most interpolated steps one drag may use, bounding long gestures.
const DRAG_MAX_STEPS: u64 = 200;
/// Error when neither a target window nor an action is supplied.
const MISSING_TARGET: &str = "Provide at least one action or a `window_id`.";
/// Top-level `send_input` arguments.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    window_id: Option<Value>,
    actions: Option<Value>,
}

const ACTIONS: &[ActionSpec] = &[
    ActionSpec {
        kind: "click",
        description: "Move the pointer to `(x, y)` and left-click.",
        required: &["x", "y"],
        optional: &[],
    },
    ActionSpec {
        kind: "double_click",
        description: "Move the pointer to `(x, y)` and double-click with the left button.",
        required: &["x", "y"],
        optional: &[],
    },
    ActionSpec {
        kind: "right_click",
        description: "Move the pointer to `(x, y)` and right-click.",
        required: &["x", "y"],
        optional: &[],
    },
    ActionSpec {
        kind: "move_to",
        description: "Move the pointer to `(x, y)` without clicking.",
        required: &["x", "y"],
        optional: &[],
    },
    ActionSpec {
        kind: "scroll",
        description: "Move the pointer to `(x, y)`, then scroll vertically and/or horizontally. At least one delta must be non-zero.",
        required: &["x", "y", "delta_y"],
        optional: &["delta_x"],
    },
    ActionSpec {
        kind: "drag",
        description: "Hold `button` at `(from_x, from_y)`, drag to `(to_x, to_y)`, and release.",
        required: &["from_x", "from_y", "to_x", "to_y"],
        optional: &["button"],
    },
    ActionSpec {
        kind: "type_text",
        description: "Type `text` into the focused control; newlines and tabs are sent as Enter and Tab.",
        required: &["text"],
        optional: &[],
    },
    ActionSpec {
        kind: "press_key",
        description: "Press all `keys` together as a chord, then release them in reverse order, e.g. `[\"CTRL\", \"O\"]`.",
        required: &["keys"],
        optional: &[],
    },
    ActionSpec {
        kind: "wait",
        description: "Wait `duration_ms` before continuing to the next action.",
        required: &["duration_ms"],
        optional: &[],
    },
];

/// Serializes GUI input across session tabs and sub-agents.
static INPUT_LOCK: Mutex<()> = Mutex::new(());

pub struct SendInputTool;

impl Tool for SendInputTool {
    fn name(&self) -> &str {
        "send_input"
    }

    fn description(&self) -> &str {
        "Execute ordered mouse and keyboard actions: clicks, pointer movement, scrolling, drags, typing, key chords, and waits. Take a `screenshot` first to choose coordinates. Coordinates are absolute across all monitors in pixels on Windows/Linux and points on macOS, matching `screenshot` geometry. Pass `window_id` from `screenshot` or `process` `wait_window` to activate the target before input; screenshots alone do not change focus. Without `window_id`, input goes to the currently focused window and the result reports that window's id, plus the new foreground when the actions move it. An empty `actions` array with `window_id` activates the window without sending input."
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
        let _guard = lock_or_cancel(&INPUT_LOCK, cancel)?;

        // Resolve first so a missing window never initializes input permissions.
        let target = window_id.map(|id| resolve_window(id, cancel)).transpose()?;

        if actions.is_empty() {
            let Some(target) = target else {
                return Err(MISSING_TARGET.into());
            };
            return Ok(target.focus(cancel)?.line);
        }

        let mut enigo = Enigo::new(&Settings::default()).map_err(|error| {
            format!(
                "Failed to initialize GUI input: {error}. macOS requires Accessibility permission; \
                 Linux requires an X11 or XWayland display."
            )
        })?;

        // Focus before actions so typing and shortcuts reach the window.
        let focused = target
            .as_ref()
            .map(|target| target.focus(cancel))
            .transpose()?;
        // Announce the input on screen; the countdown ends right before the first action.
        let rect = focused.as_ref().and_then(|focused| focused.rect);
        // Window rectangles and pointer coordinates share the native screen units.
        let pointer = pointer_location(&enigo);
        let _notice = notice::show(notice::frames_for(rect, pointer), cancel)?;
        // Showing the frame must not leave another window holding the focus.
        if let Some(target) = target.as_ref() {
            target.raise(cancel)?;
            sleep_or_cancel(RAISE_SETTLE, cancel)?;
        }
        // Report the foreground before and after untargeted input.
        let untargeted = target.is_none();
        let before = untargeted.then(|| focused_window_id(cancel)).flatten();

        perform_actions(&actions, &mut enigo, cancel)?;

        let after = untargeted.then(|| focused_window_id(cancel)).flatten();
        let mut report = Vec::new();
        if let Some(focused) = focused.as_ref()
            && focused.restored
        {
            report.push(focused.line.clone());
        }
        if untargeted {
            report.extend(foreground_lines(before, after));
        }
        report.push(format!(
            "Executed {} successfully.",
            count_actions(actions.len())
        ));
        Ok(report.join("\n"))
    }
}

/// Report the initial foreground and any subsequent focus change.
fn foreground_lines(before: Option<u32>, after: Option<u32>) -> Vec<String> {
    let mut lines = vec![match before {
        Some(id) => format!("Foreground window id {id}."),
        None => "Could not determine the foreground window id; pass `window_id` to target a \
                 window explicitly."
            .to_string(),
    }];
    if after != before {
        lines.push(match after {
            Some(id) => format!("Foreground window changed to id {id}."),
            None => "Could not determine the foreground window id after the actions.".to_string(),
        });
    }
    lines
}

/// Run actions in order, stopping at the first failure or cancel.
fn perform_actions(
    actions: &[Action],
    enigo: &mut Enigo,
    cancel: &CancellationToken,
) -> Result<(), String> {
    for (index, action) in actions.iter().enumerate() {
        let result = if cancel.is_cancelled() {
            Err(CANCEL_REASON.into())
        } else {
            action.perform(enigo, cancel)
        };
        if let Err(error) = result {
            // A cancel is a stop, not an action failure.
            let report = if cancel.is_cancelled() {
                cancelled_action(index, action.kind(), &error)
            } else {
                action_failure(index, action.kind(), &error)
            };
            return Err(format!("{report}\n{}", remaining_actions(index)));
        }
        tracing::debug!(action = %action.summary(), "send_input action");
    }
    Ok(())
}

/// The `actions` array as a tagged union; each variant declares only its fields.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Action {
    Click {
        x: i32,
        y: i32,
    },
    DoubleClick {
        x: i32,
        y: i32,
    },
    RightClick {
        x: i32,
        y: i32,
    },
    MoveTo {
        x: i32,
        y: i32,
    },
    Scroll {
        x: i32,
        y: i32,
        delta_y: i32,
        #[serde(default, deserialize_with = "nullable_default")]
        delta_x: i32,
    },
    Drag {
        from_x: i32,
        from_y: i32,
        to_x: i32,
        to_y: i32,
        #[serde(default, deserialize_with = "nullable_default")]
        button: MouseButton,
    },
    TypeText {
        text: String,
    },
    PressKey {
        #[serde(deserialize_with = "deserialize_keys")]
        keys: Vec<Key>,
    },
    Wait {
        duration_ms: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
enum MouseButton {
    #[default]
    Left,
    Middle,
    Right,
}

impl MouseButton {
    fn label(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Middle => "middle",
            Self::Right => "right",
        }
    }

    fn enigo(self) -> Button {
        match self {
            Self::Left => Button::Left,
            Self::Middle => Button::Middle,
            Self::Right => Button::Right,
        }
    }
}

/// Accept `null` for a field that defaults when omitted.
fn nullable_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

/// Parse `["CTRL", "O"]` into enigo keys during deserialization.
fn deserialize_keys<'de, D>(deserializer: D) -> Result<Vec<Key>, D::Error>
where
    D: Deserializer<'de>,
{
    let names = Vec::<String>::deserialize(deserializer)?;
    if names.is_empty() {
        return Err(serde::de::Error::custom(
            "press_key requires at least one key.",
        ));
    }
    if names.len() > MAX_CHORD_KEYS {
        return Err(serde::de::Error::custom(format!(
            "press_key accepts at most {MAX_CHORD_KEYS} keys per chord."
        )));
    }
    names
        .iter()
        .map(|name| parse_key(name).map_err(serde::de::Error::custom))
        .collect()
}

impl Action {
    /// Schema `type` of this action, without its parameters.
    fn kind(&self) -> &'static str {
        match self {
            Self::Click { .. } => "click",
            Self::DoubleClick { .. } => "double_click",
            Self::RightClick { .. } => "right_click",
            Self::MoveTo { .. } => "move_to",
            Self::Scroll { .. } => "scroll",
            Self::Drag { .. } => "drag",
            Self::TypeText { .. } => "type_text",
            Self::PressKey { .. } => "press_key",
            Self::Wait { .. } => "wait",
        }
    }

    /// Validate this action; waits return their duration so callers can sum them.
    fn validate(&self) -> Result<Option<Duration>, String> {
        match self {
            Self::Scroll {
                delta_y, delta_x, ..
            } => {
                if *delta_y == 0 && *delta_x == 0 {
                    return Err("scroll requires a non-zero delta_y or delta_x.".into());
                }
                if delta_y.unsigned_abs() > MAX_SCROLL || delta_x.unsigned_abs() > MAX_SCROLL {
                    return Err(format!(
                        "scroll deltas are limited to ±{MAX_SCROLL} wheel notches."
                    ));
                }
                Ok(None)
            }
            Self::TypeText { text } => {
                if text.contains('\0') {
                    return Err("type_text cannot contain NUL characters.".into());
                }
                let chars = text.chars().count();
                if chars > MAX_TEXT_CHARS {
                    return Err(format!(
                        "type_text has {chars} characters; the limit is {MAX_TEXT_CHARS}."
                    ));
                }
                Ok(None)
            }
            Self::Wait { duration_ms } => {
                if *duration_ms > MAX_WAIT_MS {
                    return Err(format!("wait duration_ms is limited to {MAX_WAIT_MS}."));
                }
                Ok(Some(Duration::from_millis(*duration_ms)))
            }
            _ => Ok(None),
        }
    }

    fn summary(&self) -> String {
        match self {
            Self::Click { x, y } => format!("click ({x}, {y})"),
            Self::DoubleClick { x, y } => format!("double_click ({x}, {y})"),
            Self::RightClick { x, y } => format!("right_click ({x}, {y})"),
            Self::MoveTo { x, y } => format!("move_to ({x}, {y})"),
            Self::Scroll {
                x,
                y,
                delta_y,
                delta_x,
            } => format!("scroll ({x}, {y}) dy={delta_y} dx={delta_x}"),
            Self::Drag {
                from_x,
                from_y,
                to_x,
                to_y,
                button,
            } => format!(
                "drag {} ({from_x}, {from_y}) -> ({to_x}, {to_y})",
                button.label()
            ),
            Self::TypeText { text } => format!("type_text ({} chars)", text.chars().count()),
            Self::PressKey { keys } => {
                let names: Vec<String> = keys.iter().map(|key| format!("{key:?}")).collect();
                format!("press_key [{}]", names.join(", "))
            }
            Self::Wait { duration_ms } => format!("wait {duration_ms} ms"),
        }
    }

    fn perform(&self, enigo: &mut Enigo, cancel: &CancellationToken) -> Result<(), String> {
        match self {
            Self::Click { x, y } => click(enigo, *x, *y, Button::Left, cancel),
            Self::DoubleClick { x, y } => double_click(enigo, *x, *y, cancel),
            Self::RightClick { x, y } => click(enigo, *x, *y, Button::Right, cancel),
            Self::MoveTo { x, y } => move_pointer(enigo, *x, *y),
            Self::Scroll {
                x,
                y,
                delta_y,
                delta_x,
            } => {
                move_pointer(enigo, *x, *y)?;
                sleep_or_cancel(MOVE_SETTLE, cancel)?;
                scroll(enigo, *delta_y, Axis::Vertical)?;
                scroll(enigo, *delta_x, Axis::Horizontal)
            }
            Self::Drag {
                from_x,
                from_y,
                to_x,
                to_y,
                button,
            } => drag(enigo, (*from_x, *from_y), (*to_x, *to_y), *button, cancel),
            Self::TypeText { text } => type_text(enigo, text, cancel),
            Self::PressKey { keys } => press_chord(enigo, keys),
            Self::Wait { duration_ms } => {
                sleep_or_cancel(Duration::from_millis(*duration_ms), cancel)
            }
        }
    }
}

/// One validated call: the window to focus and the actions to run.
#[derive(Debug)]
struct Prepared {
    window_id: Option<u32>,
    actions: Vec<Action>,
}

/// Parse and validate the arguments before any input runs.
fn prepare(args: &Value) -> Result<Prepared, String> {
    let args = Args::deserialize(args)
        .map_err(|error| format!("Invalid send_input arguments: {error}"))?;
    let window_id = parse_window_id(args.window_id.as_ref())?;
    let actions: Vec<Action> = parse_action_list(ACTIONS, args.actions.as_ref())?;
    if actions.is_empty() && window_id.is_none() {
        return Err(MISSING_TARGET.into());
    }
    if actions.len() > MAX_ACTIONS {
        return Err(format!(
            "`actions` has {} items; the limit is {MAX_ACTIONS}.",
            actions.len()
        ));
    }

    let mut total_wait = Duration::ZERO;
    for action in &actions {
        if let Some(wait) = action.validate()? {
            total_wait += wait;
            if total_wait > Duration::from_millis(MAX_TOTAL_WAIT_MS) {
                return Err(format!(
                    "Total wait exceeds the {MAX_TOTAL_WAIT_MS} ms limit."
                ));
            }
        }
    }
    Ok(Prepared { window_id, actions })
}

/// Key names listed when `press_key` gets an unknown key.
#[cfg(not(target_os = "macos"))]
const KEY_NAMES: &str = "CTRL, SHIFT, ALT, META, ENTER, ESC, TAB, SPACE, BACKSPACE, DELETE, \
                         INSERT, HOME, END, PAGEUP, PAGEDOWN, UP, DOWN, LEFT, or RIGHT";
/// Key names listed when `press_key` gets an unknown key; macOS has no Insert.
#[cfg(target_os = "macos")]
const KEY_NAMES: &str = "CTRL, SHIFT, ALT, META, ENTER, ESC, TAB, SPACE, BACKSPACE, DELETE, \
                         HOME, END, PAGEUP, PAGEDOWN, UP, DOWN, LEFT, or RIGHT";

/// Parse one key name or single character.
fn parse_key(raw: &str) -> Result<Key, String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err("press_key contains an empty key name.".into());
    }
    let upper = name.to_ascii_uppercase();
    let key = match upper.as_str() {
        "CTRL" | "CONTROL" => Key::Control,
        "SHIFT" => Key::Shift,
        "ALT" | "OPTION" => Key::Alt,
        "META" | "CMD" | "COMMAND" | "SUPER" | "WIN" | "WINDOWS" | "GUI" => Key::Meta,
        "ENTER" | "RETURN" => Key::Return,
        "ESC" | "ESCAPE" => Key::Escape,
        "TAB" => Key::Tab,
        "SPACE" => Key::Space,
        "BACKSPACE" | "BACK" => Key::Backspace,
        "DELETE" | "DEL" => Key::Delete,
        "HOME" => Key::Home,
        "END" => Key::End,
        "PAGEUP" | "PAGE_UP" | "PGUP" => Key::PageUp,
        "PAGEDOWN" | "PAGE_DOWN" | "PGDN" => Key::PageDown,
        "UP" | "UPARROW" | "ARROWUP" => Key::UpArrow,
        "DOWN" | "DOWNARROW" | "ARROWDOWN" => Key::DownArrow,
        "LEFT" | "LEFTARROW" | "ARROWLEFT" => Key::LeftArrow,
        "RIGHT" | "RIGHTARROW" | "ARROWRIGHT" => Key::RightArrow,
        "CAPSLOCK" | "CAPS" => Key::CapsLock,
        "INSERT" | "INS" => insert_key()?,
        _ => {
            if let Some(key) = function_key(&upper) {
                key
            } else if let Some(ch) = single_char(name) {
                character_key(ch)
            } else {
                return Err(format!(
                    "Unknown key \"{raw}\". Use a single character, F1-F20, or a name such as \
                     {KEY_NAMES}."
                ));
            }
        }
    };
    Ok(key)
}

/// The Insert key, which enigo provides on Windows and Linux only.
#[cfg(not(target_os = "macos"))]
fn insert_key() -> Result<Key, String> {
    Ok(Key::Insert)
}

/// Report Insert as unsupported instead of as an unknown name.
#[cfg(target_os = "macos")]
fn insert_key() -> Result<Key, String> {
    Err("INSERT is not available on macOS; Mac keyboards have no Insert key.".into())
}

fn function_key(name: &str) -> Option<Key> {
    const F_KEYS: [Key; 20] = [
        Key::F1,
        Key::F2,
        Key::F3,
        Key::F4,
        Key::F5,
        Key::F6,
        Key::F7,
        Key::F8,
        Key::F9,
        Key::F10,
        Key::F11,
        Key::F12,
        Key::F13,
        Key::F14,
        Key::F15,
        Key::F16,
        Key::F17,
        Key::F18,
        Key::F19,
        Key::F20,
    ];
    let number: usize = name.strip_prefix('F')?.parse().ok()?;
    F_KEYS.get(number.checked_sub(1)?).copied()
}

fn single_char(name: &str) -> Option<char> {
    let mut chars = name.chars();
    match (chars.next(), chars.next()) {
        (Some(ch), None) => Some(ch),
        _ => None,
    }
}

/// Letters are lowercased so `["CTRL", "O"]` reads as a shortcut, not Shift+O.
fn character_key(ch: char) -> Key {
    match ch {
        '\n' | '\r' => Key::Return,
        '\t' => Key::Tab,
        ' ' => Key::Space,
        _ if ch.is_ascii_alphabetic() => Key::Unicode(ch.to_ascii_lowercase()),
        _ => Key::Unicode(ch),
    }
}

fn click(
    enigo: &mut Enigo,
    x: i32,
    y: i32,
    button: Button,
    cancel: &CancellationToken,
) -> Result<(), String> {
    move_pointer(enigo, x, y)?;
    sleep_or_cancel(MOVE_SETTLE, cancel)?;
    click_button(enigo, button)
}

fn double_click(
    enigo: &mut Enigo,
    x: i32,
    y: i32,
    cancel: &CancellationToken,
) -> Result<(), String> {
    click(enigo, x, y, Button::Left, cancel)?;
    sleep_or_cancel(DOUBLE_CLICK_GAP, cancel)?;
    click_button(enigo, Button::Left)
}

fn click_button(enigo: &mut Enigo, button: Button) -> Result<(), String> {
    enigo
        .button(button, Direction::Click)
        .map_err(|error| format!("mouse click failed: {error}"))
}

fn scroll(enigo: &mut Enigo, length: i32, axis: Axis) -> Result<(), String> {
    if length == 0 {
        return Ok(());
    }
    enigo
        .scroll(length, axis)
        .map_err(|error| format!("scroll failed: {error}"))
}

fn drag(
    enigo: &mut Enigo,
    from: (i32, i32),
    to: (i32, i32),
    button: MouseButton,
    cancel: &CancellationToken,
) -> Result<(), String> {
    let (from_x, from_y) = from;
    let (to_x, to_y) = to;
    move_pointer(enigo, from_x, from_y)?;
    sleep_or_cancel(MOVE_SETTLE, cancel)?;
    let button = button.enigo();
    enigo
        .button(button, Direction::Press)
        .map_err(|error| format!("drag press at ({from_x}, {from_y}) failed: {error}"))?;

    // Release even when the move is cancelled or fails, so the button is not left down.
    let moved = drag_steps(enigo, from, to, cancel);
    let released = enigo
        .button(button, Direction::Release)
        .map_err(|error| format!("drag release at ({to_x}, {to_y}) failed: {error}"));
    match (moved, released) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(moved), Ok(())) => Err(moved),
        (Ok(()), Err(released)) => Err(released),
        (Err(moved), Err(released)) => Err(format!("{moved}; {released}")),
    }
}

/// Move in small increments so drag-aware applications see motion events.
fn drag_steps(
    enigo: &mut Enigo,
    from: (i32, i32),
    to: (i32, i32),
    cancel: &CancellationToken,
) -> Result<(), String> {
    let (from_x, from_y) = from;
    let (to_x, to_y) = to;
    let dx = i64::from(to_x) - i64::from(from_x);
    let dy = i64::from(to_y) - i64::from(from_y);
    let (steps, duration) = drag_timing(dx.abs().max(dy.abs()));
    let start = Instant::now();
    for step in 1..=steps {
        if cancel.is_cancelled() {
            return Err(CANCEL_REASON.into());
        }
        let x = (i64::from(from_x) + dx * step / steps) as i32;
        let y = (i64::from(from_y) + dy * step / steps) as i32;
        move_pointer(enigo, x, y)?;
        if step < steps {
            // Pace from the gesture start so a slow step never stretches the drag.
            let deadline = start + duration * step as u32 / steps as u32;
            let remaining = deadline.saturating_duration_since(Instant::now());
            sleep_or_cancel(remaining, cancel)?;
        }
    }
    Ok(())
}

/// Human-ish gesture pacing: a distance-scaled duration split into small steps.
fn drag_timing(distance: i64) -> (i64, Duration) {
    let ms = DRAG_BASE_MS + DRAG_MS_PER_PX * distance as f64;
    let ms = ms.clamp(DRAG_MIN_MS, DRAG_MAX_MS).round() as u64;
    let steps = (ms / DRAG_STEP_MS).clamp(1, DRAG_MAX_STEPS) as i64;
    (steps, Duration::from_millis(ms))
}

fn type_text(enigo: &mut Enigo, text: &str, cancel: &CancellationToken) -> Result<(), String> {
    let mut chunk = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if cancel.is_cancelled() {
            return Err(CANCEL_REASON.into());
        }
        match ch {
            '\r' | '\n' => {
                if ch == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                flush_text(enigo, &mut chunk)?;
                press_once(enigo, Key::Return, "Return")?;
            }
            '\t' => {
                flush_text(enigo, &mut chunk)?;
                press_once(enigo, Key::Tab, "Tab")?;
            }
            _ => {
                chunk.push(ch);
                if chunk.len() >= 512 {
                    flush_text(enigo, &mut chunk)?;
                }
            }
        }
    }
    flush_text(enigo, &mut chunk)
}

fn flush_text(enigo: &mut Enigo, chunk: &mut String) -> Result<(), String> {
    if chunk.is_empty() {
        return Ok(());
    }
    let text = std::mem::take(chunk);
    enigo
        .text(&text)
        .map_err(|error| format!("typing text failed: {error}"))
}

fn press_once(enigo: &mut Enigo, key: Key, name: &str) -> Result<(), String> {
    enigo
        .key(key, Direction::Click)
        .map_err(|error| format!("typing {name} failed: {error}"))
}

fn press_chord(enigo: &mut Enigo, keys: &[Key]) -> Result<(), String> {
    for (pressed, key) in keys.iter().enumerate() {
        if let Err(error) = enigo.key(*key, Direction::Press) {
            let release = release_keys(enigo, &keys[..pressed]);
            return Err(match release {
                Ok(()) => format!("pressing {key:?} failed: {error}"),
                Err(release_error) => {
                    format!("pressing {key:?} failed: {error}; {release_error}")
                }
            });
        }
    }
    release_keys(enigo, keys)
}

fn release_keys(enigo: &mut Enigo, keys: &[Key]) -> Result<(), String> {
    let mut first_error = None;
    for key in keys.iter().rev() {
        if let Err(error) = enigo.key(*key, Direction::Release)
            && first_error.is_none()
        {
            first_error = Some(format!("releasing {key:?} failed: {error}"));
        }
    }
    match first_error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

fn build_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "window_id": {
                "type": "integer",
                "description": "Window to activate before running actions, identified by an ID from `screenshot` or `process` `wait_window`; accepts a number or numeric string. If omitted, actions use the current focus and the result reports the foreground window's id, plus the new foreground when the actions move it. Required with an empty `actions` array to activate a window without input."
            },
            "actions": actions_schema(
                ACTIONS,
                "Ordered actions to execute. Each item has a `type` and only that action's fields. With `window_id`, an empty array activates the window without sending input.",
                None,
                MAX_ACTIONS,
                |_, field| field_schema(field),
            )
        },
        "additionalProperties": false
    })
}

fn field_schema(field: &str) -> Value {
    match field {
        "x" | "from_x" | "to_x" => integer("Absolute screen X coordinate across all monitors."),
        "y" | "from_y" | "to_y" => integer("Absolute screen Y coordinate across all monitors."),
        "delta_y" => {
            integer("Vertical wheel notches; positive scrolls down and negative scrolls up.")
        }
        "delta_x" => json!({
            "type": "integer",
            "default": 0,
            "description": "Horizontal wheel notches; positive scrolls right and negative scrolls left."
        }),
        "button" => json!({
            "type": "string",
            "enum": ["left", "right", "middle"],
            "default": "left",
            "description": "Mouse button to hold while dragging. Defaults to `left`."
        }),
        "text" => json!({
            "type": "string",
            "description": format!("Text to enter into the focused control, including newlines and tabs. Maximum {MAX_TEXT_CHARS} characters.")
        }),
        "keys" => json!({
            "type": "array",
            "description": "Keys to press together: modifiers (CTRL, SHIFT, ALT, META), ENTER, ESC, TAB, SPACE, BACKSPACE, DELETE, navigation keys, F1-F20, or single characters.",
            "minItems": 1,
            "maxItems": MAX_CHORD_KEYS,
            "items": {"type": "string"}
        }),
        "duration_ms" => json!({
            "type": "integer",
            "minimum": 0,
            "maximum": MAX_WAIT_MS,
            "description": format!("Delay before the next action in milliseconds. Total wait time per call cannot exceed {MAX_TOTAL_WAIT_MS} ms.")
        }),
        _ => unreachable!("missing schema for action field `{field}`"),
    }
}

fn integer(description: &str) -> Value {
    json!({"type": "integer", "description": description})
}
