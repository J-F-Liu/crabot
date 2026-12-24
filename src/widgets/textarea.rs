//! Multi-line text input with bounded, coalescing undo/redo history.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use iced::advanced::text::editor::Editor as _;
use iced::widget::text_editor;

use super::editor_view::EditorView;

/// The concrete laid-out editor owned by the renderer (`cosmic_text` backed).
pub(crate) type RawEditor = iced::advanced::graphics::text::Editor;

/// Messages that the `TextArea` component can process.
#[derive(Debug, Clone)]
pub enum Message {
    /// An edit action from the text editor (insert, delete, paste, …).
    Edit(text_editor::Action),
}

impl Message {
    /// Returns `true` if this message originates from a mouse click.
    pub fn is_click(&self) -> bool {
        matches!(self, Self::Edit(text_editor::Action::Click(..)))
    }

    /// Returns `true` if this message is an Enter edit (newline insertion).
    pub fn is_enter(&self) -> bool {
        matches!(
            self,
            Self::Edit(text_editor::Action::Edit(text_editor::Edit::Enter))
        )
    }
}

/// A snapshot of the text editor state used for undo/redo.
#[derive(Debug, Clone)]
struct EditSnapshot {
    text: String,
    cursor: text_editor::Cursor,
}

/// Process-wide source of unique editor buffer identities.
static NEXT_BUFFER_ID: AtomicU64 = AtomicU64::new(1);

fn next_buffer_id() -> u64 {
    NEXT_BUFFER_ID.fetch_add(1, Ordering::Relaxed)
}

/// The editor buffer plus a text revision counter and unique identity for
/// cached measurements.
#[derive(Debug)]
pub(crate) struct EditorBuffer {
    pub(crate) editor: RawEditor,
    pub(crate) revision: u64,
    /// Distinguishes buffers that happen to share the same revision counter.
    pub(crate) id: u64,
}

impl EditorBuffer {
    pub(crate) fn with_text(text: &str) -> Self {
        Self {
            editor: RawEditor::with_text(text),
            revision: 0,
            id: next_buffer_id(),
        }
    }

    fn replace(&mut self, text: &str) {
        self.editor = RawEditor::with_text(text);
        self.bump_revision();
    }

    fn perform(&mut self, action: text_editor::Action) {
        let is_edit = action.is_edit();
        self.editor.perform(action);
        if is_edit {
            self.bump_revision();
        }
    }

    fn bump_revision(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
}

impl Clone for EditorBuffer {
    /// Clones the text, cursor, and selection. The layout and scroll offset are
    /// intentionally reset until the next layout pass, and the clone gets its
    /// own identity and revision so cached measurements cannot be shared.
    fn clone(&self) -> Self {
        let mut editor = RawEditor::with_text(&self.editor.text());
        editor.move_to(self.editor.cursor());
        Self {
            editor,
            revision: 0,
            id: next_buffer_id(),
        }
    }
}

/// Maximum number of undo units retained per stack. When exceeded, the oldest
/// entry is discarded.
const MAX_HISTORY: usize = 100;

/// Maximum idle gap between edits that still coalesce into one undo unit.
const COALESCE_WINDOW: Duration = Duration::from_secs(1);

/// Coalescing class of a [`text_editor::Edit`], used for undo grouping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditKind {
    /// Character typing; inserts coalesce until a word boundary.
    Insert,
    /// Consecutive backspaces coalesce.
    Backspace,
    /// Consecutive forward-deletes coalesce.
    Delete,
    /// Paste, Enter, indent, … — always a standalone undo unit.
    Atomic,
}

impl EditKind {
    fn of(edit: &text_editor::Edit) -> Self {
        match edit {
            text_editor::Edit::Insert(_) => Self::Insert,
            text_editor::Edit::Backspace
            | text_editor::Edit::BackspaceWord
            | text_editor::Edit::BackspaceLine => Self::Backspace,
            text_editor::Edit::Delete
            | text_editor::Edit::DeleteWord
            | text_editor::Edit::DeleteLine => Self::Delete,
            _ => Self::Atomic,
        }
    }
}

/// The last edit performed, used to coalesce runs into a single undo unit.
#[derive(Debug, Clone, Copy)]
struct LastEdit {
    kind: EditKind,
    at: Instant,
    /// Whether the last inserted character was whitespace (word boundary).
    word_boundary: bool,
}

/// A multi-line text input with undo/redo history.
#[derive(Debug)]
pub struct TextArea {
    content: RefCell<EditorBuffer>,
    undo_stack: VecDeque<EditSnapshot>,
    redo_stack: VecDeque<EditSnapshot>,
    /// The most recent edit; `None` after navigation, undo/redo, or reset.
    last_edit: Option<LastEdit>,
}

impl Clone for TextArea {
    fn clone(&self) -> Self {
        Self {
            content: RefCell::new(self.content.borrow().clone()),
            undo_stack: self.undo_stack.clone(),
            redo_stack: self.redo_stack.clone(),
            last_edit: self.last_edit,
        }
    }
}

impl TextArea {
    /// Creates a new empty `TextArea`.
    pub fn new() -> Self {
        Self::with_text("")
    }

    /// Creates a new `TextArea` seeded with the given text.
    pub fn with_text(text: &str) -> Self {
        Self {
            content: RefCell::new(EditorBuffer::with_text(text)),
            undo_stack: VecDeque::new(),
            redo_stack: VecDeque::new(),
            last_edit: None,
        }
    }

