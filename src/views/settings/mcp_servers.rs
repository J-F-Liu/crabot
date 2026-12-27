//! "MCP Servers" settings tab: each configured MCP server is shown as a
//! collapsible card; expanding a card reveals its edit form.

use gpui_kit::Styled as _;
use gpui_kit::base::{h_flex, v_flex};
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
use indexmap::IndexMap;

use super::{
    SettingsEvent, SettingsState, SettingsTab, count_label, hint_label, input_field, numbered_name,
    remove_expanded, settings_click, settings_event_message, settings_input, toggle_expanded,
    unique_name,
};
use crate::app_view::{AppView, Bindings, FieldKey, SelectKey};
use crate::widgets::on_bool_message;
use crabot::i18n::Lang;
use crabot::tools::mcp::{McpServer, McpTransport};

// ── Events ──────────────────────────────────────────────────────────

/// Events for the MCP Servers tab.
#[derive(Debug, Clone)]
pub(crate) enum McpEvent {
    /// Expand/collapse the MCP server card at the given index.
    ToggleMcp(usize),
    /// Append a new blank MCP server and expand its card.
    NewMcp,
    DeleteMcp(usize),
    EditMcpName(usize, String),
    /// Switch a server's transport kind ("stdio" or "http").
    EditMcpTransport(usize, String),
    /// Edit the spawn command of a stdio server.
    EditMcpCmd(usize, String),
    /// Edit the URL of an HTTP server.
    EditMcpUrl(usize, String),
    ToggleMcpQualify(usize, bool),
    /// Add a key/value entry to the active transport's option map
    /// (env vars for stdio servers, HTTP headers for http servers).
    AddMcpMapEntry(usize),
    DeleteMcpMapEntry(usize, usize),
    EditMcpMapKey(usize, usize, String),
    EditMcpMapValue(usize, usize, String),
    /// Persist MCP servers to disk.
    SaveMcp,
}

// ── Page ───────────────────────────────────────────────────────────

pub(super) fn mcp_servers_page(
    state: &SettingsState,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    _window: &mut Window,
    _cx: &mut GpuiApp,
) -> AnyElement {
    let lang = state.language;
    let count = state.working_mcp.servers.len();
    let header = h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            h_flex()
                .gap_2()
                .items_center()
                .child(super::settings_heading(lang.tr("MCP Servers")))
                .child(hint_label(count_label(lang, count, lang.tr("server")))),
        )
        .child(
            Button::new("new-mcp-server")
                .primary()
                .small()
                .label(lang.tr("+ New Server"))
                .on_click(settings_click(root, McpEvent::NewMcp)),
        );

    let mut page = v_flex().w_full().gap_3().child(header);
    if count == 0 {
        page = page.child(hint_label(
            lang.tr("No MCP servers yet. Click + New Server to configure one."),
        ));
    } else {
        for (i, server) in state.working_mcp.servers.iter().enumerate() {
            page = page.child(div().id(("mcp-server-card", i)).w_full().child(server_card(
                state,
                i,
                server,
                state.expanded_mcp == Some(i),
                lang,
                root,
                bindings,
            )));
        }
    }

    page.child(super::save_action_row(
        state,
        SettingsTab::McpServers,
        SettingsEvent::Mcp(McpEvent::SaveMcp),
        root,
    ))
    .into_any_element()
}

// ── Server card ─────────────────────────────────────────────────────

