use std::collections::HashSet;

use crabot::model::ModelChoice;

use crate::app::model_config;
use crate::app::session_list::relabel_actions;
use crate::app::settings::{
    about::{AboutEvent, HOMEPAGE, UpdateCheck},
    ai_models::ModelsEvent,
    builtin_tools::BuiltinToolsEvent,
    custom_tools::CustomToolsEvent,
    mcp_servers::McpEvent,
    prompt_recipes::RecipesEvent,
    state::SettingsState,
    tool_playground::PlaygroundEvent,
    types::{SettingsEvent, SettingsTab},
};
use crate::app::task::{AppTask, InputFocus, UiCommand};
use crate::app::update;
use crate::app::{App, Message, ModelSettingsEvent, session_state, tool_state};
use crate::tools;

pub(crate) mod about;
pub(crate) mod ai_models;
pub(crate) mod builtin_tools;
pub(crate) mod custom_tools;
pub(crate) mod mcp_servers;
pub(crate) mod prompt_recipes;
mod row_uids;
pub(crate) mod state;
pub(crate) mod tool_playground;
pub(crate) mod types;

pub(crate) use row_uids::RowUidMap;

/// Open the settings dialog, loading working copies of all state.
pub(crate) fn open_settings(app: &mut App) -> AppTask {
    app.settings_dialog.working_models = app.models.clone();
    app.settings_dialog
        .load_prompt_recipes(app.settings.prompt_recipes.clone());
    app.settings_dialog
        .load_tools(tools::custom::ToolList::load());
    app.settings_dialog.load_mcp(tools::mcp::McpList::load());
    app.settings_dialog.load_builtin_tools(&app.settings);
    app.settings_dialog.select_first_provider();
    if app.settings_dialog.selected_tab == SettingsTab::ToolPlayground {
        app.settings_dialog
            .load_playground_tools(tool_playground::build_playground_tools(
                &app.tools.tool_registry,
            ));
    }
    // Load About tab state.
    app.settings_dialog.auto_check_updates = app.settings.auto_check_updates;
    app.settings_dialog.language = app.settings.language;
    app.settings_dialog.theme = app.settings.theme;
    app.settings_dialog.font_scale = app.settings.font_scale;
    app.settings_dialog.update_check = app
        .overlay
        .update_available
        .as_ref()
        .map(|v| UpdateCheck::Available(v.clone()))
        .unwrap_or(UpdateCheck::Idle);
    app.settings_dialog.open = true;
    maybe_fetch_models(&app.settings_dialog).unwrap_or_default()
}

/// Handle model-config events that don't open settings (selection changes).
pub(crate) fn handle_model_config(app: &mut App, event: model_config::Event) -> AppTask {
    if model_config::update(
        event,
        &mut app.models,
        &mut app.prompt.model,
        &mut app.prompt.multi_model,
    ) {
        app.models.save();
    }
    AppTask::none()
}

