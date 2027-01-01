//! Prompt panel views: system-prompt fields and the user-prompt composer,
//! menus, and files tree.

use crabot::i18n::Lang;
use crabot::system::{
    AGENTS_MD, DATE, FilepathEntry, NEW_WORKSPACE_LABEL, PREAMBLE, SKILLS, WORKSPACE,
    WORKSPACE_TREE,
};
use crabot::user::{AttachmentKind, WorkMode};
use gpui_kit::base::{ElementExt as _, h_flex, v_flex};
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::scroll::{Scrollbar, ScrollbarAxis};
use gpui_kit::component::select::Select;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, App as GpuiApp, ClipboardEntry, Div, ElementId, FontWeight, Hsla,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, TextAlign, WeakEntity, Window, div, px,
};

use super::WorkspacePickerState;
use crate::app::{App, Message, PromptEvent, PromptMenu, PromptWorkspaceState};
use crate::ui::app_view::{
    AppView, Bindings, FieldKey, SelectKey, WorkspaceConfirm, dispatch_menu_open_change,
};
use crate::ui::icons;
use crate::ui::theme::{active_colors, input_background};
use crate::ui::widgets::{
    CheckboxExt as _, always_scrollbar, dispatch_deferred, framed_select, keyed_scroll_handle,
    menu_popover, on_bool_message, on_message,
};

/// Workspace picker geometry: fixed row height, visible rows, and list padding.
const WORKSPACE_ROW_HEIGHT: f32 = 28.0;
const WORKSPACE_VISIBLE_ROWS: usize = 10;
const WORKSPACE_LIST_PADDING: f32 = 4.0;
const WORKSPACE_LIST_HEIGHT: f32 =
    WORKSPACE_ROW_HEIGHT * WORKSPACE_VISIBLE_ROWS as f32 + WORKSPACE_LIST_PADDING * 2.0;
/// Fallback popup width before the trigger has been measured.
const WORKSPACE_POPOVER_WIDTH: f32 = 240.0;

/// System-prompt panel: heading plus its toggleable section fields.
pub(crate) fn system_prompt_section(
    prompt: &PromptWorkspaceState,
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    workspace_picker: &WorkspacePickerState,
    cx: &GpuiApp,
) -> AnyElement {
    let mut fields = v_flex()
        .w_full()
        .gap_2()
        .child(preamble_picker_view(
            prompt.preamble_enabled,
            lang,
            root,
            bindings,
        ))
        .child(skills_picker_view(
            prompt.skills_enabled,
            prompt.skills_menu_expanded,
            &prompt.skills_options,
            &prompt.selected_skills,
            lang,
            root,
            cx,
        ))
        .child(workspace_field_view(
            prompt,
            lang,
            root,
            workspace_picker,
            cx,
        ));
    if prompt.agents_md_exists {
        fields = fields.child(agents_md_field_view(&prompt.agents_md, root));
    }
    fields = fields.child(date_field_view(&prompt.date, lang, root, bindings, cx));

    // Extra top offset below the model card.
    heading_section(
        "prompt-heading-system",
        lang.tr("System Prompt"),
        fields.into_any_element(),
    )
    .pt(px(4.0))
    .into_any_element()
}

/// Section heading above its content, shared by the System Prompt and User Prompt panels.
/// `id` keeps the heading's a11y node distinct: `Label` defaults its id to the call site.
fn heading_section(id: &'static str, label: impl Into<SharedString>, content: AnyElement) -> Div {
    v_flex()
        .w_full()
        .gap(px(4.0))
        .child(
            Label::new(label)
                .id(id)
                .font_weight(FontWeight::BOLD)
                .text_size(px(14.0))
                .line_height(gpui_kit::relative(1.375)),
        )
        .child(content)
}

/// User-prompt panel: heading plus composer, menus, and files tree.
pub(crate) fn user_prompt_section(
    app: &App,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    window: &mut Window,
    cx: &mut GpuiApp,
) -> AnyElement {
    heading_section(
        "prompt-heading-user",
        app.settings.language.tr("User Prompt"),
        user_prompt_view(app, root, bindings, window, cx),
    )
    .into_any_element()
}