    /// Processes a [`Message`]; `shift_held` enables Shift+Click selection.
    pub fn update(&mut self, message: Message, shift_held: bool) {
        let Message::Edit(action) = message;

        // iced maps Ctrl/Cmd+Z and Ctrl/Cmd+Y to native undo/redo; keep our
        // snapshot stacks authoritative.
        match &action {
            text_editor::Action::Edit(text_editor::Edit::Undo) => {
                self.undo();
                return;
            }
            text_editor::Action::Edit(text_editor::Edit::Redo) => {
                self.redo();
                return;
            }
            _ => {}
        }

        // Shift+Click extends the selection from the previous cursor position.
        if shift_held && matches!(action, text_editor::Action::Click(..)) {
            let anchor = self.cursor().position;
            self.perform(action);
            let cursor = self.cursor();
            self.content.get_mut().editor.move_to(text_editor::Cursor {
                position: cursor.position,
                selection: Some(anchor),
            });
        } else {
            self.perform(action);
        }
    }

    /// Renders the editor, mapping actions through `on_action`.
    pub fn view<'a, AppMessage: Clone + 'a>(
        &'a self,
        on_action: impl Fn(Message) -> AppMessage + 'a,
    ) -> EditorView<'a, AppMessage> {
        self.view_impl(on_action, None)
    }

    /// Like [`view`](Self::view), but Ctrl/Cmd+V emits `on_paste`.
    pub fn view_with_paste<'a, AppMessage: Clone + 'a>(
        &'a self,
        on_action: impl Fn(Message) -> AppMessage + 'a,
        on_paste: AppMessage,
    ) -> EditorView<'a, AppMessage> {
        self.view_impl(on_action, Some(on_paste))
    }

    fn view_impl<'a, AppMessage: Clone + 'a>(
        &'a self,
        on_action: impl Fn(Message) -> AppMessage + 'a,
        on_paste: Option<AppMessage>,
    ) -> EditorView<'a, AppMessage> {
        let editor = EditorView::new(&self.content, move |action| {
            on_action(Message::Edit(action))
        });
        match on_paste {
            Some(message) => editor.key_binding(move |press| {
                if paste_key(&press) {
                    Some(text_editor::Binding::Custom(message.clone()))
                } else {
                    text_editor::Binding::from_key_press(press)
                }
            }),
            None => editor,
        }
    }

    /// Returns the text content.
    pub fn text(&self) -> String {
        self.content.borrow().editor.text()
    }

    /// Returns `true` when the content holds no non-whitespace text.
    pub fn is_blank(&self) -> bool {
        self.text().trim().is_empty()
    }

    /// Returns the current cursor position.
    pub fn cursor(&self) -> text_editor::Cursor {
        self.content.borrow().editor.cursor()
    }

    /// Empties the content but keeps it on the undo stack, so `undo` recalls it.
    pub fn clear(&mut self) {
        self.replace_text("");
    }

    /// Replaces all text content and resets the undo/redo history.
    pub fn set_text(&mut self, text: &str) {
        self.content.get_mut().replace(text);
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.last_edit = None;
    }

    /// Replaces all text content, preserving undo history (unlike [`set_text`](Self::set_text)).
    pub fn replace_text(&mut self, text: &str) {
        self.push_undo();
        self.redo_stack.clear();
        self.last_edit = None;
        self.content.get_mut().replace(text);
    }

    /// Applies an edit action, snapshotting the state before each undo unit.
    fn perform(&mut self, action: text_editor::Action) {
        if let text_editor::Action::Edit(edit) = &action {
            let kind = EditKind::of(edit);
            // Coalesce only same-kind edits within the window; typing stops at
            // a word boundary. Otherwise start a new undo unit.
            let coalesces = self.last_edit.is_some_and(|last| {
                last.kind == kind
                    && kind != EditKind::Atomic
                    && last.at.elapsed() < COALESCE_WINDOW
                    && !(kind == EditKind::Insert && last.word_boundary)
            });
            if !coalesces {
                self.push_undo();
                self.redo_stack.clear();
            }
            self.last_edit = Some(LastEdit {
                kind,
                at: Instant::now(),
                word_boundary: matches!(edit, text_editor::Edit::Insert(c) if c.is_whitespace()),
            });
        } else {
            // Navigation, selection, and scrolling break the coalescing run.
            self.last_edit = None;
        }
        self.content.get_mut().perform(action);
    }

    fn undo(&mut self) {
        if let Some(snapshot) = self.undo_stack.pop_back() {
            self.push_redo();
            self.restore_snapshot(&snapshot);
            self.last_edit = None;
        }
    }

    fn redo(&mut self) {
        if let Some(snapshot) = self.redo_stack.pop_back() {
            self.push_undo();
            self.restore_snapshot(&snapshot);
            self.last_edit = None;
        }
    }

    fn push_undo(&mut self) {
        self.undo_stack.push_back(self.snapshot());
        if self.undo_stack.len() > MAX_HISTORY {
            self.undo_stack.pop_front();
        }
    }

    fn push_redo(&mut self) {
        self.redo_stack.push_back(self.snapshot());
        if self.redo_stack.len() > MAX_HISTORY {
            self.redo_stack.pop_front();
        }
    }

    fn snapshot(&self) -> EditSnapshot {
        EditSnapshot {
            text: self.text(),
            cursor: self.cursor(),
        }
    }

    fn restore_snapshot(&mut self, snapshot: &EditSnapshot) {
        let inner = self.content.get_mut();
        inner.replace(&snapshot.text);
        inner.editor.move_to(snapshot.cursor);
    }
}

/// Whether `press` is Ctrl/Cmd+V in a focused editor.
fn paste_key(press: &text_editor::KeyPress) -> bool {
    press.is_focused
        && press.modifiers.command()
        && !press.modifiers.alt()
        && press.key.to_latin(press.physical_key) == Some('v')
}

impl Default for TextArea {
    fn default() -> Self {
        Self::new()
    }
}
