//! The main window: a 48px tab bar across the top (Library, Discover, Disk usage, and Settings
//! on the right; Downloads opens from the status bar), under it the current tab with the toast stack (library error, sidebar error, scan
//! summary), and the status bar while something runs. Owner: ui-main.

use super::discover::{self, Discover};
use super::settings::{self, Settings};
use super::{common, disk_usage, game_page::GamePage, sidebar::Sidebar, status_bar};
use crate::state::AppState;
use crate::ui::common::Button;
use crate::ui::common::Hugeicon;
use aperto_core::model::Slot;
use aperto_core::model::StoreSite;
use aperto_core::scan::ScanReport;
use gpui_kit::TestSupportExt as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{prelude::*, *};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Library,
    Discover,
    DiskUsage,
    Settings,
    /// Not in the tab bar: the status bar opens it.
    Downloads,
}

impl Tab {
    fn title(self) -> &'static str {
        match self {
            Tab::Library => "Library",
            Tab::Discover => "Discover",
            Tab::DiskUsage => "Disk usage",
            Tab::Settings => "Settings",
            Tab::Downloads => "Downloads",
        }
    }

    fn icon(self) -> Hugeicon {
        match self {
            Tab::Library => Hugeicon::Library,
            Tab::Discover => Hugeicon::Compass,
            Tab::DiskUsage => Hugeicon::HardDrive,
            Tab::Settings => Hugeicon::Settings02,
            Tab::Downloads => Hugeicon::Download04,
        }
    }
}

/// Marks that the window's key bindings are registered (once per app).
struct KeysBound;
impl Global for KeysBound {}

pub struct MainWindow {
    pub state: Entity<AppState>,
    pub sidebar: Entity<Sidebar>,
    pub page: Entity<GamePage>,
    pub tab: Tab,
    /// Exist while their tab is shown, so each visit reads afresh; dropping Settings saves a hook
    /// still being edited.
    settings: Option<Entity<Settings>>,
    discover: Option<Entity<Discover>>,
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
        // So does the window's look.
        if let Some(data_dir) = data_dir {
            let prefs = crate::prefs::load(&data_dir);
            state.update(cx, |state, _| {
                state.sort = prefs.sort;
                state.collapsed = prefs.collapsed;
                if let Some(shortcut) = prefs.private_shortcut.as_deref().and_then(crate::state::parse_shortcut) {
                    state.private_shortcut = shortcut;
                }
            });
            crate::theme::set_look(prefs.look, window, cx);
        }
        let page = cx.new(|cx| GamePage::new(window, cx));
        let sidebar = cx.new(|cx| Sidebar::new(page.downgrade(), window, cx));
        page.update(cx, |page, _| page.sidebar = Some(sidebar.downgrade()));
        let weak = cx.weak_entity();
        let _subscriptions = vec![
            cx.intercept_keystrokes(move |event, window, cx| {
                weak.update(cx, |this, cx| this.keystroke(&event.keystroke, window, cx)).ok();
            }),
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
            tab: Tab::default(),
            settings: None,
            discover: None,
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

    /// Disk usage is measured again on every visit, as games and other files grow meanwhile.
    pub fn show_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        match tab {
            Tab::Settings => return self.show_settings(None, window, cx),
            Tab::Discover => return self.show_discover(None, window, cx),
            Tab::DiskUsage if self.tab != tab => self.state.update(cx, |state, cx| state.measure_disk(cx)),
            _ => {}
        }
        self.switch(tab, cx);
    }

    /// Shows `tab`, dropping Settings when it is left. Discover stays, with its lists and search.
    fn switch(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if tab != Tab::Settings {
            self.settings = None;
        }
        self.tab = tab;
        cx.notify();
    }

    /// The Discover tab on `store`, else on the store it shows (or the last one).
    pub fn show_discover(&mut self, store: Option<StoreSite>, window: &mut Window, cx: &mut Context<Self>) {
        match (&self.discover, store) {
            (Some(discover), store) => discover.update(cx, |discover, cx| discover.select(store, window, cx)),
            (None, store) => self.discover = Some(discover::open(store, window, cx)),
        }
        self.switch(Tab::Discover, cx);
    }

    /// The Settings tab on `page`, else on the page it shows (or showed last).
    pub fn show_settings(&mut self, page: Option<settings::Page>, window: &mut Window, cx: &mut Context<Self>) {
        match (&self.settings, page) {
            (Some(settings), Some(page)) => settings.update(cx, |settings, cx| settings.set_page(page, cx)),
            (Some(_), None) => {}
            (None, page) => self.settings = Some(settings::open(page, window, cx)),
        }
        self.switch(Tab::Settings, cx);
    }