pub(crate) fn expandable_header(
    name: &'static str,
    checked: bool,
    expanded: bool,
    lang: Lang,
    root: &WeakEntity<AppView>,
    cx: &GpuiApp,
) -> AnyElement {
    h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap_1()
        .child(
            Checkbox::new(ElementId::from(format!("prompt-enable-{name}")))
                .label(lang.tr(name).to_string())
                .text_size(px(16.0))
                .center_label()
                .checked(checked)
                .on_change(on_bool_message(root, move |v| {
                    Message::Prompt(PromptEvent::ToggleEnabled(name, v))
                })),
        )
        .child(icons::disclosure_button(
            format!("prompt-expand-{name}"),
            expanded,
            lang,
            root,
            Message::Prompt(PromptEvent::ToggleExpanded(name)),
            cx,
        ))
        .into_any_element()
}

/// Two-column prompt row: leading label and trailing control.
fn field_row(label: impl gpui_kit::IntoElement, control: impl gpui_kit::IntoElement) -> AnyElement {
    h_flex()
        .w_full()
        .items_center()
        .gap_1()
        .child(div().flex_1().min_w_0().child(label))
        .child(div().flex_1().min_w_0().child(control))
        .into_any_element()
}

/// Styled select cell shared by prompt file pickers.
fn picker_control(key: &SelectKey, bindings: &Bindings) -> AnyElement {
    match bindings.select(key) {
        Some(e) => framed_select(e.clone(), Select::new(&e).small().text_size(px(16.0)), 30.0)
            .into_any_element(),
        None => div().into_any_element(),
    }
}

/// Dropdown trigger button shared by the prompt picker popovers.
fn picker_trigger(id: &'static str, label: impl Into<SharedString>, cx: &GpuiApp) -> Button {
    Button::new(id)
        .small()
        .w_full()
        .h(px(30.0))
        .text_size(px(16.0))
        .bg(input_background(cx))
        .dropdown_caret(true)
        .border_1()
        .border_color(cx.theme().border)
        .label(label)
}

/// Content and state of one workspace picker row.
struct WorkspaceRow {
    id: ElementId,
    label: String,
    checked: bool,
    highlighted: bool,
    message: Message,
}

/// Fixed-height workspace picker row with cursor/current styling.
fn workspace_row(
    row: WorkspaceRow,
    (hover_bg, hover_fg): (Hsla, Hsla),
    root: &WeakEntity<AppView>,
) -> AnyElement {
    h_flex()
        .id(row.id)
        .w_full()
        .min_w_0()
        .h(px(WORKSPACE_ROW_HEIGHT))
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .gap_1()
        .px(px(8.0))
        .rounded(px(6.0))
        .text_size(px(14.0))
        .line_height(gpui_kit::relative(1.25))
        .cursor_pointer()
        .when(row.highlighted, |this| {
            this.bg(hover_bg).text_color(hover_fg)
        })
        .hover(move |style| style.bg(hover_bg).text_color(hover_fg))
        .child(div().flex_1().min_w_0().truncate().child(row.label))
        .child(
            Icon::new(IconName::Check)
                .xsmall()
                .flex_shrink_0()
                .when(!row.checked, |this| this.invisible()),
        )
        .on_click(on_message(root, row.message))
        .into_any_element()
}

