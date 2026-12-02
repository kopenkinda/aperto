//! The main window: sidebar beside the game page, 48px drag strips across the top, and the toast
//! stack (library error, sidebar error, scan summary). Owner: ui-main.

use super::{common, game_page::GamePage, sidebar::Sidebar};
use crate::state::AppState;
use aperto_core::model::Slot;
use aperto_core::scan::ScanReport;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::{prelude::*, *};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

/// Marks that the window's key bindings are registered (once per app).
struct KeysBound;
impl Global for KeysBound {}

pub struct MainWindow {
    pub state: Entity<AppState>,
    pub sidebar: Entity<Sidebar>,
    pub page: Entity<GamePage>,
    /// Image addresses seen per game and slot, to drop GPUI's cached pixels when one changes.
    images: HashMap<(String, Slot), (String, PathBuf)>,
    /// The scan summary dismissed last (by `finished_at`), and the summary's own state.
    dismissed_scan: Option<String>,
    scan_expanded: bool,
    scan_hovered: bool,
    scan_timer: Option<Task<()>>,
    shown_scan: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl MainWindow {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        if !cx.has_global::<KeysBound>() {
            super::sidebar::bind_keys(cx);
            cx.set_global(KeysBound);
        }
        let state = AppState::global(cx);
        // The saved sort applies from the first frame.
        let data_dir = state.read(cx).core.as_ref().map(|core| core.data_dir.clone());
        if let Some(data_dir) = data_dir {
            let sort = crate::prefs::load(&data_dir).sort;
            state.update(cx, |state, _| state.sort = sort);
        }
        let page = cx.new(|cx| GamePage::new(window, cx));
        let sidebar = cx.new(|cx| Sidebar::new(page.downgrade(), window, cx));
        page.update(cx, |page, _| page.sidebar = Some(sidebar.downgrade()));
        let _subscriptions = vec![
            cx.observe(&state, |this, _, cx| this.state_changed(cx)),
            cx.observe(&sidebar, |_, _, cx| cx.notify()),
            // Electron "focus": scan the games folder and check stale updates (throttled in core).
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.state.read(cx).focused();
                }
            }),
        ];
        let mut this = Self {
            state,
            sidebar,
            page,
            images: HashMap::new(),
            dismissed_scan: None,
            scan_expanded: false,
            scan_hovered: false,
            scan_timer: None,
            shown_scan: None,
            _subscriptions,
        };
        this.state_changed(cx);
        this
    }

    fn state_changed(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let data_dir = state.core.as_ref().map(|core| core.data_dir.clone());
        let mut stale = Vec::new();
        for game in &state.snapshot.library.games {
            for slot in Slot::ALL {
                let key = (game.id.clone(), slot);
                let address = game.image(slot).unwrap_or_default();
                let seen = self.images.get(&key).map(|(seen, _)| seen.as_str());
                if seen == Some(address) {
                    continue;
                }
                if let Some((_, file)) = self.images.remove(&key) {
                    stale.push(file);
                }
                if let Some(file) = common::image_file(game, slot, data_dir.as_deref()) {
                    // The display file keeps its name when the image changes.
                    stale.push(file.clone());
                    self.images.insert(key, (address.to_string(), file));
                }
            }
        }
        let scan =
            state.snapshot.last_scan.as_ref().filter(|scan| visible_scan(scan)).map(|scan| scan.finished_at.clone());
        for file in stale {
            cx.remove_asset::<ImgResourceLoader>(&Resource::Path(file.into()));
        }
        if scan != self.shown_scan {
            self.shown_scan = scan;
            self.scan_expanded = false;
            self.scan_hovered = false;
            self.arm_scan_timer(cx);
        }
        cx.notify();
    }

    /// The summary leaves after 6 s unless it is expanded or hovered (restarting when the
    /// pointer leaves).
    fn arm_scan_timer(&mut self, cx: &mut Context<Self>) {
        self.scan_timer = None;
        let Some(key) = self.shown_scan.clone() else { return };
        if self.scan_expanded || self.scan_hovered || self.dismissed_scan.as_ref() == Some(&key) {
            return;
        }
        self.scan_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(6)).await;
            this.update(cx, |this, cx| this.dismiss_scan(key, cx)).ok();
        }));
    }

    fn dismiss_scan(&mut self, key: String, cx: &mut Context<Self>) {
        self.dismissed_scan = Some(key);
        self.scan_timer = None;
        cx.notify();
    }

    fn render_toasts(&self, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let state = self.state.read(cx);
        let toast = |cx: &App| div().bg(cx.theme().popover).rounded(px(10.)).shadow_lg();
        let mut toasts: Vec<AnyElement> = Vec::new();
        if let Some(error) = &state.load_error {
            let alert = common::alert(
                true,
                None,
                Some("The library is unavailable"),
                Some(div().child(error.clone()).into_any_element()),
                cx,
            );
            toasts.push(toast(cx).child(alert.bg(theme.popover)).into_any_element());
        }
        if let Some(error) = self.sidebar.read(cx).error.clone() {
            let sidebar = self.sidebar.downgrade();
            let alert = common::alert(true, None, None, Some(div().pr_8().child(error).into_any_element()), cx)
                .relative()
                .bg(theme.popover)
                .child(dismiss("dismiss-error", move |_, _, cx| {
                    sidebar.update(cx, |sidebar, cx| sidebar.dismiss_error(cx)).ok();
                }));
            toasts.push(toast(cx).child(alert).into_any_element());
        }
        let scan = state
            .snapshot
            .last_scan
            .clone()
            .filter(|scan| visible_scan(scan) && self.dismissed_scan.as_ref() != Some(&scan.finished_at));
        if let Some(scan) = scan {
            toasts.push(toast(cx).child(self.scan_summary(&scan, cx)).into_any_element());
        }
        div().absolute().bottom_4().right_4().w(px(352.)).flex().flex_col().gap_2().children(toasts).into_any_element()
    }

    fn scan_summary(&self, scan: &ScanReport, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let plural = |n: usize, one: &str, many: &str| if n == 1 { one.to_string() } else { many.to_string() };
        let mut parts = Vec::new();
        if !scan.added.is_empty() {
            parts.push(format!("Added {} {}", scan.added.len(), plural(scan.added.len(), "game", "games")));
        }
        if !scan.removed.is_empty() {
            parts.push(format!(
                "removed {} missing {}",
                scan.removed.len(),
                plural(scan.removed.len(), "game", "games")
            ));
        }
        if !scan.duplicates.is_empty() {
            parts.push(format!(
                "ignored {} {}",
                scan.duplicates.len(),
                plural(scan.duplicates.len(), "duplicate", "duplicates")
            ));
        }
        if !scan.problems.is_empty() {
            parts.push(format!("{} unreadable", scan.problems.len()));
        }
        let title = if parts.is_empty() {
            "No new games found".to_string()
        } else {
            let joined = parts.join(", ");
            let mut letters = joined.chars();
            letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
        };
        let details: Vec<String> = scan
            .added
            .iter()
            .map(|name| format!("Added {name}"))
            .chain(scan.removed.iter().map(|name| format!("Removed {name}, whose folder is gone")))
            .chain(scan.duplicates.iter().map(|copy| format!("Skipped {}, a copy of {}", copy.folder, copy.of)))
            .chain(scan.problems.iter().cloned())
            .collect();
        let key = scan.finished_at.clone();
        div()
            .id("scan-summary")
            .relative()
            .rounded(px(10.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .px(px(10.))
            .py_2()
            .pr(px(40.))
            .text_sm()
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.scan_hovered = *hovered;
                this.arm_scan_timer(cx);
            }))
            .child(div().font_weight(FontWeight::MEDIUM).child(title))
            .when(!parts.is_empty(), |this| {
                this.child(
                    div()
                        .text_color(theme.muted_foreground)
                        .child(common::text_link(
                            "scan-details",
                            if self.scan_expanded { "Hide details" } else { "Show details" },
                            cx.listener(|this, _, _, cx| {
                                this.scan_expanded = !this.scan_expanded;
                                this.arm_scan_timer(cx);
                                cx.notify();
                            }),
                        ))
                        .when(self.scan_expanded, |this| {
                            this.child(
                                div()
                                    .id("scan-detail-list")
                                    .mt_2()
                                    .max_h(px(240.))
                                    .overflow_y_scroll()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .text_xs()
                                    .children(details.into_iter().map(|line| div().child(line))),
                            )
                        }),
                )
            })
            .child(dismiss("dismiss-scan", cx.listener(move |this, _, _, cx| this.dismiss_scan(key.clone(), cx))))
            .into_any_element()
    }
}

/// Automatic scans repeat the same skipped copies, so only new games or a requested scan are shown.
fn visible_scan(scan: &ScanReport) -> bool {
    !scan.added.is_empty() || !scan.removed.is_empty() || scan.requested
}

/// The X at a toast's top right.
fn dismiss(id: &'static str, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> impl IntoElement {
    div()
        .absolute()
        .top_2()
        .right_2()
        .child(Button::new(id).ghost().xsmall().icon(Lucide::X).accessibility_label("Dismiss").on_click(on_click))
}

impl Render for MainWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (background, foreground) = (theme.background, theme.foreground);
        let toasts = self.render_toasts(cx);
        div()
            .id("main-window")
            .relative()
            .size_full()
            .flex()
            .bg(background)
            .text_color(foreground)
            .text_sm()
            .child(self.sidebar.clone())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .relative()
                    .child(div().id("main-scroll").size_full().overflow_y_scrollbar().child(self.page.clone()))
                    .child(div().absolute().top_0().left_0().right_0().child(common::drag_strip("main-drag", px(48.)))),
            )
            .child(toasts)
    }
}
