//! Visual content inside a `send_input` notice frame window.

use crabot::i18n::Lang;
use crabot::tools::notice::{BORDER, Frame};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::label::Label;
use gpui_kit::{Context, ParentElement as _, Render, Styled as _, Window, div, px};

pub(crate) struct NoticeFrameView {
    pub(crate) frame: Frame,
    pub(crate) lang: Lang,
}

impl Render for NoticeFrameView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui_kit::IntoElement {
        let accent = cx.theme().warning;
        let on_accent = cx.theme().warning_foreground;
        let t = px(BORDER);

        let mut root = div().relative().w_full().h_full();
        let bars = [
            div().absolute().left_0().top_0().w_full().h(t).bg(accent),
            div()
                .absolute()
                .left_0()
                .bottom_0()
                .w_full()
                .h(t)
                .bg(accent),
            div().absolute().left_0().top_0().h_full().w(t).bg(accent),
            div().absolute().right_0().top_0().h_full().w(t).bg(accent),
        ];
        for bar in bars {
            root = root.child(bar);
        }

        if self.frame.announce {
            let label = self.frame.label();
            root = root.child(
                div()
                    .absolute()
                    .left(px(label.x))
                    .top(px(label.y))
                    .w(px(label.width))
                    .h(px(label.height))
                    .bg(accent)
                    .flex()
                    .items_center()
                    .justify_center()
                    .px_3()
                    .child(
                        Label::new(self.lang.tr(crabot::tools::notice::LABEL))
                            .text_color(on_accent)
                            .font_weight(gpui_kit::FontWeight::BOLD),
                    ),
            );
        }

        root
    }
}
