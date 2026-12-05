//! The game page: header, action bar, Overview and Mods tabs when the game has mods, alerts,
//! settings, plugins and BepInEx mods, links, activity (spec:
//! ui-main.md §4), the empty and loading states, and the page of an archived entry.
//! Owner: ui-main.
//!
//! One page entity follows the shown game; its per-game state resets when the game changes
//! (Electron keys the page by game id). Settings other than the name save on every change,
//! one after another (the library takes one change per game at a time); each control shows
//! its new value meanwhile, and a failed save puts the saved value back.

mod archive;
mod body;
mod dialogs;
mod header;
mod mods;

use super::common::{self, Picker};
use super::sidebar::{self, Sidebar};
use super::tag_editor::{TagEditor, TagsChanged};
use crate::state::AppState;
use crate::theme::Type as _;
use crate::ui::common::Button;
use crate::ui::common::Hugeicon;
use aperto_core::meta::plugins::PluginList;
use aperto_core::model::{self, Engine, Game, Kind, Place, PlaceApp, Slot};
use aperto_core::windows::rating::CrossoverRating;
use aperto_core::{Aperto, Snapshot};
use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::{ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::component::select::SelectEvent;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::{prelude::*, *};
use std::cell::Cell;
use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

/// What the sidebar's menu or the Delete button asks the page to confirm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeleteMode {
    Remove,
    Trash,
}

/// Whether Play can start the game, so the list and the page agree.
pub fn playable(game: &Game, snapshot: &Snapshot) -> bool {
    if snapshot.is_missing(&game.id) {
        return false;
    }
    match game.kind() {
        Kind::Mac | Kind::Renpy | Kind::Rgss => true,
        Kind::Nwjs => game.runtime.is_some(),
        Kind::Windows => model::runs_in(Some(game), &snapshot.library)
            .is_some_and(|place| place.app == PlaceApp::Sikarugir || snapshot.bottles.is_some()),
    }
}

/// Electron's `destructive` button: `destructive/20` fill, `destructive/30` on hover, red text.
/// The kit's `.danger()` also draws its border in the 20% fill, doubling the tint on the edge where
/// Electron's border is clear. The resting fill is a style: the custom variant's base color would
/// also draw the border, and a disabled [`Button`] otherwise draws the variant's resting colors.
fn destructive(button: Button, cx: &App) -> Button {
    let red = crate::theme::tokens::destructive();
    let colors = ButtonCustomVariant::new(cx).foreground(red).hover(red.opacity(0.3)).active(red.opacity(0.3));
    button.custom(colors).bg(red.opacity(0.2)).text_color(red)
}

type Work = Box<dyn FnOnce(&Arc<Aperto>) -> aperto_core::Result<()> + Send>;

/// Values a control shows while its save runs.
#[derive(Default)]
struct Pending {
    runtime: Option<Option<String>>,
    place: Option<Option<Place>>,
    high_resolution: Option<bool>,
    sandbox: Option<bool>,
    pixel_fix: Option<bool>,
}

/// The plugin list of an NW.js game (RPG Maker MV/MZ).
enum Plugins {
    Loading,
    /// Not an RPG Maker export: the section is hidden.
    Absent,
    Loaded(PluginList),
    Failed(String),
}

/// Icon images derived once per artwork address (header glow and tile).
struct Artwork {
    address: String,
    file: PathBuf,
    glow: Arc<Image>,
    tile: Arc<Image>,
}

