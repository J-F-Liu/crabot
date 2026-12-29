//! Settings dialog tabs, events, and message wiring.

use super::about::AboutEvent;
use super::ai_models::ModelsEvent;
use super::builtin_tools::BuiltinToolsEvent;
use super::custom_tools::CustomToolsEvent;
use super::mcp_servers::McpEvent;
use super::prompt_recipes::RecipesEvent;
use super::tool_playground::PlaygroundEvent;
use crate::app::{Message, ModelSettingsEvent};
use crabot::i18n::Lang;
use crabot::settings::ThemePreset;

#[derive(Debug, Clone, Copy, PartialEq, Eq, strum::Display)]
#[strum(serialize_all = "title_case")]
pub(crate) enum SettingsTab {
    UserInterface,
    #[strum(serialize = "AI Models")]
    AiModels,
    PromptRecipes,
    BuiltinTools,
    CustomTools,
    #[strum(serialize = "MCP Servers")]
    McpServers,
    ToolPlayground,
    About,
}

#[derive(Debug, Clone)]
pub(crate) enum SettingsEvent {
    SelectTab(SettingsTab),
    /// Switch the UI language (applied immediately, persisted to settings).
    SetLanguage(Lang),
    /// Apply one of the six theme presets (applied immediately, persisted on exit).
    SetThemePreset(ThemePreset),
    /// Change the chat font scale, clamped to 0.5–2.0 (applied immediately).
    SetFontScale(f32),
    Close,
    Models(ModelsEvent),
    Recipes(RecipesEvent),
    BuiltinTools(BuiltinToolsEvent),
    CustomTools(CustomToolsEvent),
    Mcp(McpEvent),
    Playground(PlaygroundEvent),
    About(AboutEvent),
}

/// Build the top-level `Message` carrying a settings event.
pub(crate) fn settings_event_message(event: impl Into<SettingsEvent>) -> Message {
    Message::ModelSettings(ModelSettingsEvent::Settings(event.into()))
}

macro_rules! settings_event_from {
    ($($variant:ident($ty:ty)),+ $(,)?) => {
        $(impl From<$ty> for SettingsEvent {
            fn from(event: $ty) -> Self {
                Self::$variant(event)
            }
        })+
    };
}

settings_event_from! {
    Models(ModelsEvent),
    Recipes(RecipesEvent),
    BuiltinTools(BuiltinToolsEvent),
    CustomTools(CustomToolsEvent),
    Mcp(McpEvent),
    Playground(PlaygroundEvent),
    About(AboutEvent),
}
