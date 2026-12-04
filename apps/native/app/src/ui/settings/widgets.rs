//! Pieces shared by Settings, Discover, the tag manager, the downloads popover and the link
//! dialog: the task pattern (Electron `useTask`), field rows with rich hints, alerts, store and
//! agent logos, remote images, and copy helpers.

use crate::state::AppState;
use crate::theme::Type as _;
use crate::ui::common::{self, Hugeicon};
use aperto_core::model::Site;
use aperto_core::{Aperto, Result};
use gpui_kit::base::TestTextExt as _;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::{prelude::*, *};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

/// One surface's busy flag and last error (Electron `useTask`). Shared as an entity so a child
/// view (the tag manager) can run tasks on its parent's state.
#[derive(Default)]
pub struct TaskState {
    pub busy: bool,
    pub error: Option<String>,
}

/// Runs blocking core work through [`AppState::command`] on `task`: busy while it runs, its
/// error (never a cancellation) shown after, `done` called with the value on success.
pub fn run<T: Send + 'static>(
    task: &Entity<TaskState>,
    cx: &mut App,
    work: impl FnOnce(&Arc<Aperto>) -> Result<T> + Send + 'static,
    done: impl FnOnce(T, &mut App) + 'static,
) {
    let job = AppState::global(cx).update(cx, |state, cx| state.command(cx, work));
    task.update(cx, |task, cx| {
        task.busy = true;
        task.error = None;
        cx.notify();
    });
    let task = task.downgrade();
    cx.spawn(async move |cx| {
        let result = job.await;
        cx.update(|cx| {
            let error = result.as_ref().err().filter(|e| !aperto_core::error::is_cancelled(e)).map(|e| e.to_string());
            task.update(cx, |task, cx| {
                task.busy = false;
                task.error = error;
                cx.notify();
            })
            .ok();
            if let Ok(value) = result {
                done(value, cx);
            }
        });
    })
    .detach();
}

/// Reads from core off the main thread without refreshing the snapshot (lists, searches,
/// ratings). Fails with the library's load error when there is no core.
pub fn read<T: Send + 'static>(cx: &App, work: impl FnOnce(&Aperto) -> Result<T> + Send + 'static) -> Task<Result<T>> {
    let state = AppState::global(cx);
    let state = state.read(cx);
    let Some(core) = state.core.clone() else {
        let error = state.load_error.clone().unwrap_or_default();
        return Task::ready(Err(anyhow::anyhow!(error)));
    };
    cx.background_spawn(async move { work(&core) })
}

/// Rating lookups wait here for one of core's two search slots. Core's own queue blocks the
/// thread it waits on, and a long store list would fill the background pool that snapshot
/// refreshes and images also need. The newest request goes first: it is the one on screen.
#[derive(Default)]
struct RatingSlots {
    searching: usize,
    waiting: Vec<futures::channel::oneshot::Sender<()>>,
}
impl Global for RatingSlots {}

/// The CrossOver rating for a game name; `None` when unrated or the lookup failed. Await or
/// detach the task: dropping it during the search keeps its slot.
pub fn rating(name: String, cx: &mut App) -> Task<Option<aperto_core::windows::rating::CrossoverRating>> {
    let slots = cx.default_global::<RatingSlots>();
    let turn = if slots.searching < 2 {
        slots.searching += 1;
        None
    } else {
        let (send, receive) = futures::channel::oneshot::channel();
        slots.waiting.push(send);
        Some(receive)
    };
    cx.spawn(async move |cx| {
        if let Some(turn) = turn {
            turn.await.ok()?;
        }
        let job = cx.update(|cx| read(cx, move |core| aperto_core::windows::rating::rating(core, &name)));
        let found = job.await.ok().flatten();
        // The slot passes to the newest waiter, or frees up.
        cx.update(|cx| {
            let slots = cx.default_global::<RatingSlots>();
            while let Some(next) = slots.waiting.pop() {
                if next.send(()).is_ok() {
                    return;
                }
            }
            slots.searching -= 1;
        });
        found
    })
}

/// The copy to show for a failed task, or `None` for a cancellation.
pub fn shown_error(error: &anyhow::Error) -> Option<String> {
    (!aperto_core::error::is_cancelled(error)).then(|| error.to_string())
}

/// A settings group (Sonora's layout): its name in a narrow column, its rows beside it. Groups
/// are parted by lines on the page, not boxed in cards.
pub fn group(title: impl Into<SharedString>, rows: Vec<AnyElement>, cx: &App) -> Div {
    div()
        .flex()
        .gap_6()
        .py_5()
        .child(
            div()
                .w(px(128.))
                .flex_shrink_0()
                .pt(px(2.))
                .type_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(cx.theme().muted_foreground)
                .child(title.into()),
        )
        .child(div().flex_1().min_w_0().flex().flex_col().gap_5().children(rows))
}

