//! Stable identities for text inputs, selects, and sliders bound to domain state.

use crate::app::search::SearchEvent;
use crate::app::session_state::AskAction;
use crate::app::settings::ai_models::ModelsEvent;
use crate::app::settings::builtin_tools::ToolLimitField;
use crate::app::settings::types::settings_event_message;
use crate::app::{App, ConversationEvent, Message};

use crate::ui::settings::field_bridge as settings_fields;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ModelParamKind {
    Name,
    ThinkingLevels,
    Input,
    ContextWindow,
    MaxTokens,
    CostInput,
    CostOutput,
    CostCacheRead,
    CostCacheWrite,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FieldKind {
    Input,
    MaskedInput,
    Textarea,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum FieldKey {
    Composer,
    Search,
    AskAnswer,
    PromptDate,

    ProviderName,
    ProviderBaseUrl,
    ProviderApiKey,
    ProviderExtraBody,
    ProviderHeaders,
    NewLabel,
    NewModelId,
    ModelSearch,
    ModelParam(ModelParamKind),

    MaxIterations,
    TaskMaxConcurrency,
    FillRatioThreshold,
    StreamStallTimeout,
    ToolLimit(ToolLimitField),

    /// Stable row uid (SettingsState-owned), resolved to current index on read/write.
    Recipe(u64),

    CustomToolName(usize),
    CustomToolDescription(usize),
    CustomToolCommand(usize),
    CustomToolUrl(usize),
    CustomToolBody(usize),
    CustomToolResponseTemplate(usize),
    CustomToolHeaderName(u64),
    CustomToolHeaderValue(u64),
    CustomToolParamName(u64),
    CustomToolParamDesc(u64),

    McpName(usize),
    McpCmd(usize),
    McpUrl(usize),
    McpMapKey(u64),
    McpMapValue(u64),

    PlaygroundParam(String),
    PlaygroundArrayItem(u64),
}

impl FieldKey {
    pub(crate) fn kind(&self) -> FieldKind {
        use FieldKind::*;
        match self {
            Self::Composer
            | Self::CustomToolDescription(_)
            | Self::CustomToolBody(_)
            | Self::CustomToolResponseTemplate(_) => Textarea,
            Self::ProviderApiKey => MaskedInput,
            _ => Input,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum SelectKey {
    ModelProvider,
    ModelId,
    ThinkingLevel,
    Preamble,
    Workspace,

    Language,
    ProviderSelect,
    ProviderApiType,
    ProviderAuth,
    ModelOffer,
    ModelCurrency,
    TaskProvider(crabot::model::TaskTier),
    TaskModel(crabot::model::TaskTier),
    CustomToolMode(usize),
    CustomToolHttpMethod(usize),
    CustomToolParamKind(usize, usize),
    McpTransport(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum GroupSelectKey {
    PlaygroundTool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum SliderKey {
    FontScale,
}

pub(crate) fn input_focus_field(focus: crate::app::InputFocus) -> FieldKey {
    use crate::app::InputFocus::*;
    match focus {
        Composer => FieldKey::Composer,
        Search => FieldKey::Search,
        AskAnswer => FieldKey::AskAnswer,
        NewLabel => FieldKey::NewLabel,
        NewModelId => FieldKey::NewModelId,
        NewProviderName => FieldKey::ProviderName,
    }
}

/// Read the canonical domain string for a field.
pub(crate) fn field_value(app: &App, key: &FieldKey) -> String {
    match key {
        FieldKey::Composer => app.prompt.user_prompt.clone(),
        FieldKey::Search => app.conversation.viewing().search.query.clone(),
        FieldKey::AskAnswer => app.conversation.viewing().session_state.ask_input.clone(),
        FieldKey::PromptDate => app.prompt.date.1.clone(),
        _ => settings_fields::settings_field_value(&app.settings_dialog, key).unwrap_or_default(),
    }
}

/// Apply local edits in place; return settings edits as messages for deferred dispatch.
pub(crate) fn apply_field_edit(app: &mut App, key: &FieldKey, value: String) -> Option<Message> {
    match key {
        FieldKey::Composer => {
            app.prompt.user_prompt = value;
            None
        }
        FieldKey::Search => {
            let tab = app.conversation.viewing_mut();
            tab.search.set_query(value);
            None
        }
        FieldKey::AskAnswer => {
            app.conversation.viewing_mut().session_state.ask_input = value;
            None
        }
        FieldKey::PromptDate => {
            app.prompt.date.1 = value;
            None
        }
        _ => settings_fields::settings_field_message(&app.settings_dialog, key, value),
    }
}

/// Domain messages for `InputEvent::PressEnter` on a single-line input.
pub(crate) fn field_enter_message(key: &FieldKey) -> Option<Message> {
    match key {
        FieldKey::Search => Some(Message::Conversation(ConversationEvent::SearchEvent(
            SearchEvent::Navigate(1),
        ))),
        FieldKey::AskAnswer => Some(Message::Conversation(ConversationEvent::AskAction(
            AskAction::Ok,
        ))),
        FieldKey::NewLabel => Some(settings_event_message(ModelsEvent::AddLabel)),
        FieldKey::NewModelId => Some(settings_event_message(ModelsEvent::AddModel)),
        FieldKey::ModelSearch => Some(settings_event_message(ModelsEvent::ApplyModelFilter)),
        _ => None,
    }
}

/// Domain messages for `InputEvent::Blur`.
pub(crate) fn field_blur_message(key: &FieldKey) -> Option<Message> {
    match key {
        FieldKey::NewLabel => Some(settings_event_message(ModelsEvent::LabelInputFocus(false))),
        _ => None,
    }
}

/// Fields that must have live component entities for the current domain state.
pub(crate) fn active_field_keys(app: &mut App) -> Vec<FieldKey> {
    let mut keys = vec![FieldKey::Composer, FieldKey::PromptDate];
    if app.conversation.viewing().search.visible {
        keys.push(FieldKey::Search);
    }
    let session_state = &app.conversation.viewing().session_state;
    if session_state
        .ask_request
        .as_ref()
        .is_some_and(|request| session_state.ask_custom_input || request.options.is_empty())
    {
        keys.push(FieldKey::AskAnswer);
    }
    if app.settings_dialog.open {
        keys.extend(settings_fields::active_settings_fields(
            &mut app.settings_dialog,
        ));
    }
    keys
}
