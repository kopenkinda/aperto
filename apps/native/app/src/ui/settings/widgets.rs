//! Pieces shared by Settings, Add games, the tag manager, the downloads popover and the link
//! dialog: the task pattern (Electron `useTask`), field rows with rich hints, alerts, store and
//! agent logos, remote images, and copy helpers.

use crate::state::AppState;
use aperto_core::model::{Site, StoreSite};
use aperto_core::{Aperto, Result};
use gpui_kit::assets::IconName;
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::base::TestTextExt as _;
use gpui_kit::{prelude::*, *};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};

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

/// The copy to show for a failed task, or `None` for a cancellation.
pub fn shown_error(error: &anyhow::Error) -> Option<String> {
    (!aperto_core::error::is_cancelled(error)).then(|| error.to_string())
}

/// One setting row (Electron `Field`): 144px label column, the control, and a hint below it that
/// may hold a link.
pub fn field(label: impl Into<SharedString>, control: impl IntoElement, hint: Option<AnyElement>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    div()
        .px_4()
        .py_3()
        .flex()
        .gap_4()
        .child(
            div()
                .w(px(144.))
                .flex_shrink_0()
                .min_h(px(32.))
                .flex()
                .items_center()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .child(label.into()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(control)
                .when_some(hint, |column, hint| column.child(div().text_xs().text_color(theme.muted_foreground).child(hint))),
        )
        .into_any_element()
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

/// Electron `Alert`: rounded box with an optional title; `destructive` colors the text.
pub fn alert(
    id: impl Into<ElementId>,
    icon: Option<IconName>,
    title: Option<&'static str>,
    description: impl Into<SharedString>,
    destructive: bool,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let description = description.into();
    let color = if destructive { theme.danger_foreground } else { theme.foreground };
    div()
        .id(id)
        .flex()
        .gap_2()
        .px(px(10.))
        .py_2()
        .rounded(px(10.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.popover)
        .text_sm()
        .text_color(color)
        .when_some(icon, |this, icon| this.child(Icon::new(icon).size(px(16.)).mt(px(2.))))
        .child(
            div()
                .flex()
                .flex_col()
                .gap_0p5()
                .min_w_0()
                .when_some(title, |this, title| this.child(div().font_weight(FontWeight::MEDIUM).child(title)))
                .child(
                    div()
                        .when(!destructive || title.is_some(), |this| this.text_color(theme.muted_foreground))
                        .child(description.clone())
                        .test_text(description),
                ),
        )
        .into_any_element()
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

/// A store's favicon (also used for link sites).
pub fn store_logo(store: StoreSite, size: Pixels) -> AnyElement {
    logo(store.as_str(), size)
}

pub fn site_logo(site: Site, size: Pixels) -> AnyElement {
    logo(site.as_str(), size)
}

// TODO(integrator): switch to ui-main's shared logos once `apps/native/app/assets` lands; the
// reference app's files are the same images.
static LOGOS: LazyLock<HashMap<&'static str, Arc<Image>>> = LazyLock::new(|| {
    let png = |bytes: &'static [u8]| Arc::new(Image::from_bytes(ImageFormat::Png, bytes.to_vec()));
    let svg = |bytes: &'static [u8]| Arc::new(Image::from_bytes(ImageFormat::Svg, bytes.to_vec()));
    HashMap::from([
        ("steam", png(include_bytes!("../../../../../desktop/src/assets/favicons/steam.png"))),
        ("epic", png(include_bytes!("../../../../../desktop/src/assets/favicons/epic.png"))),
        ("gog", png(include_bytes!("../../../../../desktop/src/assets/favicons/gog.png"))),
        ("itch", png(include_bytes!("../../../../../desktop/src/assets/favicons/itch.png"))),
        ("dlsite", png(include_bytes!("../../../../../desktop/src/assets/favicons/dlsite.png"))),
        ("f95", png(include_bytes!("../../../../../desktop/src/assets/favicons/f95.png"))),
        ("agent:claude", svg(include_bytes!("../../../../../desktop/src/assets/logos/claude.svg"))),
        ("agent:codex", svg(include_bytes!("../../../../../desktop/src/assets/logos/codex.svg"))),
        ("agent:copilot", svg(include_bytes!("../../../../../desktop/src/assets/logos/copilot.svg"))),
        ("agent:cursor-agent", svg(include_bytes!("../../../../../desktop/src/assets/logos/cursor.svg"))),
        ("agent:gemini", svg(include_bytes!("../../../../../desktop/src/assets/logos/gemini.svg"))),
        ("agent:opencode", svg(include_bytes!("../../../../../desktop/src/assets/logos/opencode.svg"))),
        ("agent:pi", svg(include_bytes!("../../../../../desktop/src/assets/logos/pi.svg"))),
        ("agent:qwen", svg(include_bytes!("../../../../../desktop/src/assets/logos/qwen.svg"))),
    ])
});

fn logo(key: &str, size: Pixels) -> AnyElement {
    match LOGOS.get(key) {
        Some(image) => img(image.clone()).size(size).flex_shrink_0().rounded(px(3.)).object_fit(ObjectFit::Contain).into_any_element(),
        None => div().size(size).flex_shrink_0().into_any_element(),
    }
}

/// A coding agent's logo; agents without one get a generic icon.
pub fn agent_logo(id: &str) -> AnyElement {
    if LOGOS.contains_key(format!("agent:{id}").as_str()) {
        logo(&format!("agent:{id}"), px(16.))
    } else {
        Icon::new(IconName::Bot).size(px(16.)).flex_shrink_0().into_any_element()
    }
}

/// Remote covers and banners (store search results, owned games), downloaded once per run by
/// core and shown by path (GPUI has no HTTP client). `None` until downloaded or when it failed.
#[derive(Default)]
struct RemoteImages(HashMap<String, Option<PathBuf>>);
impl Global for RemoteImages {}

pub fn remote_image(url: &str, cx: &mut App) -> Option<PathBuf> {
    if let Some(entry) = cx.default_global::<RemoteImages>().0.get(url) {
        return entry.clone();
    }
    cx.default_global::<RemoteImages>().0.insert(url.to_string(), None);
    let address = url.to_string();
    let job = cx.background_spawn(async move { aperto_core::meta::artwork::download_image(&address) });
    let url = url.to_string();
    cx.spawn(async move |cx| {
        let file = job.await.inspect_err(|error| log::warn!("Could not download {url}: {error:#}")).ok();
        cx.update(|cx| {
            cx.default_global::<RemoteImages>().0.insert(url, file);
            cx.refresh_windows();
        });
    })
    .detach();
    None
}

/// A remote image, or a muted box until it is there.
pub fn cover(url: Option<&str>, w: Pixels, h: Pixels, cx: &mut App) -> AnyElement {
    let file = url.and_then(|url| remote_image(url, cx));
    let muted = cx.theme().muted;
    match file {
        Some(file) => img(file)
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

/// The dialog shell Settings and Add games share: a 192px nav on the sidebar color beside a
/// scrolling pane.
pub fn nav_shell(title: &'static str, nav: Vec<AnyElement>, pane: AnyElement, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .size_full()
        .flex()
        .overflow_hidden()
        .rounded(px(14.))
        .text_sm()
        .text_color(theme.foreground)
        .child(
            div()
                .w(px(192.))
                .h_full()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .p_2()
                .pt_4()
                .bg(theme.sidebar)
                .border_r_1()
                .border_color(theme.sidebar_border)
                .child(div().px_2().pb_3().text_base().font_weight(FontWeight::MEDIUM).child(title))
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

/// A muted Lucide icon at 16px, as nav items use.
pub fn nav_icon(icon: IconName, cx: &App) -> AnyElement {
    Icon::new(icon).size(px(16.)).text_color(cx.theme().muted_foreground).into_any_element()
}

/// The dialog around a nav shell: 896 wide, 85% of the window high (at most 720), no padding.
pub fn shell_dialog(dialog: Dialog, window: &Window, cx: &App) -> Dialog {
    let height = (window.viewport_size().height * 0.85).min(px(720.));
    dialog.w(px(896.)).h(height).p_0().rounded(px(14.)).bg(cx.theme().popover)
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
        (value, unit) if value < 0 => format!("{} ago", count(value.unsigned_abs() as usize, unit, &format!("{unit}s"))),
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
