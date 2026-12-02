//! Sidebar: search, tag filter, sort and filter, the game list, footer (spec: ui-main.md §3).
//! Owner: ui-main. PLACEHOLDER: a plain list of the visible games.

use super::common;
use crate::state::AppState;
use gpui_kit::TestSupportExt as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{prelude::*, *};

pub struct Sidebar {
    pub state: Entity<AppState>,
    _subscriptions: Vec<Subscription>,
}

impl Sidebar {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = AppState::global(cx);
        let _subscriptions = vec![cx.observe(&state, |_, _, cx| cx.notify())];
        Self { state, _subscriptions }
    }
}

impl Render for Sidebar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let state = self.state.read(cx);
        let shown = state.shown_game().map(|game| game.id.clone());
        let rows: Vec<AnyElement> = state
            .visible_games()
            .into_iter()
            .enumerate()
            .map(|(index, game)| {
                let id = game.id.clone();
                div()
                    .id(("game-row", index))
                    .test_support()
                    .px_2()
                    .py(px(6.))
                    .rounded(px(8.))
                    .truncate()
                    .when(shown.as_deref() == Some(game.id.as_str()), |row| row.bg(theme.sidebar_accent))
                    .hover(|style| style.bg(theme.sidebar_accent))
                    .child(game.name.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let id = id.clone();
                        this.state.update(cx, |state, cx| state.select(Some(id), cx));
                    }))
                    .into_any_element()
            })
            .collect();
        let count = state.snapshot.library.games.len();
        div()
            .id("sidebar")
            .w(px(256.))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.sidebar_border)
            .child(common::drag_strip("sidebar-drag", px(48.)))
            .child(div().id("games").flex_1().min_h_0().px_2().overflow_y_scroll().children(rows))
            .child(
                div()
                    .border_t_1()
                    .border_color(theme.sidebar_border)
                    .p_2()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(if count == 1 { "1 game".to_string() } else { format!("{count} games") }),
            )
    }
}
