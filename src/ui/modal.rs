//! Pure modal specifications (localized copy and confirm/cancel events).
//!
//! `OverlayCoordinator` turns these into default-styled GPUI `Dialog`s.

use std::borrow::Cow;
use std::path::Path;

use crate::app::session_state::USER_CANCELLED_TASK;
use crate::app::{
    DeleteDialogConfirm, DeleteSessionConfirm, OverlayEvent, SubtaskConfirm, SubtaskConfirmKind,
};
use crabot::i18n::Lang;
use crabot::session::first_line_label;

/// Max title characters quoted in the dialog-delete confirmation.
const DELETE_TITLE_CHARS: usize = 40;
/// Max error characters quoted in the subtask error confirmation.
const ERROR_PREVIEW_CHARS: usize = 1_200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ModalKind {
    Workspace,
    RevertAll,
    DeleteDialog,
    DeleteSession,
    SubtaskConfirm(u64),
}

pub(crate) struct ModalSpec {
    pub(crate) kind: ModalKind,
    pub(crate) title: String,
    pub(crate) body: String,
    pub(crate) ok_label: String,
    pub(crate) cancel_label: String,
    pub(crate) ok_danger: bool,
    pub(crate) ok_event: OverlayEvent,
    pub(crate) cancel_event: OverlayEvent,
}

pub(crate) fn workspace_spec(default_path: &Path, lang: Lang) -> ModalSpec {
    ModalSpec {
        kind: ModalKind::Workspace,
        title: lang.tr("Empty Workspace").to_string(),
        body: lang
            .tr("Workspace path is empty.\n\nContinue with the default workspace?\n{}")
            .replace("{}", &default_path.display().to_string()),
        ok_label: lang.tr("Yes").to_string(),
        cancel_label: lang.tr("No").to_string(),
        ok_danger: false,
        ok_event: OverlayEvent::EmptyWorkspaceConfirm(Some(default_path.to_path_buf())),
        cancel_event: OverlayEvent::EmptyWorkspaceConfirm(None),
    }
}

pub(crate) fn revert_all_spec(lang: Lang) -> ModalSpec {
    ModalSpec {
        kind: ModalKind::RevertAll,
        title: lang.tr("Revert All Files").to_string(),
        body: lang
            .tr("Revert all files modified by this session?\n\n\
                 Modified files are restored to their original content and files \
                 created by the session are deleted. This cannot be undone.")
            .to_string(),
        ok_label: lang.tr("Revert All").to_string(),
        cancel_label: lang.tr("Cancel").to_string(),
        ok_danger: true,
        ok_event: OverlayEvent::RevertAllConfirm(true),
        cancel_event: OverlayEvent::RevertAllConfirm(false),
    }
}

pub(crate) fn delete_dialog_spec(confirm: &DeleteDialogConfirm, lang: Lang) -> ModalSpec {
    let title = first_line_label(&confirm.title, DELETE_TITLE_CHARS);
    let prompt = if confirm.ask {
        "Delete turns after the ask response in \"{}\"? The ask call and response are kept. This cannot be undone."
    } else {
        "Delete \"{}\" and all its turns? This cannot be undone."
    };
    ModalSpec {
        kind: ModalKind::DeleteDialog,
        title: lang.tr("Delete Dialog").to_string(),
        body: lang.tr(prompt).replace("{}", &title),
        ok_label: lang.tr("Delete").to_string(),
        cancel_label: lang.tr("Cancel").to_string(),
        ok_danger: true,
        ok_event: OverlayEvent::DeleteDialogConfirm(true),
        cancel_event: OverlayEvent::DeleteDialogConfirm(false),
    }
}

pub(crate) fn delete_session_spec(confirm: &DeleteSessionConfirm, lang: Lang) -> ModalSpec {
    let title = first_line_label(&confirm.title, DELETE_TITLE_CHARS);
    ModalSpec {
        kind: ModalKind::DeleteSession,
        title: lang.tr("Delete session").to_string(),
        body: lang
            .tr(
                "Delete session \"{}\" and its saved history? The current tab will show a new empty session. This cannot be undone.",
            )
            .replace("{}", &title),
        ok_label: lang.tr("Delete").to_string(),
        cancel_label: lang.tr("Cancel").to_string(),
        ok_danger: true,
        ok_event: OverlayEvent::DeleteSessionConfirm(true),
        cancel_event: OverlayEvent::DeleteSessionConfirm(false),
    }
}

pub(crate) fn subtask_confirm_spec(confirm: &SubtaskConfirm, lang: Lang) -> ModalSpec {
    let child = localize_tab_label(&confirm.tab_label, lang);
    let parent = localize_tab_label(&confirm.parent_label, lang);
    let hint = lang.tr(
        "No: keep this session open and send a new prompt or resend; the result is returned to the parent when the session finishes. Closing this tab or opening another session in it reports cancellation to the parent immediately.",
    );
    let (title, details) = match &confirm.kind {
        SubtaskConfirmKind::Stop => {
            let subtask = lang.tr("Subtask: {}").replacen("{}", &child, 1);
            let question = lang
                .tr("Return \"{}\" to {}?")
                .replacen("{}", USER_CANCELLED_TASK, 1)
                .replacen("{}", &parent, 1);
            (
                lang.tr("Stop Subtask").to_string(),
                format!("{subtask}\n\n{question}"),
            )
        }
        SubtaskConfirmKind::Error(error) => {
            let failed = lang.tr("Subtask {} failed:").replacen("{}", &child, 1);
            let question = lang
                .tr("Report this error to {}?")
                .replacen("{}", &parent, 1);
            let preview = error_preview(error);
            (
                lang.tr("Subtask Error").to_string(),
                format!("{failed}\n\n{preview}\n\n{question}"),
            )
        }
    };
    ModalSpec {
        kind: ModalKind::SubtaskConfirm(confirm.id),
        title,
        body: format!("{details}\n\n{hint}"),
        ok_label: lang.tr("Yes").to_string(),
        cancel_label: lang.tr("No").to_string(),
        ok_danger: false,
        ok_event: OverlayEvent::SubtaskConfirm {
            id: confirm.id,
            report: true,
        },
        cancel_event: OverlayEvent::SubtaskConfirm {
            id: confirm.id,
            report: false,
        },
    }
}

/// Cap the displayed error at a char boundary; the full error is still reported.
fn error_preview(error: &str) -> Cow<'_, str> {
    match error.char_indices().nth(ERROR_PREVIEW_CHARS) {
        Some((end, _)) => Cow::Owned(format!("{}…", &error[..end])),
        None => Cow::Borrowed(error),
    }
}

pub(crate) fn localize_tab_label(label: &str, lang: Lang) -> String {
    match label.strip_prefix("Session ") {
        Some(rest) => lang.tr("Session {}").replacen("{}", rest, 1),
        None => label.to_string(),
    }
}