/// A setting whose control is wide (a folder, a list of checkboxes, a script): the label and
/// the hint, then the control at full width. The hint may hold a link or code.
pub fn field(
    label: impl Into<SharedString>,
    control: impl IntoElement,
    hint: Option<AnyElement>,
    cx: &App,
) -> AnyElement {
    div().flex().flex_col().gap_2().child(label_column(label, hint, cx)).child(control).into_any_element()
}

/// A setting whose control is small (a switch, a picker, a button): the label at the start and
/// the control at the end of one line, the hint under both, so it keeps the full width.
pub fn row(
    label: impl Into<SharedString>,
    control: impl IntoElement,
    hint: Option<AnyElement>,
    cx: &App,
) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_6()
                .child(div().font_weight(FontWeight::MEDIUM).child(label.into()))
                .child(div().flex_none().child(control)),
        )
        .children(hint.map(|hint| hint_text(hint, cx)))
        .into_any_element()
}

fn label_column(label: impl Into<SharedString>, hint: Option<AnyElement>, cx: &App) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_0p5()
        .child(div().font_weight(FontWeight::MEDIUM).child(label.into()))
        .children(hint.map(|hint| hint_text(hint, cx)))
}

fn hint_text(hint: AnyElement, cx: &App) -> Div {
    div().type_xs().text_color(cx.theme().muted_foreground).child(hint)
}

/// Plain hint text, recorded for UI tests.
pub fn hint(text: impl Into<SharedString>) -> AnyElement {
    let text = text.into();
    div().child(text.clone()).test_text(text).into_any_element()
}

/// Muted text with a spinner ("Reading your library…").
pub fn loading(text: impl Into<SharedString>, cx: &App) -> AnyElement {
    let text = text.into();
    div()
        .flex()
        .items_center()
        .gap_2()
        .text_color(cx.theme().muted_foreground)
        .child(gpui_kit::component::spinner::Spinner::new().small())
        .child(div().child(text.clone()).test_text(text))
        .into_any_element()
}

/// Muted paragraph.
pub fn muted(text: impl Into<SharedString>, cx: &App) -> Div {
    let text = text.into();
    div().text_color(cx.theme().muted_foreground).child(div().child(text.clone()).test_text(text))
}

/// [`common::alert`] with a plain-text description, recorded for UI tests.
pub fn alert(
    id: impl Into<ElementId>,
    icon: Option<Hugeicon>,
    title: Option<&'static str>,
    description: impl Into<SharedString>,
    destructive: bool,
    cx: &App,
) -> AnyElement {
    let description = description.into();
    let body = div().child(description.clone()).test_text(description).into_any_element();
    common::alert(destructive, icon, title, Some(body), cx).id(id).into_any_element()
}

/// The destructive alert a surface shows for its task error.
pub fn error_alert(id: impl Into<ElementId>, error: &Option<String>, cx: &App) -> Option<AnyElement> {
    error.as_ref().map(|error| alert(id, None, None, error.clone(), true, cx))
}

