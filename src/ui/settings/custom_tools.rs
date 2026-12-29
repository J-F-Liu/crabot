//! Settings cards for command-based and HTTP API custom tools.

use gpui_kit::Styled as _;
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::label::Label;
use gpui_kit::{
    AnyElement, App as GpuiApp, Div, InteractiveElement as _, IntoElement as _, ParentElement as _,
    WeakEntity, Window, div, px, relative,
};

use super::layout::{
    add_section, card_rule, collapse_toggle, compact_settings_select, delete_button, error_label,
    form_row, hint, input_field, key_value_row, save_action_row, settings_card, settings_click,
    settings_heading, settings_input, settings_textarea, sub_card, textarea_field,
};
use crate::app::settings::custom_tools::{CustomToolsEvent, PARAM_KINDS, kind_name};
use crate::app::settings::state::{SettingsState, count_label};
use crate::app::settings::types::{SettingsEvent, SettingsTab, settings_event_message};
use crate::ui::app_view::{AppView, Bindings, FieldKey, SelectKey};
use crate::ui::widgets::{CheckboxExt as _, on_bool_message};
use crabot::i18n::Lang;
use crabot::tools::custom::{CustomTool, HttpRequest, ToolKind, ToolParameter};

// ── Page ───────────────────────────────────────────────────────────

pub(super) fn custom_tools_page(
    state: &SettingsState,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    _window: &mut Window,
    cx: &mut GpuiApp,
) -> AnyElement {
    let lang = state.language;
    let count = state.working_tools.custom_tools.len();
    let header = h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(settings_heading(lang.tr("Custom Tools"), cx))
        .child(
            Button::new("new-custom-tool")
                .primary()
                .small()
                .label(lang.tr("+ New Tool"))
                .on_click(settings_click(root, CustomToolsEvent::NewTool)),
        );

    let mut page = v_flex().w_full().gap(px(12.0)).child(header);

    if count == 0 {
        page = page.child(hint(
            cx,
            lang.tr(
                "No custom tools yet. Click + New Tool to define a command-line or HTTP API tool.",
            ),
        ));
    } else {
        let mut cards = v_flex().w_full().gap(px(8.0));
        for (i, tool) in state.working_tools.custom_tools.iter().enumerate() {
            cards = cards.child(div().id(("custom-tool-card", i)).w_full().child(tool_card(
                state,
                i,
                tool,
                state.expanded_tool == Some(i),
                lang,
                root,
                bindings,
                cx,
            )));
        }
        page = page.child(cards);
    }

    if let Some(error) = &state.tool_form_error {
        page = page.child(error_label(cx, error.clone(), 12.0));
    }

    page.child(save_action_row(
        state,
        SettingsTab::CustomTools,
        SettingsEvent::CustomTools(CustomToolsEvent::SaveTools),
        root,
    ))
    .into_any_element()
}

// ── Tool card ─────────────────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
fn tool_card(
    state: &SettingsState,
    index: usize,
    tool: &CustomTool,
    expanded: bool,
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    cx: &GpuiApp,
) -> AnyElement {
    let display_name = if tool.name.trim().is_empty() {
        lang.tr("untitled").to_string()
    } else {
        tool.name.clone()
    };
    let summary = match &tool.kind {
        ToolKind::Command(_) => count_label(lang, tool.parameters.len(), lang.tr("parameter")),
        ToolKind::Http(request) => format!(
            "HTTP {} · {}",
            request.method,
            count_label(lang, tool.parameters.len(), lang.tr("parameter"))
        ),
    };

    let toggle = collapse_toggle(
        ("toggle-custom-tool", index),
        expanded,
        lang.tr("Toggle tool"),
        root,
        CustomToolsEvent::ToggleTool(index),
        cx,
        h_flex()
            .items_center()
            .gap(px(6.0))
            .child(
                Label::new(display_name)
                    .id(("custom-tool-name", index))
                    .font_weight(gpui_kit::FontWeight::BOLD)
                    .text_size(px(13.0))
                    .line_height(relative(1.375)),
            )
            .child(hint(cx, summary).id(("custom-tool-summary", index))),
    );
    let header_row = h_flex()
        .w_full()
        .gap(px(6.0))
        .items_center()
        .child(toggle)
        .child(div().flex_1())
        .child(delete_button(
            ("delete-custom-tool", index),
            lang.tr("Delete"),
            root,
            CustomToolsEvent::DeleteTool(index),
            cx,
        ));

    let mut card = settings_card(cx)
        .py(px(10.0))
        .gap(px(10.0))
        .child(header_row);
    if expanded {
        card = card
            .child(card_rule(cx))
            .child(tool_form(state, index, tool, lang, root, bindings, cx));
    }
    card.into_any_element()
}

