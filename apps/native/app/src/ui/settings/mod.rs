//! Settings: a dialog over the main window with six pages, Library, Links & tags, Accounts,
//! Apps, Runtimes, Hooks (spec: ui-settings.md §1-3; Owner decisions). Owner: ui-settings.

pub mod accounts;
mod runtimes;
pub(crate) mod widgets;

use self::accounts::AccountRow;
use self::widgets::{TaskState, count, field, hint};
use super::common::{self, Choice, Groups, Picker};
use super::tag_manager::TagManager;
use crate::state::AppState;
use crate::theme::Type as _;
use crate::ui::common::Button;
use crate::ui::common::Hugeicon;
use aperto_core::launch::components::Component;
use aperto_core::launch::nwjs::Release;
use aperto_core::model::{self, HookEvent, Place, PlaceApp, Site, StoreSite};
use aperto_core::{Aperto, accounts::AccountState, scan, settings};
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::select::{Select, SelectEvent};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _};
use gpui_kit::{prelude::*, *};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

/// Core's `updates::STALE_MS`, which it keeps private: an update check older than this is due.
const UPDATES_STALE_MS: i64 = 12 * 3_600_000;

/// Settings pages in nav order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    Library,
    Links,
    Accounts,
    Apps,
    Runtimes,
    Hooks,
}

impl Page {
    pub const ALL: [Page; 6] = [Page::Library, Page::Links, Page::Accounts, Page::Apps, Page::Runtimes, Page::Hooks];

    pub fn title(self) -> &'static str {
        match self {
            Page::Library => "Library",
            Page::Links => "Links & tags",
            Page::Accounts => "Accounts",
            Page::Apps => "Apps",
            Page::Runtimes => "Runtimes",
            Page::Hooks => "Hooks",
        }
    }

    /// The page's key in `<data>/ui.json`.
    fn key(self) -> &'static str {
        match self {
            Page::Library => "library",
            Page::Links => "links",
            Page::Accounts => "accounts",
            Page::Apps => "apps",
            Page::Runtimes => "runtimes",
            Page::Hooks => "hooks",
        }
    }

    fn icon(self) -> Hugeicon {
        match self {
            Page::Library => Hugeicon::Library,
            Page::Links => Hugeicon::Tag01,
            Page::Accounts => Hugeicon::UserCircle,
            Page::Apps => Hugeicon::Computer,
            Page::Runtimes => Hugeicon::Cpu,
            Page::Hooks => Hugeicon::CommandLine,
        }
    }
}

/// The open dialog, if any.
#[derive(Default)]
struct Memory {
    open: Option<WeakEntity<Settings>>,
}
impl Global for Memory {}

/// Opens Settings over `window` (the main window) on `page`, else on the last page shown. When
/// it is already open, only switches the page; over another dialog (Add games, a game's links)
/// it does not open, since it would stack on top of it.
pub fn open(page: Option<Page>, window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        // A Settings entity outlives its dialog's exit transition, so only an open dialog counts.
        let open = cx.default_global::<Memory>().open.as_ref().and_then(WeakEntity::upgrade);
        if let (Some(settings), Some(page)) = (open, page) {
            settings.update(cx, |settings, cx| settings.set_page(page, cx));
        }
        return;
    }
    let core = AppState::global(cx).read(cx).core.clone();
    let page = match (page, &core) {
        // A page asked for (Runtimes from a game page) is the last page used too.
        (Some(page), Some(core)) => {
            crate::prefs::update(&core.data_dir, |prefs| prefs.settings_page = Some(page.key().into()));
            page
        }
        (Some(page), None) => page,
        (None, core) => {
            let saved = core.as_ref().and_then(|core| crate::prefs::load(&core.data_dir).settings_page);
            Page::ALL.into_iter().find(|page| Some(page.key()) == saved.as_deref()).unwrap_or_default()
        }
    };
    let settings = cx.new(|cx| Settings::new(page, window, cx));
    cx.default_global::<Memory>().open = Some(settings.downgrade());
    let focus = settings.read(cx).focus.clone();
    window.open_dialog(cx, move |dialog, window, cx| {
        widgets::shell_dialog(dialog, window, cx).close_button(false).child(settings.clone())
    });
    // Settings itself takes focus, as Electron's dialog does, rather than its first control,
    // which would show its focus ring (the Scan now button on Library).
    focus.focus(window, cx);
}

