//! "MCP Servers" settings tab: each configured server is a collapsible card with an edit form.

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
use indexmap::IndexMap;

use super::layout::{
    add_section, card_rule, collapse_toggle, compact_settings_select, delete_button, form_row,
    hint, input_field, key_value_row, save_action_row, settings_card, settings_click,
    settings_heading, settings_input,
};
use crate::app::settings::mcp_servers::McpEvent;
use crate::app::settings::state::SettingsState;
use crate::app::settings::types::{SettingsEvent, SettingsTab, settings_event_message};
use crate::ui::app_view::{AppView, Bindings, FieldKey, SelectKey};
use crate::ui::widgets::{CheckboxExt as _, on_bool_message};
use crabot::i18n::Lang;
use crabot::tools::mcp::{McpServer, McpTransport};

pub(super) fn mcp_servers_page(
    state: &SettingsState,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    _window: &mut Window,
    cx: &mut GpuiApp,
) -> AnyElement {
    let lang = state.language;
    let count = state.working_mcp.servers.len();
    let header = h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(settings_heading(lang.tr("MCP Servers"), cx))
        .child(
            Button::new("new-mcp-server")
                .primary()
                .small()
                .label(lang.tr("+ New Server"))
                .on_click(settings_click(root, McpEvent::NewMcp)),
        );

    let mut page = v_flex().w_full().gap(px(12.0)).child(header);
    if count == 0 {
        page = page.child(hint(
            cx,
            lang.tr("No MCP servers yet. Click + New Server to configure one."),
        ));
    } else {
        let mut cards = v_flex().w_full().gap(px(8.0));
        for (i, server) in state.working_mcp.servers.iter().enumerate() {
            cards = cards.child(div().id(("mcp-server-card", i)).w_full().child(server_card(
                state,
                i,
                server,
                state.expanded_mcp == Some(i),
                lang,
                root,
                bindings,
                cx,
            )));
        }
        page = page.child(cards);
    }

    page.child(save_action_row(
        state,
        SettingsTab::McpServers,
        SettingsEvent::Mcp(McpEvent::SaveMcp),
        root,
    ))
    .into_any_element()
}

// ── Server card ─────────────────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
fn server_card(
    state: &SettingsState,
    index: usize,
    server: &McpServer,
    expanded: bool,
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    cx: &GpuiApp,
) -> AnyElement {
    let display_name = if server.name.trim().is_empty() {
        lang.tr("untitled").to_string()
    } else {
        server.name.clone()
    };

    let toggle = collapse_toggle(
        ("toggle-mcp", index),
        expanded,
        lang.tr("Toggle MCP server"),
        root,
        McpEvent::ToggleMcp(index),
        cx,
        h_flex()
            .items_center()
            .gap(px(6.0))
            .child(
                Label::new(display_name)
                    .id(("mcp-server-name", index))
                    .font_weight(gpui_kit::FontWeight::BOLD)
                    .text_size(px(13.0))
                    .line_height(relative(1.375)),
            )
            .child(
                hint(cx, transport_summary(&server.transport)).id(("mcp-server-summary", index)),
            ),
    );
    let header_row = h_flex()
        .w_full()
        .gap(px(6.0))
        .items_center()
        .child(toggle)
        .child(div().flex_1())
        .child(delete_button(
            ("delete-mcp", index),
            lang.tr("Delete"),
            root,
            McpEvent::DeleteMcp(index),
            cx,
        ));

    let mut card = settings_card(cx)
        .py(px(10.0))
        .gap(px(10.0))
        .child(header_row);
    if expanded {
        card = card
            .child(card_rule(cx))
            .child(server_form(state, index, server, lang, root, bindings, cx));
    }
    card.into_any_element()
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

#[allow(clippy::too_many_arguments)]
fn server_form(
    state: &SettingsState,
    index: usize,
    server: &McpServer,
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    cx: &GpuiApp,
) -> Div {
    let name_key = FieldKey::McpName(index);
    let transport_widget = compact_settings_select(&SelectKey::McpTransport(index), bindings)
        .map(|select| select.into_any_element())
        .unwrap_or_else(|| div().into_any_element());

    let (transport_fields, map) = match &server.transport {
        McpTransport::Stdio { env_vars, .. } => {
            let cmd_key = FieldKey::McpCmd(index);
            (
                input_field(
                    lang.tr("Command"),
                    "",
                    settings_input(&cmd_key, bindings, lang.tr("Command"), cx),
                    cx,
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
                    "",
                    settings_input(&url_key, bindings, lang.tr("URL"), cx),
                    cx,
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
        .gap(px(8.0))
        .child(input_field(
            lang.tr("Name"),
            "",
            settings_input(&name_key, bindings, lang.tr("Name"), cx),
            cx,
        ))
        .child(form_row(
            lang.tr("Transport"),
            div().w(px(110.0)).child(transport_widget),
            cx,
        ))
        .child(transport_fields)
        .child(map_section(state, index, map, lang, root, bindings, cx))
        .child(form_row(
            lang.tr("Qualify"),
            Checkbox::new(("mcp-qualify", index))
                .label(qualify_label)
                .text_size(px(16.0))
                .center_label()
                .checked(server.qualify_tool_names)
                .on_change(on_bool_message(root, move |v| {
                    settings_event_message(McpEvent::ToggleMcpQualify(index, v))
                })),
            cx,
        ))
}

// ── Env vars / headers ──────────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
fn map_section(
    state: &SettingsState,
    server_index: usize,
    map: (&str, &str, &IndexMap<String, String>),
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    cx: &GpuiApp,
) -> Div {
    let (label, key_placeholder, map) = map;
    let cards = map
        .iter()
        .enumerate()
        .map(|(entry_index, _)| {
            map_entry_row(
                state,
                server_index,
                entry_index,
                key_placeholder,
                lang,
                root,
                bindings,
                cx,
            )
            .into_any_element()
        })
        .collect();
    add_section(
        label,
        lang,
        gpui_kit::ElementId::named_usize("add-mcp-map", server_index),
        root,
        McpEvent::AddMcpMapEntry(server_index),
        cards,
        cx,
    )
}

#[allow(clippy::too_many_arguments)]
fn map_entry_row(
    state: &SettingsState,
    server_index: usize,
    index: usize,
    key_placeholder: &str,
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    cx: &GpuiApp,
) -> Div {
    let uid = state.mcp_map_row_uids.get(&server_index, index);
    let key_input = uid
        .map(FieldKey::McpMapKey)
        .and_then(|key| settings_input(&key, bindings, key_placeholder, cx));
    let value_input = uid
        .map(FieldKey::McpMapValue)
        .and_then(|key| settings_input(&key, bindings, lang.tr("value"), cx));
    let delete = delete_button(
        ("delete-mcp-map", (server_index << 16) + index),
        lang.tr("Delete entry"),
        root,
        McpEvent::DeleteMcpMapEntry(server_index, index),
        cx,
    );
    key_value_row(key_input, value_input, delete, cx)
}
