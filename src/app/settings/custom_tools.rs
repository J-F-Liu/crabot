//! Custom Tools tab events and state transitions.

use crabot::tools::custom::{
    CustomTool, HttpHeader, HttpMethod, ParameterType, ToolKind, ToolMode, ToolParameter,
};

use super::state::{
    SettingsState, ToolDraft, numbered_name, remove_expanded, toggle_expanded, unique_name,
};
use super::types::SettingsTab;

/// Simple parameter kinds offered by the type picker. Complex kinds
/// (array / object / union) are preserved but cannot be edited here.
pub(crate) const PARAM_KINDS: &[&str] = &["string", "integer", "number", "boolean"];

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
            state.header_row_uids.remove_key(&index);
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
                state.header_row_uids.remove(&tool_index, index);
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
                state.param_row_uids.remove(&tool_index, index);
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
