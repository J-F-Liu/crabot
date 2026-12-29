//! Builtin Tools settings page: agent limits, tool limits, and task models.

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::label::Label;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::{AnyElement, App as GpuiApp, Styled as _, WeakEntity, Window, div, px, relative};

use super::layout::{
    framed_settings_select, hint, save_action_row, section_title, settings_card, settings_heading,
    settings_input_compact,
};
use crate::app::settings::builtin_tools::{BuiltinToolsEvent, ToolLimitField};
use crate::app::settings::state::SettingsState;
use crate::app::settings::types::{SettingsEvent, SettingsTab, settings_event_message};
use crate::ui::app_view::{AppView, Bindings, FieldKey, SelectKey};
use crate::ui::widgets::on_bool_message;
use crabot::i18n::Lang;
use crabot::model::TaskTier;
use gpui_kit::InteractiveElement as _;
use gpui_kit::IntoElement as _;
use gpui_kit::ParentElement as _;

// ── Page ───────────────────────────────────────────────────────────

fn label_cell(
    width: f32,
    label: impl Into<gpui_kit::SharedString>,
    id: impl Into<gpui_kit::ElementId>,
) -> gpui_kit::Div {
    div().w(px(width)).flex_shrink_0().child(
        Label::new(label.into())
            .id(id)
            .text_size(px(13.0))
            .line_height(relative(1.375)),
    )
}

fn input_cell(
    width: f32,
    key: &FieldKey,
    bindings: &Bindings,
    label: &str,
    cx: &GpuiApp,
) -> gpui_kit::Div {
    div()
        .w(px(width))
        .flex_shrink_0()
        .children(settings_input_compact(key, bindings, label, cx))
}

pub(super) fn builtin_tools_page(
    state: &SettingsState,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    _window: &mut Window,
    cx: &mut GpuiApp,
) -> AnyElement {
    let lang = state.language;
    v_flex()
        .w_full()
        .gap(px(6.0))
        .child(settings_heading(lang.tr("Builtin Tools"), cx))
        .child(agent_card(state, bindings, cx))
        .child(network_card(state, root, cx))
        .child(tool_limits_card(state, bindings, cx))
        .child(task_models_card(state, root, bindings, lang, cx))
        .child(save_action_row(
            state,
            SettingsTab::BuiltinTools,
            SettingsEvent::BuiltinTools(BuiltinToolsEvent::SaveBuiltinTools),
            root,
        ))
        .into_any_element()
}

fn agent_card(state: &SettingsState, bindings: &Bindings, cx: &GpuiApp) -> gpui_kit::Div {
    let lang = state.language;
    settings_card(cx)
        .child(section_title(lang.tr("Agent"), cx))
        .child(
            v_flex()
                .w_full()
                .gap(px(4.0))
                .child(numeric_row(
                    FieldKey::MaxIterations,
                    lang.tr("Max iterations"),
                    lang.tr("Tool-calling rounds before the agent gives up."),
                    bindings,
                    cx,
                ))
                .child(numeric_row(
                    FieldKey::TaskMaxConcurrency,
                    lang.tr("Max concurrent sub-agents"),
                    lang.tr(
                        "Sub-agents the task tool runs at once; extra spawns wait in the Task Queue.",
                    ),
                    bindings,
                    cx,
                ))
                .child(numeric_row(
                    FieldKey::FillRatioThreshold,
                    lang.tr("Renew threshold (%)"),
                    lang.tr("Context fill ratio that triggers a renew reminder."),
                    bindings,
                    cx,
                ))
                .child(numeric_row(
                    FieldKey::StreamStallTimeout,
                    lang.tr("Stream stall timeout (s)"),
                    lang.tr(
                        "Seconds with no stream data or response headers before giving up. 0 = off.",
                    ),
                    bindings,
                    cx,
                )),
        )
}

fn numeric_row(
    key: FieldKey,
    label: &str,
    hint_text: &str,
    bindings: &Bindings,
    cx: &GpuiApp,
) -> impl gpui_kit::IntoElement {
    h_flex()
        .w_full()
        .gap(px(8.0))
        .items_center()
        .child(label_cell(
            180.0,
            label,
            format!("builtin-agent-label-{label}"),
        ))
        .child(input_cell(110.0, &key, bindings, label, cx))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(hint(cx, hint_text).id(format!("builtin-agent-hint-{label}"))),
        )
}

fn network_card(state: &SettingsState, root: &WeakEntity<AppView>, cx: &GpuiApp) -> gpui_kit::Div {
    let lang = state.language;
    let title_row = h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .child(section_title(lang.tr("Network"), cx))
        .child(hint(cx, lang.tr("Takes effect on restart.")));
    settings_card(cx).child(title_row).child(
        v_flex()
            .w_full()
            .gap(px(6.0))
            .child(proxy_toggle(
                "proxy-llm",
                state.working_use_system_proxy_llm,
                lang.tr("LLM traffic via system proxy"),
                lang.tr("Windows system proxy; HTTP(S)_PROXY env elsewhere."),
                root,
                BuiltinToolsEvent::ToggleUseSystemProxyLlm,
                cx,
            ))
            .child(proxy_toggle(
                "proxy-tools",
                state.working_use_system_proxy_tools,
                lang.tr("Tools traffic via system proxy"),
                lang.tr("Fetch, custom HTTP tools, bash curl/wget, and child processes."),
                root,
                BuiltinToolsEvent::ToggleUseSystemProxyTools,
                cx,
            )),
    )
}

