//! Prompt Recipes settings page per work mode.

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App as GpuiApp, AppContext as _, Context, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, WeakEntity, Window,
    div, px, relative,
};

use super::layout::{
    card_rule, collapse_toggle, delete_button, hint, save_action_row, settings_card,
    settings_heading, settings_input,
};
use crate::app::settings::prompt_recipes::RecipesEvent;
use crate::app::settings::state::{SettingsState, count_label};
use crate::app::settings::types::{SettingsEvent, SettingsTab, settings_event_message};
use crate::ui::app_view::{AppView, Bindings, FieldKey};
use crate::ui::theme::active_colors;
use crate::ui::widgets::{dispatch_deferred, on_message};
use crabot::i18n::Lang;
use crabot::user::WorkMode;

// ── Page ───────────────────────────────────────────────────────────

pub(super) fn prompt_recipes_page(
    state: &SettingsState,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    _window: &mut Window,
    cx: &mut GpuiApp,
) -> AnyElement {
    let lang = state.language;
    let mut body = v_flex().w_full().gap(px(8.0));

    let work_modes = WorkMode::all();
    if work_modes.is_empty() {
        body = body.child(hint(
            cx,
            lang.tr("No work modes found. Ensure workmode.md is configured."),
        ));
    } else {
        for (i, mode) in work_modes.iter().enumerate() {
            body = body.child(mode_card(
                state,
                i,
                mode,
                state.expanded_recipe_mode == Some(i),
                lang,
                root,
                bindings,
                cx,
            ));
        }
    }

    v_flex()
        .w_full()
        .gap(px(12.0))
        .child(settings_heading(lang.tr("Prompt Recipes"), cx))
        .child(body)
        .child(save_action_row(
            state,
            SettingsTab::PromptRecipes,
            SettingsEvent::Recipes(RecipesEvent::SavePromptRecipes),
            root,
        ))
        .into_any_element()
}

struct RecipeDragPayload {
    from_uid: u64,
    mode_key: String,
    label: String,
}

struct RecipeDragPreview(String);

impl Render for RecipeDragPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = active_colors(cx);
        div()
            .px(px(10.0))
            .py(px(4.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(c.border_strong)
            .bg(c.card)
            .text_color(c.text)
            .text_size(px(12.0))
            .child(self.0.clone())
    }
}

#[allow(clippy::too_many_arguments)]
fn mode_card(
    state: &SettingsState,
    index: usize,
    mode: &WorkMode,
    expanded: bool,
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    cx: &GpuiApp,
) -> AnyElement {
    let mode_key = mode.name.to_lowercase();
    let recipes = state
        .working_prompt_recipes
        .get(&mode_key)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let display_name = mode.label(lang).to_string();
    let toggle = collapse_toggle(
        ("recipe-mode-toggle", index),
        expanded,
        display_name.clone(),
        root,
        RecipesEvent::ToggleRecipeMode(index),
        cx,
        h_flex()
            .items_center()
            .gap(px(6.0))
            .child(
                Label::new(display_name)
                    .id(("recipe-mode-name", index))
                    .font_weight(gpui_kit::FontWeight::BOLD)
                    .text_size(px(13.0))
                    .line_height(relative(1.375)),
            )
            .child(
                hint(cx, count_label(lang, recipes.len(), lang.tr("recipe")))
                    .id(format!("recipe-mode-count-{index}")),
            ),
    );
    let header = h_flex().w_full().items_center().child(toggle);

    let mut card = settings_card(cx).py(px(10.0)).gap(px(10.0)).child(header);
    if expanded {
        card = card.child(card_rule(cx));
        let mut list = v_flex().w_full().gap(px(8.0));
        if recipes.is_empty() {
            list = list.child(hint(
                cx,
                lang.tr("No recipes for this mode. Click + Add Recipe to create one."),
            ));
        }
        for idx in 0..recipes.len() {
            let uid = state.recipe_row_uids.get(&mode_key, idx);
            let input = uid.and_then(|id| {
                settings_input(&FieldKey::Recipe(id), bindings, lang.tr("Recipe"), cx)
            });
            let row_key = uid.map_or_else(|| format!("idx-{idx}"), |uid| uid.to_string());
            let row_label = format!("{} {}", lang.tr("Recipe"), idx + 1);

            let drag_handle = div()
                .id(format!("recipe-drag-{mode_key}-{row_key}"))
                .w(px(70.0))
                .flex_shrink_0()
                .flex()
                .justify_end()
                .cursor_grab()
                .when_some(uid, |handle, uid| {
                    handle.on_drag(
                        RecipeDragPayload {
                            from_uid: uid,
                            mode_key: mode_key.clone(),
                            label: row_label.clone(),
                        },
                        |payload: &RecipeDragPayload, _, _, cx: &mut GpuiApp| {
                            cx.new(|_| RecipeDragPreview(payload.label.clone()))
                        },
                    )
                })
                .child(
                    Label::new(row_label)
                        .id(format!("recipe-row-label-{mode_key}-{row_key}"))
                        .text_size(px(12.0))
                        .line_height(relative(1.375))
                        .text_color(active_colors(cx).text_muted),
                );

            let row = h_flex()
                .id(format!("recipe-row-{mode_key}-{row_key}"))
                .w_full()
                .items_center()
                .gap(px(8.0))
                .when_some(uid, |row, uid| {
                    let drop_root = root.clone();
                    let target_mode = mode_key.clone();
                    row.can_drop(move |dragged, _, _| {
                        dragged
                            .downcast_ref::<RecipeDragPayload>()
                            .is_some_and(|d| d.from_uid != uid && d.mode_key == target_mode)
                    })
                    .drag_over::<RecipeDragPayload>(|style, _, _, cx| {
                        style.bg(active_colors(cx).hover)
                    })
                    .on_drop::<RecipeDragPayload>(
                        move |dragged, window, cx| {
                            let msg = settings_event_message(RecipesEvent::MoveRecipe(
                                dragged.from_uid,
                                uid,
                            ));
                            dispatch_deferred(&drop_root, window, cx, vec![msg]);
                        },
                    )
                })
                .child(drag_handle)
                .child(div().flex_1().min_w_0().children(input))
                .child(delete_button(
                    format!("recipe-delete-{mode_key}-{row_key}"),
                    lang.tr("Delete"),
                    root,
                    RecipesEvent::DeleteRecipe(mode_key.clone(), idx),
                    cx,
                ));
            list = list.child(row);
        }
        list = list.child(
            h_flex().w_full().child(
                Button::new(gpui_kit::ElementId::named_usize(
                    format!("recipe-add-{mode_key}"),
                    0,
                ))
                .primary()
                .small()
                .h(px(24.0))
                .px(px(10.0))
                .text_size(px(12.0))
                .label(lang.tr("+ Add Recipe"))
                .on_click(on_message(
                    root,
                    settings_event_message(SettingsEvent::Recipes(RecipesEvent::NewRecipe(
                        mode_key.clone(),
                    ))),
                )),
            ),
        );
        card = card.child(list);
    }

    card.into_any_element()
}
