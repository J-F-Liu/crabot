//! Settings cards for command-based and HTTP API custom tools.

use gpui_kit::Styled as _;
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::form::Field;
use gpui_kit::component::group_box::{GroupBox, GroupBoxVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::{IconName, Sizable as _};
use gpui_kit::{
    AnyElement, App as GpuiApp, Div, InteractiveElement as _, IntoElement as _, ParentElement as _,
    WeakEntity, Window, div, px,
};

use super::{
    SettingsEvent, SettingsState, SettingsTab, ToolDraft, count_label, hint_label, input_field,
    numbered_name, remove_expanded, settings_click, settings_event_message, settings_input,
    settings_textarea, textarea_field, toggle_expanded, unique_name,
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
    _cx: &mut GpuiApp,
) -> AnyElement {
    let lang = state.language;
    let count = state.working_tools.custom_tools.len();
    let header = h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            h_flex()
                .gap_2()
                .items_center()
                .child(super::settings_heading(lang.tr("Custom Tools")))
                .child(hint_label(count_label(lang, count, lang.tr("tool")))),
        )
        .child(
            Button::new("new-custom-tool")
                .primary()
                .small()
                .label(lang.tr("+ New Tool"))
                .on_click(settings_click(root, CustomToolsEvent::NewTool)),
        );

    let mut page = v_flex().w_full().gap_3().child(header);

    if count == 0 {
        page = page.child(hint_label(lang.tr(
            "No custom tools yet. Click + New Tool to define a command-line or HTTP API tool.",
        )));
    } else {
        for (i, tool) in state.working_tools.custom_tools.iter().enumerate() {
            page = page.child(div().id(("custom-tool-card", i)).w_full().child(tool_card(
                state,
                i,
                tool,
                state.expanded_tool == Some(i),
                lang,
                root,
                bindings,
            )));
        }
    }

    if let Some(error) = &state.tool_form_error {
        page = page.child(Alert::error("custom-tool-form-error", error.clone()));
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

fn tool_card(
    state: &SettingsState,
    index: usize,
    tool: &CustomTool,
    expanded: bool,
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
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

    let header_row = h_flex()
        .w_full()
        .gap_2()
        .items_center()
        .child(
            Button::new(("toggle-custom-tool", index))
                .ghost()
                .small()
                .icon(if expanded {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .label(display_name)
                .accessibility_label(lang.tr("Toggle tool"))
                .on_click(settings_click(root, CustomToolsEvent::ToggleTool(index))),
        )
        .child(hint_label(summary))
        .child(div().flex_1())
        .child(
            Button::new(("delete-custom-tool", index))
                .ghost()
                .danger()
                .small()
                .label(lang.tr("Delete"))
                .on_click(settings_click(root, CustomToolsEvent::DeleteTool(index))),
        );

    let mut group = GroupBox::new()
        .id(("settings-custom-tool", index))
        .outline()
        .child(header_row);
    if expanded {
        group = group.child(tool_form(state, index, tool, lang, root, bindings));
    }
    group.into_any_element()
}

// ── Edit form ─────────────────────────────────────────────────────

fn tool_form(
    state: &SettingsState,
    index: usize,
    tool: &CustomTool,
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
) -> Div {
    let name_key = FieldKey::CustomToolName(index);
    let desc_key = FieldKey::CustomToolDescription(index);
    let kind_select = super::settings_select_or_empty(&SelectKey::CustomToolMode(index), bindings);

    let request_form = match &tool.kind {
        ToolKind::Command(_) => {
            let key = FieldKey::CustomToolCommand(index);
            v_flex()
                .w_full()
                .gap_2()
                .child(input_field(
                    lang.tr("Command"),
                    lang.tr("Command template, e.g. git log {args}"),
                    settings_input(&key, bindings, lang.tr("Command")),
                ))
                .child(hint_label(lang.tr(
                    "Command uses TinyTemplate syntax: {param} inserts a value, {{ if param }}…{{ endif }} adds conditional arguments.",
                )))
        }
        ToolKind::Http(request) => http_form(state, index, request, lang, root, bindings),
    };

    v_flex()
        .w_full()
        .gap_2()
        .pt_2()
        .child(input_field(
            lang.tr("Name"),
            lang.tr("snake_case name used by the model"),
            settings_input(&name_key, bindings, lang.tr("Name")),
        ))
        .child(
            Field::new()
                .label(lang.tr("Type").to_string())
                .child(div().w(px(200.0)).child(kind_select)),
        )
        .child(textarea_field(
            lang.tr("Description"),
            lang.tr("What the tool does — shown to the model"),
            settings_textarea(&desc_key, bindings, lang.tr("Description")),
        ))
        .child(request_form)
        .child(params_section(state, index, tool, lang, root, bindings))
}

fn http_form(
    state: &SettingsState,
    index: usize,
    request: &HttpRequest,
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
) -> Div {
    let url_key = FieldKey::CustomToolUrl(index);
    let body_key = FieldKey::CustomToolBody(index);
    let tpl_key = FieldKey::CustomToolResponseTemplate(index);
    let method_widget =
        super::settings_select_or_empty(&SelectKey::CustomToolHttpMethod(index), bindings);

    v_flex()
        .w_full()
        .gap_2()
        .child(
            Field::new()
                .label(lang.tr("Method").to_string())
                .child(div().w(px(160.0)).child(method_widget)),
        )
        .child(input_field(
            lang.tr("Request URL"),
            "https://api.example.com/v1/search",
            settings_input(&url_key, bindings, lang.tr("Request URL")),
        ))
        .child(headers_section(state, index, request, lang, root, bindings))
        .child(textarea_field(
            lang.tr("Body"),
            lang.tr("JSON or text; {param} inserts a value"),
            settings_textarea(&body_key, bindings, lang.tr("Body")),
        ))
        .child(textarea_field(
            lang.tr("Response Template"),
            lang.tr("Optional TinyTemplate for the JSON response"),
            settings_textarea(&tpl_key, bindings, lang.tr("Response Template")),
        ))
        .child(hint_label(lang.tr(
            "HTTP request uses TinyTemplate syntax: {param} inserts a value (percent-encoded in the URL, type-preserving in a JSON body), and {env.VAR} inserts an environment variable.",
        )))
        .child(hint_label(lang.tr(
            "JSON braces are written normally; optional fields can use {{ if param }}…{{ endif }}.",
        )))
        .child(hint_label(lang.tr(
            "Response Template is applied to the JSON response: use {response.field}, {body}, {status}, or {{ for item in response.results }}…{{ endfor }}. Leave empty to return the raw body.",
        )))
}

// ── Headers ───────────────────────────────────────────────────────

fn headers_section(
    state: &SettingsState,
    tool_index: usize,
    request: &HttpRequest,
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
) -> Div {
    let mut section = v_flex().w_full().gap_2().child(
        h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .child(Label::new(lang.tr("Headers")))
            .child(
                Button::new(("add-header", tool_index))
                    .outline()
                    .small()
                    .label(lang.tr("Add header"))
                    .on_click(settings_click(
                        root,
                        CustomToolsEvent::AddToolHeader(tool_index),
                    )),
            ),
    );
    for (header_index, _) in request.headers.iter().enumerate() {
        section = section.child(header_row(
            state,
            tool_index,
            header_index,
            lang,
            root,
            bindings,
        ));
    }
    section
}

fn header_row(
    state: &SettingsState,
    tool_index: usize,
    header_index: usize,
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
) -> Div {
    let uid = state.header_row_uid(tool_index, header_index);
    let name_input = uid
        .map(FieldKey::CustomToolHeaderName)
        .and_then(|key| settings_input(&key, bindings, lang.tr("Header name")));
    let value_input = uid
        .map(FieldKey::CustomToolHeaderValue)
        .and_then(|key| settings_input(&key, bindings, lang.tr("Header value")));
    let delete = Button::new(("delete-header", (tool_index << 16) + header_index))
        .ghost()
        .danger()
        .small()
        .icon(IconName::Close)
        .accessibility_label(lang.tr("Delete header"))
        .on_click(settings_click(
            root,
            CustomToolsEvent::DeleteToolHeader(tool_index, header_index),
        ));
    super::key_value_row(
        format!("settings-custom-tool-header-{tool_index}-{header_index}"),
        name_input,
        value_input,
        delete,
    )
}

// ── Parameters ────────────────────────────────────────────────────

fn params_section(
    state: &SettingsState,
    tool_index: usize,
    tool: &CustomTool,
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
) -> Div {
    let mut section = v_flex().w_full().gap_2().child(
        h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .child(Label::new(lang.tr("Parameters")))
            .child(
                Button::new(("add-param", tool_index))
                    .outline()
                    .small()
                    .label(lang.tr("Add parameter"))
                    .on_click(settings_click(
                        root,
                        CustomToolsEvent::AddToolParam(tool_index),
                    )),
            ),
    );
    for (param_index, param) in tool.parameters.iter().enumerate() {
        section = section.child(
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
                )),
        );
    }
    section
}

fn param_card(
    state: &SettingsState,
    tool_index: usize,
    index: usize,
    param: &ToolParameter,
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
) -> Div {
    let uid = state.param_row_uid(tool_index, index);
    let name_input = uid
        .map(FieldKey::CustomToolParamName)
        .and_then(|key| settings_input(&key, bindings, lang.tr("Parameter name")));
    let desc_input = uid.map(FieldKey::CustomToolParamDesc).and_then(|key| {
        settings_input(
            &key,
            bindings,
            lang.tr("Parameter description — shown to the model"),
        )
    });
    let kind_widget: AnyElement = if PARAM_KINDS.contains(&kind_name(&param.kind)) {
        super::settings_select_or_empty(
            &SelectKey::CustomToolParamKind(tool_index, index),
            bindings,
        )
    } else {
        Label::new(kind_name(&param.kind)).into_any_element()
    };

    div().w_full().child(
        GroupBox::new()
            .id(format!("settings-custom-tool-param-{tool_index}-{index}"))
            .outline()
            .child(
                v_flex()
                    .w_full()
                    .gap_2()
                    .child(
                        h_flex()
                            .w_full()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .children(name_input.map(|i| i.w_full())),
                            )
                            .child(div().w(px(130.0)).flex_shrink_0().child(kind_widget))
                            .child(
                                Checkbox::new(("param-required", (tool_index << 16) + index))
                                    .label(lang.tr("required"))
                                    .checked(param.required)
                                    .on_change(on_bool_message(root, move |v| {
                                        settings_event_message(
                                            CustomToolsEvent::ToggleParamRequired(
                                                tool_index, index, v,
                                            ),
                                        )
                                    })),
                            )
                            .child(
                                Button::new(("delete-param", (tool_index << 16) + index))
                                    .ghost()
                                    .danger()
                                    .small()
                                    .icon(IconName::Close)
                                    .accessibility_label(lang.tr("Delete parameter"))
                                    .on_click(settings_click(
                                        root,
                                        CustomToolsEvent::DeleteToolParam(tool_index, index),
                                    )),
                            ),
                    )
                    .children(desc_input.map(|i| i.w_full())),
            ),
    )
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