/// Workspace picker: fixed-height scrolling list plus a pinned "Select new..." footer.
fn workspace_picker_control(
    prompt: &PromptWorkspaceState,
    lang: Lang,
    root: &WeakEntity<AppView>,
    picker: &WorkspacePickerState,
    cx: &GpuiApp,
) -> AnyElement {
    let rows = prompt.workspace_rows();
    let current_row = rows.current_row();
    let entries = rows.into_entries();
    let trigger_label = current_row
        .and_then(|row| entries.get(row))
        .map(|entry| entry.display.clone())
        .unwrap_or_else(|| lang.tr("Please select").to_string());

    let colors = active_colors(cx);
    let hover_bg: Hsla = colors.accent.into();
    let hover_fg: Hsla = colors.on_accent.into();
    let border_color = cx.theme().border;
    let open_root = root.clone();
    let content_root = root.clone();
    let action_root = root.clone();
    let scroll = picker.scroll.clone();
    let open_scroll = picker.scroll.clone();
    let content_focus = picker.focus.clone();
    let trigger_width = picker.trigger_width.clone();
    let width = trigger_width.get();
    let popup_width = if width > 0.0 {
        width
    } else {
        WORKSPACE_POPOVER_WIDTH
    };
    let cursor = prompt.workspace_menu_cursor;

    let popover = Popover::new("workspace-picker-popover")
        .anchor(Anchor::TopLeft)
        .offset(px(1.0))
        .p(px(0.0))
        .w(px(popup_width))
        .open(prompt.workspace_menu_expanded)
        .track_focus(&picker.focus)
        .on_open_change(
            move |is_open: &bool, window: &mut Window, cx: &mut GpuiApp| {
                if *is_open && let Some(row) = current_row {
                    open_scroll.scroll_to_item(row);
                }
                dispatch_menu_open_change(&open_root, window, cx, PromptMenu::Workspace, *is_open);
            },
        )
        .trigger(picker_trigger(
            "workspace-picker-trigger",
            trigger_label,
            cx,
        ))
        .content(move |_, _, _| -> AnyElement {
            let mut list = v_flex()
                .id("workspace-popover-list")
                .w_full()
                .max_h(px(WORKSPACE_LIST_HEIGHT))
                .px(px(WORKSPACE_LIST_PADDING))
                .py(px(WORKSPACE_LIST_PADDING))
                .overflow_y_scroll()
                .track_scroll(&scroll);
            for (index, entry) in entries.iter().enumerate() {
                list = list.child(workspace_row(
                    WorkspaceRow {
                        id: ElementId::from(format!("workspace-option-{index}")),
                        label: entry.display.clone(),
                        checked: current_row == Some(index),
                        highlighted: index == cursor,
                        message: Message::Prompt(PromptEvent::SelectWorkspace(entry.path.clone())),
                    },
                    (hover_bg, hover_fg),
                    &content_root,
                ));
            }
            let footer = workspace_row(
                WorkspaceRow {
                    id: ElementId::from("workspace-select-new"),
                    label: lang.tr(NEW_WORKSPACE_LABEL).to_string(),
                    checked: false,
                    highlighted: cursor >= entries.len(),
                    message: Message::Prompt(PromptEvent::PickWorkspace),
                },
                (hover_bg, hover_fg),
                &content_root,
            );

            div()
                .w_full()
                .track_focus(&content_focus)
                .key_context("WorkspacePicker")
                .on_action({
                    let action_root = action_root.clone();
                    move |_: &WorkspaceConfirm, window: &mut Window, cx: &mut GpuiApp| {
                        dispatch_deferred(
                            &action_root,
                            window,
                            cx,
                            vec![Message::Prompt(PromptEvent::ConfirmWorkspace)],
                        );
                    }
                })
                .child(
                    div()
                        .relative()
                        .w_full()
                        .child(list)
                        .child(Scrollbar::vertical(&scroll).viewport_from_layout()),
                )
                .child(
                    div()
                        .w_full()
                        .border_t_1()
                        .border_color(border_color)
                        .p(px(WORKSPACE_LIST_PADDING))
                        .child(footer),
                )
                .into_any_element()
        })
        .into_any_element();

    div()
        .w_full()
        .on_prepaint(move |bounds, _, _| {
            trigger_width.set(f32::from(bounds.size.width));
        })
        .child(popover)
        .into_any_element()
}

