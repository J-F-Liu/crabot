//! Left-pane composition: model config, prompt panel, sessions, and tools.

pub mod model_config;
pub mod prompt;
pub mod session_list;
pub mod tool_list;

use gpui_kit::base::v_flex;
use gpui_kit::{
    AnyElement, App as GpuiApp, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, div, px,
};

use self::model_config::model_config_view;
use self::prompt::{system_prompt_section, user_prompt_section};
use self::session_list::session_picker_view;
use self::tool_list::tool_list_view;
use crate::app::App;
use crate::ui::app_view::{AppView, Bindings};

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

    let body = v_flex()
        .w_full()
        .gap_2()
        .px_3()
        .py_1()
        .child(system_prompt_section(prompt, lang, root, bindings, cx))
        .child(session_picker_view(
            &conversation.session_list,
            &viewing_tab.session.id,
            conversation.session_list_loading,
            conversation.session_menu_open,
            lang,
            root,
            cx,
        ))
        .child(user_prompt_section(app, root, bindings, window, cx))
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
