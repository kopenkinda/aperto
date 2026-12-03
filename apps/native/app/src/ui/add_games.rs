//! The Add games dialog: store list, owned games, "From a folder…" (spec: ui-settings.md §5).
//! Opens as a dialog in the main window. Owner: ui-settings.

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
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _};
use gpui_kit::{prelude::*, *};
use std::collections::HashMap;

/// Opens Add games in `window` on `store` (else the last or first signed-in store).
pub fn open(store: Option<StoreSite>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| AddGames::new(store, window, cx));
    let focus = view.read(cx).focus.clone();
    window.open_dialog(cx, move |dialog, window, cx| {
        widgets::shell_dialog(dialog, window, cx).close_button(false).child(view.clone())
    });
    // The dialog itself takes focus, as Electron's does after a click: otherwise the kit focuses
    // the first button and rings it ("Sign in to Steam").
    focus.focus(window, cx);
}

/// The store picked last, kept while the app runs.
#[derive(Default)]
struct LastStore(Option<StoreSite>);
impl Global for LastStore {}

/// Height of one owned-game row in the list, gap included.
const ROW_HEIGHT: f32 = 58.;

pub struct AddGames {
    state: Entity<AppState>,
    store: StoreSite,
    task: Entity<TaskState>,
    accounts: Vec<Entity<AccountRow>>,
    /// The signed-in store's games; `None` while reading.
    games: Option<Vec<OwnedGame>>,
    /// Which store, adult setting and account `games` belongs to; a newer read replaces an
    /// older one.
    loaded: Option<(StoreSite, bool, AccountState)>,
    generation: usize,
    query: Entity<InputState>,
    scroll: UniformListScrollHandle,
    /// CrossOver ratings by title; `None` while looking up or when unrated.
    ratings: HashMap<String, Option<CrossoverRating>>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl AddGames {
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
                // A store still checking its sign-in counts, so Add games does not open on Steam
                // for the moment the check takes.
                shown.iter().copied().find(|store| {
                    matches!(snapshot.account(*store), AccountState::SignedIn { .. } | AccountState::Checking)
                })
            })
            .unwrap_or(StoreSite::Steam);
        let task = cx.new(|_| TaskState::default());
        let query = cx.new(|cx| InputState::new(window, cx));
        let accounts =
            StoreSite::ALL.into_iter().map(|store| cx.new(|cx| AccountRow::new(store, false, window, cx))).collect();
        let _subscriptions = vec![
            cx.observe_in(&state, window, |this, _, window, cx| {
                this.sync(window, cx);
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
            scroll: UniformListScrollHandle::new(),
            ratings: HashMap::new(),
            focus: cx.focus_handle(),
            _subscriptions,
        };
        this.sync(window, cx);
        this
    }

    fn select(&mut self, store: StoreSite, window: &mut Window, cx: &mut Context<Self>) {
        self.store = store;
        cx.default_global::<LastStore>().0 = Some(store);
        self.sync(window, cx);
        cx.notify();
    }

    /// Reads the owned games when a signed-in store is shown whose list is not loaded, also after
    /// adult content or the account changes (Electron kept the old list, SUSPECT).
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let snapshot = &self.state.read(cx).snapshot;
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
        self.games = None;
        self.query.update(cx, |query, cx| query.set_value("", window, cx));
        self.task.update(cx, |task, cx| {
            task.error = None;
            cx.notify();
        });
        let store = self.store;
        let job = widgets::read(cx, move |core| stores::owned_games(core, store));
        let window = window.window_handle();
        cx.spawn(async move |this, cx| {
            let result = job.await;
            window
                .update(cx, |_, window, cx| {
                    this.update(cx, |this, cx| {
                        // A late answer for a store the user left is dropped.
                        if this.generation != generation {
                            return;
                        }
                        if let Err(error) = &result {
                            this.task.update(cx, |task, cx| {
                                task.error = widgets::shown_error(error);
                                cx.notify();
                            });
                        }
                        let games = result.unwrap_or_default();
                        let placeholder = format!("Search {} games", games.len());
                        this.query.update(cx, |query, cx| query.set_placeholder(placeholder, window, cx));
                        this.games = Some(games);
                        cx.notify();
                    })
                    .ok();
                })
                .ok();
        })
        .detach();
    }

    fn add_from_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.close_dialog(cx);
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

    /// The CrossOver rating for a title, looked up once per dialog.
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

    fn render_rows(
        &mut self,
        range: std::ops::Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        // Only this batch's rows are copied, not the list or the snapshot.
        let query = self.query(cx);
        let games: Vec<OwnedGame> = self.shown_games(&query).skip(range.start).take(range.len()).cloned().collect();
        let state = self.state.clone();
        (range.start..)
            .zip(games)
            .map(|(index, game)| {
                let theme = cx.theme().clone();
                let snapshot = &state.read(cx).snapshot;
                let has_folder = snapshot.library.games_folder.is_some();
                let download = snapshot
                    .store_downloads
                    .iter()
                    .find(|item| item.site == game.site && item.game_id == game.game_id)
                    .map(|download| download.detail.clone());
                let in_library = game.site.site().is_some_and(|site| {
                    snapshot.library.games.iter().any(|item| item.link(site).is_some_and(|link| link.id == game.page))
                });
                let subline = match &download {
                    Some(detail) => detail.clone(),
                    None => std::iter::once(game.author.as_str())
                        .chain(game.platforms.iter().map(|platform| platform.label()))
                        .filter(|part| !part.is_empty())
                        .collect::<Vec<_>>()
                        .join(" · "),
                };
                // Games without a Mac version would run through CrossOver.
                let windows_only =
                    game.platforms.contains(&Platform::Windows) && !game.platforms.contains(&Platform::Mac);
                let stars = windows_only
                    .then(|| self.rating(&game.title, cx))
                    .flatten()
                    .map(|rating| stars(index, &rating, cx));
                let action = if download.is_some() {
                    let (site, game_id) = (game.site, game.game_id.clone());
                    let group: SharedString = format!("stop-{index}").into();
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
                        .into_any_element()
                } else if in_library {
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .pr_2()
                        .type_xs()
                        .text_color(theme.muted_foreground)
                        .child(Icon::new(Hugeicon::Tick02).size(px(14.)))
                        .child("In library")
                        .into_any_element()
                } else {
                    let (site, id) = (game.site, game.id.clone());
                    Button::new(("download", index))
                        .outline()
                        .small()
                        .icon(Hugeicon::Download04)
                        .label(if site == StoreSite::Steam { "Install" } else { "Download" })
                        .disabled(site != StoreSite::Steam && !has_folder)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let id = id.clone();
                            // A download that looks like a listed game is asked about, not shown as
                            // an error, in the main window even when Add games has closed meanwhile.
                            widgets::run(
                                &this.task,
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
                        }))
                        .into_any_element()
                };
                let cover = super::metadata_dialog::cover(game.cover.as_deref(), 48., 40., cx);
                div()
                    .id(("owned", index))
                    .h(px(ROW_HEIGHT))
                    .pb_1()
                    .child(
                        div()
                            .h_full()
                            .flex()
                            .items_center()
                            .gap_3()
                            .p(px(6.))
                            .rounded(px(10.))
                            .border_1()
                            .border_color(theme.border)
                            .child(cover)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().truncate().font_weight(FontWeight::MEDIUM).child(game.title.clone()))
                                    .child(
                                        div().truncate().type_xs().text_color(theme.muted_foreground).child(subline),
                                    ),
                            )
                            .children(stars)
                            .child(action),
                    )
                    .into_any_element()
            })
            .collect()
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
            parts.push(
                div()
                    .rounded(px(8.))
                    .bg(theme.muted.opacity(0.6))
                    .px_3()
                    .py_2()
                    .type_xs()
                    .text_color(theme.muted_foreground)
                    .child(notice)
                    .into_any_element(),
            );
        }
        parts.extend(widgets::error_alert("add-games-error", &error, cx));
        match &self.games {
            None => parts.push(widgets::loading("Reading your library…", cx)),
            Some(games) if games.is_empty() => {
                if error.is_none() {
                    parts.push(
                        widgets::muted(format!("This account owns no games on {name} yet."), cx).into_any_element(),
                    );
                }
            }
            Some(_) => {
                parts.push(
                    Input::new(&self.query)
                        .id("search-owned")
                        .aria_label(format!("Search your {name} games"))
                        .prefix(Icon::new(Hugeicon::Search01).text_color(theme.muted_foreground))
                        .into_any_element(),
                );
                let query = self.query(cx);
                let count = self.shown_games(&query).count();
                parts.push(
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(
                            uniform_list("owned-games", count, cx.processor(Self::render_rows))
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
        .mr_1()
        .flex()
        .flex_shrink_0()
        .items_center()
        .cursor_pointer()
        .hover(|style| style.opacity(0.8))
        .children((1..=5).map(|star| {
            let filled = star <= rating.stars;
            Icon::new(if filled { Hugeicon::StarFilled } else { Hugeicon::Star }).size(px(12.)).text_color(if filled {
                palette::amber_400()
            } else {
                muted
            })
        }))
        .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tooltip.clone()).build(window, cx))
        .on_click(move |_, _, cx| cx.open_url(&url))
        .into_any_element()
}

impl Render for AddGames {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let store = self.store;
        let snapshot = &self.state.read(cx).snapshot;
        let account = snapshot.account(store);
        let signed_in = account.is_signed_in();
        let has_folder = snapshot.library.games_folder.is_some();
        let stores: Vec<_> =
            model::shown_stores(&snapshot.library).into_iter().map(|item| (item, snapshot.account(item))).collect();
        let mut nav: Vec<AnyElement> = stores
            .into_iter()
            .map(|(item, account)| {
                let sign_in = matches!(account, AccountState::SignedOut | AccountState::Expired { .. }).then(|| {
                    div()
                        .type_xs()
                        .font_weight(FontWeight::NORMAL)
                        .text_color(theme.muted_foreground)
                        .child("Sign in")
                        .into_any_element()
                });
                widgets::nav_item(
                    ("store", item as usize),
                    crate::ui::common::site_logo(item.as_str(), true).size(px(16.)).into_any_element(),
                    item.label(),
                    sign_in,
                    item == store,
                    cx,
                )
                .on_click(cx.listener(move |this, _, window, cx| this.select(item, window, cx)))
                .into_any_element()
            })
            .collect();
        nav.push(
            widgets::nav_item(
                "from-folder",
                widgets::nav_icon(Hugeicon::FolderAdd, cx),
                "From a folder…",
                None,
                false,
                cx,
            )
            .mt_auto()
            .on_click(cx.listener(|this, _, window, cx| this.add_from_folder(window, cx)))
            .into_any_element(),
        );
        let description = if account == AccountState::Checking {
            format!("Checking your {} account…", store.label())
        } else if !signed_in {
            format!("Sign in to {} to add the games you own.", store.label())
        } else if store == StoreSite::Steam {
            "Steam installs the game, the Mac version when there is one; it joins the library when Steam finishes."
                .into()
        } else if has_folder {
            "Downloads the Mac version when there is one, or else the Windows one, into the games folder.".into()
        } else {
            "Choose a games folder in Settings to download games into.".into()
        };
        let body = if signed_in {
            self.store_games(cx)
        } else {
            let row = self.accounts.iter().find(|row| row.read(cx).store == store).cloned();
            row.map(|row| row.into_any_element()).into_iter().collect()
        };
        let pane = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .p_6()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().type_lg().font_weight(FontWeight::SEMIBOLD).child(if signed_in {
                        format!("Your {} games", store.label())
                    } else {
                        store.label().to_string()
                    }))
                    .child(widgets::muted(description, cx)),
            )
            .children(body);
        widgets::nav_shell("Add games", nav, pane.into_any_element(), cx)
            .id("add-games")
            .track_focus(&self.focus)
            .child(close_button())
    }
}

/// shadcn's dialog close: a 28px ghost square with a 16px cross, 8px from the corner. The kit's is
/// 24 with a 14px cross, so the dialog opens with `close_button(false)` and draws this.
fn close_button() -> Button {
    Button::new("close")
        .ghost()
        .accessibility_label("Close")
        .absolute()
        .top_2()
        .right_2()
        .size(px(28.))
        .px_0()
        .child(crate::ui::common::icon(Hugeicon::Cancel01, 16.))
        .on_click(|_, window, cx| window.close_dialog(cx))
}
