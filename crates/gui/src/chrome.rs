//! The heading and brand share the first row with native Windows caption targets.
use super::{Desk, LOGO, ico};
use gpui_kit::{
    component::{ActiveTheme, h_flex, v_flex},
    *,
};

const HEADER: f32 = 76.;
const BUTTON_WIDTH: f32 = 46.;
const BUTTON_HEIGHT: f32 = 34.;

pub fn brand() -> Div {
    h_flex()
        .h(px(HEADER))
        .flex_shrink_0()
        .px_5()
        .gap(px(10.))
        .window_control_area(WindowControlArea::Drag)
        .child(img(LOGO.clone()).size(px(32.)).flex_shrink_0())
        .child(
            div()
                .text_lg()
                .font_weight(FontWeight::BOLD)
                .child("RustClean"),
        )
}

impl Desk {
    pub(super) fn caption(&self, title: Div, window: &Window, cx: &App) -> Div {
        let t = cx.theme();
        let zoom = if window.is_maximized() {
            ("window-restore", self.tr("还原", "Restore"))
        } else {
            ("window-maximize", self.tr("最大化", "Maximize"))
        };
        let mut buttons = h_flex().h(px(BUTTON_HEIGHT)).flex_shrink_0();
        for (area, icon, label) in [
            (
                WindowControlArea::Min,
                "window-minimize",
                self.tr("最小化", "Minimize"),
            ),
            (WindowControlArea::Max, zoom.0, zoom.1),
            (
                WindowControlArea::Close,
                "window-close",
                self.tr("关闭", "Close"),
            ),
        ] {
            let close = matches!(area, WindowControlArea::Close);
            let hover = if close { rgb(0xc42b1c).into() } else { t.muted };
            let pressed = if close {
                rgb(0xaa2017).into()
            } else {
                t.border
            };
            let fg = if close { white() } else { t.foreground };
            buttons = buttons.child(
                h_flex()
                    .id(icon)
                    .role(Role::Button)
                    .aria_label(label)
                    .w(px(BUTTON_WIDTH))
                    .h_full()
                    .justify_center()
                    .text_color(t.foreground)
                    .hover(move |s| s.bg(hover).text_color(fg))
                    .active(move |s| s.bg(pressed).text_color(fg))
                    .window_control_area(area)
                    .child(ico(icon)),
            );
        }
        // GPUI uses the first matching non-client hitbox. Keep the draggable
        // regions separate from the buttons so Windows also owns snap layouts.
        h_flex()
            .h(px(HEADER))
            .flex_shrink_0()
            .child(
                title
                    .pl_6()
                    .h_full()
                    .flex_1()
                    .window_control_area(WindowControlArea::Drag),
            )
            .child(
                v_flex()
                    .h_full()
                    .flex_shrink_0()
                    .child(buttons)
                    .child(div().flex_1().window_control_area(WindowControlArea::Drag)),
            )
    }
}
