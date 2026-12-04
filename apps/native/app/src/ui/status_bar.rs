//! The status bar along the window's bottom edge and the Downloads tab it opens. The bar shows
//! the first job running in the background (a store download or update, unarchiving, a runtime
//! install, a scan or an update check) with its progress; the tab lists them all with Stop.
//! Appearance settings choose whether the bar stays when nothing runs. Owner: ui-main.

use super::main_window::{MainWindow, Tab};
use crate::state::AppState;
use crate::theme::{Look, Type as _, palette};
use crate::ui::common::{self, Button, Hugeicon};
use aperto_core::Aperto;
use aperto_core::model::StoreSite;
use aperto_core::snapshot::Snapshot;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::{prelude::*, *};
use std::path::PathBuf;
use std::rc::Rc;

/// One thing in progress, as the bar and the Downloads tab show it.
struct Job {
    mark: Mark,
    title: SharedString,
    detail: SharedString,
    /// 0..=1, or `None` while the step cannot measure itself.
    progress: Option<f64>,
    /// Stop's tooltip and action; scans and update checks cannot be stopped.
    stop: Option<(&'static str, Rc<dyn Fn(&Aperto)>)>,
}

enum Mark {
    Site(StoreSite),
    Icon(Hugeicon),
}

fn jobs(snapshot: &Snapshot) -> Vec<Job> {
    let downloads = snapshot.store_downloads.iter().map(|download| {
        let (site, id) = (download.site, download.game_id.clone());
        Job {
            mark: Mark::Site(site),
            title: download.title.clone().into(),
            detail: download.detail.clone().into(),
            progress: download.progress,
            stop: Some((
                if site == StoreSite::Steam {
                    "Stop following this install; Steam goes on installing it"
                } else {
                    "Stop downloading"
                },
                Rc::new(move |core: &Aperto| core.downloads.stop(site, &id)),
            )),
        }
    });
    let unarchiving = snapshot.unarchiving.iter().map(|job| {
        let path: PathBuf = job.path.clone();
        let name = snapshot.archives.iter().find(|entry| entry.path == job.path).map(|entry| entry.name.clone());
        let name = name.unwrap_or_else(|| path.file_name().unwrap_or_default().to_string_lossy().into_owned());
        Job {
            mark: Mark::Icon(Hugeicon::Archive),
            title: name.into(),
            detail: job.progress.detail.clone().into(),
            progress: job.progress.fraction,
            stop: Some(("Stop unarchiving", Rc::new(move |core: &Aperto| core.scans.stop_unarchive(&path)))),
        }
    });
    let runtimes = snapshot.runtime_downloads.iter().map(|download| {
        let version = download.version.clone();
        Job {
            mark: Mark::Icon(Hugeicon::Download04),
            title: format!("NW.js {version}").into(),
            detail: download.detail.clone().into(),
            progress: None,
            stop: Some(("Stop installing", Rc::new(move |core: &Aperto| core.runtime_downloads.cancel(&version)))),
        }
    });
    let checking = snapshot.checking_updates.as_ref().map(|check| {
        // Never "N+1 of N" when a snapshot arrives with every game checked.
        let count = format!("{} of {}", (check.checked + 1).min(check.total), check.total);
        Job {
            mark: Mark::Icon(Hugeicon::Refresh),
            title: "Checking for updates".into(),
            detail: match &check.game {
                Some(game) => format!("{game} · {count}"),
                None => count,
            }
            .into(),
            progress: Some(check.checked as f64 / check.total.max(1) as f64),
            stop: None,
        }
    });
    let scanning = snapshot.scanning.then(|| Job {
        mark: Mark::Icon(Hugeicon::Refresh),
        title: "Scanning the games folder".into(),
        detail: "Looking for new and moved games".into(),
        progress: None,
        stop: None,
    });
    downloads.chain(unarchiving).chain(runtimes).chain(scanning).chain(checking).collect()
}

fn mark(mark: &Mark, size: f32) -> AnyElement {
    match mark {
        Mark::Site(site) => common::site_logo(site.as_str(), true).size(px(size)).into_any_element(),
        Mark::Icon(icon) => common::icon(*icon, size).into_any_element(),
    }
}

fn progress(id: impl Into<ElementId>, fraction: Option<f64>) -> Progress {
    Progress::new(id)
        .h_1()
        .color(palette::blue_500())
        .value(fraction.map_or(25., |fraction| (fraction * 100.) as f32))
        .loading(fraction.is_none())
}

fn percent(fraction: Option<f64>) -> Option<String> {
    fraction.map(|fraction| format!("{}%", (fraction * 100.).round()))
}

/// The bar, or `None` while nothing runs and Appearance says to hide it then.
pub fn render(state: &AppState, current: Tab, cx: &Context<MainWindow>) -> Option<AnyElement> {
    let theme = cx.theme();
    let jobs = jobs(&state.snapshot);
    let always = cx.try_global::<Look>().is_some_and(|look| look.status_bar);
    if jobs.is_empty() && !always {
        return None;
    }
    let muted = theme.muted_foreground;
    let content = match jobs.first() {
        None => div()
            .flex()
            .items_center()
            .gap_2()
            .text_color(muted)
            .child(common::icon(Hugeicon::Download04, 14.))
            .child("Downloads")
            .into_any_element(),
        Some(first) => div()
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .child(div().flex_shrink_0().text_color(muted).child(mark(&first.mark, 14.)))
            .child(
                div()
                    .flex_shrink_0()
                    .max_w(px(320.))
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(first.title.clone()),
            )
            .child(div().flex_1().min_w_0().truncate().text_color(muted).child(first.detail.clone()))
            .when(jobs.len() > 1, |this| {
                this.child(div().flex_shrink_0().text_color(muted).child(format!("+{} more", jobs.len() - 1)))
            })
            .child(div().w(px(200.)).flex_shrink_0().child(progress("status-progress", first.progress)))
            .child(
                div()
                    .w(px(32.))
                    .flex_shrink_0()
                    .text_right()
                    .text_color(muted)
                    .font_features(common::tabular())
                    .children(percent(first.progress)),
            )
            .into_any_element(),
    };
    let open = current == Tab::Downloads;
    Some(
        div()
            .id("status-bar")
            .h(px(32.))
            .flex_shrink_0()
            .px_4()
            .flex()
            .items_center()
            .type_xs()
            .bg(if open { theme.sidebar_accent } else { theme.sidebar })
            .border_t_1()
            .border_color(theme.sidebar_border)
            .when(!open, |this| this.cursor_pointer().hover(|style| style.bg(theme.sidebar_accent)))
            .child(content)
            .on_click(cx.listener(|this, _, window, cx| this.show_tab(Tab::Downloads, window, cx)))
            .into_any_element(),
    )
}

/// The Downloads tab: every job with its progress and Stop.
pub fn page(state: &AppState, cx: &Context<MainWindow>) -> AnyElement {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let jobs = jobs(&state.snapshot);
    let core = state.core.clone();
    let rows = jobs.into_iter().enumerate().map(|(index, job)| {
        div()
            .flex()
            .items_center()
            .gap_4()
            .py_4()
            .when(index > 0, |this| this.border_t_1().border_color(theme.border))
            .child(
                div()
                    .size_8()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(muted)
                    .child(mark(&job.mark, 24.)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_base()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(job.title.clone()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_color(muted)
                                    .font_features(common::tabular())
                                    .children(percent(job.progress)),
                            ),
                    )
                    .child(progress(("job-progress", index), job.progress))
                    .child(div().truncate().text_color(muted).child(job.detail)),
            )
            .when_some(job.stop, |this, (tooltip, stop)| {
                let core = core.clone();
                this.child(
                    Button::new(("stop-job", index))
                        .outline()
                        .small()
                        .label("Stop")
                        .accessibility_label(format!("Stop {}", job.title))
                        .tooltip(tooltip)
                        .on_click(move |_, _, _| {
                            if let Some(core) = &core {
                                stop(core);
                            }
                        }),
                )
            })
    });
    let rows: Vec<_> = rows.collect();
    let list = if rows.is_empty() {
        div()
            .pt_6()
            .text_color(muted)
            .child("Nothing is running. Store downloads, updates and unarchiving show here while they run.")
            .into_any_element()
    } else {
        div().flex().flex_col().children(rows).into_any_element()
    };
    div()
        .id("downloads")
        .size_full()
        .overflow_y_scroll()
        .child(
            div()
                .max_w(px(760.))
                .mx_auto()
                .px_6()
                .pt_8()
                .pb_6()
                .child(div().type_2xl().font_weight(FontWeight::SEMIBOLD).pb_2().child("Downloads"))
                .child(list),
        )
        .into_any_element()
}