/// Handle a `SettingsEvent`, mutating form state and applying side effects.
pub(crate) fn handle_event(app: &mut App, event: SettingsEvent) -> AppTask {
    match event {
        SettingsEvent::Close => {
            app.settings_dialog.update(event);
            app.settings.auto_check_updates = app.settings_dialog.auto_check_updates;
            app.settings_dialog.open = false;
        }
        SettingsEvent::SetLanguage(lang) => {
            app.settings_dialog.update(event);
            app.settings.language = lang;
            relabel_actions(&mut app.conversation.session_list, lang);
            for entries in app.conversation.session_list_cache.values_mut() {
                relabel_actions(entries, lang);
            }
            return AppTask::ui(UiCommand::RemeasureAll);
        }
        SettingsEvent::SetFontScale(_) => {
            app.settings_dialog.update(event);
            app.set_font_scale(app.settings_dialog.font_scale);
            return AppTask::ui(UiCommand::RemeasureAll);
        }
        SettingsEvent::SetThemePreset(preset) => {
            app.settings_dialog.update(event);
            app.set_theme_preset(preset);
        }
        SettingsEvent::Models(ModelsEvent::SaveModels) => {
            app.settings_dialog.update(event);
            app.models = app.settings_dialog.working_models.clone();
            app.models.save();
            // Validate the live selection; recorded labels fall back via session.model on restore.
            let label = app.models.ensure_valid_label(&app.prompt.model.label);
            if label != app.prompt.model.label {
                app.prompt.model = ModelChoice::from_label(&app.models, &label);
            } else {
                app.prompt.model.sanitize(&app.models);
            }
            app.prompt.multi_model.prune(&app.models);
        }
        SettingsEvent::Recipes(RecipesEvent::SavePromptRecipes) => {
            app.settings_dialog.update(event);
            app.settings.prompt_recipes = app.settings_dialog.working_prompt_recipes.clone();
            app.save_settings();
        }
        SettingsEvent::BuiltinTools(BuiltinToolsEvent::SaveBuiltinTools) => {
            app.settings_dialog.update(event);
            // Apply parsed values, then persist + hot-swap tool limits. The
            // explicit swap also covers a failed save, where the dialog value
            // still differs from the process-wide static.
            app.settings_dialog.apply_builtin_tools(&mut app.settings);
            app.save_settings();
            tools::init_tool_limits(app.settings.tool_limits);
            // A raised sub-agent limit should start queued tasks right away.
            return session_state::process_task_queue(app);
        }
        SettingsEvent::CustomTools(CustomToolsEvent::SaveTools) => {
            app.settings_dialog.update(event);
            // Validation failed: do not persist or register invalid tools.
            if app.settings_dialog.tool_form_error.is_some() {
                return AppTask::none();
            }
            // Persist custom tools and sync the tool registry.
            let old_names: HashSet<String> =
                app.tools.tool_registry.custom_names().into_iter().collect();
            app.settings_dialog.working_tools.save();
            app.tools
                .tool_registry
                .register_custom(app.settings_dialog.working_tools.clone());
            let new_names: HashSet<String> =
                app.tools.tool_registry.custom_names().into_iter().collect();
            // Deleted tools lose their enabled state; new tools default to enabled.
            let removed: Vec<String> = old_names.difference(&new_names).cloned().collect();
            let added: Vec<String> = new_names.difference(&old_names).cloned().collect();
            // Apply to the live pane only; session records update when next sent.
            tool_state::apply_names(&mut app.tools.enabled_tools, &removed, &added);
        }
        SettingsEvent::Mcp(McpEvent::SaveMcp) => {
            app.settings_dialog.update(event);
            // Persist MCP servers and sync the tool registry.
            app.settings_dialog.working_mcp.save();
            let servers = app.settings_dialog.working_mcp.servers.clone();
            let old_servers =
                std::mem::replace(&mut app.tools.tool_registry.mcp_servers, servers.clone());
            return tool_state::apply_saved_mcp_servers(app, &old_servers, &servers);
        }
        SettingsEvent::Models(ModelsEvent::SelectProvider(_))
        | SettingsEvent::Models(ModelsEvent::RefreshModels) => {
            app.settings_dialog.update(event);

            return maybe_fetch_models(&app.settings_dialog).unwrap_or_default();
        }
        SettingsEvent::Playground(PlaygroundEvent::ExecutePlaygroundTool) => {
            return execute_playground_tool(app, event);
        }
        SettingsEvent::Playground(
            e @ PlaygroundEvent::PlaygroundToolResult(generation, _, is_todo),
        ) => {
            if app.settings_dialog.playground_generation == generation {
                app.settings_dialog.update(SettingsEvent::Playground(e));
                if is_todo {
                    let snapshot = app.tools.tool_registry.snapshot_todo();
                    if let Ok(mut items) = app.conversation.viewing_mut().todo_items.lock() {
                        *items = snapshot;
                    }
                }
            }
        }
        SettingsEvent::SelectTab(tab) => {
            app.settings_dialog.update(event);
            if tab == SettingsTab::ToolPlayground {
                app.settings_dialog.refresh_playground_tools(
                    tool_playground::build_playground_tools(&app.tools.tool_registry),
                );
            }
        }
        SettingsEvent::About(AboutEvent::CheckForUpdate) => {
            app.settings_dialog.update(event);
            return AppTask::perform(update::check_for_updates(), |result| {
                Message::ModelSettings(ModelSettingsEvent::Settings(SettingsEvent::About(
                    AboutEvent::UpdateCheckResult(result),
                )))
            });
        }
        SettingsEvent::About(AboutEvent::OpenHomepage) => {
            if let Err(error) = open::that(HOMEPAGE) {
                tracing::warn!("Failed to open homepage: {error}");
            }
        }
        SettingsEvent::About(AboutEvent::ToggleAutoCheckUpdates(v)) => {
            app.settings_dialog.update(event);
            app.settings.auto_check_updates = v;
        }
        SettingsEvent::About(AboutEvent::UpdateCheckResult(latest)) => {
            app.settings_dialog
                .update(SettingsEvent::About(AboutEvent::UpdateCheckResult(
                    latest.clone(),
                )));
            if let Some(version) = latest {
                app.settings.last_update_version = Some(version.clone());
                app.save_settings();
                app.overlay.update_available = Some(version);
            }
        }
        _ => {
            let focus = match &event {
                SettingsEvent::Models(ModelsEvent::StartAddLabel) => Some(InputFocus::NewLabel),
                SettingsEvent::Models(ModelsEvent::NewProvider) => {
                    Some(InputFocus::NewProviderName)
                }
                SettingsEvent::Models(ModelsEvent::StartAddModel) => Some(InputFocus::NewModelId),
                _ => None,
            };
            app.settings_dialog.update(event);
            if let Some(focus) = focus {
                return AppTask::ui(UiCommand::focus(focus, None));
            }
        }
    }
    AppTask::none()
}