// ── Edit form ─────────────────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
fn tool_form(
    state: &SettingsState,
    index: usize,
    tool: &CustomTool,
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    cx: &GpuiApp,
) -> Div {
    let name_key = FieldKey::CustomToolName(index);
    let desc_key = FieldKey::CustomToolDescription(index);
    let kind_select = compact_settings_select(&SelectKey::CustomToolMode(index), bindings)
        .map(|select| select.into_any_element())
        .unwrap_or_else(|| div().into_any_element());

    let request_form = match &tool.kind {
        ToolKind::Command(_) => {
            let key = FieldKey::CustomToolCommand(index);
            v_flex()
                .w_full()
                .gap(px(8.0))
                .child(input_field(
                    lang.tr("Command"),
                    "",
                    settings_input(&key, bindings, lang.tr("Command"), cx),
                    cx,
                ))
                .child(hint(
                    cx,
                    lang.tr(
                        "Command uses TinyTemplate syntax: {param} inserts a value, {{ if param }}…{{ endif }} adds conditional arguments.",
                    ),
                ))
        }
        ToolKind::Http(request) => http_form(state, index, request, lang, root, bindings, cx),
    };

    v_flex()
        .w_full()
        .gap(px(8.0))
        .child(input_field(
            lang.tr("Name"),
            "",
            settings_input(&name_key, bindings, lang.tr("Name"), cx),
            cx,
        ))
        .child(form_row(
            lang.tr("Type"),
            div().w(px(160.0)).child(kind_select),
            cx,
        ))
        .child(textarea_field(
            lang.tr("Description"),
            "",
            settings_textarea(&desc_key, bindings, lang.tr("Description"), cx)
                .map(|area| area.h(px(64.0))),
            cx,
        ))
        .child(request_form)
        .child(params_section(state, index, tool, lang, root, bindings, cx))
}

#[allow(clippy::too_many_arguments)]
fn http_form(
    state: &SettingsState,
    index: usize,
    request: &HttpRequest,
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    cx: &GpuiApp,
) -> Div {
    let url_key = FieldKey::CustomToolUrl(index);
    let body_key = FieldKey::CustomToolBody(index);
    let tpl_key = FieldKey::CustomToolResponseTemplate(index);
    let method_widget = compact_settings_select(&SelectKey::CustomToolHttpMethod(index), bindings)
        .map(|select| select.into_any_element())
        .unwrap_or_else(|| div().into_any_element());

    v_flex()
        .w_full()
        .gap(px(8.0))
        .child(form_row(
            lang.tr("Method"),
            div().w(px(110.0)).child(method_widget),
            cx,
        ))
        .child(input_field(
            lang.tr("Request URL"),
            "",
            settings_input(&url_key, bindings, lang.tr("Request URL"), cx),
            cx,
        ))
        .child(headers_section(state, index, request, lang, root, bindings, cx))
        .child(textarea_field(
            lang.tr("Body"),
            "",
            settings_textarea(&body_key, bindings, lang.tr("Body"), cx).map(|area| area.h(px(120.0))),
            cx,
        ))
        .child(textarea_field(
            lang.tr("Response Template"),
            "",
            settings_textarea(&tpl_key, bindings, lang.tr("Response Template"), cx)
                .map(|area| area.h(px(100.0))),
            cx,
        ))
        .child(hint(
            cx,
            lang.tr(
                "HTTP request uses TinyTemplate syntax: {param} inserts a value (percent-encoded in the URL, type-preserving in a JSON body), and {env.VAR} inserts an environment variable.",
            ),
        ))
        .child(hint(
            cx,
            lang.tr(
                "JSON braces are written normally; optional fields can use {{ if param }}…{{ endif }}.",
            ),
        ))
        .child(hint(
            cx,
            lang.tr(
                "Response Template is applied to the JSON response: use {response.field}, {body}, {status}, or {{ for item in response.results }}…{{ endfor }}. Leave empty to return the raw body.",
            ),
        ))
}

