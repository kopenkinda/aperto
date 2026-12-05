//! The Discover tab: store list, owned games, "From a folder…" (spec: ui-settings.md §5, then
//! the Add games dialog). Owner: ui-settings.

use super::settings::accounts::AccountRow;
use super::settings::widgets::{self, TaskState};
use crate::state::AppState;
use crate::theme::{Type as _, palette};
use crate::ui::common::Button;
use crate::ui::common::Hugeicon;
use aperto_core::accounts::AccountState;
use aperto_core::library::LookAlike;
use aperto_core::model::{self, StoreSite};
use aperto_core::stores::{self, OwnedGame, Platform};
use aperto_core::windows::rating::CrossoverRating;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, VirtualListScrollHandle, WindowExt as _, v_virtual_list,
};
use gpui_kit::{prelude::*, *};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

/// Discover for the Discover tab on `store` (else the last or first signed-in store). It takes
/// focus itself, so the first button ("Sign in to Steam") shows no focus ring.
pub fn open(store: Option<StoreSite>, window: &mut Window, cx: &mut App) -> Entity<Discover> {
    let view = cx.new(|cx| Discover::new(store, window, cx));
    view.read(cx).focus.clone().focus(window, cx);
    view
}

/// The store picked last, kept while the app runs.
#[derive(Default)]
struct LastStore(Option<StoreSite>);
impl Global for LastStore {}