pub(crate) fn preamble_picker_view(
    checked: bool,
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
) -> AnyElement {
    let label = Checkbox::new("preamble-enable")
        .label(lang.tr(PREAMBLE).to_string())
        .text_size(px(16.0))
        .center_label()
        .checked(checked)
        .on_change(on_bool_message(root, |v| {
            Message::Prompt(PromptEvent::ToggleEnabled(PREAMBLE, v))
        }));
    // 1.6.0 refreshed the file list whenever the picker was opened.
    let refresh_root = root.clone();
    let picker = div()
        .id("preamble-picker-wrap")
        .w_full()
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            dispatch_deferred(
                &refresh_root,
                window,
                cx,
                vec![Message::Prompt(PromptEvent::RefreshPreambleOptions)],
            );
        })
        .child(picker_control(&SelectKey::Preamble, bindings));
    field_row(label, picker)
}

/// Skills checkbox + multi-select popover of skill files.
pub(crate) fn skills_picker_view(
    enabled: bool,
    expanded: bool,
    options: &[FilepathEntry],
    selected: &[String],
    lang: Lang,
    root: &WeakEntity<AppView>,
    cx: &GpuiApp,
) -> AnyElement {
    let summary = if selected.is_empty() {
        lang.tr("None selected").to_string()
    } else if selected.len() <= 2 {
        selected.join(", ")
    } else {
        selected[..2].join(", ") + "..."
    };

    let option_names: Vec<String> = options.iter().map(|e| e.display.clone()).collect();
    let selected_names: Vec<String> = selected.to_vec();
    let open_root = root.clone();
    let content_root = root.clone();
    let popover = Popover::new("skills-popover")
        .anchor(Anchor::TopLeft)
        .offset(px(1.0))
        .p(px(4.0))
        .w(px(240.0))
        .open(expanded)
        .on_open_change(move |open: &bool, window: &mut Window, cx: &mut GpuiApp| {
            dispatch_menu_open_change(&open_root, window, cx, PromptMenu::Skills, *open);
        })
        .trigger(picker_trigger("skills-trigger", summary, cx))
        .content(move |_, _, _| -> AnyElement {
            let mut col = v_flex().w_full().gap_1();
            let content_root = content_root.clone();
            for name in &option_names {
                let checked = selected_names.contains(name);
                let toggle_name = name.clone();
                col = col.child(
                    Checkbox::new(ElementId::from(format!("skill-cb-{name}")))
                        .label(name.clone())
                        .checked(checked)
                        .on_change(on_bool_message(&content_root, move |v| {
                            Message::Prompt(PromptEvent::ToggleSkill(toggle_name.clone(), v))
                        })),
                );
            }
            div()
                .id("skills-popover-scroll")
                .w_full()
                .max_h(px(280.0))
                .child(col)
                .overflow_y_scroll()
                .into_any_element()
        });

    let label = Checkbox::new("skills-enable")
        .label(lang.tr(SKILLS).to_string())
        .text_size(px(16.0))
        .center_label()
        .checked(enabled)
        .on_change(on_bool_message(root, |v| {
            Message::Prompt(PromptEvent::ToggleEnabled(SKILLS, v))
        }));
    field_row(label, popover.into_any_element())
}

pub(crate) fn workspace_field_view(
    prompt: &PromptWorkspaceState,
    lang: Lang,
    root: &WeakEntity<AppView>,
    picker: &WorkspacePickerState,
    cx: &GpuiApp,
) -> AnyElement {
    let label = Checkbox::new("workspace-enable")
        .label(lang.tr(WORKSPACE).to_string())
        .text_size(px(16.0))
        .center_label()
        .checked(prompt.workspace.0)
        .on_change(on_bool_message(root, |v| {
            Message::Prompt(PromptEvent::ToggleEnabled(WORKSPACE, v))
        }));
    field_row(
        label,
        workspace_picker_control(prompt, lang, root, picker, cx),
    )
}

pub(crate) fn agents_md_field_view(
    field: &(bool, String),
    root: &WeakEntity<AppView>,
) -> AnyElement {
    Checkbox::new("agents-md-enable")
        .label(AGENTS_MD.to_string())
        .text_size(px(16.0))
        .center_label()
        .checked(field.0)
        .on_change(on_bool_message(root, |v| {
            Message::Prompt(PromptEvent::ToggleEnabled(AGENTS_MD, v))
        }))
        .into_any_element()
}