// ── Headers ───────────────────────────────────────────────────────

fn headers_section(
    state: &SettingsState,
    tool_index: usize,
    request: &HttpRequest,
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    cx: &GpuiApp,
) -> Div {
    let cards = request
        .headers
        .iter()
        .enumerate()
        .map(|(header_index, _)| {
            header_row(state, tool_index, header_index, lang, root, bindings, cx).into_any_element()
        })
        .collect();
    add_section(
        lang.tr("Headers"),
        lang,
        ("add-header", tool_index),
        root,
        CustomToolsEvent::AddToolHeader(tool_index),
        cards,
        cx,
    )
}

#[allow(clippy::too_many_arguments)]
fn header_row(
    state: &SettingsState,
    tool_index: usize,
    header_index: usize,
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    cx: &GpuiApp,
) -> Div {
    let uid = state.header_row_uids.get(&tool_index, header_index);
    let name_input = uid
        .map(FieldKey::CustomToolHeaderName)
        .and_then(|key| settings_input(&key, bindings, lang.tr("Header name"), cx));
    let value_input = uid
        .map(FieldKey::CustomToolHeaderValue)
        .and_then(|key| settings_input(&key, bindings, lang.tr("Header value"), cx));
    let delete = delete_button(
        ("delete-header", (tool_index << 16) + header_index),
        lang.tr("Delete header"),
        root,
        CustomToolsEvent::DeleteToolHeader(tool_index, header_index),
        cx,
    );
    key_value_row(name_input, value_input, delete, cx)
}

// ── Parameters ────────────────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
fn params_section(
    state: &SettingsState,
    tool_index: usize,
    tool: &CustomTool,
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    cx: &GpuiApp,
) -> Div {
    let cards = tool
        .parameters
        .iter()
        .enumerate()
        .map(|(param_index, param)| {
            div()
                .id(format!("param-card-{tool_index}-{param_index}"))
                .w_full()
                .child(param_card(
                    state,
                    tool_index,
                    param_index,
                    param,
                    lang,
                    root,
                    bindings,
                    cx,
                ))
                .into_any_element()
        })
        .collect();
    add_section(
        lang.tr("Parameters"),
        lang,
        ("add-param", tool_index),
        root,
        CustomToolsEvent::AddToolParam(tool_index),
        cards,
        cx,
    )
}

#[allow(clippy::too_many_arguments)]
fn param_card(
    state: &SettingsState,
    tool_index: usize,
    index: usize,
    param: &ToolParameter,
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    cx: &GpuiApp,
) -> Div {
    let uid = state.param_row_uids.get(&tool_index, index);
    let name_input = uid
        .map(FieldKey::CustomToolParamName)
        .and_then(|key| settings_input(&key, bindings, lang.tr("Parameter name"), cx));
    let desc_input = uid.map(FieldKey::CustomToolParamDesc).and_then(|key| {
        settings_input(
            &key,
            bindings,
            lang.tr("Parameter description — shown to the model"),
            cx,
        )
    });
    let kind_widget: AnyElement = if PARAM_KINDS.contains(&kind_name(&param.kind)) {
        compact_settings_select(&SelectKey::CustomToolParamKind(tool_index, index), bindings)
            .map(|select| select.into_any_element())
            .unwrap_or_else(|| div().into_any_element())
    } else {
        Label::new(kind_name(&param.kind)).into_any_element()
    };

    sub_card(cx)
        .child(
            h_flex()
                .w_full()
                .gap(px(8.0))
                .items_center()
                .child(div().flex_1().min_w_0().children(name_input))
                .child(div().w(px(110.0)).flex_shrink_0().child(kind_widget))
                .child(
                    Checkbox::new(("param-required", (tool_index << 16) + index))
                        .label(lang.tr("required"))
                        .text_size(px(12.0))
                        .center_label()
                        .checked(param.required)
                        .on_change(on_bool_message(root, move |v| {
                            settings_event_message(CustomToolsEvent::ToggleParamRequired(
                                tool_index, index, v,
                            ))
                        })),
                )
                .child(delete_button(
                    ("delete-param", (tool_index << 16) + index),
                    lang.tr("Delete parameter"),
                    root,
                    CustomToolsEvent::DeleteToolParam(tool_index, index),
                    cx,
                )),
        )
        .children(desc_input)
}