pub struct Discover {
    state: Entity<AppState>,
    store: StoreSite,
    task: Entity<TaskState>,
    accounts: Vec<Entity<AccountRow>>,
    /// The signed-in store's games, from core's copy at once and then read again; `None` until
    /// first read.
    games: Option<Vec<OwnedGame>>,
    /// Which store, adult setting and account `games` belongs to; a newer read replaces an
    /// older one.
    loaded: Option<(StoreSite, bool, AccountState)>,
    generation: usize,
    query: Entity<InputState>,
    scroll: VirtualListScrollHandle,
    /// Cards per grid row and the grid's width, from the window's width at the last render.
    columns: usize,
    width: Pixels,
    /// The banner's game above the grid; none while searching.
    featured: Option<OwnedGame>,
    /// CrossOver ratings by title; `None` while looking up or when unrated.
    ratings: HashMap<String, Option<CrossoverRating>>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Discover {
    fn new(store: Option<StoreSite>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = AppState::global(cx);
        // Only a store the user chose is remembered; the fallback is worked out again next time.
        if store.is_some() {
            cx.default_global::<LastStore>().0 = store;
        }
        let last = cx.default_global::<LastStore>().0;
        let snapshot = &state.read(cx).snapshot;
        let shown = model::shown_stores(&snapshot.library);
        let store = store
            .or(last.filter(|store| shown.contains(store)))
            .or_else(|| {
                // A store still checking its sign-in counts, so Discover does not open on Steam
                // for the moment the check takes.
                shown.iter().copied().find(|store| {
                    matches!(snapshot.account(*store), AccountState::SignedIn { .. } | AccountState::Checking)
                })
            })
            .unwrap_or(StoreSite::Steam);
        let task = cx.new(|_| TaskState::default());
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        let accounts =
            StoreSite::ALL.into_iter().map(|store| cx.new(|cx| AccountRow::new(store, false, window, cx))).collect();
        let _subscriptions = vec![
            cx.observe(&state, |this, _, cx| {
                this.sync(cx);
                cx.notify();
            }),
            cx.observe(&task, |_, _, cx| cx.notify()),
            cx.subscribe(&query, |_, _, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    cx.notify();
                }
            }),
        ];
        let mut this = Self {
            state,
            store,
            task,
            accounts,
            games: None,
            loaded: None,
            generation: 0,
            query,
            scroll: VirtualListScrollHandle::new(),
            columns: 1,
            width: px(0.),
            featured: None,
            ratings: HashMap::new(),
            focus: cx.focus_handle(),
            _subscriptions,
        };
        this.sync(cx);
        this
    }

    /// Shows `store`, or reads the shown store's games again when coming back to the tab.
    pub fn select(&mut self, store: Option<StoreSite>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(store) = store.filter(|store| *store != self.store) {
            self.store = store;
            cx.default_global::<LastStore>().0 = Some(store);
            self.query.update(cx, |query, cx| query.set_value("", window, cx));
            self.scroll = VirtualListScrollHandle::new();
        }
        self.loaded = None;
        self.sync(cx);
        cx.notify();
    }

    /// Reads the owned games when a signed-in store is shown whose list is not loaded, also after
    /// adult content or the account changes (Electron kept the old list, SUSPECT). The list read
    /// last shows meanwhile, so only a store's first read shows as loading.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let snapshot = &state.snapshot;
        let key = (self.store, snapshot.library.adult(), snapshot.account(self.store));
        if !snapshot.account(self.store).is_signed_in() {
            self.loaded = None;
            return;
        }
        if self.loaded.as_ref() == Some(&key) {
            return;
        }
        self.loaded = Some(key);
        self.generation += 1;
        let generation = self.generation;
        self.games = state.core.as_ref().and_then(|core| core.stores.cached_owned(self.store));
        self.task.update(cx, |task, cx| {
            task.error = None;
            cx.notify();
        });
        let store = self.store;
        let job = widgets::read(cx, move |core| stores::owned_games(core, store));
        cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |this, cx| {
                // A late answer for a store the user left is dropped.
                if this.generation != generation {
                    return;
                }
                let games = match result {
                    Ok(games) => games,
                    // A list already shown stays; its store answers next time.
                    Err(_) if this.games.is_some() => return,
                    Err(error) => {
                        this.task.update(cx, |task, cx| {
                            task.error = widgets::shown_error(&error);
                            cx.notify();
                        });
                        Vec::new()
                    }
                };
                if this.games.as_ref() != Some(&games) {
                    this.games = Some(games);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn add_from_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        let handle = window.window_handle();
        let state = self.state.clone();
        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(folder) = paths.into_iter().next() else { return };
            let job = state.update(cx, |state, cx| {
                state.command(cx, move |core| aperto_core::library::add_games_from(core, &folder))
            });
            match job.await {
                Ok(looks) => cx.update(|cx| looks.into_iter().for_each(|look| super::look_alike::ask(look, cx))),
                Err(error) => {
                    if let Some(message) = widgets::shown_error(&error) {
                        handle.update(cx, |_, window, cx| window.push_notification(message, cx)).ok();
                    }
                }
            }
        })
        .detach();
    }

    /// The CrossOver rating for a title, looked up once per visit.
    fn rating(&mut self, title: &str, cx: &mut Context<Self>) -> Option<CrossoverRating> {
        if let Some(rating) = self.ratings.get(title) {
            return rating.clone();
        }
        self.ratings.insert(title.to_string(), None);
        let job = widgets::rating(title.to_string(), cx);
        let title = title.to_string();
        cx.spawn(async move |this, cx| {
            let found = job.await;
            this.update(cx, |this, cx| {
                this.ratings.insert(title, found);
                cx.notify();
            })
            .ok();
        })
        .detach();
        None
    }

    /// The owned games the search matches, given `query` from [`Self::query`].
    fn shown_games<'a>(&'a self, query: &'a str) -> impl Iterator<Item = &'a OwnedGame> {
        self.games.iter().flatten().filter(move |game| game.title.to_lowercase().contains(query))
    }

    fn query(&self, cx: &App) -> String {
        self.query.read(cx).value().trim().to_lowercase()
    }

    /// Pick of the day: a game with art that is not in the library yet, another one each day.
    /// Stores list games by title, not by when they were bought, so there is no "newest" to show.
    fn pick_featured(&self, cx: &App) -> Option<OwnedGame> {
        let site = self.store.site()?;
        let library = &self.state.read(cx).snapshot.library;
        let linked: HashSet<&str> =
            library.games.iter().filter_map(|game| game.link(site)).map(|link| link.id.as_str()).collect();
        let candidates: Vec<&OwnedGame> = self
            .games
            .iter()
            .flatten()
            .filter(|game| game.cover.is_some() && !linked.contains(game.page.as_str()))
            .collect();
        let day = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs() / 86_400;
        candidates.get(day as usize % candidates.len().max(1)).map(|game| (*game).clone())
    }

    /// The banner, then one grid row of cards per item.
    fn render_rows(
        &mut self,
        range: std::ops::Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        let banner = usize::from(self.featured.is_some());
        if let Some(game) = self.featured.clone().filter(|_| range.start == 0) {
            rows.push(self.banner(&game, cx));
        }
        let range = range.start.max(banner) - banner..range.end - banner;
        let columns = self.columns;
        // Only this batch's games are copied, not the list or the snapshot.
        let query = self.query(cx);
        let games: Vec<OwnedGame> =
            self.shown_games(&query).skip(range.start * columns).take(range.len() * columns).cloned().collect();
        let height = cover_height(self.store) + CARD_TEXT + GAP;
        for (row, chunk) in (range.start..).zip(games.chunks(columns)) {
            let mut cards = Vec::new();
            for (column, game) in chunk.iter().enumerate() {
                cards.push(self.card(row * columns + column, game, cx));
            }
            rows.push(div().h(px(height)).flex().gap(px(GAP)).children(cards).into_any_element());
        }
        rows
    }

    /// A game's card: its cover, title, maker, platforms and CrossOver rating, and Download.
    fn card(&mut self, index: usize, game: &OwnedGame, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let snapshot = &self.state.read(cx).snapshot;
        let has_folder = snapshot.library.games_folder.is_some();
        let download = snapshot
            .store_downloads
            .iter()
            .find(|item| item.site == game.site && item.game_id == game.game_id)
            .map(|download| download.detail.clone());
        let in_library = game.site.site().is_some_and(|site| {
            snapshot.library.games.iter().any(|item| item.link(site).is_some_and(|link| link.id == game.page))
        });
        let platforms = download.is_none().then(|| platforms(&game.platforms, 12.));
        let detail = download.clone().unwrap_or_else(|| game.author.clone());
        // Games without a Mac version would run through CrossOver.
        let windows_only =
            game.platforms.contains(&Platform::Windows) && !game.platforms.contains(&Platform::Mac) && look(cx).ratings;
        let stars =
            windows_only.then(|| self.rating(&game.title, cx)).flatten().map(|rating| stars(index, &rating, cx));
        let action = if download.is_some() {
            let (site, game_id) = (game.site, game.game_id.clone());
            let group: SharedString = format!("stop-{index}").into();
            Some(
                div()
                    .group(group.clone())
                    .child(
                        Button::new(("stop-download", index))
                            .ghost()
                            .small()
                            .accessibility_label(format!("Stop downloading {}", game.title))
                            .tooltip("Stop")
                            .w(px(28.))
                            .px_0()
                            .child(
                                div()
                                    .group_hover(group.clone(), |style| style.hidden())
                                    .child(Spinner::new().with_size(px(16.))),
                            )
                            .child(
                                div()
                                    .hidden()
                                    .group_hover(group, |style| style.flex())
                                    .child(Icon::new(Hugeicon::Cancel01).size(px(16.))),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(core) = &this.state.read(cx).core {
                                    core.downloads.stop(site, &game_id);
                                }
                            })),
                    )
                    .into_any_element(),
            )
        } else if in_library {
            None
        } else {
            let (site, id) = (game.site, game.id.clone());
            let label = if site == StoreSite::Steam { "Install" } else { "Download" };
            Some(
                Button::new(("download", index))
                    .ghost()
                    .small()
                    .icon(Hugeicon::Download04)
                    .accessibility_label(format!("{label} {}", game.title))
                    .tooltip(label)
                    .disabled(site != StoreSite::Steam && !has_folder)
                    .on_click(cx.listener(move |this, _, _, cx| this.download(site, id.clone(), cx)))
                    .into_any_element(),
            )
        };
        let cover = super::metadata_dialog::cover(game.cover.as_deref(), CARD_WIDTH, cover_height(game.site), cx);
        let badge = in_library.then(|| {
            div()
                .absolute()
                .top_2()
                .left_2()
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .py_0p5()
                .rounded(px(6.))
                .bg(black().opacity(0.7))
                .text_color(white())
                .type_xs()
                .child(Icon::new(Hugeicon::Tick02).size(px(12.)))
                .child("In library")
        });
        div()
            .id(("owned", index))
            .w(px(CARD_WIDTH))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().relative().rounded(px(8.)).overflow_hidden().child(cover).children(badge))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().font_weight(FontWeight::MEDIUM).child(game.title.clone()))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(div().min_w_0().truncate().type_xs().text_color(muted).child(detail))
                                    .children(platforms)
                                    .child(div().flex_1())
                                    .children(stars),
                            ),
                    )
                    .children(action),
            )
            .into_any_element()
    }

    /// Downloads or installs an owned game. One that looks like a listed game is asked about, not
    /// shown as an error, in the main window even when Discover was left meanwhile.
    fn download(&mut self, site: StoreSite, id: String, cx: &mut Context<Self>) {
        widgets::run(
            &self.task,
            cx,
            move |core| match stores::downloads::download_owned(core, site, &id) {
                Ok(()) => Ok(None),
                Err(error) => error.downcast::<LookAlike>().map(Some),
            },
            |look, cx| {
                if let Some(look) = look {
                    super::look_alike::ask(look, cx);
                }
            },
        );
    }

    /// The pick of the day across the grid's width: its cover on a blur of itself, title, maker,
    /// platforms, rating and Download.
    fn banner(&mut self, game: &OwnedGame, cx: &mut Context<Self>) -> AnyElement {
        let snapshot = &self.state.read(cx).snapshot;
        let has_folder = snapshot.library.games_folder.is_some();
        let download = snapshot
            .store_downloads
            .iter()
            .find(|item| item.site == game.site && item.game_id == game.game_id)
            .map(|download| download.detail.clone());
        let windows_only =
            game.platforms.contains(&Platform::Windows) && !game.platforms.contains(&Platform::Mac) && look(cx).ratings;
        let stars =
            windows_only.then(|| self.rating(&game.title, cx)).flatten().map(|rating| stars(usize::MAX, &rating, cx));
        let cover_h = BANNER_HEIGHT - 48.;
        let url = game.cover.clone().unwrap_or_default();
        let backdrop = widgets::remote_image(&url, cx).map(|file| {
            img(crate::ui::common::blurred(&file, &url, 6.))
                .absolute()
                .rounded(px(12.))
                .inset_0()
                .size_full()
                .object_fit(ObjectFit::Cover)
        });
        let (site, id) = (game.site, game.id.clone());
        let action = match download {
            Some(detail) => div().text_color(white().opacity(0.7)).child(detail).into_any_element(),
            None => Button::new("featured-download")
                .primary()
                .icon(Hugeicon::Download04)
                .label(if site == StoreSite::Steam { "Install" } else { "Download" })
                .disabled(site != StoreSite::Steam && !has_folder)
                .on_click(cx.listener(move |this, _, _, cx| this.download(site, id.clone(), cx)))
                .into_any_element(),
        };
        let cover = super::metadata_dialog::cover(game.cover.as_deref(), cover_h * ratio(game.site), cover_h, cx);
        let banner = div()
            .h(px(BANNER_HEIGHT))
            .relative()
            .rounded(px(12.))
            .overflow_hidden()
            .bg(cx.theme().muted)
            .children(backdrop)
            // GPUI does not clip children to rounded corners, so each layer is rounded itself.
            .child(div().absolute().inset_0().rounded(px(12.)).bg(black().opacity(0.45)))
            .child(
                div()
                    .relative()
                    .size_full()
                    .p_6()
                    .flex()
                    .items_center()
                    .gap_8()
                    .child(div().flex_shrink_0().rounded(px(8.)).overflow_hidden().shadow_lg().child(cover))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap_4()
                            .text_color(white())
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .type_2xl()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .line_clamp(2)
                                            .child(game.title.clone()),
                                    )
                                    .child(div().text_color(white().opacity(0.7)).child(game.author.clone())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .child(platforms(&game.platforms, 16.))
                                    .children(stars),
                            )
                            .child(action),
                    ),
            );
        div().pb(px(GAP)).child(banner).into_any_element()
    }

    fn store_games(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let store = self.store;
        let name = store.label();
        let adult = self.state.read(cx).snapshot.library.adult();
        let error = self.task.read(cx).error.clone();
        let mut parts = Vec::new();
        if !adult {
            // Steam marks adult games, so they are left out; the others do not reliably.
            let notice = if store == StoreSite::Steam {
                "Games with adult sexual content are hidden while it is off in Settings.".to_string()
            } else {
                format!(
                    "Adult sexual content is off, but {name} does not mark such games in a way Aperto can rely on, so some may still appear here. What you download is up to you."
                )
            };
            parts.push(div().type_xs().text_color(theme.muted_foreground).child(notice).into_any_element());
        }
        parts.extend(widgets::error_alert("add-games-error", &error, cx));
        match &self.games {
            // Cards the shape of the grid, so nothing moves when it arrives.
            None => {
                let card = || {
                    div()
                        .w(px(CARD_WIDTH))
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(Skeleton::new().w(px(CARD_WIDTH)).h(px(cover_height(store))).rounded(px(8.)))
                        .child(Skeleton::new().w(px(160.)).h(px(12.)).rounded(px(4.)))
                        .child(Skeleton::new().w(px(100.)).h(px(10.)).rounded(px(4.)))
                };
                let row = || {
                    div()
                        .h(px(cover_height(store) + CARD_TEXT + GAP))
                        .flex()
                        .gap(px(GAP))
                        .children((0..self.columns).map(|_| card()))
                };
                parts.push(div().children((0..2).map(|_| row())).into_any_element());
            }
            Some(games) if games.is_empty() => {
                if error.is_none() {
                    parts.push(
                        widgets::muted(format!("This account owns no games on {name} yet."), cx).into_any_element(),
                    );
                }
            }
            Some(_) => {
                let query = self.query(cx);
                let count = self.shown_games(&query).count();
                let row = size(self.width, px(cover_height(store) + CARD_TEXT + GAP));
                let banner = self.featured.as_ref().map(|_| size(self.width, px(BANNER_HEIGHT + GAP)));
                let sizes = banner.into_iter().chain(std::iter::repeat_n(row, count.div_ceil(self.columns))).collect();
                if count == 0 {
                    parts.push(widgets::muted(format!("No games match “{query}”."), cx).into_any_element());
                }
                parts.push(
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(
                            v_virtual_list(cx.entity(), "owned-games", Rc::new(sizes), Self::render_rows)
                                .track_scroll(&self.scroll)
                                .size_full(),
                        )
                        .into_any_element(),
                );
            }
        }
        parts
    }
}

