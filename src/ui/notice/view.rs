//! Visual content inside a `send_input` notice frame window.

use crabot::i18n::Lang;
use crabot::tools::notice::{BORDER, Frame, LABEL_BORDER, LABEL_RADIUS};
use gpui_kit::component::label::Label;
use gpui_kit::{Context, ParentElement as _, Render, Styled as _, Window, div, px};

use crate::ui::theme::active_colors;

pub(crate) struct NoticeFrameView {
    pub(crate) frame: Frame,
    pub(crate) lang: Lang,
}

impl Render for NoticeFrameView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui_kit::IntoElement {
        // Match v1.6.0's screen_notice colors: accent ring, card capsule, strong text.
        let colors = active_colors(cx);
        let accent = colors.accent;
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
                    .bg(colors.card)
                    .border(px(LABEL_BORDER))
                    .border_color(accent)
                    .rounded(px(LABEL_RADIUS))
                    .flex()
                    .items_center()
                    .justify_center()
                    .px(px(16.0))
                    .child(
                        Label::new(self.lang.tr(crabot::tools::notice::LABEL))
                            .text_color(colors.text)
                            .text_size(px(17.0)),
                    ),
            );
        }

        root
    }
}
