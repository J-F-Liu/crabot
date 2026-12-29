//! Settings dialog content and tab dispatch.

use gpui_kit::base::v_flex;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Styled as _, WeakEntity, Window, div, px, relative,
};

use self::layout::accent_rule;
use crate::app::settings::state::tab_title;
use crate::app::settings::types::{SettingsEvent, SettingsTab, settings_event_message};
use crate::ui::app_view::AppView;
use crate::ui::theme::active_colors;
use crate::ui::widgets::on_message;

pub mod about;
pub mod ai_models;
pub mod builtin_tools;
pub mod custom_tools;
pub mod field_bridge;
pub mod layout;
pub mod mcp_servers;
pub mod prompt_recipes;
pub mod tool_playground;
pub mod user_interface;

/// Content rendered inside the Settings `Dialog`; created once on `AppView` and reused.
pub(crate) struct SettingsDialogContent {
    pub(crate) root: WeakEntity<AppView>,
}

impl SettingsDialogContent {
    pub(crate) fn new(root: WeakEntity<AppView>) -> Self {
        Self { root }
    }
}

impl Render for SettingsDialogContent {
    fn render(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl gpui_kit::IntoElement {
        let Some(root_entity) = self.root.upgrade() else {
            return div().into_any_element();
        };
        let root = self.root.clone();

        root_entity.update(cx, |root_ref, vcx| {
            let state = &root_ref.app.settings_dialog;
            let bindings_snapshot = root_ref.bindings.clone();
            let lang = state.language;

            let tabs = [
                SettingsTab::UserInterface,
                SettingsTab::AiModels,
                SettingsTab::PromptRecipes,
                SettingsTab::BuiltinTools,
                SettingsTab::CustomTools,
                SettingsTab::McpServers,
                SettingsTab::ToolPlayground,
                SettingsTab::About,
            ];
            let c = active_colors(vcx);
            let mut side = v_flex()
                .w(px(160.0))
                .h_full()
                .flex_shrink_0()
                .gap(px(2.0))
                .py(px(8.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(c.border)
                .bg(c.surface);
            for (index, tab) in tabs.into_iter().enumerate() {
                let active = state.selected_tab == tab;
                let button = Button::new(("settings-nav", index))
                    .small()
                    .text_size(px(13.0))
                    .accessibility_label(tab_title(tab, lang))
                    .w_full()
                    .rounded(px(6.0))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_start()
                            .child(tab_title(tab, lang)),
                    );
                let button = if active {
                    button.primary()
                } else {
                    button.ghost()
                };
                side = side.child(button.on_click(on_message(
                    &root,
                    settings_event_message(SettingsEvent::SelectTab(tab)),
                )));
            }

            let page: AnyElement = match state.selected_tab {
                SettingsTab::UserInterface => user_interface::user_interface_page(
                    state,
                    &root,
                    &bindings_snapshot,
                    window,
                    vcx,
                ),
                SettingsTab::AiModels => {
                    ai_models::ai_models_page(state, &root, &bindings_snapshot, window, vcx)
                }
                SettingsTab::PromptRecipes => prompt_recipes::prompt_recipes_page(
                    state,
                    &root,
                    &bindings_snapshot,
                    window,
                    vcx,
                ),
                SettingsTab::BuiltinTools => {
                    builtin_tools::builtin_tools_page(state, &root, &bindings_snapshot, window, vcx)
                }
                SettingsTab::CustomTools => {
                    custom_tools::custom_tools_page(state, &root, &bindings_snapshot, window, vcx)
                }
                SettingsTab::McpServers => {
                    mcp_servers::mcp_servers_page(state, &root, &bindings_snapshot, window, vcx)
                }
                SettingsTab::ToolPlayground => {
                    tool_playground::playground_page(state, &root, &bindings_snapshot, window, vcx)
                }
                SettingsTab::About => {
                    about::about_page(state, &root, &bindings_snapshot, window, vcx)
                }
            };

            let scroll_body = div()
                .id("settings-page-scroll")
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(page)
                .overflow_y_scrollbar();

            // Keep the 1.6.0 body size and shrink on small viewports so the dialog never clips.
            let viewport_height = f32::from(window.viewport_size().height);
            let content_height = (viewport_height - 150.0).clamp(320.0, 721.5);

            v_flex()
                .w_full()
                .h(px(content_height))
                .min_h_0()
                .gap(px(12.0))
                .line_height(relative(1.375))
                .child(accent_rule(vcx))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .flex()
                        .gap(px(16.0))
                        .child(side)
                        .child(scroll_body),
                )
                .into_any_element()
        })
    }
}