/// Card width, fixed so each cover is decoded at one size however wide the window is.
const CARD_WIDTH: f32 = 236.;
/// Space between cards, across and down.
const GAP: f32 = 24.;
/// The title and detail lines under a cover.
const CARD_TEXT: f32 = 48.;

/// The pick of the day's banner.
const BANNER_HEIGHT: f32 = 280.;

/// Width over height of a store's art, so no store's covers are cropped: Steam's header, itch.io's
/// cover, DLsite's 4:3 work image, and GOG's and Epic's 16:9 art.
fn ratio(store: StoreSite) -> f32 {
    match store {
        StoreSite::Steam => 460. / 215.,
        StoreSite::Itch => 315. / 250.,
        StoreSite::Dlsite => 4. / 3.,
        _ => 16. / 9.,
    }
}

fn cover_height(store: StoreSite) -> f32 {
    (CARD_WIDTH / ratio(store)).round()
}

fn look(cx: &App) -> crate::theme::Look {
    cx.try_global::<crate::theme::Look>().copied().unwrap_or_default()
}

/// The platforms' logos in a row.
fn platforms(platforms: &[Platform], size: f32) -> Div {
    div()
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(size / 2.))
        .children(platforms.iter().map(|platform| crate::ui::common::platform_logo(*platform, size)))
}