pub(crate) fn date_field_view(
    field: &(bool, String),
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    cx: &GpuiApp,
) -> AnyElement {
    let mut row = h_flex().w_full().items_center().gap_2().child(
        Checkbox::new("date-enable")
            .label(lang.tr(DATE).to_string())
            .text_size(px(16.0))
            .center_label()
            .flex_1()
            .checked(field.0)
            .on_change(on_bool_message(root, |v| {
                Message::Prompt(PromptEvent::ToggleEnabled(DATE, v))
            })),
    );
    if let Some(e) = bindings.input(&FieldKey::PromptDate) {
        row = row.child(
            div().w(px(110.0)).child(
                Input::new(&e)
                    .id("prompt-date-input")
                    .small()
                    .w_full()
                    .h(px(26.0))
                    .px(px(6.0))
                    .text_size(px(16.0))
                    .rounded(px(2.0))
                    .bg(cx.theme().button)
                    .border_color(active_colors(cx).border_strong)
                    .text_align(TextAlign::Center),
            ),
        );
    }
    row.into_any_element()
}

pub(crate) fn user_prompt_view(
    app: &App,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    window: &mut Window,
    cx: &mut GpuiApp,
) -> AnyElement {
    let prompt = &app.prompt;
    let lang = app.settings.language;
    let has_model_target = !prompt.multi_model.is_active(&app.models)
        || prompt.multi_model.selected_count(&app.models) > 0;
    let can_send = has_model_target
        && (!prompt.user_prompt.trim().is_empty() || !prompt.attachments.is_empty());

    // Work mode toggle + joined mode segments.
    let mut workmode_tabs = h_flex().items_center();
    for (ix, mode) in WorkMode::all().iter().enumerate() {
        let mode = *mode;
        let mut button = Button::new(("workmode-tab", ix))
            .small()
            .h(px(26.0))
            .px(px(10.0))
            .text_size(px(13.0))
            .rounded(px(0.0))
            .border_1()
            .border_color(cx.theme().border)
            .label(mode.label(lang).to_string())
            .on_click(on_message(
                root,
                Message::Prompt(PromptEvent::SelectWorkMode(mode)),
            ));
        if ix > 0 {
            button = button.ml(px(-1.0));
        }
        button = if mode == prompt.workmode {
            button.primary()
        } else {
            button.secondary()
        };
        workmode_tabs = workmode_tabs.child(button);
    }

    let workmode_row = h_flex()
        .w_full()
        .items_center()
        .gap_2()
        .child(
            div().flex_1().min_w_0().child(
                Checkbox::new("workmode-enable")
                    .label(lang.tr("Work mode").to_string())
                    .text_size(px(16.0))
                    .center_label()
                    .whitespace_nowrap()
                    .checked(prompt.workmode_enabled)
                    .on_change(on_bool_message(root, |v| {
                        Message::Prompt(PromptEvent::ToggleWorkMode(v))
                    })),
            ),
        )
        .child(workmode_tabs);

    let files = files_field_view(
        &prompt.files,
        !prompt.workspace.1.as_os_str().is_empty(),
        lang,
        root,
        window,
        cx,
    );

    // Composer textarea with image-paste interception.
    let composer = bindings.composer();
    let paste_root = root.clone();
    let editor = Textarea::new(&composer)
        .w_full()
        .h(px(120.0))
        .text_size(px(16.0))
        .rounded(px(2.0))
        .bg(input_background(cx))
        .border_color(active_colors(cx).border_strong)
        .aria_label(lang.tr("User Prompt").to_string())
        .on_paste(
            move |item: &gpui_kit::ClipboardItem, window: &mut Window, cx: &mut GpuiApp| -> bool {
                let mut images = Vec::new();
                for entry in item.entries() {
                    if let ClipboardEntry::Image(img) = entry {
                        images.push(std::sync::Arc::new(img.clone()));
                    }
                }
                if images.is_empty() {
                    false
                } else {
                    dispatch_deferred(
                        &paste_root,
                        window,
                        cx,
                        vec![Message::Prompt(PromptEvent::PasteImages(images))],
                    );
                    true
                }
            },
        );

    let recipe_popover = recipe_popover_view(app, root, lang, cx);
    let attach_button = Button::new("attach-menu-btn")
        .small()
        .h(px(27.0))
        .px(px(8.0))
        .text_size(px(14.0))
        .border_1()
        .border_color(cx.theme().border)
        .label(lang.tr("Attachment ▾").to_string());
    let attach_menu = menu_popover("menu:attach", attach_button, {
        let menu_root = root.clone();
        move |menu, _, _| {
            menu.item(
                PopupMenuItem::new(lang.tr("Attach text file").to_string()).on_click(on_message(
                    &menu_root,
                    Message::Prompt(PromptEvent::AttachFile(AttachmentKind::Text)),
                )),
            )
            .item(
                PopupMenuItem::new(lang.tr("Attach image file").to_string()).on_click(on_message(
                    &menu_root,
                    Message::Prompt(PromptEvent::AttachFile(AttachmentKind::Image)),
                )),
            )
        }
    });

    let mut col = v_flex()
        .w_full()
        .gap(px(4.0))
        .pb(px(4.0))
        .child(workmode_row)
        .child(files);
    if prompt.drop_hover {
        col = col.child(
            Alert::info(
                "drop-hover-alert",
                lang.tr("Drop files to attach").to_string(),
            )
            .banner(),
        );
    }
    col = col.child(div().w_full().child(editor));

    if !prompt.attachments.is_empty() {
        let mut chips = div().w_full().flex().flex_row().flex_wrap().gap_1();
        for (index, item) in prompt.attachments.iter().enumerate() {
            let tip = lang.tr("Remove attachment").to_string();
            chips = chips.child(
                h_flex()
                    .id(("attachment-chip", index))
                    .items_center()
                    .gap_1()
                    .child(Label::new(format!(
                        "{} {}",
                        item.kind.icon(),
                        item.display_name()
                    )))
                    .child(
                        Button::new(("remove-attachment", index))
                            .icon(IconName::Close)
                            .ghost()
                            .xsmall()
                            .accessibility_label(tip.clone())
                            .tooltip(tip)
                            .on_click(on_message(
                                root,
                                Message::Prompt(PromptEvent::RemoveAttachment(index)),
                            )),
                    ),
            );
        }
        col = col.child(chips);
    }

    col.child(
        h_flex()
            .w_full()
            .items_center()
            .gap_2()
            .child(recipe_popover)
            .child(attach_menu)
            .child(div().flex_1())
            .child({
                let mut send = Button::new("send-prompt-btn")
                    .primary()
                    .small()
                    .h(px(28.0))
                    .text_size(px(13.0))
                    .label(lang.tr("Send").to_string())
                    .w(px(80.0))
                    .on_click(on_message(root, Message::Prompt(PromptEvent::SendPrompt)));
                if !can_send {
                    // Half-strength accent fill with the normal label color.
                    let c = active_colors(cx);
                    send = send
                        .disabled(true)
                        .bg(gpui_kit::Hsla {
                            a: 0.5,
                            ..c.accent.into()
                        })
                        .text_color(c.on_accent);
                }
                send
            }),
    )
    .into_any_element()
}