#[allow(clippy::too_many_arguments)]
fn proxy_toggle(
    id: &'static str,
    enabled: bool,
    label: &'static str,
    hint_text: &'static str,
    root: &WeakEntity<AppView>,
    make: fn(bool) -> BuiltinToolsEvent,
    cx: &GpuiApp,
) -> impl gpui_kit::IntoElement {
    h_flex()
        .w_full()
        .gap(px(8.0))
        .items_center()
        .child(
            Switch::new(id)
                .small()
                .checked(enabled)
                .accessibility_label(label)
                .on_change(on_bool_message(root, move |v| {
                    settings_event_message(make(v))
                })),
        )
        .child(
            Label::new(label.to_string())
                .id(format!("builtin-{id}-label"))
                .text_size(px(12.0)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(hint(cx, hint_text).id(format!("builtin-{id}-hint"))),
        )
}

fn limit_row(
    state: &SettingsState,
    field: ToolLimitField,
    bindings: &Bindings,
    cx: &GpuiApp,
) -> impl gpui_kit::IntoElement {
    let lang = state.language;
    let key = FieldKey::ToolLimit(field);
    let label = field.label(lang);
    h_flex()
        .w_full()
        .gap(px(8.0))
        .items_center()
        .child(label_cell(
            180.0,
            label,
            format!("builtin-tool-limit-label-{field:?}"),
        ))
        .child(input_cell(110.0, &key, bindings, label, cx))
}

fn tool_limits_card(state: &SettingsState, bindings: &Bindings, cx: &GpuiApp) -> gpui_kit::Div {
    let lang = state.language;
    let (left_fields, right_fields) = ToolLimitField::ALL.split_at(8);
    let column_rows = |fields: &[ToolLimitField]| {
        fields
            .iter()
            .copied()
            .fold(v_flex().flex_1().min_w_0().gap(px(3.0)), |col, f| {
                col.child(limit_row(state, f, bindings, cx))
            })
    };
    settings_card(cx)
        .child(section_title(lang.tr("Tool Limits"), cx))
        .child(
            h_flex()
                .w_full()
                .gap(px(12.0))
                .items_start()
                .child(column_rows(left_fields))
                .child(column_rows(right_fields)),
        )
}

fn task_models_card(
    state: &SettingsState,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    lang: Lang,
    cx: &GpuiApp,
) -> gpui_kit::Div {
    let no_providers = state.working_models.providers.is_empty();
    let rows = TaskTier::ALL
        .into_iter()
        .fold(v_flex().w_full().gap(px(3.0)), |col, tier| {
            col.child(
                div()
                    .id(("task-tier-row", tier as usize))
                    .w_full()
                    .child(tier_row(state, tier, root, bindings, no_providers, cx)),
            )
        });
    settings_card(cx)
        .child(section_title(lang.tr("Sub-agent Models"), cx))
        .child(hint(
            cx,
            lang.tr(
                "Models used by the task tool per difficulty tier. Inherit uses the parent session's model.",
            ),
        ))
        .child(rows)
}

fn tier_row(
    state: &SettingsState,
    tier: TaskTier,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    no_providers: bool,
    cx: &GpuiApp,
) -> impl gpui_kit::IntoElement {
    let lang = state.language;
    let cfg = state.working_task_models.get_config(tier);
    let inherit = cfg.is_empty();
    let mut toggle = Switch::new(("task-inherit", tier as usize))
        .small()
        .checked(if no_providers { true } else { inherit })
        .accessibility_label(lang.tr("Inherit"));
    if no_providers {
        toggle = toggle.disabled(true);
    } else {
        toggle = toggle.on_change(on_bool_message(root, move |v| {
            settings_event_message(BuiltinToolsEvent::TaskModelInherit(tier, v))
        }));
    }

    let pickers: AnyElement = if inherit || no_providers {
        hint(cx, lang.tr("Inherit parent model"))
            .id(format!("task-tier-hint-{tier:?}"))
            .into_any_element()
    } else {
        let mut row = h_flex().flex_1().min_w_0().gap(px(4.0));
        if let Some(select) = framed_settings_select(&SelectKey::TaskProvider(tier), bindings) {
            row = row.child(div().flex_1().min_w_0().child(select));
        }
        if let Some(select) = framed_settings_select(&SelectKey::TaskModel(tier), bindings) {
            row = row.child(div().flex_1().min_w_0().child(select));
        }
        row.into_any_element()
    };

    h_flex()
        .w_full()
        .gap(px(8.0))
        .items_center()
        .child(label_cell(
            60.0,
            lang.tr(tier.label()),
            format!("task-tier-label-{tier:?}"),
        ))
        .child(toggle)
        .child(
            Label::new(lang.tr("Inherit"))
                .id(format!("task-tier-inherit-{tier:?}"))
                .text_size(px(12.0)),
        )
        .child(div().flex_1().min_w_0().child(pickers))
}
