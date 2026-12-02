//! The main window: sidebar beside the game page, 48px drag strips across the top. Owner: ui-main.

use super::{common, game_page::GamePage, sidebar::Sidebar};
use crate::state::AppState;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{prelude::*, *};

pub struct MainWindow {
    pub state: Entity<AppState>,
    pub sidebar: Entity<Sidebar>,
    pub page: Entity<GamePage>,
    _subscriptions: Vec<Subscription>,
}

impl MainWindow {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = AppState::global(cx);
        let sidebar = cx.new(|cx| Sidebar::new(window, cx));
        let page = cx.new(|cx| GamePage::new(window, cx));
        let _subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            // Electron "focus": scan the games folder and check stale updates (throttled in core).
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.state.read(cx).focused();
                }
            }),
        ];
        Self { state, sidebar, page, _subscriptions }
    }
}

impl Render for MainWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .id("main-window")
            .size_full()
            .flex()
            .bg(theme.background)
            .text_color(theme.foreground)
            .text_sm()
            .child(self.sidebar.clone())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .relative()
                    .child(self.page.clone())
                    .child(div().absolute().top_0().left_0().right_0().child(common::drag_strip("main-drag", px(48.)))),
            )
    }
}
