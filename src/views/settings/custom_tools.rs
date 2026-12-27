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

use super::{
    SettingsEvent, SettingsState, SettingsTab, ToolDraft, count_label, input_field, numbered_name,
    remove_expanded, settings_click, settings_event_message, settings_input, settings_textarea,
    textarea_field, toggle_expanded, unique_name,
};
use crate::app_view::{AppView, Bindings, FieldKey, SelectKey};
use crate::widgets::on_bool_message;
use crabot::i18n::Lang;
use crabot::tools::custom::{
    CustomTool, HttpHeader, HttpMethod, HttpRequest, ParameterType, ToolKind, ToolMode,
    ToolParameter,
};

/// Simple parameter kinds offered by the type picker. Complex kinds
/// (array / object / union) are preserved but cannot be edited here.
pub(crate) const PARAM_KINDS: &[&str] = &["string", "integer", "number", "boolean"];

// ── Events ──────────────────────────────────────────────────────────

/// Identifies which text field in the custom-tool form is being edited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolTextField {
    Description,
    Body,
    ResponseTemplate,
}

/// Events for the Custom Tools tab.
#[derive(Debug, Clone)]
pub(crate) enum CustomToolsEvent {
    /// Expand/collapse the tool card at the given index.
    ToggleTool(usize),
    /// Append a new blank tool and expand its card.
    NewTool,
    DeleteTool(usize),
    EditToolName(usize, String),
    /// Switch between a CLI command and an HTTP request.
    SetToolKind(usize, ToolMode),
    EditToolCommand(usize, String),
    EditToolMethod(usize, HttpMethod),
    EditToolUrl(usize, String),
    AddToolHeader(usize),
    DeleteToolHeader(usize, usize),
    EditToolHeaderName(usize, usize, String),
    EditToolHeaderValue(usize, usize, String),
    AddToolParam(usize),
    DeleteToolParam(usize, usize),
    EditParamName(usize, usize, String),
    EditParamKind(usize, usize, String),
    EditParamDescription(usize, usize, String),
    ToggleParamRequired(usize, usize, bool),
    /// A multi-line text edit in the custom-tool form.
    EditToolText(usize, ToolTextField, String),
    /// Persist custom tools to disk.
    SaveTools,
}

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
        .child(super::settings_heading(lang.tr("Custom Tools"), cx))
        .child(
            Button::new("new-custom-tool")
                .primary()
                .small()
                .label(lang.tr("+ New Tool"))
                .on_click(settings_click(root, CustomToolsEvent::NewTool)),
        );

    let mut page = v_flex().w_full().gap(px(12.0)).child(header);

    if count == 0 {
        page = page.child(super::hint(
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
        page = page.child(super::error_label(cx, error.clone(), 12.0));
    }

    page.child(super::save_action_row(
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

    let toggle = super::collapse_toggle(
        ("toggle-custom-tool", index),
        expanded,
        lang.tr("Toggle tool"),
        root,
        CustomToolsEvent::ToggleTool(index),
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
            .child(super::hint(cx, summary).id(("custom-tool-summary", index))),
    );
    let header_row = h_flex()
        .w_full()
        .gap(px(6.0))
        .items_center()
        .child(toggle)
        .child(div().flex_1())
        .child(super::delete_button(
            ("delete-custom-tool", index),
            lang.tr("Delete"),
            root,
            CustomToolsEvent::DeleteTool(index),
            cx,
        ));

    let mut card = super::settings_card(cx)
        .py(px(10.0))
        .gap(px(10.0))
        .child(header_row);
    if expanded {
        card = card
            .child(super::card_rule(cx))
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
    let kind_select = super::settings_select(&SelectKey::CustomToolMode(index), bindings, cx)
        .map(|select| select.h(px(27.0)).text_size(px(12.0)))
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
                .child(super::hint(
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
        .child(super::form_row(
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
    let method_widget =
        super::settings_select(&SelectKey::CustomToolHttpMethod(index), bindings, cx)
            .map(|select| select.h(px(27.0)).text_size(px(12.0)))
            .map(|select| select.into_any_element())
            .unwrap_or_else(|| div().into_any_element());

    v_flex()
        .w_full()
        .gap(px(8.0))
        .child(super::form_row(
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
        .child(super::hint(
            cx,
            lang.tr(
                "HTTP request uses TinyTemplate syntax: {param} inserts a value (percent-encoded in the URL, type-preserving in a JSON body), and {env.VAR} inserts an environment variable.",
            ),
        ))
        .child(super::hint(
            cx,
            lang.tr(
                "JSON braces are written normally; optional fields can use {{ if param }}…{{ endif }}.",
            ),
        ))
        .child(super::hint(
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
    super::add_section(
        lang.tr("Headers"),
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
    let uid = state.header_row_uid(tool_index, header_index);
    let name_input = uid
        .map(FieldKey::CustomToolHeaderName)
        .and_then(|key| settings_input(&key, bindings, lang.tr("Header name"), cx));
    let value_input = uid
        .map(FieldKey::CustomToolHeaderValue)
        .and_then(|key| settings_input(&key, bindings, lang.tr("Header value"), cx));
    let delete = super::delete_button(
        ("delete-header", (tool_index << 16) + header_index),
        lang.tr("Delete header"),
        root,
        CustomToolsEvent::DeleteToolHeader(tool_index, header_index),
        cx,
    );
    super::key_value_row(name_input, value_input, delete, cx)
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
    super::add_section(
        lang.tr("Parameters"),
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
    let uid = state.param_row_uid(tool_index, index);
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
        super::settings_select(
            &SelectKey::CustomToolParamKind(tool_index, index),
            bindings,
            cx,
        )
        .map(|select| select.h(px(27.0)).text_size(px(12.0)).into_any_element())
        .unwrap_or_else(|| div().into_any_element())
    } else {
        Label::new(kind_name(&param.kind)).into_any_element()
    };

    super::sub_card(cx)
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
                        .checked(param.required)
                        .on_change(on_bool_message(root, move |v| {
                            settings_event_message(CustomToolsEvent::ToggleParamRequired(
                                tool_index, index, v,
                            ))
                        })),
                )
                .child(super::delete_button(
                    ("delete-param", (tool_index << 16) + index),
                    lang.tr("Delete parameter"),
                    root,
                    CustomToolsEvent::DeleteToolParam(tool_index, index),
                    cx,
                )),
        )
        .children(desc_input)
}

// ── Kind helpers ──────────────────────────────────────────────────

/// Human-readable name of any parameter type.
pub(crate) fn kind_name(kind: &ParameterType) -> &'static str {
    match kind {
        ParameterType::Null => "null",
        ParameterType::String => "string",
        ParameterType::Integer => "integer",
        ParameterType::Number => "number",
        ParameterType::Boolean => "boolean",
        ParameterType::Array(_) => "array",
        ParameterType::Object(_) => "object",
        ParameterType::Union(_) => "union",
    }
}

// ── Update ─────────────────────────────────────────────────────────

/// Handle a Custom Tools tab event, mutating `state.working_tools`.
pub(super) fn update(state: &mut SettingsState, event: CustomToolsEvent) {
    // A new edit clears the previous save error; SaveTools sets it again on failure.
    state.tool_form_error = None;
    match event {
        CustomToolsEvent::ToggleTool(index) => {
            toggle_expanded(&mut state.expanded_tool, index);
        }
        CustomToolsEvent::NewTool => {
            let name = unique_name("new_tool", |n| {
                state.working_tools.custom_tools.iter().any(|t| t.name == n)
            });
            state.working_tools.custom_tools.push(CustomTool {
                name,
                ..CustomTool::default()
            });
            state.tool_drafts.push(ToolDraft::default());
            state.expanded_tool = Some(state.working_tools.custom_tools.len() - 1);
        }
        CustomToolsEvent::DeleteTool(index) => {
            if index < state.working_tools.custom_tools.len() {
                state.working_tools.custom_tools.remove(index);
                if index < state.tool_drafts.len() {
                    state.tool_drafts.remove(index);
                }
            }
            state.expanded_tool = remove_expanded(state.expanded_tool, index);
            state.header_row_uids.clear();
            state.param_row_uids.clear();
        }
        CustomToolsEvent::EditToolName(index, v) => {
            if let Some(t) = state.tool_mut(index) {
                t.name = v;
            }
        }
        CustomToolsEvent::SetToolKind(index, mode) => {
            state.header_row_uids.remove(&index);
            state.set_tool_kind(index, mode);
        }
        CustomToolsEvent::EditToolCommand(index, v) => {
            if let Some(t) = state.tool_mut(index)
                && let ToolKind::Command(command) = &mut t.kind
            {
                *command = v;
            }
        }
        CustomToolsEvent::EditToolMethod(index, method) => {
            if let Some(http) = state.http_mut(index) {
                http.method = method;
            }
        }
        CustomToolsEvent::EditToolUrl(index, v) => {
            if let Some(http) = state.http_mut(index) {
                http.url = v;
            }
        }
        CustomToolsEvent::AddToolHeader(index) => {
            if let Some(http) = state.http_mut(index) {
                http.headers.push(HttpHeader::default());
            }
        }
        CustomToolsEvent::DeleteToolHeader(tool_index, index) => {
            if let Some(http) = state.http_mut(tool_index)
                && index < http.headers.len()
            {
                http.headers.remove(index);
                super::fields::remove_row_uid(&mut state.header_row_uids, &tool_index, index);
            }
        }
        CustomToolsEvent::EditToolHeaderName(tool_index, index, v) => {
            if let Some(header) = state.header_mut(tool_index, index) {
                header.name = v;
            }
        }
        CustomToolsEvent::EditToolHeaderValue(tool_index, index, v) => {
            if let Some(header) = state.header_mut(tool_index, index) {
                header.value = v;
            }
        }
        CustomToolsEvent::AddToolParam(index) => {
            if let Some(t) = state.tool_mut(index) {
                let name = numbered_name("param", t.parameters.len() + 1, |n| {
                    t.parameters.iter().any(|p| p.name == n)
                });
                t.parameters.push(ToolParameter {
                    name,
                    kind: ParameterType::String,
                    description: String::new(),
                    required: true,
                });
            }
        }
        CustomToolsEvent::DeleteToolParam(tool_index, index) => {
            if let Some(t) = state.tool_mut(tool_index)
                && index < t.parameters.len()
            {
                t.parameters.remove(index);
                super::fields::remove_row_uid(&mut state.param_row_uids, &tool_index, index);
            }
        }
        CustomToolsEvent::EditParamName(tool_index, index, v) => {
            if let Some(p) = state.param_mut(tool_index, index) {
                p.name = v;
            }
        }
        CustomToolsEvent::EditParamKind(tool_index, index, kind) => {
            if let Some(p) = state.param_mut(tool_index, index) {
                p.kind = match kind.as_str() {
                    "integer" => ParameterType::Integer,
                    "number" => ParameterType::Number,
                    "boolean" => ParameterType::Boolean,
                    _ => ParameterType::String,
                };
            }
        }
        CustomToolsEvent::EditParamDescription(tool_index, index, v) => {
            if let Some(p) = state.param_mut(tool_index, index) {
                p.description = v;
            }
        }
        CustomToolsEvent::ToggleParamRequired(tool_index, index, v) => {
            if let Some(p) = state.param_mut(tool_index, index) {
                p.required = v;
            }
        }
        CustomToolsEvent::EditToolText(index, field, value) => match field {
            ToolTextField::Description => {
                if let Some(t) = state.tool_mut(index) {
                    t.description = value;
                }
            }
            ToolTextField::Body => {
                if let Some(http) = state.http_mut(index) {
                    http.body = value;
                }
            }
            ToolTextField::ResponseTemplate => {
                if let Some(http) = state.http_mut(index) {
                    http.response_template = value;
                }
            }
        },
        CustomToolsEvent::SaveTools => match save_tools(state) {
            Ok(()) => state.save_feedback = Some(SettingsTab::CustomTools),
            Err(error) => state.tool_form_error = Some(error),
        },
    }
}

/// Validate a normalized clone, leaving the working copy untouched on error.
fn save_tools(state: &mut SettingsState) -> Result<(), String> {
    // Normalize a clone so failed validation cannot discard working edits.
    let mut normalized = state.working_tools.clone();
    for tool in &mut normalized.custom_tools {
        tool.name = tool.name.trim().to_string();
        if let ToolKind::Http(request) = &mut tool.kind {
            request.url = request.url.trim().to_string();
            for header in &mut request.headers {
                header.name = header.name.trim().to_string();
            }
        }
    }

    for tool in normalized
        .custom_tools
        .iter()
        .filter(|tool| !tool.name.is_empty())
    {
        tool.validate()?;
    }

    // Retain after validation so a header value without a name reports an error.
    for tool in &mut normalized.custom_tools {
        if let ToolKind::Http(request) = &mut tool.kind {
            request.headers.retain(|header| !header.name.is_empty());
        }
    }
    let dropped: Vec<usize> = normalized
        .custom_tools
        .iter()
        .enumerate()
        .filter_map(|(index, tool)| tool.name.is_empty().then_some(index))
        .collect();
    normalized.custom_tools.retain(|tool| !tool.name.is_empty());
    for &index in dropped.iter().rev() {
        if index < state.tool_drafts.len() {
            state.tool_drafts.remove(index);
        }
    }
    state.working_tools = normalized;
    if let Some(expanded) = state.expanded_tool {
        if dropped.contains(&expanded) {
            state.expanded_tool = None;
        } else {
            state.expanded_tool =
                Some(expanded - dropped.iter().filter(|&&index| index < expanded).count());
        }
    }
    Ok(())
}