pub struct GamePage {
    pub state: Entity<AppState>,
    /// The sidebar beside it, whose task the empty state's button runs.
    pub sidebar: Option<WeakEntity<Sidebar>>,
    /// The game this page's state belongs to.
    game_id: Option<String>,
    /// The game of each page task and save in flight. Electron keys the page by game, so only
    /// the shown game's tasks make it busy, and only they report errors or follow up.
    tasks: Vec<Option<String>>,
    error: Option<String>,
    queue: VecDeque<(Option<String>, Work)>,
    saving: bool,
    pending: Pending,
    name: Entity<InputState>,
    saved_name: String,
    flags: Entity<TextareaState>,
    saved_flags: String,
    /// The flags field's height once its grip was dragged.
    flags_height: Option<Pixels>,
    tags: Entity<TagEditor>,
    saved_tags: Vec<String>,
    runtime: Picker,
    place: Picker,
    /// Unity "Display" and "Graphics API".
    options: [Picker; 2],
    /// Shown after choosing an older runtime, which backs up the game's browser data first.
    downgraded: bool,
    engine: Option<Engine>,
    rating: Option<CrossoverRating>,
    plugins: Plugins,
    /// BepInEx and its mods; `None` without BepInEx in a game that is not a Unity game.
    mods: Option<aperto_core::meta::bepinex::State>,
    /// Overview or Mods, when the game has mods.
    section: mods::Section,
    /// Filters the plugin or mod list.
    plugin_search: Entity<InputState>,
    was_running: bool,
    /// The folder plugins and mods were read from, and whether it was missing then; relinking,
    /// updating or reconnecting a drive changes it.
    files: (String, bool),
    artwork: Option<Artwork>,
    tag_line_width: Rc<Cell<Pixels>>,
    /// The header's title row, which decides whether the tracked title fits on one line.
    title_width: Rc<Cell<Pixels>>,
    expanded: HashSet<String>,
    delete_menu: bool,
    artwork_url: Entity<InputState>,
    artwork_slot: Slot,
    confirm: DeleteMode,
    trash_folder: Option<PathBuf>,
    delete_data: bool,
    /// A removal asked for from the sidebar before its game was shown here.
    pending_delete: Option<(String, DeleteMode)>,
    archive: archive::ArchiveJob,
    archive_size: archive::ArchiveSize,
    /// Games whose itch.io update is downloading (their Update buttons are off).
    updating: HashSet<String>,
    _subscriptions: Vec<Subscription>,
}

