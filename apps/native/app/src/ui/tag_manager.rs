//! Settings > Links & tags > Tags: Find online, Blocked, the tag list with rename, color, block
//! and delete (spec: ui-settings.md §4). Owner: ui-settings. PLACEHOLDER.

use crate::state::AppState;
use gpui_kit::{prelude::*, *};

pub struct TagManager {
    pub state: Entity<AppState>,
}

impl TagManager {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self { state: AppState::global(cx) }
    }
}

impl Render for TagManager {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}
