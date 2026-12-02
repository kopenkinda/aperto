//! Small pieces both UIs use: drag strips, the settings card and field rows. Owner: ui-main
//! (ui-settings asks for additions rather than editing).

use gpui_kit::base::InteractiveElementExt as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{prelude::*, *};

/// A strip that moves the window (Electron's 48px `app-drag` regions); double-click zooms.
pub fn drag_strip(id: impl Into<ElementId>, height: Pixels) -> Stateful<Div> {
    div()
        .id(id)
        .h(height)
        .w_full()
        .flex_shrink_0()
        .on_mouse_move(|event: &MouseMoveEvent, window, _| {
            if event.pressed_button == Some(MouseButton::Left) {
                window.start_window_move();
            }
        })
        .on_double_click(|_, window, _| window.titlebar_double_click())
}

/// Section title + rounded card whose rows are separated by lines (Settings, game page).
pub fn section(title: impl Into<SharedString>, rows: Vec<AnyElement>, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(div().text_xs().font_weight(FontWeight::MEDIUM).text_color(theme.muted_foreground).child(title.into()))
        .child(
            div()
                .flex()
                .flex_col()
                .rounded(px(10.))
                .border_1()
                .border_color(theme.border)
                .bg(Hsla::from(rgb(0x171717)).opacity(0.4))
                .children(rows.into_iter().enumerate().map(|(index, row)| {
                    div().when(index > 0, |row| row.border_t_1().border_color(theme.border)).child(row)
                })),
        )
}

/// One setting row: 144px label column, control column with an optional hint.
pub fn field(label: impl Into<SharedString>, control: impl IntoElement, hint: Option<SharedString>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    div()
        .px_4()
        .py_3()
        .flex()
        .gap_4()
        .child(div().w(px(144.)).flex_shrink_0().min_h(px(32.)).flex().items_center().text_sm().font_weight(FontWeight::MEDIUM).child(label.into()))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(control)
                .when_some(hint, |column, hint| column.child(div().text_xs().text_color(theme.muted_foreground).child(hint))),
        )
        .into_any_element()
}