impl GamePage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = AppState::global(cx);
        let name = cx.new(|cx| InputState::new(window, cx));
        let flags = cx.new(|cx| TextareaState::new(window, cx).rows(3));
        let tags = cx.new(|cx| TagEditor::new(Vec::new(), "Add a tag", window, cx));
        let plugin_search = cx.new(|cx| InputState::new(window, cx).placeholder("Search plugins"));
        let artwork_url = cx.new(|cx| InputState::new(window, cx).placeholder("https://example.com/image.png"));
        let runtime = Picker::new(window, cx);
        let place = Picker::new(window, cx);
        let options = [Picker::new(window, cx), Picker::new(window, cx)];
        let mut subscriptions = vec![
            cx.observe_in(&state, window, |this, _, window, cx| this.sync(window, cx)),
            cx.subscribe_in(&name, window, |this, input, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.save_name(window, cx),
                InputEvent::Change => {
                    // `maxLength={160}`.
                    let text = input.read(cx).value();
                    if text.chars().count() > 160 {
                        let cut: String = text.chars().take(160).collect();
                        input.update(cx, |input, cx| input.set_value(cut, window, cx));
                    }
                    cx.notify();
                }
                _ => {}
            }),
            cx.subscribe_in(&flags, window, |this, input, event: &InputEvent, window, cx| match event {
                InputEvent::Blur => {
                    let text = input.read(cx).value().to_string();
                    this.save_flags(text, window, cx);
                }
                // The Unity selects and the "custom value" hint read the text.
                InputEvent::Change => {
                    this.sync_options(window, cx);
                    cx.notify();
                }
                _ => {}
            }),
            cx.subscribe_in(&tags, window, |this, _, TagsChanged(tags): &TagsChanged, window, cx| {
                let Some(id) = this.game_id.clone() else { return };
                let tags = tags.clone();
                this.save(window, cx, move |core| aperto_core::library::set_tags(core, &id, &tags));
            }),
            cx.subscribe(&plugin_search, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe_in(&artwork_url, window, |this, _, event: &InputEvent, window, cx| {
                // The Electron dialog is a form: Return downloads.
                if let InputEvent::PressEnter { .. } = event
                    && !this.busy()
                {
                    this.download_artwork(this.artwork_slot, window, cx);
                }
                cx.notify();
            }),
            cx.subscribe_in(
                &runtime.select,
                window,
                |this, _, SelectEvent::Confirm(value): &SelectEvent<_>, window, cx| {
                    if let Some(version) = value.clone() {
                        this.change_runtime(version, window, cx);
                    }
                },
            ),
            cx.subscribe_in(
                &place.select,
                window,
                |this, _, SelectEvent::Confirm(value): &SelectEvent<_>, window, cx| {
                    let place = value.as_deref().and_then(common::place_from_key);
                    this.change_place(place, window, cx);
                },
            ),
        ];
        for (index, picker) in options.iter().enumerate() {
            subscriptions.push(cx.subscribe_in(
                &picker.select,
                window,
                move |this, _, SelectEvent::Confirm(value): &SelectEvent<_>, window, cx| {
                    if let Some(choice) = value.as_deref().and_then(|value| value.parse().ok()) {
                        this.choose_option(index, choice, window, cx);
                    }
                },
            ));
        }
        let mut page = Self {
            state,
            sidebar: None,
            game_id: None,
            tasks: Vec::new(),
            error: None,
            queue: VecDeque::new(),
            saving: false,
            pending: Pending::default(),
            name,
            saved_name: String::new(),
            flags,
            saved_flags: String::new(),
            flags_height: None,
            tags,
            saved_tags: Vec::new(),
            runtime,
            place,
            options,
            downgraded: false,
            engine: None,
            rating: None,
            plugins: Plugins::Loading,
            mods: None,
            section: mods::Section::default(),
            plugin_search,
            was_running: false,
            files: Default::default(),
            artwork: None,
            tag_line_width: Rc::new(Cell::new(px(0.))),
            title_width: Rc::new(Cell::new(px(0.))),
            expanded: HashSet::new(),
            delete_menu: false,
            artwork_url,
            artwork_slot: Slot::Icon,
            confirm: DeleteMode::Remove,
            trash_folder: None,
            delete_data: false,
            pending_delete: None,
            archive: archive::ArchiveJob::default(),
            archive_size: archive::ArchiveSize::default(),
            updating: HashSet::new(),
            _subscriptions: subscriptions,
        };
        page.sync(window, cx);
        page
    }

    /// The game shown, unless an archived entry is selected.
    fn game<'a>(&self, cx: &'a App) -> Option<&'a Game> {
        let state = self.state.read(cx);
        if sidebar::selected_archive(state).is_some() {
            return None;
        }
        state.shown_game()
    }

    fn data_dir(&self, cx: &App) -> Option<PathBuf> {
        self.state.read(cx).core.as_ref().map(|core| core.data_dir.clone())
    }

    /// Follows the snapshot: loads another game, or brings controls in step with saved values.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(game) = self.game(cx).cloned() else {
            self.save_typed_flags(window, cx);
            self.game_id = None;
            cx.notify();
            return;
        };
        if self.game_id.as_deref() != Some(game.id.as_str()) {
            self.load(&game, window, cx);
        }
        let snapshot = &self.state.read(cx).snapshot;
        let running = snapshot.is_running(&game.id);
        let runtimes = runtime_choices(snapshot);
        let place_groups =
            common::place_choices(snapshot.bottles.as_deref(), &snapshot.wrappers, default_place(snapshot));
        let data_dir = self.data_dir(cx);

        // Text fields follow outside changes unless they hold an edit of their own.
        if self.saved_name != game.name {
            if self.name.read(cx).value() == self.saved_name {
                let name = game.name.clone();
                self.name.update(cx, |input, cx| input.set_value(name, window, cx));
            }
            self.saved_name = game.name.clone();
        }
        let flags = game.flags.join("\n");
        if self.saved_flags != flags {
            if self.flags.read(cx).value() == self.saved_flags {
                let text = flags.clone();
                self.flags.update(cx, |input, cx| input.set_value(text, window, cx));
            }
            self.saved_flags = flags;
        }
        // Tags also change outside the field: renamed or deleted in Settings, or added from a link.
        if self.saved_tags != game.tags {
            self.saved_tags = game.tags.clone();
            let tags = game.tags.clone();
            self.tags.update(cx, |editor, cx| editor.set_tags(tags, cx));
        }

        // A save that landed shows the saved value from now on.
        let pending = &mut self.pending;
        if pending.runtime.as_ref() == Some(&game.runtime) {
            pending.runtime = None;
        }
        let own_place = model::runs_in(Some(&game), &model::Library::default());
        if pending.place.as_ref() == Some(&own_place) {
            pending.place = None;
        }
        if pending.high_resolution == Some(game.high_resolution == Some(true)) {
            pending.high_resolution = None;
        }
        if pending.sandbox == Some(game.sandbox_on()) {
            pending.sandbox = None;
        }
        if pending.pixel_fix == Some(game.pixel_fix_on()) {
            pending.pixel_fix = None;
        }
        let runtime = self.pending.runtime.clone().unwrap_or(game.runtime.clone());
        self.runtime.set(runtimes, runtime.as_deref(), window, cx);
        // No place of its own shows the default's label as the placeholder, muted as in Electron.
        let place = self.pending.place.clone().unwrap_or(own_place);
        let place = place.map(|place| common::place_key(Some(&place)));
        self.place.set(place_groups, place.as_deref(), window, cx);
        self.sync_options(window, cx);

        // Images: the glow and tile copies are made once per artwork address.
        let address = game.artwork.clone().unwrap_or_default();
        if self.artwork.as_ref().map(|artwork| artwork.address.as_str()) != Some(address.as_str()) {
            self.artwork = common::image_file(&game, Slot::Icon, data_dir.as_deref()).map(|file| Artwork {
                glow: common::blurred(&file, &address, 4.),
                tile: common::blurred(&file, &address, 14.),
                file,
                address,
            });
        }

        // Launching can add the getPixel fix, and a game can change its mods, so both are read
        // again when it closes, moves or comes back.
        let files = (game.root.clone(), self.state.read(cx).snapshot.is_missing(&game.id));
        if self.was_running && !running || self.files != files {
            self.files = files;
            self.load_plugins(&game, cx);
            self.load_mods(&game, cx);
        }
        self.was_running = running;
        cx.notify();
    }

    /// The Unity Display and Graphics selects follow the flags text, as typed.
    fn sync_options(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.flags.read(cx).value().to_string();
        for (index, option) in [&model::UNITY_DISPLAY, &model::UNITY_GRAPHICS].into_iter().enumerate() {
            let chosen = model::chosen_option(option, &text);
            let mut choices: Vec<common::Choice> = option
                .choices
                .iter()
                .enumerate()
                .map(|(index, choice)| common::Choice::new(index.to_string(), choice.label))
                .collect();
            if chosen.is_none() {
                choices.push(common::Choice { disabled: true, ..common::Choice::new("custom", "Custom") });
            }
            let value = chosen.map_or("custom".to_string(), |index| index.to_string());
            self.options[index].set(common::Groups::flat(choices), Some(&value), window, cx);
        }
    }

    /// Before the page leaves a game: GPUI sends the flags field's Blur on the next frame,
    /// after the switch, so an unsaved edit is saved here, to the game it was typed for.
    fn save_typed_flags(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.game_id.clone().filter(|id| self.state.read(cx).snapshot.game(id).is_some()) else {
            return;
        };
        let text = self.flags.read(cx).value().to_string();
        if text != self.saved_flags {
            let changes = aperto_core::library::GameChanges { flags: Some(text), ..Default::default() };
            self.save(window, cx, move |core| aperto_core::library::update_game(core, &id, changes));
        }
    }

    /// A new game: everything per game starts over.
    fn load(&mut self, game: &Game, window: &mut Window, cx: &mut Context<Self>) {
        self.save_typed_flags(window, cx);
        if let Some(old) = self.game_id.as_deref().and_then(|id| self.state.read(cx).snapshot.game(id)).cloned() {
            // GPUI keeps a decoded image until it is removed; the banner is up to 2400 px wide
            // and the icon 900 px (lists show small thumbnails instead).
            for slot in [Slot::Banner, Slot::Icon] {
                if let Some(file) = common::image_file(&old, slot, self.data_dir(cx).as_deref()) {
                    cx.remove_asset::<ImgResourceLoader>(&Resource::Path(file.into()));
                }
            }
        }
        self.game_id = Some(game.id.clone());
        self.error = None;
        self.pending = Pending::default();
        self.downgraded = false;
        self.engine = None;
        self.rating = None;
        self.expanded.clear();
        self.flags_height = None;
        self.delete_menu = false;
        self.artwork = None;
        self.saved_name = game.name.clone();
        self.saved_flags = game.flags.join("\n");
        self.saved_tags = game.tags.clone();
        self.was_running = self.state.read(cx).snapshot.is_running(&game.id);
        self.files = (game.root.clone(), self.state.read(cx).snapshot.is_missing(&game.id));
        let (name, flags, tags) = (game.name.clone(), self.saved_flags.clone(), game.tags.clone());
        self.name.update(cx, |input, cx| input.set_value(name, window, cx));
        self.flags.update(cx, |input, cx| {
            input.set_value(flags, window, cx);
            let placeholder =
                if game.kind() == Kind::Nwjs { "--force-device-scale-factor=1" } else { "-screen-width\n1920" };
            input.set_placeholder(placeholder, window, cx);
        });
        self.tags.update(cx, |editor, cx| editor.set_tags(tags, cx));
        self.plugin_search.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.set_placeholder(if game.kind() == Kind::Nwjs { "Search plugins" } else { "Search mods" }, window, cx);
        });
        self.plugins = Plugins::Loading;
        self.mods = None;
        // A game whose files are gone has no plugins, mods or engine to read.
        if self.state.read(cx).snapshot.is_missing(&game.id) {
            self.plugins = Plugins::Absent;
        } else if game.kind() == Kind::Nwjs {
            self.load_plugins(game, cx);
        } else {
            self.load_mods(game, cx);
            // Unknown engines just get no controls; the flags text still works.
            let id = game.id.clone();
            let task = self.state.update(cx, |state, cx| {
                state.command(cx, move |core| core.game(&id).map(|game| aperto_core::windows::engine(&game)))
            });
            self.follow(task, cx, |this, engine| this.engine = engine.ok().flatten());
        }
        // Games that run through CrossOver show how well CodeWeavers rates them.
        let ratings = cx.try_global::<crate::theme::Look>().copied().unwrap_or_default().ratings;
        if ratings && (game.steam.is_some() || game.kind() == Kind::Windows) {
            let task = super::settings::widgets::rating(game.name.clone(), cx);
            self.follow(task, cx, |this, rating| this.rating = rating);
        }
        if let Some((id, mode)) = self.pending_delete.take()
            && id == game.id
        {
            self.start_delete(mode, window, cx);
        }
    }

    fn load_plugins(&mut self, game: &Game, cx: &mut Context<Self>) {
        if game.kind() != Kind::Nwjs {
            return;
        }
        let id = game.id.clone();
        let task = self
            .state
            .update(cx, |state, cx| state.command(cx, move |core| aperto_core::meta::plugins::plugins(core, &id)));
        let id = game.id.clone();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                if this.game_id.as_deref() == Some(id.as_str()) {
                    this.plugins = match result {
                        Ok(Some(list)) => Plugins::Loaded(list),
                        Ok(None) => Plugins::Absent,
                        Err(error) => Plugins::Failed(error.to_string()),
                    };
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Hands a quiet lookup's result (engine, rating) to `done` while its game is still shown.
    fn follow<T: 'static>(&self, task: Task<T>, cx: &mut Context<Self>, done: impl FnOnce(&mut Self, T) + 'static) {
        let id = self.game_id.clone();
        cx.spawn(async move |this, cx| {
            let value = task.await;
            this.update(cx, |this, cx| {
                if this.game_id == id {
                    done(this, value);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Runs a page task (busy, one error string cleared when the next starts); `done` gets the
    /// value with the window.
    fn run<T: Send + 'static>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Arc<Aperto>) -> aperto_core::Result<T> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let id = self.game_id.clone();
        let task = self.state.update(cx, |state, cx| state.command(cx, work));
        self.tasks.push(id.clone());
        self.error = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                if !this.finish(&id) {
                    return;
                }
                match result {
                    Ok(value) => done(this, value, window, cx),
                    Err(error) if !aperto_core::error::is_cancelled(&error) => this.error = Some(error.to_string()),
                    Err(_) => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn act(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Arc<Aperto>) -> aperto_core::Result<()> + Send + 'static,
    ) {
        self.run(window, cx, work, |_, (), _, _| {});
    }

    /// Queues a settings save after the page's earlier ones.
    fn save(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Arc<Aperto>) -> aperto_core::Result<()> + Send + 'static,
    ) {
        self.queue.push_back((self.game_id.clone(), Box::new(work)));
        self.next_save(window, cx);
    }

    /// Whether a task of the shown game is in flight.
    fn busy(&self) -> bool {
        self.tasks.contains(&self.game_id)
    }

    /// Ends a task of game `id`; true when that game is still shown.
    fn finish(&mut self, id: &Option<String>) -> bool {
        if let Some(index) = self.tasks.iter().position(|task| task == id) {
            self.tasks.swap_remove(index);
        }
        self.game_id == *id
    }

    fn next_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let Some((id, work)) = self.queue.pop_front() else { return };
        let task = self.state.update(cx, |state, cx| state.command(cx, work));
        self.saving = true;
        self.tasks.push(id.clone());
        if self.game_id == id {
            self.error = None;
        }
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.saving = false;
                if this.finish(&id)
                    && let Err(error) = result
                {
                    if !aperto_core::error::is_cancelled(&error) {
                        this.error = Some(error.to_string());
                    }
                    // The controls show the saved values again.
                    this.pending = Pending::default();
                    this.sync(window, cx);
                }
                this.next_save(window, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn update_game(&mut self, changes: aperto_core::library::GameChanges, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.game_id.clone() else { return };
        self.save(window, cx, move |core| aperto_core::library::update_game(core, &id, changes));
    }

    fn save_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_string();
        if name.is_empty() || name == self.saved_name {
            return;
        }
        self.name.update(cx, |input, cx| input.set_value(name.clone(), window, cx));
        self.update_game(aperto_core::library::GameChanges { name: Some(name), ..Default::default() }, window, cx);
    }

    fn revert_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.saved_name.clone();
        self.name.update(cx, |input, cx| input.set_value(name, window, cx));
    }

    fn save_flags(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if text != self.flags.read(cx).value() {
            let shown = text.clone();
            self.flags.update(cx, |input, cx| input.set_value(shown, window, cx));
        }
        if text != self.saved_flags {
            self.update_game(aperto_core::library::GameChanges { flags: Some(text), ..Default::default() }, window, cx);
        }
        cx.notify();
    }

    fn choose_option(&mut self, index: usize, choice: usize, window: &mut Window, cx: &mut Context<Self>) {
        let option = [&model::UNITY_DISPLAY, &model::UNITY_GRAPHICS][index];
        let text = model::choose_option(option, &self.flags.read(cx).value(), choice);
        self.save_flags(text, window, cx);
    }

    fn set_software_rendering(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let text = model::choose_option(&model::NWJS_SOFTWARE, &self.flags.read(cx).value(), usize::from(on));
        self.save_flags(text, window, cx);
    }

    fn change_runtime(&mut self, version: String, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.game(cx).and_then(|game| game.runtime.clone());
        self.downgraded = current.is_some_and(|current| model::compare_versions(&version, &current).is_lt());
        self.pending.runtime = Some(Some(version.clone()));
        self.update_game(
            aperto_core::library::GameChanges { runtime: Some(Some(version)), ..Default::default() },
            window,
            cx,
        );
    }

    fn change_place(&mut self, place: Option<Place>, window: &mut Window, cx: &mut Context<Self>) {
        let name = |app| place.as_ref().filter(|place| place.app == app).map(|place| place.name.clone());
        let changes = aperto_core::library::GameChanges {
            bottle: Some(name(PlaceApp::Crossover)),
            wrapper: Some(name(PlaceApp::Sikarugir)),
            ..Default::default()
        };
        self.pending.place = Some(place);
        self.update_game(changes, window, cx);
    }

    fn change_switch(&mut self, field: Toggle, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut changes = aperto_core::library::GameChanges::default();
        match field {
            Toggle::HighResolution => {
                self.pending.high_resolution = Some(on);
                changes.high_resolution = Some(on);
            }
            Toggle::Sandbox => {
                self.pending.sandbox = Some(on);
                changes.sandbox = Some(on);
            }
        }
        self.update_game(changes, window, cx);
    }

    /// The sidebar's "Remove from Library…" / "Delete from Disk…".
    pub fn request_delete(&mut self, id: String, mode: DeleteMode, window: &mut Window, cx: &mut Context<Self>) {
        if self.game_id.as_deref() == Some(id.as_str()) {
            self.start_delete(mode, window, cx);
        } else {
            self.pending_delete = Some((id, mode));
        }
    }

    /// Remove asks at once; deleting from disk first asks core which folder would go to the
    /// Trash (Steam installs are uninstalled through Steam instead).
    fn start_delete(&mut self, mode: DeleteMode, window: &mut Window, cx: &mut Context<Self>) {
        let Some(game) = self.game(cx) else { return };
        let steam = model::steam_app(game).is_some();
        let id = game.id.clone();
        self.delete_menu = false;
        if mode == DeleteMode::Remove || steam {
            self.trash_folder = None;
            self.open_confirm(mode, window, cx);
            return;
        }
        self.run(
            window,
            cx,
            move |core| aperto_core::library::folder_to_trash(core, &id),
            |this, folder, window, cx| {
                this.trash_folder = Some(folder);
                this.open_confirm(DeleteMode::Trash, window, cx);
            },
        );
    }

    fn toggle_play(&mut self, via: aperto_core::launch::Via, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.game_id.clone() else { return };
        if self.state.read(cx).snapshot.is_active(&id) {
            self.act(window, cx, move |core| aperto_core::launch::stop(core, &id));
        } else {
            self.act(window, cx, move |core| aperto_core::launch::launch(core, &id, via));
        }
    }

    /// Settings > Runtimes (install a runtime, pick a bottle or wrapper).
    fn open_runtimes(cx: &mut App) {
        crate::window::open_settings(Some(crate::ui::settings::Page::Runtimes), cx);
    }

    /// Clicking a tag: clear the search and show exactly the games with that tag.
    fn show_tag(&mut self, tag: String, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            state.search.clear();
            state.filters = model::Filters { tags: vec![tag], ..Default::default() };
            cx.notify();
        });
    }

    fn render_empty(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let state = self.state.read(cx);
        let folder = state.snapshot.library.games_folder.clone();
        let scanning = state.snapshot.scanning;
        let sidebar = self.sidebar.clone().and_then(|sidebar| sidebar.upgrade());
        let sidebar_busy = sidebar.as_ref().is_some_and(|sidebar| sidebar.read(cx).busy);
        let (title, body, label): (&str, String, &str) = match &folder {
            Some(folder) => ("No games found yet", format!("Aperto looks for NW.js, Mac, and Windows games in {folder}."), "Scan again"),
            None => (
                "Choose your games folder",
                "Aperto finds the NW.js, Mac, and Windows games inside it and keeps the list up to date. Your files stay where they are.".into(),
                "Choose folder",
            ),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_4()
            .text_center()
            .child(common::aperto_mark(56.).text_color(theme.muted_foreground))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .child(div().type_lg().font_weight(FontWeight::MEDIUM).child(title))
                    .child(div().max_w(px(384.)).type_sm().text_color(theme.muted_foreground).child(body)),
            )
            .child(
                Button::new("empty-action")
                    .primary()
                    .large()
                    .map(
                        |button| {
                            if scanning { button.child(Spinner::new()) } else { button.icon(Hugeicon::FolderOpen) }
                        },
                    )
                    .label(label)
                    .disabled(sidebar_busy || scanning)
                    .on_click(move |_, _, cx| {
                        if let Some(sidebar) = &sidebar {
                            let has_folder = folder.is_some();
                            sidebar.update(cx, |sidebar, cx| {
                                if has_folder { sidebar.scan(cx) } else { sidebar.choose_games_folder(cx) }
                            });
                        }
                    }),
            )
            .into_any_element()
    }
}

#[derive(Clone, Copy)]
enum Toggle {
    HighResolution,
    Sandbox,
}

/// The "Runs in" choice that picks no place of the game's own.
fn default_place(snapshot: &Snapshot) -> String {
    model::runs_in(None, &snapshot.library).map_or("Default".to_string(), |place| format!("Default ({})", place.name))
}

/// Installed runtimes, newest first ("None" is only shown, never offered).
fn runtime_choices(snapshot: &Snapshot) -> common::Groups {
    let mut versions: Vec<&str> = snapshot.library.runtimes.iter().map(|runtime| runtime.version.as_str()).collect();
    versions.sort_by(|a, b| model::compare_versions(b, a));
    common::Groups::flat(
        versions.into_iter().map(|version| common::Choice::new(version, format!("NW.js {version}"))).collect(),
    )
}

impl Render for GamePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let state = self.state.read(cx);
        let content = if state.load_error.is_some() {
            div().into_any_element()
        } else if !state.loaded {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(Spinner::new().with_size(px(24.)).color(theme.muted_foreground))
                .into_any_element()
        } else if let Some(entry) = sidebar::selected_archive(state)
            // With only archived entries listed, the first one shows, as the first game would.
            .or_else(|| state.snapshot.library.games.is_empty().then(|| state.snapshot.archives.first()).flatten())
            .cloned()
        {
            self.render_archive(&entry, window, cx)
        } else if state.snapshot.library.games.is_empty() {
            self.render_empty(cx)
        } else if let Some(game) = self.game(cx).cloned().filter(|game| self.game_id.as_ref() == Some(&game.id)) {
            div()
                .flex()
                .flex_col()
                .child(self.render_header(&game, window, cx))
                .child(self.render_actions(&game, window, cx))
                .child(self.render_body(&game, window, cx))
                .into_any_element()
        } else {
            div().into_any_element()
        };
        div().id("game-page").size_full().child(content)
    }
}
