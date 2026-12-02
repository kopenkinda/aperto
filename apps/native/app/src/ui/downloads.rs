//! The sidebar footer's downloads ring and popover (spec: ui-settings.md §6, ui-main.md §3.6).
//! The sidebar places it while store downloads run. Owner: ui-settings. PLACEHOLDER.

use crate::state::AppState;
use gpui_kit::{prelude::*, *};

/// The ring button with its popover; renders nothing without downloads.
pub fn downloads_button(state: &Entity<AppState>, cx: &App) -> AnyElement {
    let _ = (state, cx);
    div().into_any_element()
}
