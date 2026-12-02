//! The sidebar footer's downloads ring and popover (spec: ui-settings.md §6, ui-main.md §3.6).
//! The sidebar places it while store downloads run. Owner: ui-settings.

use crate::state::AppState;
use crate::theme::{Type as _, palette};
use crate::ui::common::Button;
use crate::ui::common::Hugeicon;
use aperto_core::model::StoreSite;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::progress::{Progress, ProgressCircle};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::{prelude::*, *};

/// The ring button with its popover; renders nothing without downloads.
pub fn downloads_button(state: &Entity<AppState>, cx: &App) -> AnyElement {
    let downloads = &state.read(cx).snapshot.store_downloads;
    if downloads.is_empty() {
        return div().into_any_element();
    }
    // The mean when every size is known; else a spinning quarter.
    let known = downloads.iter().all(|download| download.progress.is_some());
    let progress = if known {
        downloads.iter().filter_map(|download| download.progress).sum::<f64>() / downloads.len() as f64
    } else {
        0.25
    };
    let label = match downloads.as_slice() {
        [one] => format!("Downloading {}", one.title),
        many => format!("Downloading {} games", many.len()),
    };
    let ring = ProgressCircle::new("downloads-ring")
        .size(px(20.))
        .color(palette::blue_500())
        .value((progress * 100.) as f32)
        .loading(!known)
        .child(Icon::new(Hugeicon::Download04).size(px(12.)));
    let state = state.clone();
    Popover::new("downloads")
        .anchor(Anchor::BottomRight)
        .w(px(320.))
        .p_1()
        .gap_1()
        .trigger(
            // Electron's icon-sm: a 28px square around the 20px ring.
            Button::new("downloads-button")
                .ghost()
                .small()
                .size(px(28.))
                .px_0()
                .tooltip("Downloads")
                .accessibility_label(label)
                .child(ring),
        )
        .content(move |_, _, cx| {
            let theme = cx.theme();
            let rows =
                state.read(cx).snapshot.store_downloads.clone().into_iter().enumerate().map(|(index, download)| {
                    let (site, game_id, core) = (download.site, download.game_id.clone(), state.read(cx).core.clone());
                    let bar = Progress::new(("download-progress", index))
                        .h_1()
                        .color(palette::blue_500())
                        .value(download.progress.map_or(25., |progress| (progress * 100.) as f32))
                        .loading(download.progress.is_none());
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .rounded(px(8.))
                        .px_2()
                        .py(px(6.))
                        .child(crate::ui::common::site_logo(download.site.as_str(), true).size(px(16.)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(div().truncate().child(download.title.clone()))
                                .child(bar)
                                .child(
                                    div()
                                        .truncate()
                                        .type_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(download.detail.clone()),
                                ),
                        )
                        .child(
                            Button::new(("stop-download", index))
                                .ghost()
                                .small()
                                .size(px(28.))
                                .px_0()
                                // icon-sm keeps Electron's 16px icon; `.icon()` would draw it at 14.
                                .child(crate::ui::common::icon(Hugeicon::Cancel01, 16.))
                                .accessibility_label(format!("Stop {}", download.title))
                                .tooltip(if site == StoreSite::Steam {
                                    "Stop following this install; Steam goes on installing it"
                                } else {
                                    "Stop downloading"
                                })
                                .on_click(move |_, _, _| {
                                    if let Some(core) = &core {
                                        core.downloads.stop(site, &game_id);
                                    }
                                }),
                        )
                });
            div()
                .flex()
                .flex_col()
                .gap_1()
                .text_sm()
                .child(
                    div()
                        .px_2()
                        .pt(px(6.))
                        .pb_1()
                        .type_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.muted_foreground)
                        .child("Downloads"),
                )
                .children(rows)
        })
        .into_any_element()
}
