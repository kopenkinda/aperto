//! The Disk usage tab: per disk, one bar splitting it into games, Aperto's data, other files and
//! free space, then every game ranked by the space its folder takes. Owner: ui-main.

use super::{common, main_window::MainWindow, sidebar};
use crate::state::AppState;
use crate::theme::Type as _;
use aperto_core::launch::components::{Disk, DiskUsage};
use aperto_core::model::format_size;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::{prelude::*, *};

pub fn render(state: &AppState, cx: &Context<MainWindow>) -> AnyElement {
    let theme = cx.theme();
    let measuring = state.measuring_disk();
    let content = match &state.disk_usage {
        None if measuring => div()
            .pt_24()
            .flex()
            .justify_center()
            .child(Spinner::new().with_size(px(24.)).color(theme.muted_foreground))
            .into_any_element(),
        None => div().into_any_element(),
        Some(usage) => div()
            .flex()
            .flex_col()
            .gap_8()
            .children(usage.disks.iter().enumerate().map(|(index, disk)| disk_card(index, disk, measuring, cx)))
            .child(games(state, usage, cx))
            .into_any_element(),
    };
    div()
        .id("disk-usage")
        .size_full()
        .overflow_y_scroll()
        .child(div().max_w(px(960.)).mx_auto().px_8().py_6().child(content))
        .into_any_element()
}

/// The disk's parts in bar order, with their colors: games stand out, the rest stays gray.
fn parts(disk: &Disk, cx: &App) -> [(&'static str, u64, Hsla); 4] {
    let theme = cx.theme();
    let used = disk.capacity.saturating_sub(disk.free);
    let other = used.saturating_sub(disk.games + disk.aperto);
    [
        ("Games", disk.games, theme.progress_bar),
        ("Aperto", disk.aperto, theme.chart_2),
        ("Other files", other, theme.chart_4),
        ("Free", disk.free, theme.secondary),
    ]
}

fn disk_card(index: usize, disk: &Disk, measuring: bool, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let parts = parts(disk, cx);
    let capacity = disk.capacity.max(1) as f32;
    let share = |bytes: u64| format!("{}%", (bytes as f32 / capacity * 100.).round());
    let bar = div().h_2().w_full().flex().gap(px(2.)).rounded_full().overflow_hidden().children(
        parts.iter().enumerate().filter(|(_, (_, bytes, _))| *bytes > 0).map(|(part, (name, bytes, color))| {
            let tip: SharedString = format!("{name}: {}, {} of the disk", format_size(*bytes), share(*bytes)).into();
            div()
                .id(("disk-part", index * 4 + part))
                .h_full()
                .w(relative(*bytes as f32 / capacity))
                .min_w(px(2.))
                .flex_shrink(1.)
                .bg(*color)
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        }),
    );
    let legend =
        div().flex().flex_wrap().gap_x_5().gap_y_1().type_xs().children(parts.iter().map(|(name, bytes, color)| {
            div().flex().items_center().gap_1p5().child(div().size_2().rounded(px(2.)).bg(*color)).child(*name).child(
                div().text_color(theme.muted_foreground).font_features(common::tabular()).child(format_size(*bytes)),
            )
        }));
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .flex()
                .items_baseline()
                .gap_2()
                .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(disk.name.clone()))
                .child(div().text_color(theme.muted_foreground).font_features(common::tabular()).child(format!(
                    "{} free of {}",
                    format_size(disk.free),
                    format_size(disk.capacity)
                )))
                .when(measuring && index == 0, |this| {
                    this.child(div().ml_auto().child(Spinner::new().with_size(px(14.)).color(theme.muted_foreground)))
                }),
        )
        .child(bar)
        .child(legend)
}

/// Every measured game, largest first, on one baseline scaled to the largest.
fn games(state: &AppState, usage: &DiskUsage, cx: &Context<MainWindow>) -> impl IntoElement {
    let theme = cx.theme();
    let total = usage.games_total();
    let largest = usage.games.first().map_or(1, |(_, bytes)| (*bytes).max(1)) as f32;
    let data_dir = state.core.as_ref().map(|core| core.data_dir.clone());
    let snapshot = &state.snapshot;
    let rows = usage.games.iter().enumerate().filter_map(|(position, (id, bytes))| {
        let game = snapshot.game(id)?;
        let percent = if total == 0 { 0. } else { *bytes as f32 / total as f32 * 100. };
        let tip: SharedString =
            format!("{}\n{}, {percent:.0}% of the games\nClick to show in Library", game.name, format_size(*bytes))
                .into();
        let id = id.clone();
        Some(
            div()
                .id(("disk-game", position))
                .h(px(36.))
                .px_2()
                .flex()
                .items_center()
                .gap(px(10.))
                .rounded(px(8.))
                .cursor_pointer()
                .hover(|style| style.bg(theme.secondary))
                .child(sidebar::row_tile(game, data_dir.as_deref(), cx))
                .child(div().w(px(280.)).flex_shrink_0().truncate().child(game.name.clone()))
                .child(
                    div().flex_1().min_w_0().child(
                        div()
                            .h_2()
                            .w(relative(*bytes as f32 / largest))
                            .min_w(px(2.))
                            .rounded(px(4.))
                            .bg(theme.progress_bar),
                    ),
                )
                .child(
                    div()
                        .w(px(72.))
                        .flex_shrink_0()
                        .text_right()
                        .text_color(theme.muted_foreground)
                        .font_features(common::tabular())
                        .child(format_size(*bytes)),
                )
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .on_click(cx.listener(move |this, _, window, cx| this.show_game(id.clone(), window, cx))),
        )
    });
    let count = usage.games.len();
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .items_baseline()
                .gap_2()
                .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child("Games"))
                .child(div().text_color(theme.muted_foreground).font_features(common::tabular()).child(format!(
                    "{count} {}, {}",
                    if count == 1 { "game" } else { "games" },
                    format_size(total)
                ))),
        )
        .child(div().flex().flex_col().children(rows))
}
