//! The game page: header, action bar, alerts, settings, plugins, links, activity (spec:
//! ui-main.md §4). Owner: ui-main. PLACEHOLDER: loading, error, empty library, game name.

use crate::state::AppState;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{prelude::*, *};

pub struct GamePage {
    pub state: Entity<AppState>,
    _subscriptions: Vec<Subscription>,
}

impl GamePage {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = AppState::global(cx);
        let _subscriptions = vec![cx.observe(&state, |_, _, cx| cx.notify())];
        Self { state, _subscriptions }
    }
}

impl Render for GamePage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let state = self.state.read(cx);
        let body: SharedString = if let Some(error) = &state.load_error {
            format!("The library is unavailable. {error}").into()
        } else if !state.loaded {
            "Loading…".into()
        } else if let Some(game) = state.shown_game() {
            game.name.clone().into()
        } else if state.snapshot.library.games_folder.is_none() {
            "Choose your games folder".into()
        } else {
            "No games found yet".into()
        };
        div()
            .id("game-page")
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .text_color(theme.muted_foreground)
            .child(body)
    }
}
