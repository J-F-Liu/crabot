//! Client-facing session controls: model, thinking level, and work mode.

use std::path::{Path, PathBuf};

use crabot::config_options::{self, ConfigOptionView};
use crabot::i18n::Lang;
use crabot::model::ModelList;
use crabot::session::{SessionOptions, read_session_meta};
use tokio::sync::oneshot;

use crate::app::App;
use crate::app::session_list::{SessionRef, locate_session};

/// Errors from client-facing session controls, mapped to protocol errors by the ACP bridge.
#[derive(Debug)]
pub(crate) enum SessionControlError {
    NotFound(String),
    InvalidParams(String),
    Internal(String),
}

/// Reply channel for client-facing session control requests.
pub(crate) type ControlReply<T> = oneshot::Sender<Result<T, SessionControlError>>;

/// Outcome of a `session/options` query: ready views or a saved file to load off-thread.
pub(crate) enum OptionsQuery {
    Ready(Vec<ConfigOptionView>),
    File(PathBuf),
}

/// Whether both paths point at the same directory (canonicalized compare).
pub(crate) fn same_directory(a: &Path, b: &Path) -> bool {
    a == b
        || dunce::canonicalize(a)
            .ok()
            .zip(dunce::canonicalize(b).ok())
            .is_some_and(|(a, b)| a == b)
}

/// Reject a request when `cwd` is not the session's workspace directory.
fn ensure_workspace(cwd: &Path, workspace: &Path) -> Result<(), SessionControlError> {
    if same_directory(cwd, workspace) {
        Ok(())
    } else {
        Err(SessionControlError::InvalidParams(
            "cwd does not match the session workspace".into(),
        ))
    }
}

/// Config options for recorded options.
fn config_view(app: &App, options: &SessionOptions) -> Vec<ConfigOptionView> {
    config_options::view(options, &app.models, app.settings.language)
}

/// Config options for the tab at `pos`.
pub(crate) fn tab_config_options(app: &App, pos: usize) -> Vec<ConfigOptionView> {
    config_view(app, &app.tab_options(pos).to_session_options())
}

/// Config options for a saved session file (blocking I/O; call off the UI thread).
fn saved_file_config_options(
    path: &Path,
    cwd: &Path,
    models: &ModelList,
    lang: Lang,
) -> Result<Vec<ConfigOptionView>, SessionControlError> {
    let meta = read_session_meta(path).map_err(SessionControlError::Internal)?;
    ensure_workspace(cwd, &meta.workspace)?;
    let mut recorded = meta.options.unwrap_or_default();
    // Legacy sessions: fall back to the model recorded by the last request.
    recorded.model = recorded.model_label(models, meta.model.as_ref());
    Ok(config_options::view(&recorded, models, lang))
}

/// Load a saved session's config options off the UI thread and send the reply.
pub(crate) fn spawn_saved_config_options(
    path: PathBuf,
    cwd: PathBuf,
    models: ModelList,
    lang: Lang,
    reply: ControlReply<Vec<ConfigOptionView>>,
) {
    crate::app::task::tokio_handle().spawn(async move {
        let result = tokio::task::spawn_blocking(move || {
            saved_file_config_options(&path, &cwd, &models, lang)
        })
        .await
        .unwrap_or_else(|error| {
            Err(SessionControlError::Internal(format!(
                "session load failed: {error}"
            )))
        });
        let _ = reply.send(result);
    });
}

/// Apply `edit` to the tab's control options and persist them.
fn update_session_controls(
    app: &mut App,
    pos: usize,
    edit: impl FnOnce(&mut SessionOptions, &ModelList) -> Result<(), SessionControlError>,
) -> Result<(), SessionControlError> {
    let mut options = app.tab_options(pos);
    let mut recorded = options.to_session_options();
    edit(&mut recorded, &app.models)?;
    options.apply_control_options(&recorded, &app.models);
    app.write_tab_options(pos, &options);
    Ok(())
}

/// Apply one strict config option change to the tab at `pos`.
pub(crate) fn apply_config_value(
    app: &mut App,
    pos: usize,
    id: &str,
    value: &str,
) -> Result<Vec<ConfigOptionView>, SessionControlError> {
    update_session_controls(app, pos, |recorded, models| {
        config_options::apply(recorded, id, value, models)
            .map_err(SessionControlError::InvalidParams)
    })?;
    Ok(tab_config_options(app, pos))
}

/// Apply `session/new` initial values leniently (invalid entries are ignored).
pub(crate) fn apply_initial_config_values(
    app: &mut App,
    pos: usize,
    values: &[(String, String)],
) -> Vec<ConfigOptionView> {
    if !values.is_empty() {
        let _ = update_session_controls(app, pos, |recorded, models| {
            config_options::apply_initial(recorded, values, models);
            Ok(())
        });
    }
    tab_config_options(app, pos)
}

/// Resolve a `session/options` query: active tab first, else a saved session file.
pub(crate) fn query_config_options(
    app: &App,
    session_id: Option<&str>,
    cwd: &Path,
) -> Result<OptionsQuery, SessionControlError> {
    if !cwd.is_absolute() {
        return Err(SessionControlError::InvalidParams(
            "cwd must be an absolute path".into(),
        ));
    }
    let Some(session_id) = session_id else {
        let options = app.new_tab_options();
        return Ok(OptionsQuery::Ready(config_view(
            app,
            &options.to_session_options(),
        )));
    };
    match locate_session(app, session_id, cwd) {
        Some(SessionRef::Tab(pos)) => {
            let workspace = &app.conversation.session_tabs[pos].session.workspace;
            ensure_workspace(cwd, workspace)?;
            Ok(OptionsQuery::Ready(tab_config_options(app, pos)))
        }
        Some(SessionRef::File(path)) => Ok(OptionsQuery::File(path)),
        None => Err(SessionControlError::NotFound(session_id.to_string())),
    }
}