/// CodeWeavers' rating as five stars that open its page.
fn stars(index: usize, rating: &CrossoverRating, cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground.opacity(0.5);
    let url = rating.url.clone();
    let tooltip = format!(
        "CodeWeavers rates {} {} of 5 in CrossOver on Mac.\nClick to open its page.",
        rating.title, rating.stars
    );
    div()
        .id(("stars", index))
        .flex()
        .flex_shrink_0()
        .items_center()
        .cursor_pointer()
        .hover(|style| style.opacity(0.8))
        .children((1..=5).map(|star| {
            let filled = star <= rating.stars;
            Icon::new(if filled { Hugeicon::StarFilled } else { Hugeicon::Star }).size(px(10.)).text_color(if filled {
                palette::amber_400()
            } else {
                muted
            })
        }))
        .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tooltip.clone()).build(window, cx))
        .on_click(move |_, _, cx| cx.open_url(&url))
        .into_any_element()
}

impl Render for Discover {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let store = self.store;
        // As many cards as fit beside the page's 32px margins.
        let room = window.viewport_size().width / px(1.) - 64.;
        self.columns = (((room + GAP) / (CARD_WIDTH + GAP)).floor() as usize).clamp(1, 6);
        let width = px(self.columns as f32 * (CARD_WIDTH + GAP) - GAP);
        self.width = width;
        self.featured = if look(cx).featured && self.query(cx).is_empty() { self.pick_featured(cx) } else { None };
        let snapshot = &self.state.read(cx).snapshot;
        let account = snapshot.account(store);
        let signed_in = account.is_signed_in();
        let has_folder = snapshot.library.games_folder.is_some();
        let stores: Vec<_> =
            model::shown_stores(&snapshot.library).into_iter().map(|item| (item, snapshot.account(item))).collect();
        let tabs = stores.into_iter().map(|(item, account)| {
            let current = item == store;
            let signed_out = matches!(account, AccountState::SignedOut | AccountState::Expired { .. });
            div()
                .id(("store", item as usize))
                .flex()
                .items_center()
                .gap_2()
                .border_b_2()
                .border_color(if current { theme.foreground } else { transparent_black() })
                .font_weight(FontWeight::MEDIUM)
                .text_color(if current { theme.foreground } else { theme.muted_foreground })
                .when(!current, |this| this.cursor_pointer().hover(|style| style.text_color(theme.foreground)))
                .child(crate::ui::common::site_logo(item.as_str(), true).size(px(16.)))
                .child(item.label())
                .when(signed_out, |this| {
                    this.child(
                        div()
                            .type_xs()
                            .font_weight(FontWeight::NORMAL)
                            .text_color(theme.muted_foreground)
                            .child("Sign in"),
                    )
                })
                .on_click(cx.listener(move |this, _, window, cx| this.select(Some(item), window, cx)))
        });
        let tabs = div().flex_shrink_0().border_b_1().border_color(theme.border).child(
            div().w(width).mx_auto().h_11().flex().items_stretch().gap_6().children(tabs).child(div().flex_1()).child(
                div().flex().items_center().child(
                    Button::new("from-folder")
                        .ghost()
                        .small()
                        .icon(Hugeicon::FolderAdd)
                        .label("From a folder…")
                        .on_click(cx.listener(|this, _, window, cx| this.add_from_folder(window, cx))),
                ),
            ),
        );
        // Signed out, the account row below says what signing in does.
        let description = if !signed_in {
            None
        } else if store == StoreSite::Steam {
            Some(
                "Steam installs the game, the Mac version when there is one; it joins the library when Steam finishes.",
            )
        } else if has_folder {
            Some("Downloads the Mac version when there is one, or else the Windows one, into the games folder.")
        } else {
            Some("Choose a games folder in Settings to download games into.")
        };
        let count = self.games.as_ref().filter(|_| signed_in).map(|games| match games.len() {
            1 => "1 game".to_string(),
            count => format!("{count} games"),
        });
        let body = if signed_in {
            self.store_games(cx)
        } else {
            let row = self.accounts.iter().find(|row| row.read(cx).store == store).cloned();
            row.map(|row| row.into_any_element()).into_iter().collect()
        };
        let title = if signed_in { format!("Your {} games", store.label()) } else { store.label().to_string() };
        let header = div()
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_baseline()
                    .gap_3()
                    .child(div().truncate().type_2xl().font_weight(FontWeight::SEMIBOLD).child(title))
                    .children(count.map(|count| {
                        div()
                            .flex_shrink_0()
                            .text_color(theme.muted_foreground)
                            .font_features(crate::ui::common::tabular())
                            .child(count)
                    })),
            )
            .when(signed_in, |this| {
                this.child(
                    div().w(px(240.)).flex_shrink_0().child(
                        Input::new(&self.query)
                            .id("search-owned")
                            .aria_label(format!("Search your {} games", store.label()))
                            .prefix(Icon::new(Hugeicon::Search01).text_color(theme.muted_foreground)),
                    ),
                )
            });
        let page = div()
            .w(width)
            .mx_auto()
            .flex_1()
            .min_h_0()
            .pt_6()
            .flex()
            .flex_col()
            .gap_5()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(header)
                    .children(description.map(|description| widgets::muted(description, cx))),
            )
            .children(body);
        div()
            .id("discover")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .text_sm()
            .text_color(theme.foreground)
            .child(tabs)
            .child(page)
    }
}
