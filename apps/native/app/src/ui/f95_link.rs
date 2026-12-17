//! The question when F95zone's "Open in F95zone Library" button names a thread no library game
//! is linked to: link it to one of the library's games (as the link dialog does, with tags,
//! banner and update), or open the thread in the browser.

use crate::state::AppState;
use crate::theme::Type as _;
use crate::ui::common::{self, Button, Choice};
use aperto_core::meta::linking::{self, ApplyMetadata};
use aperto_core::model::{self, Site};
use aperto_core::stores::f95::{self, Details};
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::select::{SearchableVec, Select, SelectState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IndexPath, WindowExt as _};
use gpui_kit::{prelude::*, *};

/// Asks in the main window (opening it if needed) about F95zone thread `thread`, with what
/// F95zone said about it when that is known.
pub fn ask(thread: String, details: Option<Details>, cx: &mut App) {
    crate::window::with_main_window(cx, move |window, cx| {
        // From core, not the snapshot, which may not be read yet when a link starts Aperto.
        let state = AppState::global(cx).read(cx);
        let library = state.core.as_ref().map(|core| core.library()).unwrap_or_default();
        // Private games are not offered while they are hidden.
        let private = if state.private_shown { Default::default() } else { library.private_games(&[], &[]) };
        let mut games: Vec<_> = library.listed().filter(|game| !private.contains(&game.id)).collect();
        games.sort_by_cached_key(|game| game.name.to_lowercase());
        let likely = details
            .as_ref()
            .and_then(|details| games.iter().position(|game| model::title_matches(&game.name, &details.name)));
        let choices: Vec<Choice> = games.iter().map(|game| Choice::new(game.id.clone(), game.name.clone())).collect();
        let select = cx.new(|cx| {
            SelectState::new(SearchableVec::new(choices), likely.map(IndexPath::new), window, cx).searchable(true)
        });
        let name = details.as_ref().map(|details| details.name.clone()).filter(|name| !name.is_empty());
        let title = format!("{} isn't in your library", name.as_deref().unwrap_or("This F95zone game"));
        let about = details
            .as_ref()
            .map(|details| {
                let parts = [details.developer.as_deref(), details.version.as_deref()];
                parts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
            })
            .filter(|about| !about.is_empty());
        window.open_dialog(cx, move |dialog, _, cx| {
            let theme = cx.theme();
            let chosen = select.read(cx).selected_value().cloned();
            let (thread, details) = (thread.clone(), details.clone());
            common::dialog(dialog, title.clone(), cx)
                .children(about.clone().map(|about| div().type_sm().text_color(theme.muted_foreground).child(about)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .mt_2()
                        .child(div().text_sm().font_weight(FontWeight::MEDIUM).child("Link it to"))
                        .child(
                            Select::new(&select)
                                .id("f95-link-game")
                                .placeholder("Choose a game")
                                .search_placeholder("Search your library"),
                        ),
                )
                .footer(
                    common::dialog_footer(cx)
                        .child(
                            Button::new("f95-link-cancel")
                                .outline()
                                .label("Cancel")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child({
                            let url = model::source_url(Site::F95, &thread);
                            Button::new("f95-link-open").outline().label("Open the thread").on_click(
                                move |_, window, cx| {
                                    window.close_dialog(cx);
                                    cx.open_url(&url);
                                },
                            )
                        })
                        .child(
                            Button::new("f95-link-apply").primary().label("Link").disabled(chosen.is_none()).on_click(
                                move |_, window, cx| {
                                    let Some(game) = chosen.clone() else { return };
                                    link(thread.clone(), details.clone(), game, window, cx);
                                },
                            ),
                        ),
                )
        });
    });
}

/// Links `game` to the thread as the link dialog does with its defaults (every new tag, the
/// cover as banner when the game has none, the latest version for updates), then shows the
/// game; a failure shows as a toast.
fn link(thread: String, details: Option<Details>, game: String, window: &mut Window, cx: &mut App) {
    window.close_dialog(cx);
    let state = AppState::global(cx);
    let job = state.update(cx, |state, cx| {
        state.command(cx, move |core| {
            let details = match details {
                Some(details) => details,
                None => f95::details(core, &thread)?,
            };
            let banner = details.cover.filter(|_| core.game(&game).is_ok_and(|game| game.banner.is_none()));
            linking::apply_metadata(
                core,
                ApplyMetadata {
                    id: game.clone(),
                    site: Site::F95,
                    match_id: thread,
                    title: details.name,
                    tags: details.tags,
                    banner,
                    version: details.version,
                },
            )?;
            Ok(game)
        })
    });
    let handle = window.window_handle();
    cx.spawn(async move |cx| match job.await {
        Ok(id) => state.update(cx, |state, cx| state.select(Some(id), cx)),
        Err(error) => {
            handle.update(cx, |_, window, cx| window.push_notification(error.to_string(), cx)).ok();
        }
    })
    .detach();
}
