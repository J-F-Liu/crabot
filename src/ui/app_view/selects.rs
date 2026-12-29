//! Select option computation and confirm-message mapping outside Settings.

use std::path::Path;

use gpui_kit::component::searchable_list::SearchableGroup;

use crate::app::model_config::{Event as ModelConfigEvent, thinking_picker};
use crate::app::settings::types::SettingsTab;
use crate::app::{App, Message, ModelSettingsEvent, PromptEvent};
use crate::ui::settings::field_bridge as settings_fields;
use crate::ui::widgets::SelectOption;
use crabot::i18n::Lang;
use crabot::system::{self, FilepathEntry};

use super::{GroupSelectKey, SelectKey};

pub(crate) fn active_select_keys(app: &App) -> Vec<SelectKey> {
    let mut keys = vec![
        SelectKey::ModelProvider,
        SelectKey::ModelId,
        SelectKey::ThinkingLevel,
        SelectKey::Preamble,
        SelectKey::Workspace,
    ];
    if app.settings_dialog.open {
        keys.extend(settings_fields::active_settings_selects(
            &app.settings_dialog,
        ));
    }
    keys
}

pub(crate) fn active_group_select_keys(app: &App) -> Vec<GroupSelectKey> {
    if app.settings_dialog.open && app.settings_dialog.selected_tab == SettingsTab::ToolPlayground {
        vec![GroupSelectKey::PlaygroundTool]
    } else {
        Vec::new()
    }
}

pub(crate) fn select_spec(key: &SelectKey, app: &App) -> (Vec<SelectOption>, Option<String>) {
    match key {
        SelectKey::ModelProvider => {
            let opts = app
                .models
                .providers
                .iter()
                .map(|(id, p)| SelectOption::new(id, p.name.clone()))
                .collect();
            let selected = app
                .models
                .get_config(&app.prompt.selected_model)
                .map(|c| c.provider_id.clone());
            (opts, selected)
        }
        SelectKey::ModelId => {
            let cfg = app.models.get_config(&app.prompt.selected_model);
            let selected = cfg.map(|c| c.model_id.clone());
            let opts = cfg
                .and_then(|c| app.models.providers.get(&c.provider_id))
                .map(|p| {
                    p.models
                        .iter()
                        .map(|m| {
                            let title = if m.name.is_empty() { &m.id } else { &m.name };
                            SelectOption::new(&m.id, title)
                        })
                        .collect()
                })
                .unwrap_or_default();
            (opts, selected)
        }
        SelectKey::ThinkingLevel => {
            let cfg = app.models.get_config(&app.prompt.selected_model);
            let model = cfg.and_then(|c| app.models.get_model(c));
            let (levels, selected) = thinking_picker(cfg, model);
            let opts = levels
                .into_iter()
                .map(|l| SelectOption::new(l, l))
                .collect();
            (opts, Some(selected.to_string()))
        }
        SelectKey::Preamble => {
            let opts = app
                .prompt
                .preamble_options
                .iter()
                .map(|e| SelectOption::new(&e.display, &e.display))
                .collect();
            let selected = (!app.prompt.selected_preamble.is_empty())
                .then(|| app.prompt.selected_preamble.clone());
            (opts, selected)
        }
        SelectKey::Workspace => workspace_select_spec(
            &app.prompt.workspace.1,
            &app.prompt.workspace_options,
            app.settings.language,
        ),
        _ => settings_fields::settings_select_spec(key, &app.settings_dialog).unwrap_or_default(),
    }
}

pub(crate) fn select_confirm_message(key: &SelectKey, value: &str, app: &App) -> Option<Message> {
    match key {
        SelectKey::ModelProvider => Some(Message::ModelSettings(ModelSettingsEvent::ModelConfig(
            ModelConfigEvent::SelectProvider(value.to_string()),
        ))),
        SelectKey::ModelId => Some(Message::ModelSettings(ModelSettingsEvent::ModelConfig(
            ModelConfigEvent::SelectModel(value.to_string()),
        ))),
        SelectKey::ThinkingLevel => Some(Message::ModelSettings(ModelSettingsEvent::ModelConfig(
            ModelConfigEvent::SelectThinkingLevel(value.to_string()),
        ))),
        SelectKey::Preamble => app
            .prompt
            .preamble_options
            .iter()
            .find(|e| e.display == value)
            .cloned()
            .map(|entry| Message::Prompt(PromptEvent::SelectPreamble(entry))),
        SelectKey::Workspace => workspace_entry_for_value(
            value,
            &app.prompt.workspace.1,
            &app.prompt.workspace_options,
        )
        .map(|entry| Message::Prompt(PromptEvent::SelectWorkspace(entry))),
        _ => settings_fields::settings_select_message(key, value),
    }
}

pub(crate) fn group_select_spec(
    _key: GroupSelectKey,
    app: &App,
) -> (Vec<SearchableGroup<SelectOption>>, Option<String>) {
    settings_fields::playground_tool_groups(&app.settings_dialog)
}

pub(crate) fn group_select_message(_key: GroupSelectKey, value: &str) -> Message {
    settings_fields::playground_tool_message(value)
}

pub(crate) fn group_lists_equal(
    a: &[SearchableGroup<SelectOption>],
    b: &[SearchableGroup<SelectOption>],
) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(x, y)| x.title == y.title && x.items == y.items)
}

fn workspace_select_spec(
    current: &Path,
    recent: &[FilepathEntry],
    lang: Lang,
) -> (Vec<SelectOption>, Option<String>) {
    let mut entries = recent.to_vec();
    if !current.as_os_str().is_empty() && !entries.iter().any(|e| e.path == current) {
        entries.insert(
            0,
            FilepathEntry {
                display: system::workspace_display(current),
                path: current.to_path_buf(),
            },
        );
    }
    let opts: Vec<SelectOption> = entries
        .iter()
        .map(|e| {
            let title = if e.path.as_os_str().is_empty() {
                lang.tr(&e.display)
            } else {
                e.display.as_str()
            };
            SelectOption::new(e.path.to_string_lossy().to_string(), title)
        })
        .collect();
    let selected = if current.as_os_str().is_empty() {
        None
    } else {
        let cur = current.to_string_lossy().to_string();
        opts.iter().any(|o| o.value == cur).then_some(cur)
    };
    (opts, selected)
}

fn workspace_entry_for_value(
    value: &str,
    current: &Path,
    recent: &[FilepathEntry],
) -> Option<FilepathEntry> {
    if let Some(entry) = recent.iter().find(|e| e.path.to_string_lossy() == value) {
        return Some(entry.clone());
    }
    if !current.as_os_str().is_empty() && current.to_string_lossy() == value {
        return Some(FilepathEntry {
            display: system::workspace_display(current),
            path: current.to_path_buf(),
        });
    }
    None
}
