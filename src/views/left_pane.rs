//! Left-pane composition: model config, system prompt fields, session picker,
//! user prompt, and tool list.

use gpui_kit::base::v_flex;
use gpui_kit::component::label::Label;
use gpui_kit::{
    AnyElement, App as GpuiApp, FontWeight, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, div, px,
};

use super::model_config::model_config_view;
use super::session_list::session_picker_view;
use super::system_prompt::{
    agents_md_field_view, date_field_view, preamble_picker_view, skills_picker_view,
    workspace_field_view,
};
use super::tool_list::tool_list_view;
use super::user_prompt::user_prompt_view;
use crate::app::App;
use crate::app_view::{AppView, Bindings};
use gpui_kit::InteractiveElement as _;

pub(crate) fn left_pane_view(
    app: &App,
    bindings: &Bindings,
    root: &WeakEntity<AppView>,
    window: &mut Window,
    cx: &mut GpuiApp,
) -> AnyElement {
    let lang = app.settings.language;
    let prompt = &app.prompt;
    let conversation = &app.conversation;
    let viewing_tab = conversation.viewing();

    let model_header = div()
        .w_full()
        .px(px(10.0))
        .pt(px(2.0))
        .child(model_config_view(
            &app.models,
            &prompt.selected_model,
            &prompt.multi_model,
            lang,
            root,
            bindings,
            cx,
        ));

    let mut body = v_flex()
        .w_full()
        .gap_2()
        .px_3()
        .py_1()
        .child(
            Label::new(lang.tr("System Prompt").to_string())
                .font_weight(FontWeight::BOLD)
                .text_size(px(14.0))
                .line_height(gpui_kit::relative(1.375)),
        )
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
            &prompt.workspace,
            lang,
            root,
            bindings,
        ));

    if prompt.agents_md_exists {
        body = body.child(agents_md_field_view(&prompt.agents_md, root));
    }

    body = body
        .child(date_field_view(&prompt.date, lang, root, bindings, cx))
        .child(session_picker_view(
            &conversation.session_list,
            &viewing_tab.session.id,
            conversation.session_list_loading,
            conversation.session_menu_open,
            lang,
            root,
            cx,
        ))
        .child(
            Label::new(lang.tr("User Prompt").to_string())
                .font_weight(FontWeight::BOLD)
                .text_size(px(14.0))
                .line_height(gpui_kit::relative(1.375)),
        )
        .child(user_prompt_view(app, root, bindings, window, cx))
        .child(tool_list_view(&app.tools, lang, root, cx));

    let scroll = div()
        .id("left-pane-scroll")
        .flex_1()
        .min_h_0()
        .w_full()
        .child(body)
        .overflow_y_scroll();

    v_flex()
        .w_full()
        .h_full()
        .min_h_0()
        .child(model_header)
        .child(scroll)
        .into_any_element()
}