fn server_card(
    state: &SettingsState,
    index: usize,
    server: &McpServer,
    expanded: bool,
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
) -> AnyElement {
    let display_name = if server.name.trim().is_empty() {
        lang.tr("untitled").to_string()
    } else {
        server.name.clone()
    };

    let header_row = h_flex()
        .w_full()
        .gap_2()
        .items_center()
        .child(
            Button::new(("toggle-mcp", index))
                .ghost()
                .small()
                .icon(if expanded {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .label(display_name)
                .accessibility_label(lang.tr("Toggle MCP server"))
                .on_click(settings_click(root, McpEvent::ToggleMcp(index))),
        )
        .child(hint_label(transport_summary(&server.transport)))
        .child(div().flex_1())
        .child(
            Button::new(("delete-mcp", index))
                .ghost()
                .danger()
                .small()
                .label(lang.tr("Delete"))
                .on_click(settings_click(root, McpEvent::DeleteMcp(index))),
        );

    let mut group = GroupBox::new()
        .id(("settings-mcp-server", index))
        .outline()
        .child(header_row);
    if expanded {
        group = group.child(server_form(state, index, server, lang, root, bindings));
    }
    group.into_any_element()
}

/// One-line summary of the transport, e.g. `stdio · npx -y @org/server`.
fn transport_summary(transport: &McpTransport) -> String {
    let (kind, target) = match transport {
        McpTransport::Stdio { cmd, .. } => ("stdio", cmd.as_str()),
        McpTransport::Http { url, .. } => ("http", url.as_str()),
    };
    let target = target.trim();
    if target.is_empty() {
        kind.to_string()
    } else {
        format!("{kind} · {}", crabot::truncate_chars(target, 48))
    }
}

// ── Edit form ─────────────────────────────────────────────────────

fn server_form(
    state: &SettingsState,
    index: usize,
    server: &McpServer,
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
) -> Div {
    let name_key = FieldKey::McpName(index);
    let transport_widget =
        super::settings_select_or_empty(&SelectKey::McpTransport(index), bindings);

    let (transport_fields, map) = match &server.transport {
        McpTransport::Stdio { env_vars, .. } => {
            let cmd_key = FieldKey::McpCmd(index);
            (
                input_field(
                    lang.tr("Command"),
                    lang.tr("Command to spawn, e.g. npx -y @org/server"),
                    settings_input(&cmd_key, bindings, lang.tr("Command")),
                )
                .into_any_element(),
                (lang.tr("Env Vars"), "NAME", env_vars),
            )
        }
        McpTransport::Http { headers, .. } => {
            let url_key = FieldKey::McpUrl(index);
            (
                input_field(
                    lang.tr("URL"),
                    lang.tr("Server URL, e.g. http://localhost:8000/mcp"),
                    settings_input(&url_key, bindings, lang.tr("URL")),
                )
                .into_any_element(),
                (lang.tr("Headers"), "Header-Name", headers),
            )
        }
    };

    let name = if server.name.trim().is_empty() {
        "server"
    } else {
        server.name.trim()
    };
    let qualify_label = lang
        .tr("Prefix tool names with \"{name}_\"")
        .replace("{name}", name);

    v_flex()
        .w_full()
        .gap_2()
        .pt_2()
        .child(input_field(
            lang.tr("Name"),
            lang.tr("Unique name for this server"),
            settings_input(&name_key, bindings, lang.tr("Name")),
        ))
        .child(
            Field::new()
                .label(lang.tr("Transport").to_string())
                .child(div().w(px(180.0)).child(transport_widget)),
        )
        .child(transport_fields)
        .child(map_section(state, index, map, lang, root, bindings))
        .child(
            h_flex().w_full().gap_2().items_center().child(
                Checkbox::new(("mcp-qualify", index))
                    .label(qualify_label)
                    .checked(server.qualify_tool_names)
                    .on_change(on_bool_message(root, move |v| {
                        settings_event_message(McpEvent::ToggleMcpQualify(index, v))
                    })),
            ),
        )
}

// ── Env vars / headers ──────────────────────────────────────────────

fn map_section(
    state: &SettingsState,
    server_index: usize,
    map: (&str, &str, &IndexMap<String, String>),
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
) -> Div {
    let (label, key_placeholder, map) = map;
    let mut section = v_flex().w_full().gap_2().child(
        h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .child(Label::new(label.to_string()))
            .child(
                Button::new(("add-mcp-map", server_index))
                    .outline()
                    .small()
                    .label(lang.tr("Add entry"))
                    .on_click(settings_click(root, McpEvent::AddMcpMapEntry(server_index))),
            ),
    );
    for (entry_index, _) in map.iter().enumerate() {
        section = section.child(map_entry_row(
            state,
            server_index,
            entry_index,
            key_placeholder,
            lang,
            root,
            bindings,
        ));
    }
    section
}

fn map_entry_row(
    state: &SettingsState,
    server_index: usize,
    index: usize,
    key_placeholder: &str,
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
) -> Div {
    let uid = state.mcp_map_row_uid(server_index, index);
    let key_input = uid
        .map(FieldKey::McpMapKey)
        .and_then(|key| settings_input(&key, bindings, key_placeholder));
    let value_input = uid
        .map(FieldKey::McpMapValue)
        .and_then(|key| settings_input(&key, bindings, lang.tr("value")));
    let delete = Button::new(("delete-mcp-map", (server_index << 16) + index))
        .ghost()
        .danger()
        .small()
        .icon(IconName::Close)
        .accessibility_label(lang.tr("Delete entry"))
        .on_click(settings_click(
            root,
            McpEvent::DeleteMcpMapEntry(server_index, index),
        ));
    super::key_value_row(
        format!("settings-mcp-map-{server_index}-{index}"),
        key_input,
        value_input,
        delete,
    )
}

// ── Update ─────────────────────────────────────────────────────────

/// Handle an MCP Servers tab event, mutating `state.working_mcp`.
pub(super) fn update(state: &mut SettingsState, event: McpEvent) {
    match event {
        McpEvent::ToggleMcp(index) => {
            toggle_expanded(&mut state.expanded_mcp, index);
        }
        McpEvent::NewMcp => {
            let name = unique_name("new_server", |n| {
                state.working_mcp.servers.iter().any(|s| s.name == n)
            });
            state.working_mcp.servers.push(McpServer {
                name,
                transport: McpTransport::Stdio {
                    cmd: String::new(),
                    env_vars: IndexMap::new(),
                },
                qualify_tool_names: false,
                prompt: String::new(),
            });
            state.expanded_mcp = Some(state.working_mcp.servers.len() - 1);
        }
        McpEvent::DeleteMcp(index) => {
            if index < state.working_mcp.servers.len() {
                state.working_mcp.servers.remove(index);
            }
            state.expanded_mcp = remove_expanded(state.expanded_mcp, index);
            state.mcp_map_row_uids.clear();
        }
        McpEvent::EditMcpName(index, v) => {
            if let Some(s) = state.mcp_mut(index) {
                s.name = v;
            }
        }
        McpEvent::EditMcpTransport(index, kind) => {
            if let Some(s) = state.mcp_mut(index) {
                let new_transport = match (kind.as_str(), &s.transport) {
                    ("http", McpTransport::Stdio { .. }) => Some(McpTransport::Http {
                        url: String::new(),
                        headers: IndexMap::new(),
                    }),
                    ("stdio", McpTransport::Http { .. }) => Some(McpTransport::Stdio {
                        cmd: String::new(),
                        env_vars: IndexMap::new(),
                    }),
                    _ => None,
                };
                if let Some(transport) = new_transport {
                    s.transport = transport;
                    state.mcp_map_row_uids.remove(&index);
                }
            }
        }
        McpEvent::EditMcpCmd(index, v) => {
            if let Some(s) = state.mcp_mut(index)
                && let McpTransport::Stdio { cmd, .. } = &mut s.transport
            {
                *cmd = v;
            }
        }
        McpEvent::EditMcpUrl(index, v) => {
            if let Some(s) = state.mcp_mut(index)
                && let McpTransport::Http { url, .. } = &mut s.transport
            {
                *url = v;
            }
        }
        McpEvent::ToggleMcpQualify(index, v) => {
            if let Some(s) = state.mcp_mut(index) {
                s.qualify_tool_names = v;
            }
        }
        McpEvent::AddMcpMapEntry(index) => {
            if let Some(s) = state.mcp_mut(index) {
                let (map, base) = match &mut s.transport {
                    McpTransport::Stdio { env_vars, .. } => (env_vars, "KEY"),
                    McpTransport::Http { headers, .. } => (headers, "HEADER"),
                };
                let key = numbered_name(base, map.len() + 1, |k| map.contains_key(k));
                map.insert(key, String::new());
            }
        }
        McpEvent::DeleteMcpMapEntry(server_index, index) => {
            if let Some(map) = state.mcp_map_mut(server_index)
                && index < map.len()
            {
                map.shift_remove_index(index);
                super::fields::remove_row_uid(&mut state.mcp_map_row_uids, &server_index, index);
            }
        }
        McpEvent::EditMcpMapKey(server_index, index, new_key) => {
            // Rename the key in place, keeping the entry's position so
            // the row (and its input focus) doesn't jump while typing.
            // Renames that would collide with an existing key are ignored.
            if let Some(map) = state.mcp_map_mut(server_index)
                && index < map.len()
                && !map.contains_key(&new_key)
                && let Some((_, value)) = map.shift_remove_index(index)
            {
                let last = map.len();
                map.insert(new_key, value);
                map.move_index(last, index);
            }
        }
        McpEvent::EditMcpMapValue(server_index, index, v) => {
            if let Some(map) = state.mcp_map_mut(server_index)
                && let Some((_, value)) = map.get_index_mut(index)
            {
                *value = v;
            }
        }
        McpEvent::SaveMcp => {
            state.mcp_map_row_uids.clear();
            // Drop servers left with a blank name — they cannot be connected.
            state
                .working_mcp
                .servers
                .retain(|s| !s.name.trim().is_empty());
            for s in &mut state.working_mcp.servers {
                s.name = s.name.trim().to_string();
                // Drop key/value entries with a blank key.
                match &mut s.transport {
                    McpTransport::Stdio { env_vars, .. } => {
                        env_vars.retain(|k, _| !k.trim().is_empty());
                    }
                    McpTransport::Http { headers, .. } => {
                        headers.retain(|k, _| !k.trim().is_empty());
                    }
                }
            }
            // Deduplicate server names — keep the first occurrence of each name.
            // Duplicate names would corrupt the connection map and enable state.
            let mut seen = std::collections::HashSet::new();
            state
                .working_mcp
                .servers
                .retain(|s| seen.insert(s.name.clone()));
            // Collapse the card — indices may have shifted after pruning.
            state.expanded_mcp = None;
            state.save_feedback = Some(SettingsTab::McpServers);
        }
    }
}