/// One hook's textarea; `text` mirrors it so closing Settings can save without an App.
struct Hook {
    event: HookEvent,
    input: Entity<TextareaState>,
    saved: String,
    text: String,
    task: Entity<TaskState>,
}

pub struct Settings {
    pub state: Entity<AppState>,
    pub page: Page,
    core: Option<Arc<Aperto>>,
    task: Entity<TaskState>,
    /// Downloads besides NW.js runtimes; `None` until read (read on every open).
    components: Option<Vec<Component>>,
    /// NW.js releases once "Install NW.js" fetched them; `release` picks one.
    releases: Vec<Release>,
    release: Picker,
    loading_releases: bool,
    /// "Check now" is running.
    checking: bool,
    /// The last "Check now" failed while the check stamp was this, so until a later check
    /// succeeds and moves the stamp, the status must not claim everything is up to date.
    check_failed: Option<Option<String>>,
    /// Removed games' artwork files by address. They are not in the snapshot's library, so the
    /// store finds them; read once per change, not on every frame.
    removed_images: HashMap<String, PathBuf>,
    place: Picker,
    terminal: Picker,
    hooks: Vec<Hook>,
    tags: Entity<TagManager>,
    accounts: Vec<Entity<AccountRow>>,
    /// Held while no control has focus, so Escape and Tab still reach the dialog.
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Settings {
    pub fn new(page: Page, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = AppState::global(cx);
        let core = state.read(cx).core.clone();
        let task = cx.new(|_| TaskState::default());
        let library = state.read(cx).snapshot.library.clone();
        let place = Picker::new(window, cx);
        let terminal = Picker::new(window, cx);
        let release = Picker::new(window, cx);
        let hooks = HookEvent::ALL
            .into_iter()
            .map(|event| {
                let saved = library.hook(event).unwrap_or_default().to_string();
                let placeholder = match event {
                    HookEvent::GameStart => "osascript -e 'quit app \"Slack\"'",
                    HookEvent::GameEnd => "open -a Slack",
                    _ => "",
                };
                let input = cx.new(|cx| {
                    TextareaState::new(window, cx)
                        .auto_grow(3, 12)
                        .placeholder(placeholder)
                        .default_value(saved.clone())
                });
                Hook { event, input, text: saved.clone(), saved, task: cx.new(|_| TaskState::default()) }
            })
            .collect::<Vec<_>>();
        let mut subscriptions = vec![
            cx.observe_in(&state, window, |this, _, window, cx| {
                this.sync(window, cx);
                cx.notify();
            }),
            cx.observe(&task, |_, _, cx| cx.notify()),
            cx.subscribe(&place.select, |this, _, event: &SelectEvent<Groups>, cx| {
                let SelectEvent::Confirm(Some(value)) = event else { return };
                let place = common::place_from_key(value);
                let name = |app| place.as_ref().filter(|place| place.app == app).map(|place| place.name.clone());
                let (bottle, wrapper) = (name(PlaceApp::Crossover), name(PlaceApp::Sikarugir));
                widgets::run(&this.task, cx, move |core| settings::set_default_place(core, bottle, wrapper), |_, _| {});
            }),
            cx.subscribe(&terminal.select, |this, _, event: &SelectEvent<Groups>, cx| {
                let SelectEvent::Confirm(Some(value)) = event else { return };
                let terminal = (!value.is_empty()).then(|| value.clone());
                widgets::run(&this.task, cx, move |core| settings::set_terminal(core, terminal), |_, _| {});
            }),
            cx.observe(&release.select, |_, _, cx| cx.notify()),
        ];
        for (index, hook) in hooks.iter().enumerate() {
            subscriptions.push(cx.observe(&hook.task, |_, _, cx| cx.notify()));
            subscriptions.push(cx.subscribe(&hook.input, move |this, input, event: &InputEvent, cx| match event {
                InputEvent::Change => this.hooks[index].text = input.read(cx).value().to_string(),
                InputEvent::Blur => this.save_hook(index, cx),
                _ => {}
            }));
        }
        let accounts = StoreSite::ACCOUNTS
            .into_iter()
            .map(|store| cx.new(|cx| AccountRow::new(store, true, window, cx)))
            .collect();
        let tags = cx.new(|cx| TagManager::new(window, cx));
        let mut this = Self {
            state,
            page,
            core,
            task,
            components: None,
            releases: Vec::new(),
            release,
            loading_releases: false,
            checking: false,
            check_failed: None,
            removed_images: HashMap::new(),
            place,
            terminal,
            hooks,
            tags,
            accounts,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        this.sync(window, cx);
        this.read_components(cx);
        this
    }

    pub fn set_page(&mut self, page: Page, cx: &mut Context<Self>) {
        self.save_hooks(cx);
        self.page = page;
        if let Some(core) = &self.core {
            crate::prefs::update(&core.data_dir, |prefs| prefs.settings_page = Some(page.key().into()));
        }
        cx.notify();
    }

    /// Games download their runtimes on launch, so the list is read each time Settings opens.
    fn read_components(&mut self, cx: &mut Context<Self>) {
        let job = widgets::read(cx, aperto_core::launch::components::components);
        cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |this, cx| {
                // Electron showed a failed read as "Nothing downloaded yet." (SUSPECT); say why.
                if let Err(error) = &result {
                    this.task.update(cx, |task, cx| {
                        task.error = widgets::shown_error(error);
                        cx.notify();
                    });
                }
                this.components = Some(result.unwrap_or_default());
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn remove_component(&mut self, id: String, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        widgets::run(
            &self.task,
            cx,
            move |core| aperto_core::launch::components::remove_component(core, &id),
            move |list, cx| {
                this.update(cx, |this, cx| {
                    this.components = Some(list);
                    cx.notify();
                })
                .ok();
            },
        );
    }

    /// Follows the saved settings: select items and values, and hooks edited outside Aperto.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let snapshot = self.state.read(cx).snapshot.clone();
        let library = &snapshot.library;
        self.removed_images = snapshot
            .removed_games
            .iter()
            .filter_map(|game| {
                let address = game.artwork.clone()?;
                let path = self.core.as_ref()?.store.image_path(&address)?;
                Some((address, path))
            })
            .collect();

        // Windows place: "Nowhere chosen", the bottles, the wrappers.
        let current = model::runs_in(None, library);
        let (mut bottles, mut wrappers) = (snapshot.bottles.clone().unwrap_or_default(), snapshot.wrappers.clone());
        // A default place that was deleted still shows as the value (Electron showed a blank
        // trigger, SUSPECT).
        if let Some(Place { app, name }) = &current {
            let names = if *app == PlaceApp::Crossover { &mut bottles } else { &mut wrappers };
            if !names.contains(name) {
                names.push(name.clone());
            }
        }
        let places = common::place_choices(Some(&bottles), &wrappers, "Nowhere chosen");
        self.place.set(places, Some(&common::place_key(current.as_ref())), window, cx);

        // Terminal: "Automatic (<first installed>)", then each installed one.
        let automatic =
            snapshot.terminals.first().map_or("Automatic".to_string(), |first| format!("Automatic ({})", first.name));
        let items: Vec<Choice> = std::iter::once(Choice::new("", automatic))
            .chain(snapshot.terminals.iter().map(|terminal| Choice::new(terminal.id.clone(), terminal.name.clone())))
            .collect();
        let value = library
            .terminal
            .clone()
            .filter(|id| snapshot.terminals.iter().any(|terminal| &terminal.id == id))
            .unwrap_or_default();
        self.terminal.set(Groups::flat(items), Some(&value), window, cx);

        for hook in &mut self.hooks {
            let saved = library.hook(hook.event).unwrap_or_default().to_string();
            if saved != hook.saved {
                hook.saved = saved.clone();
                if hook.input.read(cx).value() != saved.as_str() {
                    hook.text = saved.clone();
                    hook.input.update(cx, |input, cx| input.set_value(saved, window, cx));
                }
            }
        }
    }

    fn save_hook(&mut self, index: usize, cx: &mut Context<Self>) {
        let hook = &self.hooks[index];
        if hook.text == hook.saved {
            return;
        }
        let (event, script) = (hook.event, hook.text.clone());
        widgets::run(&hook.task, cx, move |core| settings::set_hook(core, event, &script), |_, _| {});
    }

    /// Hooks save on blur; switching pages saves too, since a blur may not come (SUSPECT).
    fn save_hooks(&mut self, cx: &mut Context<Self>) {
        for index in 0..self.hooks.len() {
            self.save_hook(index, cx);
        }
    }

    fn choose_folder(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        let task = self.task.clone();
        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(folder) = paths.into_iter().next() else { return };
            cx.update(|cx| {
                widgets::run(
                    &task,
                    cx,
                    move |core| {
                        settings::set_games_folder(core, Some(folder.to_string_lossy().into_owned()))?;
                        scan::scan_games_folder(core, true).map(drop)
                    },
                    |_, _| {},
                )
            });
        })
        .detach();
    }

    /// A check takes minutes, so only its own button waits; the rest of Settings stays usable.
    fn check_updates(&mut self, cx: &mut Context<Self>) {
        self.checking = true;
        self.check_failed = None;
        let this = cx.entity().downgrade();
        let job = self
            .state
            .update(cx, |state, cx| state.command(cx, |core| aperto_core::meta::updates::check_updates(core)));
        cx.spawn(async move |_, cx| {
            let result = job.await;
            this.update(cx, |this, cx| {
                this.checking = false;
                if let Err(error) = result {
                    this.check_failed = Some(this.state.read(cx).snapshot.library.updates_checked_at.clone());
                    this.task.update(cx, |task, cx| {
                        task.error = widgets::shown_error(&error);
                        cx.notify();
                    });
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn library_page(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let busy = self.task.read(cx).busy;
        let snapshot = &self.state.read(cx).snapshot;
        let library = &snapshot.library;
        let mut sections = Vec::new();

        let folder = match &library.games_folder {
            Some(folder) => div()
                .id("games-folder")
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap_1()
                .rounded(px(10.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.input.opacity(0.3))
                .py(px(2.))
                .pr(px(2.))
                .pl_3()
                .child(div().flex_1().min_w_0().truncate().font_family("Menlo").text_xs().child(folder.clone()))
                .tooltip({
                    let folder = folder.clone();
                    move |window, cx| gpui_kit::component::tooltip::Tooltip::new(folder.clone()).build(window, cx)
                })
                .child(
                    Button::new("scan-now")
                        .ghost()
                        .small()
                        .icon(Hugeicon::Refresh)
                        .loading(snapshot.scanning)
                        .disabled(snapshot.scanning)
                        .tooltip("Scan now")
                        .accessibility_label("Scan now")
                        .on_click(cx.listener(|this, _, _, cx| {
                            widgets::run(
                                &this.task,
                                cx,
                                |core| scan::scan_games_folder(core, true).map(drop),
                                |_, _| {},
                            )
                        })),
                )
                .child(
                    Button::new("clear-games-folder")
                        .ghost()
                        .small()
                        .icon(Hugeicon::Cancel01)
                        .tooltip("Stop using this folder")
                        .accessibility_label("Stop using this folder")
                        .on_click(cx.listener(|this, _, _, cx| {
                            widgets::run(&this.task, cx, |core| settings::set_games_folder(core, None), |_, _| {})
                        })),
                )
                .into_any_element(),
            None => widgets::muted("None", cx).flex_1().into_any_element(),
        };
        let control = div().flex().items_center().gap_2().child(folder).child(
            Button::new("choose-games-folder")
                .outline()
                .icon(Hugeicon::FolderOpen)
                .label(if library.games_folder.is_some() { "Change" } else { "Choose" })
                .disabled(busy || snapshot.scanning)
                .on_click(cx.listener(|this, _, _, cx| this.choose_folder(cx))),
        );
        sections.push(common::section(
            "Games",
            vec![field(
                "Games folder",
                control,
                Some(hint(
                    "Aperto adds the NW.js, Ren'Py, RPG Maker XP–VX Ace, Windows, and Mac games in this folder when it opens and when you come back to it. Copies of a game you already have are skipped; other versions are added separately.",
                )),
                cx,
            )],
            cx,
        ));

        if !snapshot.removed_games.is_empty() {
            let mut removed: Vec<_> = snapshot.removed_games.iter().collect();
            removed.sort_by(|a, b| model::compare_text(&a.name, &b.name));
            let rows = removed.into_iter().enumerate().map(|(index, game)| {
                let thumbnail = game.artwork.as_deref().and_then(|address| {
                    let path = self.removed_images.get(address)?;
                    Some(img(crate::ui::common::thumbnail(path, address, 48)).size_full().into_any_element())
                });
                let (restore_id, forget_id) = (game.id.clone(), game.id.clone());
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .py(px(6.))
                    .pr_2()
                    .pl_4()
                    .child(
                        div()
                            .size_6()
                            .flex_shrink_0()
                            .rounded(px(4.))
                            .overflow_hidden()
                            .bg(theme.muted)
                            .children(thumbnail),
                    )
                    .child(
                        div().flex_1().min_w_0().child(div().truncate().child(game.name.clone())).child(
                            div()
                                .id(("removed-folder", index))
                                .truncate()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(game.folder.clone())
                                .tooltip({
                                    let folder = game.folder.clone();
                                    move |window, cx| {
                                        gpui_kit::component::tooltip::Tooltip::new(folder.clone()).build(window, cx)
                                    }
                                }),
                        ),
                    )
                    .child(Button::new(("restore", index)).outline().small().label("Restore").disabled(busy).on_click(
                        cx.listener(move |this, _, _, cx| {
                            let id = restore_id.clone();
                            widgets::run(
                                &this.task,
                                cx,
                                move |core| aperto_core::library::restore_game(core, &id),
                                |_, _| {},
                            )
                        }),
                    ))
                    .child(
                        Button::new(("forget", index))
                            .ghost()
                            .small()
                            .icon(Hugeicon::Cancel01)
                            .accessibility_label(format!("Forget {}", game.name))
                            .tooltip("Forget for good; the next scan adds the folder as a new game")
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let id = forget_id.clone();
                                widgets::run(
                                    &this.task,
                                    cx,
                                    move |core| aperto_core::library::forget_game(core, &id),
                                    |_, _| {},
                                )
                            })),
                    )
            });
            sections.push(common::section(
                "Removed games",
                vec![div().id("removed-games").max_h(px(288.)).overflow_y_scroll().children(rows).into_any_element()],
                cx,
            ));
        }

        if library.adult() {
            let checking = self.checking || snapshot.checking_updates.is_some();
            let linked = library.games.iter().filter(|game| game.update.is_some()).count();
            let outdated = library.games.iter().filter(|game| model::update_available(game)).count();
            // Core checks again once the stamp is `UPDATES_STALE_MS` old and stamps only a success,
            // so an old stamp may mean a background check failed, or only that none ran yet.
            let stale = library
                .updates_checked_at
                .as_deref()
                .and_then(model::parse_iso)
                .is_none_or(|at| model::now_ms() - at >= UPDATES_STALE_MS);
            let failed = self.check_failed.as_ref() == Some(&library.updates_checked_at);
            let status = if let Some((checked, total)) = snapshot.checking_updates {
                format!("Checking {} of {total}…", checked + 1)
            } else if linked == 0 {
                "No game has been found on F95zone yet.".into()
            } else if outdated > 0 {
                format!("{} available", count(outdated, "update", "updates"))
            } else if failed {
                // Owner decision: never claim "up to date" after a failed check.
                "Could not check F95zone. Try again later.".into()
            } else if stale {
                "No updates when last checked.".into()
            } else {
                "Everything is up to date.".into()
            };
            let checked = match library.updates_checked_at.as_deref().and_then(|at| widgets::ago(at, model::now_ms())) {
                Some(ago) => format!("Last checked {ago}."),
                None => "Not checked yet.".into(),
            };
            let control = div()
                .flex()
                .items_center()
                .gap_3()
                .child(
                    Button::new("check-updates")
                        .outline()
                        .icon(Hugeicon::Refresh)
                        .loading(checking)
                        .label("Check now")
                        .disabled(checking)
                        .on_click(cx.listener(|this, _, _, cx| this.check_updates(cx))),
                )
                .child(widgets::muted(status, cx));
            sections.push(common::section(
                "Updates",
                vec![field(
                    "F95zone",
                    control,
                    Some(hint(format!(
                        "Aperto compares the version in each game's folder name with its F95zone thread twice a day, while it runs. A game is linked to its thread when F95zone knows exactly one game by its name. {checked}"
                    ))),
                    cx,
                )],
                cx,
            ));
        }
        sections.into_iter().map(IntoElement::into_any_element).collect()
    }

    fn links_page(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let library = &self.state.read(cx).snapshot.library;
        let shown = model::shown_sites(library);
        let saved = library.link_sites.clone().unwrap_or_else(|| vec![Site::Steam]);
        let sites = model::available_sites(library).into_iter().map(|site| {
            let saved = saved.clone();
            labeled(
                Checkbox::new(("link-site", site as usize)).checked(shown.contains(&site)),
                common::site_logo(site.as_str(), true),
                site.label(),
            )
            .on_click(cx.listener(move |this, on: &bool, _, cx| {
                // The saved choice, so hidden adult sites keep theirs.
                let sites: Vec<Site> = if *on {
                    saved.iter().copied().chain([site]).collect()
                } else {
                    saved.iter().copied().filter(|item| *item != site).collect()
                };
                widgets::run(&this.task, cx, move |core| settings::set_link_sites(core, &sites), |_, _| {});
            }))
        });
        let adult = library.adult();
        let links = common::section(
            "Links",
            vec![
                field(
                    "Links",
                    div().min_h(px(32.)).flex().flex_wrap().items_center().gap_4().children(sites),
                    Some(hint(
                        "Shown on each game's page, where linking a game adds its tags and banner. Finding tags for every game searches only these sites. Untick all to hide links.",
                    )),
                    cx,
                ),
                field(
                    "Adult sexual content",
                    div().mt(px(6.)).flex().child(
                        common::switch(
                            "adult-content",
                            adult,
                            false,
                            cx.theme().popover,
                            {
                                let task = self.task.clone();
                                move |on, _, cx| {
                                    let on = *on;
                                    widgets::run(
                                        &task,
                                        cx,
                                        move |core| settings::set_adult_content(core, on),
                                        |_, _| {},
                                    )
                                }
                            },
                            cx,
                        )
                        .accessibility_label("Adult sexual content"),
                    ),
                    Some(hint("Shows F95zone and DLsite links, and checks F95zone for game updates.")),
                    cx,
                ),
            ],
            cx,
        );
        let tags = common::section("Tags", vec![self.tags.clone().into_any_element()], cx);
        vec![links.into_any_element(), tags.into_any_element()]
    }

    fn accounts_page(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let snapshot = &self.state.read(cx).snapshot;
        let shown = model::shown_sites(&snapshot.library);
        // DLsite and F95zone show with adult content on, and stay reachable while signed in, even
        // when hidden (Electron hid DLsite's sign-out, SUSPECT).
        let rows: Vec<_> = self
            .accounts
            .iter()
            .filter(|row| {
                let store = row.read(cx).store;
                let signed_in = !matches!(snapshot.account(store), AccountState::SignedOut | AccountState::Checking);
                let site = store.site().filter(|site| site.is_adult());
                site.is_none_or(|site| shown.contains(&site)) || signed_in
            })
            .cloned()
            .collect();
        rows.into_iter()
            .map(|row| {
                let store = row.read(cx).store;
                common::section(store.label(), vec![row.into_any_element()], cx).into_any_element()
            })
            .collect()
    }

    fn apps_page(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let snapshot = &self.state.read(cx).snapshot;
        let missing = snapshot.bottles.is_none() && snapshot.wrappers.is_empty();
        let windows_hint = if missing {
            let text = "Windows games run through CrossOver in /Applications or a Sikarugir wrapper in ~/Applications/Sikarugir. Install Sikarugir Creator with brew install --cask Sikarugir-App/sikarugir/sikarugir and make a wrapper with it; sikarugir.com is not the project's site.";
            let code = "brew install --cask Sikarugir-App/sikarugir/sikarugir";
            let start = text.find(code).unwrap_or_default();
            let style = HighlightStyle {
                background_color: Some(cx.theme().muted),
                color: Some(cx.theme().foreground),
                ..Default::default()
            };
            StyledText::new(text).with_highlights([(start..start + code.len(), style)]).into_any_element()
        } else {
            hint(
                "Run in this CrossOver bottle or Sikarugir wrapper unless a game picks another. Aperto runs the game's .exe directly, without installing anything in it.",
            )
        };
        let hidden = snapshot.library.hidden_agents.clone().unwrap_or_default();
        let agents = (!snapshot.agents.is_empty()).then(|| {
            div().min_h(px(32.)).flex().flex_wrap().items_center().gap_4().children(
                snapshot.agents.iter().enumerate().map(|(index, agent)| {
                    let (id, hidden) = (agent.id.clone(), hidden.clone());
                    labeled(
                        Checkbox::new(("agent", index)).checked(!hidden.contains(&agent.id)),
                        common::agent_logo(&agent.id, 16.),
                        agent.name.clone(),
                    )
                    .on_click(cx.listener(move |this, on: &bool, _, cx| {
                        let agents: Vec<String> = if *on {
                            hidden.iter().filter(|item| **item != id).cloned().collect()
                        } else {
                            hidden.iter().cloned().chain([id.clone()]).collect()
                        };
                        widgets::run(&this.task, cx, move |core| settings::set_hidden_agents(core, &agents), |_, _| {});
                    }))
                }),
            )
        });
        let agents_hint = if snapshot.agents.is_empty() {
            "None found. Install Claude Code, Codex, OpenCode, or another supported agent to open it in a game's folder."
        } else {
            "Offered beside the terminal button on game pages and on failed launches. Untick one to hide it."
        };
        let section = common::section(
            "Apps",
            vec![
                field(
                    "Windows games",
                    picker(&self.place, cx).id("windows-place").disabled(missing),
                    Some(windows_hint),
                    cx,
                ),
                field("Coding agents", div().children(agents), Some(hint(agents_hint)), cx),
                field(
                    "Terminal",
                    picker(&self.terminal, cx).id("terminal"),
                    Some(hint(
                        "Opens a game's folder from its page. Automatic prefers Ghostty, iTerm, or Warp over Terminal.",
                    )),
                    cx,
                ),
            ],
            cx,
        );
        vec![section.into_any_element()]
    }

    fn hooks_page(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let alert = widgets::alert(
            "hooks-warning",
            Some(Hugeicon::Alert02),
            Some("For power users"),
            "These are shell commands run in your login shell with your full permissions, outside Aperto’s sandbox, like a game’s autoexec but for Aperto: turn on a focus mode, quit apps that get in the way, or anything else. Aperto does not check what they do. Their output is not shown; a failed start hook is noted in the game’s launch history.",
            false,
            cx,
        );
        let fields: Vec<AnyElement> = self
            .hooks
            .iter()
            .map(|hook| {
                let copy = match hook.event {
                    HookEvent::AppStart => "Runs in the background once Aperto has read the library.",
                    HookEvent::AppQuit => "Runs in the background as Aperto quits, and keeps running after it has.",
                    HookEvent::GameStart => {
                        "Runs before every game launches, which waits up to 30 seconds for it. Runs in the game's folder, with APERTO_GAME_ID, APERTO_GAME_NAME, APERTO_GAME_FOLDER, and APERTO_GAME_KIND set."
                    }
                    HookEvent::GameEnd => {
                        "Runs in the background after every game closes, also when it fails to start. Gets the same variables."
                    }
                };
                let error = hook.task.read(cx).error.clone();
                field(
                    hook.event.label(),
                    div().text_xs().font_family("Menlo").child(Textarea::new(&hook.input).min_h(px(80.))),
                    Some(hint(error.unwrap_or_else(|| copy.to_string()))),
                    cx,
                )
            })
            .collect();
        let mut fields = fields.into_iter();
        let aperto: Vec<_> = fields.by_ref().take(2).collect();
        let games: Vec<_> = fields.collect();
        vec![
            alert,
            common::section("Aperto", aperto, cx).into_any_element(),
            common::section("Games", games, cx).into_any_element(),
        ]
    }
}

/// A full-width select whose first choice ("Nowhere chosen", "Automatic") is muted like a
/// placeholder, as Electron shows its null value. Padded as Electron's trigger (`pl-2.5 pr-2`).
fn picker(picker: &Picker, cx: &App) -> Select<Groups> {
    let empty = picker.select.read(cx).selected_value().is_none_or(String::is_empty);
    Select::new(&picker.select)
        .w_full()
        .pl(px(10.))
        .pr_2()
        .when(empty, |select| select.text_color(cx.theme().muted_foreground))
}

/// A checkbox labeled with a logo and a name, all of it clickable, as Electron's label rows are.
/// The label is 20px high so the box lines up with the name.
fn labeled(checkbox: Checkbox, logo: impl IntoElement, name: impl Into<SharedString>) -> Checkbox {
    let name = name.into();
    checkbox.accessibility_label(name.clone()).child(div().h_5().flex().items_center().gap_2().child(logo).child(name))
}

impl Drop for Settings {
    /// Closing Settings may skip the blur that saves a hook (Electron SUSPECT): save it here.
    fn drop(&mut self) {
        let Some(core) = self.core.clone() else { return };
        let unsaved: Vec<(HookEvent, String)> = self
            .hooks
            .iter()
            .filter(|hook| hook.text != hook.saved)
            .map(|hook| (hook.event, hook.text.clone()))
            .collect();
        if !unsaved.is_empty() {
            std::thread::spawn(move || {
                for (event, script) in unsaved {
                    if let Err(error) = settings::set_hook(&core, event, &script) {
                        log::warn!("Could not save the {} hook: {error:#}", event.as_str());
                    }
                }
            });
        }
    }
}

impl Render for Settings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let nav = Page::ALL
            .into_iter()
            .map(|page| {
                widgets::nav_item(
                    ("settings-page", page as usize),
                    widgets::nav_icon(page.icon(), cx),
                    page.title(),
                    None,
                    page == self.page,
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.set_page(page, cx)))
                .into_any_element()
            })
            .collect();
        let body = match self.page {
            Page::Library => self.library_page(cx),
            Page::Links => self.links_page(cx),
            Page::Accounts => self.accounts_page(cx),
            Page::Apps => self.apps_page(cx),
            Page::Runtimes => self.runtimes_page(cx),
            Page::Hooks => self.hooks_page(cx),
        };
        let error = self.task.read(cx).error.clone();
        let pane = div()
            .id("settings-pane")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .p_6()
            .flex()
            .flex_col()
            .gap_6()
            .child(div().type_lg().font_weight(FontWeight::SEMIBOLD).child(self.page.title()))
            .children(widgets::error_alert("settings-error", &error, cx))
            .children(body);
        // Electron's dialog close button (`icon-sm` ghost at top-2 right-2); the kit's is smaller.
        let close = Button::new("close-settings")
            .ghost()
            .small()
            .icon(Hugeicon::Cancel01)
            .accessibility_label("Close")
            .absolute()
            .top_2()
            .right_2()
            .on_click(|_, window, cx| window.close_dialog(cx));
        widgets::nav_shell("Settings", nav, pane.into_any_element(), cx)
            .id("settings")
            .track_focus(&self.focus)
            .child(close)
    }
}