fn recipe_popover_view(
    app: &App,
    root: &WeakEntity<AppView>,
    lang: crabot::i18n::Lang,
    cx: &GpuiApp,
) -> impl IntoElement {
    let prompt = &app.prompt;
    let mode_key = prompt.workmode.name.to_lowercase();
    let recipes: Vec<String> = app
        .settings
        .prompt_recipes
        .get(&mode_key)
        .cloned()
        .unwrap_or_default();
    let open_root = root.clone();
    let content_root = root.clone();
    let colors = active_colors(cx);
    let hover_bg: gpui_kit::Hsla = colors.accent.into();
    let hover_fg: gpui_kit::Hsla = colors.on_accent.into();

    Popover::new("recipe-popover")
        .anchor(Anchor::TopLeft)
        .offset(px(1.0))
        .p(px(4.0))
        .w(px(360.0))
        .open(prompt.recipe_dropdown_expanded)
        .on_open_change(move |open: &bool, window: &mut Window, cx: &mut GpuiApp| {
            dispatch_menu_open_change(&open_root, window, cx, PromptMenu::Recipe, *open);
        })
        .trigger(
            Button::new("recipe-trigger")
                .small()
                .h(px(27.0))
                .px(px(8.0))
                .text_size(px(14.0))
                .bg(input_background(cx))
                .border_1()
                .border_color(cx.theme().border)
                .label(lang.tr("Recipes ▾").to_string()),
        )
        .content(move |_, _, _| -> AnyElement {
            let mut col = v_flex().w_full().gap(px(2.0));
            for (i, recipe) in recipes.iter().enumerate() {
                col = col.child(
                    div()
                        .id(("recipe-item", i))
                        .w_full()
                        .min_w_0()
                        .px(px(10.0))
                        .py(px(4.0))
                        .rounded(px(6.0))
                        .text_size(px(14.0))
                        .line_height(gpui_kit::relative(1.25))
                        .child(div().w_full().min_w_0().child(recipe.clone()))
                        .hover(move |style| style.bg(hover_bg).text_color(hover_fg))
                        .on_click(on_message(
                            &content_root,
                            Message::Prompt(PromptEvent::SelectRecipe(i)),
                        )),
                );
            }
            div()
                .id("recipe-popover-scroll")
                .w_full()
                .max_h(px(260.0))
                .child(col)
                .overflow_y_scroll()
                .into_any_element()
        })
}