fn execute_playground_tool(app: &mut App, event: SettingsEvent) -> AppTask {
    // Clone data needed for execution *before* mutating state.
    let info = app
        .settings_dialog
        .playground_selected_index
        .and_then(|i| app.settings_dialog.playground_tools.get(i).cloned());
    let param_values = app.settings_dialog.playground_param_values.clone();

    let Some(info) = info else {
        return AppTask::none();
    };
    let Some(tool) = app.tools.tool_registry.find_tool(&info.name) else {
        return AppTask::done(Message::ModelSettings(ModelSettingsEvent::Settings(
            SettingsEvent::Playground(PlaygroundEvent::PlaygroundToolResult(
                0,
                Err(format!("Tool '{}' not found in registry", info.name)),
                false,
            )),
        )));
    };

    // Now safe to update state (sets running, bumps generation, resets cancel).
    app.settings_dialog.update(event);

    let generation = app.settings_dialog.playground_generation;
    let args = tool_playground::build_params_json(&info.schema_raw, &param_values);
    let workspace = app.prompt.workspace.1.clone();
    let cancel = app.settings_dialog.playground_cancel.clone();
    let is_todo = info.name == "todo";
    AppTask::perform(
        async move {
            tokio::task::spawn_blocking(move || tool.execute(&args, &workspace, &cancel))
                .await
                .unwrap_or_else(|e| Err(format!("Tool panicked: {e}")))
        },
        move |result| {
            Message::ModelSettings(ModelSettingsEvent::Settings(SettingsEvent::Playground(
                PlaygroundEvent::PlaygroundToolResult(generation, result, is_todo),
            )))
        },
    )
}

/// Return a model-fetch [`AppTask`] if provider needs refresh its model list.
fn maybe_fetch_models(state: &SettingsState) -> Option<AppTask> {
    if !state.needs_fetch() {
        return None;
    }
    let base_url = state.provider_base_url().to_string();
    if base_url.is_empty() {
        return None;
    }
    let api_key = state.provider_api_key().to_string();
    let provider_id = state.current_provider_id().to_string();
    let generation = state.models_fetch_generation;
    Some(AppTask::perform(
        async move {
            let models =
                crabot::model::fetch_available_models(&base_url, &api_key, crabot::app_title())
                    .await;
            (provider_id, generation, models)
        },
        |(provider_id, generation, result)| {
            Message::ModelSettings(ModelSettingsEvent::Settings(SettingsEvent::Models(
                ModelsEvent::ModelsFetched(provider_id, generation, result),
            )))
        },
    ))
}