    /// Opens a game's page from another tab.
    pub fn show_game(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.select(Some(id), cx));
        self.show_tab(Tab::Library, window, cx);
    }

    /// Every keystroke comes here before anything acts on it. While Settings asks for the
    /// private collections shortcut, the keystroke answers it; otherwise that shortcut shows or
    /// hides them.
    fn keystroke(&mut self, typed: &Keystroke, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(settings) = self.settings.clone().filter(|settings| settings.read(cx).recording) {
            settings.update(cx, |settings, cx| settings.record(typed, cx));
            return cx.stop_propagation();
        }
        let state = self.state.read(cx);
        let shortcut = &state.private_shortcut;
        if typed.modifiers == shortcut.modifiers && typed.key == shortcut.key {
            self.show_private(!state.private_shown, window, cx);
            cx.stop_propagation();
        }
    }

    /// Hiding also closes any open dialog, which may name a private game or act on the game
    /// shown in its place.
    fn show_private(&mut self, shown: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !shown {
            window.close_all_dialogs(cx);
        }
        self.state.update(cx, |state, cx| state.show_private(shown, cx));
    }

    /// The only sign that private collections are in sight; clicking it hides them again.
    fn private_chip(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let theme = cx.theme();
        let state = self.state.read(cx);
        let tip: SharedString = format!(
            "Private collections are shown. Click or press {} to hide them.",
            Kbd::format(&state.private_shortcut)
        )
        .into();
        state.private_shown.then(|| {
            div()
                .id("private-shown")
                .test_support()
                .self_center()
                .h_6()
                .px_2()
                .flex()
                .items_center()
                .gap_1()
                .rounded_full()
                .bg(theme.secondary)
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .hover(|style| style.bg(theme.secondary_hover))
                .child(common::icon(Hugeicon::View, 14.))
                .child("Private shown")
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .on_click(cx.listener(|this, _, window, cx| this.show_private(false, window, cx)))
        })
    }

    /// Steam's top bar: the window controls, then the tabs, Settings at the far end. The current
    /// tab is underlined.
    fn render_tabs(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let tab = |tab: Tab| {
            let current = tab == self.tab;
            div()
                .id(tab.title())
                .flex()
                .items_center()
                .gap_2()
                // Centres the label on the traffic lights: the underline takes 2px off the bottom.
                .pt(px(4.))
                .border_b_2()
                .border_color(if current { theme.foreground } else { transparent_black() })
                .font_weight(FontWeight::MEDIUM)
                .text_color(if current { theme.foreground } else { theme.muted_foreground })
                .when(!current, |this| this.cursor_pointer().hover(|style| style.text_color(theme.foreground)))
                .child(common::icon(tab.icon(), 16.))
                .child(tab.title())
                .on_click(cx.listener(move |this, _, window, cx| this.show_tab(tab, window, cx)))
        };
        common::drag_strip("tab-bar", px(48.))
            .flex()
            .items_stretch()
            .gap_6()
            // Clears the traffic lights at (16, 18).
            .pl(px(92.))
            .pr_6()
            .bg(theme.sidebar)
            .border_b_1()
            .border_color(theme.sidebar_border)
            .child(tab(Tab::Library))
            .child(tab(Tab::Discover))
            .child(tab(Tab::DiskUsage))
            .child(div().flex_1())
            .children(self.private_chip(cx))
            .child(tab(Tab::Settings))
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
    div().absolute().top_2().right_2().child(
        Button::new(id).ghost().xsmall().icon(Hugeicon::Cancel01).accessibility_label("Dismiss").on_click(on_click),
    )
}

impl Render for MainWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let foreground = theme.foreground;
        let toasts = self.render_toasts(cx);
        let content = match self.tab {
            Tab::Library => div()
                .size_full()
                .flex()
                .child(self.sidebar.clone())
                .child(
                    div().id("main-scroll").flex_1().min_w_0().h_full().overflow_y_scrollbar().child(self.page.clone()),
                )
                .into_any_element(),
            Tab::DiskUsage => disk_usage::render(self.state.read(cx), cx),
            Tab::Downloads => status_bar::page(self.state.read(cx), cx),
            Tab::Discover => {
                self.discover.clone().map(IntoElement::into_any_element).unwrap_or_else(|| Empty.into_any_element())
            }
            Tab::Settings => {
                self.settings.clone().map(IntoElement::into_any_element).unwrap_or_else(|| Empty.into_any_element())
            }
        };
        div()
            .id("main-window")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            // No fill: the kit's root paints the background, once, so a see-through window
            // stays as clear as its opacity.
            .text_color(foreground)
            .text_sm()
            .child(self.render_tabs(cx))
            // Toasts sit inside the tab's area so they never cover the status bar.
            .child(div().relative().flex_1().min_h_0().child(content).child(toasts))
            .children(status_bar::render(self.state.read(cx), self.tab, cx))
    }
}