/// "1 game" / "3 games".
pub fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Site names in a sentence: "Steam", "Steam and GOG", "Steam, GOG, and itch.io".
pub fn site_list(sites: &[Site]) -> String {
    let names: Vec<&str> = sites.iter().map(|site| site.label()).collect();
    match names.as_slice() {
        [] => String::new(),
        [one] => one.to_string(),
        [a, b] => format!("{a} and {b}"),
        [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
    }
}

/// Remote covers and banners (store search results, owned games), downloaded once per run by
/// core and shown by path (GPUI has no HTTP client). A long store list queues its images, so
/// they do not fill the background pool that snapshot refreshes also need.
#[derive(Default)]
struct RemoteImages {
    /// `None` while queued, downloading, or after a failure.
    files: HashMap<String, Option<PathBuf>>,
    queue: Vec<String>,
    downloading: usize,
}
impl Global for RemoteImages {}

const IMAGE_DOWNLOADS: usize = 4;
/// A failed image is forgotten after this, so the next draw that shows it tries again.
const IMAGE_RETRY: std::time::Duration = std::time::Duration::from_secs(60);

pub fn remote_image(url: &str, cx: &mut App) -> Option<PathBuf> {
    let images = cx.default_global::<RemoteImages>();
    if let Some(entry) = images.files.get(url) {
        return entry.clone();
    }
    images.files.insert(url.to_string(), None);
    images.queue.push(url.to_string());
    next_image(cx);
    None
}

/// Starts the newest queued download (the one on screen) when a slot is free.
fn next_image(cx: &mut App) {
    let images = cx.default_global::<RemoteImages>();
    if images.downloading >= IMAGE_DOWNLOADS {
        return;
    }
    let Some(url) = images.queue.pop() else { return };
    images.downloading += 1;
    let address = url.clone();
    let job = cx.background_spawn(async move { aperto_core::meta::artwork::download_image(&address) });
    cx.spawn(async move |cx| {
        let file = job.await.inspect_err(|error| log::warn!("Could not download {url}: {error:#}")).ok();
        let failed = file.is_none();
        cx.update(|cx| {
            let images = cx.default_global::<RemoteImages>();
            images.downloading -= 1;
            if let Some(file) = file {
                images.files.insert(url.clone(), Some(file));
                cx.refresh_windows();
            }
            next_image(cx);
        });
        if failed {
            cx.background_executor().timer(IMAGE_RETRY).await;
            cx.update(|cx| cx.default_global::<RemoteImages>().files.remove(&url));
        }
    })
    .detach();
}

/// A remote image, or a muted box until it is there.
pub fn cover(url: Option<&str>, w: Pixels, h: Pixels, cx: &mut App) -> AnyElement {
    let file = url.and_then(|url| remote_image(url, cx));
    let muted = cx.theme().muted;
    // GPUI keeps a decoded image for the session and store art can be 2560 px wide, so list
    // covers show a small thumbnail instead.
    let side = w.max(h);
    let source = |file: PathBuf| -> ImageSource {
        if side <= px(64.) {
            crate::ui::common::thumbnail(&file, url.unwrap_or_default(), 2 * f32::from(side) as u32).into()
        } else {
            file.into()
        }
    };
    match file {
        Some(file) => img(source(file))
            .w(w)
            .h(h)
            .flex_shrink_0()
            .rounded(px(4.))
            .object_fit(ObjectFit::Cover)
            .with_fallback(move || div().size_full().bg(muted).into_any_element())
            .into_any_element(),
        None => div().w(w).h(h).flex_shrink_0().rounded(px(4.)).bg(muted).into_any_element(),
    }
}

/// A tab with its own page list where the Library sidebar sits, so switching tabs keeps the
/// layout (Discover, Settings).
pub fn nav_shell(nav: Vec<AnyElement>, pane: AnyElement, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .size_full()
        .flex()
        .text_sm()
        .text_color(theme.foreground)
        .child(
            div()
                .w(px(256.))
                .h_full()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .p_2()
                .pt_3()
                .bg(theme.sidebar)
                .border_r_1()
                .border_color(theme.sidebar_border)
                .children(nav),
        )
        .child(pane)
}

/// One nav item: icon or logo, label, optional trailing element.
pub fn nav_item(
    id: impl Into<ElementId>,
    leading: AnyElement,
    label: impl Into<SharedString>,
    trailing: Option<AnyElement>,
    current: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .py(px(6.))
        .rounded(px(8.))
        .cursor_pointer()
        .hover(|style| style.bg(theme.sidebar_accent))
        .when(current, |item| item.bg(theme.sidebar_accent).font_weight(FontWeight::MEDIUM))
        .child(leading)
        .child(div().flex_1().min_w_0().truncate().child(label.into()))
        .children(trailing)
}

/// A muted Hugeicon at 16px, as nav items use.
pub fn nav_icon(icon: Hugeicon, cx: &App) -> AnyElement {
    Icon::new(icon).size(px(16.)).text_color(cx.theme().muted_foreground).into_any_element()
}

/// "5 minutes ago", "yesterday" (Intl.RelativeTimeFormat "en", numeric auto), for ISO `time`.
pub fn ago(time: &str, now_ms: i64) -> Option<String> {
    let then = aperto_core::model::parse_iso(time)?;
    let round = |x: f64| (x + 0.5).floor() as i64;
    let minutes = round((then - now_ms) as f64 / 60_000.0);
    let (value, unit) = if minutes > -60 {
        (minutes, "minute")
    } else if minutes > -24 * 60 {
        (round(minutes as f64 / 60.0), "hour")
    } else {
        (round(minutes as f64 / (24.0 * 60.0)), "day")
    };
    Some(match (value, unit) {
        (0, "minute") => "this minute".into(),
        (0, "hour") => "this hour".into(),
        (0, _) => "today".into(),
        (-1, "day") => "yesterday".into(),
        (1, "day") => "tomorrow".into(),
        (value, unit) if value < 0 => {
            format!("{} ago", count(value.unsigned_abs() as usize, unit, &format!("{unit}s")))
        }
        (value, unit) => format!("in {}", count(value as usize, unit, &format!("{unit}s"))),
    })
}

#[cfg(test)]
mod tests {
    use super::{ago, site_list};
    use aperto_core::model::Site;

    #[test]
    fn says_how_long_ago_like_intl_relative_time() {
        let now = aperto_core::model::parse_iso("2026-05-10T12:00:00.000Z").unwrap();
        let at = |iso| ago(iso, now).unwrap();
        assert_eq!(at("2026-05-10T12:00:10.000Z"), "this minute");
        assert_eq!(at("2026-05-10T11:59:00.000Z"), "1 minute ago");
        assert_eq!(at("2026-05-10T11:01:00.000Z"), "59 minutes ago");
        assert_eq!(at("2026-05-10T11:00:00.000Z"), "1 hour ago");
        assert_eq!(at("2026-05-09T11:00:00.000Z"), "yesterday");
        assert_eq!(at("2026-05-07T12:00:00.000Z"), "3 days ago");
        assert_eq!(site_list(&[Site::Steam, Site::Gog, Site::Itch]), "Steam, GOG, and itch.io");
        assert_eq!(site_list(&[Site::Steam, Site::Gog]), "Steam and GOG");
    }
}
