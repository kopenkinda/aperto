//! The Add games dialog: store list, owned games, "From a folder…" (spec: ui-settings.md §5).
//! Opens as a dialog in the main window. Owner: ui-settings. PLACEHOLDER.

use aperto_core::model::StoreSite;
use gpui_kit::*;

/// Opens Add games in `window` on `store` (else the last or first signed-in store).
pub fn open(store: Option<StoreSite>, window: &mut Window, cx: &mut App) {
    let _ = (store, window, cx);
    log::warn!("Add games is not built yet");
}
