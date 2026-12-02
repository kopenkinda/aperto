//! The link dialog: search a site, pick the match, choose tags and banner (spec: ui-settings.md
//! §8, metadata.md §5). Not for F95zone (PLAN). Owner: ui-settings. PLACEHOLDER.

use aperto_core::model::Site;
use gpui_kit::*;

/// Opens "Link <game> on <Site>" in `window`.
pub fn open(game_id: String, site: Site, window: &mut Window, cx: &mut App) {
    let _ = (game_id, site, window, cx);
    log::warn!("The link dialog is not built yet");
}