fn files_field_view(
    files: &crate::app::FileTreePane,
    workspace_set: bool,
    lang: crabot::i18n::Lang,
    root: &WeakEntity<AppView>,
    window: &mut Window,
    cx: &mut GpuiApp,
) -> AnyElement {
    let header = expandable_header(
        WORKSPACE_TREE,
        files.enabled,
        files.expanded,
        lang,
        root,
        cx,
    );
    if !files.expanded {
        return v_flex().w_full().child(header).into_any_element();
    }

    let body: AnyElement = if files.tree.is_empty() {
        let text = if workspace_set {
            lang.tr("Loading…")
        } else {
            lang.tr("No workspace selected.")
        };
        div()
            .text_color(cx.theme().muted_foreground)
            .child(
                Label::new(text.to_string())
                    .text_size(px(12.0))
                    .line_height(gpui_kit::relative(1.375)),
            )
            .into_any_element()
    } else {
        let scroll_handle = keyed_scroll_handle(window, cx, ("workspace-tree-scroll-state", 0u64));
        div()
            .relative()
            .w_full()
            .h(px(200.0))
            .rounded(px(2.0))
            .border_1()
            .border_color(active_colors(cx).border_strong)
            .bg(input_background(cx))
            .child(
                h_flex()
                    .id("workspace-tree-scroll")
                    .size_full()
                    .items_start()
                    .overflow_scroll()
                    .track_scroll(&scroll_handle)
                    .child(
                        h_flex()
                            .flex_none()
                            .flex_nowrap()
                            .items_start()
                            .px(px(6.0))
                            .py(px(4.0))
                            .font_family(cx.theme().mono_font_family.clone())
                            .child(
                                Label::new(files.tree.clone())
                                    .text_size(px(16.0))
                                    .line_height(gpui_kit::relative(1.375))
                                    .whitespace_nowrap(),
                            ),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(always_scrollbar(
                        &scroll_handle,
                        "workspace-tree-vscroll",
                        ScrollbarAxis::Vertical,
                    ))
                    .child(always_scrollbar(
                        &scroll_handle,
                        "workspace-tree-hscroll",
                        ScrollbarAxis::Horizontal,
                    )),
            )
            .into_any_element()
    };

    v_flex()
        .w_full()
        .gap_1()
        .pt(px(4.0))
        .child(header)
        .child(body)
        .into_any_element()
}
