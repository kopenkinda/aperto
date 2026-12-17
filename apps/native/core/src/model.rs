//! library.json, wire-compatible with the earlier Electron app, and the pure
//! functions over it that the UI and every core module share.
//!
//! Compatibility rules:
//! - Field names are camelCase; field order follows the Electron schema.
//! - Fields Aperto does not know are kept (`extra`) and written back, so a newer or older Aperto
//!   loses nothing. Migration removes the old `source` key and `update.thread`/`update.title`, so
//!   those never come back from `extra`.
//! - Optional fields that Electron allows as `null` read `null` and absent alike, and are written
//!   absent when `None`. Required nullable fields (`artwork`, `runtime`, `lastPlayed`, …) are
//!   always written, as `null` when `None`.

use crate::error::{Result, bail};
use fancy_regex::Regex as FancyRegex;
use indexmap::IndexMap;
use regex::Regex;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

/// Unknown keys of a JSON object, kept in file order.
pub type Extra = Map<String, Value>;

// ---------------------------------------------------------------------------------------------
// Schema
// ---------------------------------------------------------------------------------------------

/// The only library version. Any other value fails to load (the file is then never overwritten).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Version1;

impl Serialize for Version1 {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_u64(1)
    }
}

impl<'de> Deserialize<'de> for Version1 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        match Value::deserialize(deserializer)? {
            Value::Number(number) if number.as_u64() == Some(1) => Ok(Version1),
            other => Err(serde::de::Error::custom(format!("expected version 1, found {other}"))),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Library {
    pub version: Version1,
    pub games: Vec<Game>,
    pub runtimes: Vec<Runtime>,
    /// Newest first, at most [`LAUNCH_HISTORY`].
    pub launches: Vec<Launch>,
    /// Plugin-list backup records, one per game.
    pub backups: Vec<Backup>,
    /// Folder scanned for games, as the user picked it (not resolved).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub games_folder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_bottle: Option<String>,
    /// Wins over `default_bottle`; at most one of the two is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_wrapper: Option<String>,
    /// Terminal bundle id; `None` picks one automatically.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hooks: Option<Hooks>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updates_checked_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_tags: Option<Vec<String>>,
    /// Absent means `[steam]`; empty hides links.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_sites: Option<Vec<Site>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden_agents: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adult_content: Option<bool>,
    /// Electron account names. Read once by `accounts` for migration; never written as truth.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub itch_user: Option<LegacyUser>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steam_user: Option<LegacyUser>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub epic_user: Option<LegacyUser>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dlsite_user: Option<LegacyUser>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gog_user: Option<LegacyUser>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag_colors: Option<IndexMap<String, TagColor>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub collections: Vec<Collection>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// A named group of games in the sidebar, as in Steam: hand-picked `games`, or, with a
/// `filter`, every game matching it (a dynamic collection).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Collection {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub games: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<Filters>,
    /// Kept out of sight, with its games, until the app is asked to show private collections.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub private: bool,
}

impl Collection {
    /// Whether `game` is in the collection: picked by hand, or matching its filter.
    pub fn contains(&self, game: &Game, running: &[String], missing: &[String], now: i64) -> bool {
        match &self.filter {
            Some(filter) => matches_game(game, filter, "", running, missing, now),
            None => self.games.contains(&game.id),
        }
    }
}

/// Launch history length kept in library.json.
pub const LAUNCH_HISTORY: usize = 100;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Game {
    /// Lowercase UUID v4; per-game data folders are named by it.
    pub id: String,
    /// The game's folder (resolved). Mac games: the `.app`.
    pub folder: String,
    /// Where the game runs from, such as `<folder>/www`. Mac games: the `.app`.
    pub root: String,
    /// Display name, 1 to 160 characters.
    pub name: String,
    /// Normalized: lowercase, trimmed, single spaces, distinct.
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub favorite: Option<bool>,
    /// Icon address (`aperto-image://…`), or an inline data URL that the store moves to a file.
    pub artwork: Option<String>,
    /// The icon was chosen by the user. Absent: not known yet (filled by scans).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_icon: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub banner: Option<String>,
    /// NW.js runtime version; `None` for other kinds.
    pub runtime: Option<String>,
    /// NW.js switches, or plain arguments (a switch's value is the next item).
    pub flags: Vec<String>,
    pub added_at: String,
    /// Start of the last launch.
    pub last_played: Option<String>,
    /// Launches started; absent in older libraries (count the history instead).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plays: Option<i64>,
    /// Seconds played; absent in older libraries (sum the history instead).
    #[serde(default, skip_serializing_if = "Option::is_none", serialize_with = "seconds::serialize")]
    pub playtime: Option<f64>,
    /// Removed from the list but remembered; Settings can restore it.
    pub removed: bool,
    /// Absent means NW.js; use [`Game::kind`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<Kind>,
    /// `.exe`, `.app`, Ren'Py launcher `.py`, or RGSS `.ini`; `None` for NW.js.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executable: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bottle: Option<String>,
    /// Wins over `bottle`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrapper: Option<String>,
    /// Installed by Steam inside a CrossOver bottle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steam: Option<SteamInstall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub high_resolution: Option<bool>,
    /// Absent means on; use [`Game::pixel_fix_on`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pixel_fix: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub links: Option<Links>,
    /// F95zone or itch.io version check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<Update>,
    /// Absent means on; use [`Game::sandbox_on`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<bool>,
    /// New in the rewrite: the archive this game was unarchived from (hides its archived entry).
    /// The Electron app drops it when it writes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_archive: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

mod seconds {
    use serde::Serializer;

    /// Writes whole seconds as integers, as JavaScript does (`120`, not `120.0`).
    pub fn serialize<S: Serializer>(value: &Option<f64>, serializer: S) -> Result<S::Ok, S::Error> {
        match value {
            Some(v) if v.fract() == 0.0 && v.abs() < 9e15 => serializer.serialize_i64(*v as i64),
            Some(v) => serializer.serialize_f64(*v),
            None => serializer.serialize_none(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SteamInstall {
    pub app_id: String,
    pub bottle: String,
    /// Folder name under `steamapps/common`.
    pub installdir: String,
    /// Mac path of the bottle's `steam.exe`.
    pub client: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub id: String,
    pub title: String,
}

/// A game's store and community pages, by site.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Links {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub f95: Option<Link>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steam: Option<Link>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gog: Option<Link>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dlsite: Option<Link>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub itch: Option<Link>,
    #[serde(flatten)]
    pub extra: Extra,
}

impl Links {
    pub fn get(&self, site: Site) -> Option<&Link> {
        self.slot(site).as_ref()
    }

    pub fn set(&mut self, site: Site, link: Option<Link>) {
        *self.slot_mut(site) = link;
    }

    pub fn is_empty(&self) -> bool {
        Site::ALL.iter().all(|site| self.get(*site).is_none()) && self.extra.is_empty()
    }

    fn slot(&self, site: Site) -> &Option<Link> {
        match site {
            Site::Steam => &self.steam,
            Site::Gog => &self.gog,
            Site::Itch => &self.itch,
            Site::F95 => &self.f95,
            Site::Dlsite => &self.dlsite,
        }
    }

    fn slot_mut(&mut self, site: Site) -> &mut Option<Link> {
        match site {
            Site::Steam => &mut self.steam,
            Site::Gog => &mut self.gog,
            Site::Itch => &mut self.itch,
            Site::F95 => &mut self.f95,
            Site::Dlsite => &mut self.dlsite,
        }
    }
}

/// What the last version check learned. No `extra`: migration leftovers (`thread`, `title`) drop.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Update {
    /// This copy's version, read from its folder or name.
    pub installed: Option<String>,
    pub latest: String,
    pub checked_at: String,
    /// Where `latest` comes from: `itch`, or absent for F95zone (records the Electron app wrote).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<Site>,
}

impl Update {
    pub fn site(&self) -> Site {
        self.site.unwrap_or(Site::F95)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Hooks {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_start: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_quit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_start: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_end: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

impl Hooks {
    pub fn get(&self, event: HookEvent) -> Option<&str> {
        match event {
            HookEvent::AppStart => self.app_start.as_deref(),
            HookEvent::AppQuit => self.app_quit.as_deref(),
            HookEvent::GameStart => self.game_start.as_deref(),
            HookEvent::GameEnd => self.game_end.as_deref(),
        }
    }

    pub fn set(&mut self, event: HookEvent, script: Option<String>) {
        let slot = match event {
            HookEvent::AppStart => &mut self.app_start,
            HookEvent::AppQuit => &mut self.app_quit,
            HookEvent::GameStart => &mut self.game_start,
            HookEvent::GameEnd => &mut self.game_end,
        };
        *slot = script;
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Runtime {
    pub version: String,
    pub installed_at: String,
    pub sha256: String,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Launch {
    pub id: String,
    pub game_id: String,
    /// Label: NW.js version, `macOS`, `mkxp-z`, `Ren'Py <v>`, bottle name, `Steam · <bottle>`,
    /// `Steam`, `Sikarugir · <wrapper>`.
    pub runtime: String,
    pub started_at: String,
    /// The game's own arguments (never the sandbox wrapper's).
    pub flags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandboxed: Option<bool>,
    pub ended_at: Option<String>,
    pub outcome: Outcome,
    pub detail: String,
    /// Last 64 KiB of output, after any start-hook problem.
    pub log: String,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Backup {
    pub game_id: String,
    /// sha256 hex of the game's plugins.js before Aperto first changed it.
    pub original: String,
    pub last_written: String,
    /// Hash of a write in progress; a file with this hash is not an outside change.
    pub pending: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegacyUser {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Nwjs,
    Windows,
    Mac,
    Renpy,
    Rgss,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Running,
    Ended,
    Failed,
    Stopped,
    Interrupted,
}

/// Sites a game can link to, in display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Site {
    Steam,
    Gog,
    Itch,
    F95,
    Dlsite,
}

/// Accounts Aperto signs in to, in display order: the stores, then F95zone, which is an account
/// but not a store (no owned games, not in [`StoreSite::ALL`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StoreSite {
    Steam,
    Epic,
    Gog,
    Itch,
    Dlsite,
    F95,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TagColor {
    Red,
    Orange,
    Amber,
    Green,
    Teal,
    Blue,
    Violet,
    Pink,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HookEvent {
    AppStart,
    AppQuit,
    GameStart,
    GameEnd,
}

/// Engines with launch switches Aperto offers as controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    Unity,
}

/// A game image slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Slot {
    Icon,
    Banner,
}

impl Slot {
    pub const ALL: [Slot; 2] = [Slot::Icon, Slot::Banner];

    pub fn as_str(self) -> &'static str {
        match self {
            Slot::Icon => "icon",
            Slot::Banner => "banner",
        }
    }

    /// Longest side of the display image.
    pub fn display_size(self) -> u32 {
        match self {
            Slot::Icon => 900,
            Slot::Banner => 2400,
        }
    }
}

/// A coding agent the user's shell can run (`claude`, "Claude Code").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    pub id: String,
    pub name: String,
}

/// Where a Windows game runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub app: PlaceApp,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlaceApp {
    Crossover,
    Sikarugir,
}

impl Place {
    /// `CrossOver · <name>` / `Sikarugir · <name>`.
    pub fn label(&self) -> String {
        match self.app {
            PlaceApp::Crossover => format!("CrossOver · {}", self.name),
            PlaceApp::Sikarugir => format!("Sikarugir · {}", self.name),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Accessors
// ---------------------------------------------------------------------------------------------

impl Library {
    /// An empty version 1 library (what a missing library.json starts as).
    pub fn new() -> Self {
        Self::default()
    }

    pub fn game(&self, id: &str) -> Option<&Game> {
        self.games.iter().find(|game| game.id == id)
    }

    pub fn game_mut(&mut self, id: &str) -> Option<&mut Game> {
        self.games.iter_mut().find(|game| game.id == id)
    }

    /// Games in the list (not removed).
    pub fn listed(&self) -> impl Iterator<Item = &Game> {
        self.games.iter().filter(|game| !game.removed)
    }

    /// Ids of the games in a private collection, removed games included.
    pub fn private_games(&self, running: &[String], missing: &[String]) -> HashSet<String> {
        let now = now_ms();
        let private: Vec<&Collection> = self.collections.iter().filter(|collection| collection.private).collect();
        let games = self.games.iter().filter(|game| private.iter().any(|c| c.contains(game, running, missing, now)));
        games.map(|game| game.id.clone()).collect()
    }

    pub fn adult(&self) -> bool {
        self.adult_content == Some(true)
    }

    pub fn blocked(&self) -> &[String] {
        self.blocked_tags.as_deref().unwrap_or_default()
    }

    pub fn tag_color(&self, tag: &str) -> Option<TagColor> {
        self.tag_colors.as_ref()?.get(tag).copied()
    }

    pub fn hook(&self, event: HookEvent) -> Option<&str> {
        self.hooks.as_ref()?.get(event)
    }
}

impl Game {
    pub fn kind(&self) -> Kind {
        self.kind.unwrap_or_default()
    }

    pub fn is_favorite(&self) -> bool {
        self.favorite == Some(true)
    }

    /// Runs in Aperto's sandbox unless turned off (only `false` turns it off).
    pub fn sandbox_on(&self) -> bool {
        self.sandbox != Some(false)
    }

    /// getPixel fix wanted unless turned off.
    pub fn pixel_fix_on(&self) -> bool {
        self.pixel_fix != Some(false)
    }

    pub fn link(&self, site: Site) -> Option<&Link> {
        self.links.as_ref()?.get(site)
    }

    pub fn image(&self, slot: Slot) -> Option<&str> {
        match slot {
            Slot::Icon => self.artwork.as_deref(),
            Slot::Banner => self.banner.as_deref(),
        }
    }

    pub fn set_image(&mut self, slot: Slot, value: Option<String>) {
        match slot {
            Slot::Icon => self.artwork = value,
            Slot::Banner => self.banner = value,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Load, migrate, write
// ---------------------------------------------------------------------------------------------

/// Parses library.json text: JSON, then [`migrate_library`], then the schema.
pub fn decode(text: &str) -> Result<Library> {
    let value: Value = serde_json::from_str(text)?;
    Ok(serde_json::from_value(migrate_library(value))?)
}

/// library.json text: pretty, 2-space indent, no trailing newline.
pub fn encode(library: &Library) -> String {
    serde_json::to_string_pretty(library).expect("a library always serializes")
}

/// Compact JSON, as `library.json.previous` holds.
pub fn encode_compact(library: &Library) -> String {
    serde_json::to_string(library).expect("a library always serializes")
}

/// Brings a library written by an older Aperto up to date before decoding: the single `source`
/// link and the F95zone thread that update checks kept become `links` (existing links win,
/// `source` before the thread). `source` is removed so `extra` never brings it back.
pub fn migrate_library(mut data: Value) -> Value {
    let Some(games) = data.get_mut("games").and_then(Value::as_array_mut) else {
        return data;
    };
    for game in games.iter_mut() {
        let Some(game) = game.as_object_mut() else { continue };
        let source = game.remove("source").filter(|source| !source.is_null());
        let update = game.get("update");
        let thread = update.and_then(|u| u.get("thread")).and_then(Value::as_str).filter(|t| !t.is_empty());
        if source.is_none() && thread.is_none() {
            continue;
        }
        let thread = thread.map(|thread| {
            let title = update.and_then(|u| u.get("title")).and_then(Value::as_str).unwrap_or("");
            (thread.to_string(), title.to_string())
        });
        let mut links = game.get("links").and_then(Value::as_object).cloned().unwrap_or_default();
        let mut add = |site: &str, id: Value, title: Value| {
            if links.get(site).is_none_or(Value::is_null) {
                links.insert(site.to_string(), serde_json::json!({ "id": id, "title": title }));
            }
        };
        if let Some(Value::Object(source)) = &source
            && let Some(site) = source.get("site").and_then(Value::as_str)
        {
            let get = |key: &str| source.get(key).cloned().unwrap_or(Value::Null);
            add(site, get("id"), get("title"));
        }
        if let Some((thread, title)) = thread {
            add("f95", Value::String(thread), Value::String(title));
        }
        game.insert("links".to_string(), Value::Object(links));
    }
    data
}

// ---------------------------------------------------------------------------------------------
// Labels (UI copy)
// ---------------------------------------------------------------------------------------------

impl Site {
    pub const ALL: [Site; 5] = [Site::Steam, Site::Gog, Site::Itch, Site::F95, Site::Dlsite];

    pub fn label(self) -> &'static str {
        match self {
            Site::Steam => "Steam",
            Site::Gog => "GOG",
            Site::Itch => "itch.io",
            Site::F95 => "F95zone",
            Site::Dlsite => "DLsite",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Site::Steam => "steam",
            Site::Gog => "gog",
            Site::Itch => "itch",
            Site::F95 => "f95",
            Site::Dlsite => "dlsite",
        }
    }

    /// Adult sites only show with adult content on.
    pub fn is_adult(self) -> bool {
        matches!(self, Site::F95 | Site::Dlsite)
    }

    /// The same store as a sign-in store, if it is one.
    pub fn store(self) -> Option<StoreSite> {
        match self {
            Site::Steam => Some(StoreSite::Steam),
            Site::Gog => Some(StoreSite::Gog),
            Site::Itch => Some(StoreSite::Itch),
            Site::Dlsite => Some(StoreSite::Dlsite),
            Site::F95 => Some(StoreSite::F95),
        }
    }
}

impl StoreSite {
    /// The stores: games to download, Add games tabs.
    pub const ALL: [StoreSite; 5] =
        [StoreSite::Steam, StoreSite::Epic, StoreSite::Gog, StoreSite::Itch, StoreSite::Dlsite];
    /// Every account: the stores and F95zone.
    pub const ACCOUNTS: [StoreSite; 6] =
        [StoreSite::Steam, StoreSite::Epic, StoreSite::Gog, StoreSite::Itch, StoreSite::Dlsite, StoreSite::F95];

    pub fn label(self) -> &'static str {
        match self {
            StoreSite::Steam => "Steam",
            StoreSite::Epic => "Epic Games",
            StoreSite::Gog => "GOG",
            StoreSite::Itch => "itch.io",
            StoreSite::Dlsite => "DLsite",
            StoreSite::F95 => "F95zone",
        }
    }

    /// Wire name, also the credential file name.
    pub fn as_str(self) -> &'static str {
        match self {
            StoreSite::Steam => "steam",
            StoreSite::Epic => "epic",
            StoreSite::Gog => "gog",
            StoreSite::Itch => "itch",
            StoreSite::Dlsite => "dlsite",
            StoreSite::F95 => "f95",
        }
    }

    /// The link site downloads from this store are linked to (Epic has none).
    pub fn site(self) -> Option<Site> {
        match self {
            StoreSite::Steam => Some(Site::Steam),
            StoreSite::Gog => Some(Site::Gog),
            StoreSite::Itch => Some(Site::Itch),
            StoreSite::Dlsite => Some(Site::Dlsite),
            StoreSite::F95 => Some(Site::F95),
            StoreSite::Epic => None,
        }
    }
}

impl Kind {
    /// Order of the Type filter.
    pub const FILTER_ORDER: [Kind; 5] = [Kind::Nwjs, Kind::Rgss, Kind::Renpy, Kind::Windows, Kind::Mac];

    /// Type filter label.
    pub fn label(self) -> &'static str {
        match self {
            Kind::Nwjs => "NW.js",
            Kind::Rgss => "RPG Maker XP–VX Ace",
            Kind::Renpy => "Ren'Py",
            Kind::Windows => "Windows",
            Kind::Mac => "Mac",
        }
    }

    /// "No <game label> was found there." (relink).
    pub fn game_label(self) -> &'static str {
        match self {
            Kind::Nwjs => "NW.js game",
            Kind::Windows => "Windows game",
            Kind::Mac => "Mac app",
            Kind::Renpy => "Ren'Py game",
            Kind::Rgss => "RPG Maker XP–VX Ace game",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Nwjs => "nwjs",
            Kind::Windows => "windows",
            Kind::Mac => "mac",
            Kind::Renpy => "renpy",
            Kind::Rgss => "rgss",
        }
    }

    /// Kinds Aperto starts itself can run in its sandbox.
    pub fn sandboxable(self) -> bool {
        matches!(self, Kind::Nwjs | Kind::Renpy | Kind::Rgss)
    }
}

impl TagColor {
    /// Picker order.
    pub const ALL: [TagColor; 8] = [
        TagColor::Red,
        TagColor::Orange,
        TagColor::Amber,
        TagColor::Green,
        TagColor::Teal,
        TagColor::Blue,
        TagColor::Violet,
        TagColor::Pink,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            TagColor::Red => "red",
            TagColor::Orange => "orange",
            TagColor::Amber => "amber",
            TagColor::Green => "green",
            TagColor::Teal => "teal",
            TagColor::Blue => "blue",
            TagColor::Violet => "violet",
            TagColor::Pink => "pink",
        }
    }
}

impl HookEvent {
    pub const ALL: [HookEvent; 4] = [HookEvent::AppStart, HookEvent::AppQuit, HookEvent::GameStart, HookEvent::GameEnd];

    pub fn label(self) -> &'static str {
        match self {
            HookEvent::AppStart => "Aperto opens",
            HookEvent::AppQuit => "Aperto quits",
            HookEvent::GameStart => "A game starts",
            HookEvent::GameEnd => "A game ends",
        }
    }

    /// `APERTO_HOOK` value.
    pub fn as_str(self) -> &'static str {
        match self {
            HookEvent::AppStart => "appStart",
            HookEvent::AppQuit => "appQuit",
            HookEvent::GameStart => "gameStart",
            HookEvent::GameEnd => "gameEnd",
        }
    }
}

/// Plugins Aperto adds for its own switches; the plugin list leaves them out.
pub const MANAGED_PLUGINS: [&str; 2] = ["Aperto_PixelFix", "Cheat_Menu"];

// ---------------------------------------------------------------------------------------------
// Text order and time
// ---------------------------------------------------------------------------------------------

static COLLATOR: LazyLock<icu_collator::CollatorBorrowed<'static>> = LazyLock::new(|| {
    icu_collator::Collator::try_new(Default::default(), Default::default()).expect("compiled collation data")
});

/// JavaScript's `a.localeCompare(b)` (ICU root collation): the order of names, tags and folders.
pub fn compare_text(a: &str, b: &str) -> Ordering {
    COLLATOR.compare(a, b)
}

/// `new Date().toISOString()`: UTC with milliseconds and `Z`.
pub fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// Milliseconds since the epoch of an ISO timestamp (`Date.parse`), or `None` when unreadable.
pub fn parse_iso(text: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(text).ok().map(|time| time.timestamp_millis())
}

/// Milliseconds since the epoch now.
pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn fancy(pattern: &str) -> FancyRegex {
    FancyRegex::new(pattern).expect("valid pattern")
}

fn plain(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid pattern")
}

fn replace_all(regex: &FancyRegex, text: &str, with: &str) -> String {
    regex.replace_all(text, with).into_owned()
}

// ---------------------------------------------------------------------------------------------
// Sites, stores, places
// ---------------------------------------------------------------------------------------------

/// Sites Aperto can link to: adult ones only with adult content on.
pub fn available_sites(library: &Library) -> Vec<Site> {
    Site::ALL.into_iter().filter(|site| library.adult() || !site.is_adult()).collect()
}

/// Sites shown on game pages and searched by Find tags, in display order (absent setting: Steam).
pub fn shown_sites(library: &Library) -> Vec<Site> {
    let chosen = library.link_sites.as_deref().unwrap_or(&[Site::Steam]);
    available_sites(library).into_iter().filter(|site| chosen.contains(site)).collect()
}

/// Sites a game is linked to, in display order (also the banner and tag source priority). With
/// a library, adult sites are left out unless adult content is on.
pub fn linked_sites(game: &Game, library: Option<&Library>) -> Vec<Site> {
    Site::ALL
        .into_iter()
        .filter(|site| game.link(*site).is_some())
        .filter(|site| library.is_none_or(|library| library.adult() || !site.is_adult()))
        .collect()
}

/// Stores to offer: DLsite only while it is also shown in game links.
pub fn shown_stores(library: &Library) -> Vec<StoreSite> {
    let dlsite = shown_sites(library).contains(&Site::Dlsite);
    StoreSite::ALL.into_iter().filter(|store| *store != StoreSite::Dlsite || dlsite).collect()
}

/// Installed coding agents minus those hidden in Settings.
pub fn shown_agents(agents: &[Agent], library: &Library) -> Vec<Agent> {
    let hidden = library.hidden_agents.as_deref().unwrap_or_default();
    agents.iter().filter(|agent| !hidden.contains(&agent.id)).cloned().collect()
}

/// Where a Windows game runs: its wrapper, its bottle, the default wrapper, the default bottle.
pub fn runs_in(game: Option<&Game>, library: &Library) -> Option<Place> {
    let place = |app, name: &Option<String>| {
        name.as_ref().filter(|name| !name.is_empty()).map(|name| Place { app, name: name.clone() })
    };
    game.and_then(|game| place(PlaceApp::Sikarugir, &game.wrapper))
        .or_else(|| game.and_then(|game| place(PlaceApp::Crossover, &game.bottle)))
        .or_else(|| place(PlaceApp::Sikarugir, &library.default_wrapper))
        .or_else(|| place(PlaceApp::Crossover, &library.default_bottle))
}

/// The Steam app id a Steam client installed this game as (bottle Steam, or a Mac game in a Mac
/// Steam library). `None` for games only linked to Steam.
pub fn steam_app(game: &Game) -> Option<String> {
    if let Some(steam) = &game.steam {
        return Some(steam.app_id.clone());
    }
    if game.kind() == Kind::Mac && game.root.contains("/steamapps/common/") {
        return game.link(Site::Steam).map(|link| link.id.clone());
    }
    None
}

/// A game's page on a site.
pub fn source_url(site: Site, id: &str) -> String {
    match site {
        Site::F95 => format!("https://f95zone.to/threads/{id}/"),
        Site::Steam => format!("https://store.steampowered.com/app/{id}/"),
        Site::Gog => format!("https://www.gog.com/en/game/{id}"),
        Site::Dlsite => {
            let floor = if id.starts_with("VJ") {
                "pro"
            } else if id.starts_with("BJ") {
                "books"
            } else {
                "maniax"
            };
            format!("https://www.dlsite.com/{floor}/work/=/product_id/{id}.html")
        }
        Site::Itch => format!("https://{id}"),
    }
}

// ---------------------------------------------------------------------------------------------
// Formatting
// ---------------------------------------------------------------------------------------------

/// Bytes as `"<n> MB"` (at least 1), or `"<x.y> GB"` from 1 GB. Decimal units.
pub fn format_size(bytes: u64) -> String {
    let bytes = bytes as f64;
    if bytes >= 1e9 {
        format!("{:.1} GB", (bytes / 1e8).round() / 10.0)
    } else {
        format!("{} MB", ((bytes / 1e6).round() as u64).max(1))
    }
}

/// `45s`, `12m`, `3h 5m`.
pub fn format_seconds(total: f64) -> String {
    let seconds = total.round().max(0.0) as u64;
    if seconds < 60 {
        return format!("{seconds}s");
    }
    let minutes = (seconds as f64 / 60.0).round() as u64;
    if minutes < 60 {
        return format!("{minutes}m");
    }
    format!("{}h {}m", minutes / 60, minutes % 60)
}

// ---------------------------------------------------------------------------------------------
// Tags
// ---------------------------------------------------------------------------------------------

static SPACES: LazyLock<Regex> = LazyLock::new(|| plain(r"\s+"));

/// Lowercased, trimmed, single-spaced, distinct tags; text with commas counts as several.
pub fn normalize_tags<S: AsRef<str>>(input: &[S]) -> Vec<String> {
    let mut seen = HashSet::new();
    input
        .iter()
        .flat_map(|text| text.as_ref().split(','))
        .map(|tag| SPACES.replace_all(tag.trim(), " ").to_lowercase())
        .filter(|tag| !tag.is_empty() && seen.insert(tag.clone()))
        .collect()
}

/// [`normalize_tags`] minus the library's blocked tags. Every tag write goes through this.
pub fn allowed_tags<S: AsRef<str>>(library: &Library, tags: &[S]) -> Vec<String> {
    let blocked = library.blocked();
    normalize_tags(tags).into_iter().filter(|tag| !blocked.contains(tag)).collect()
}

/// Every tag with how many games carry it, most used first, ties by name.
pub fn tag_counts<'a>(games: impl IntoIterator<Item = &'a Game>) -> Vec<(String, usize)> {
    let mut counts: IndexMap<&str, usize> = IndexMap::new();
    for game in games {
        for tag in &game.tags {
            *counts.entry(tag).or_default() += 1;
        }
    }
    let mut counts: Vec<_> = counts.into_iter().map(|(tag, n)| (tag.to_string(), n)).collect();
    counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| compare_text(&a.0, &b.0)));
    counts
}

// ---------------------------------------------------------------------------------------------
// Titles and versions
// ---------------------------------------------------------------------------------------------

static BRACKETS: LazyLock<Regex> = LazyLock::new(|| plain(r"\([^)]*\)|\[[^\]]*\]"));
static DATE_WORD: LazyLock<FancyRegex> =
    LazyLock::new(|| fancy(r"(?i)(?<![\p{L}\p{N}])v?[0-9]{4}-[0-9]{2}-[0-9]{2}(?![\p{L}\p{N}])"));
static VERSION_WORD: LazyLock<FancyRegex> =
    LazyLock::new(|| fancy(r"(?i)(?<![\p{L}\p{N}])(?:v|ver|version|build)\s?\.?[0-9][A-Za-z0-9_.]*"));
static DLC_WORD: LazyLock<FancyRegex> = LazyLock::new(|| fancy(r"(?i)(?<![\p{L}\p{N}])dlc\s?[0-9]*(?![\p{L}\p{N}])"));
static DOTTED_NUMBER: LazyLock<FancyRegex> =
    LazyLock::new(|| fancy(r"(?i)(?<![\p{L}\p{N}])[0-9]+(?:\.[0-9]+)+[a-z]?(?![\p{L}\p{N}])"));
static RELEASE_WORDS: LazyLock<FancyRegex> = LazyLock::new(|| {
    fancy(
        r"(?i)(?<![\p{L}\p{N}])(?:steam|r18|en|eng|english|uncensored|decensored|censored|full version|patched|pc|final|compressed)(?![\p{L}\p{N}])",
    )
});
static TRAILING_PUNCTUATION: LazyLock<Regex> = LazyLock::new(|| plain(r"[\s\-–~:]+$"));
static NOT_WORD: LazyLock<Regex> = LazyLock::new(|| plain(r"[^\p{L}\p{N}]+"));
static SUBTITLE: LazyLock<Regex> = LazyLock::new(|| plain(r"\s*[~:\x{2013}\x{2014}]\s*|\s+-\s+"));

/// A library name as a search query: without versions, bracketed notes, dates, DLC numbers, and
/// release words ("Steam", "Uncensored", "Full Version") that store titles leave out.
pub fn search_name(name: &str) -> String {
    let text = BRACKETS.replace_all(name, " ");
    let text = replace_all(&DATE_WORD, &text, " ");
    let text = replace_all(&VERSION_WORD, &text, " ");
    let text = replace_all(&DLC_WORD, &text, " ");
    let text = replace_all(&DOTTED_NUMBER, &text, " ");
    let text = replace_all(&RELEASE_WORDS, &text, " ");
    let text = TRAILING_PUNCTUATION.replace(&text, "");
    SPACES.replace_all(&text, " ").trim().to_string()
}

fn comparable(title: &str) -> String {
    NOT_WORD.replace_all(&search_name(title).to_lowercase(), "").into_owned()
}

/// The part before a subtitle: "Nightmare Knight ~Sacred Maiden~" gives "Nightmare Knight".
pub fn main_title(title: &str) -> &str {
    SUBTITLE.split(title).next().unwrap_or(title)
}

/// Whether a store title clearly names the same game: the same words, or a store title with a
/// subtitle the library name leaves out (never the other way round, which may be a sequel).
pub fn title_matches(name: &str, title: &str) -> bool {
    let a = comparable(name);
    let b = comparable(title);
    if a.chars().count() < 3 || b.chars().count() < 3 {
        return false;
    }
    if a == b {
        return true;
    }
    let short = comparable(main_title(&search_name(title)));
    short == a && short.chars().count() >= 6
}

#[derive(Clone, Debug, PartialEq)]
enum VersionPart {
    Number(f64),
    Text(String),
}

static DATE: LazyLock<Regex> = LazyLock::new(|| plain(r"([0-9]{4})-([0-9]{2})-([0-9]{2})"));
static VERSION_TOKEN: LazyLock<Regex> = LazyLock::new(|| plain(r"(?i)[0-9]+(?:\.[0-9]+)*[a-z]?"));

/// The version-like part of a label: "v1.18c" is 1.18c, "Ch.3 v0.5" is 0.5, a date counts as
/// Y.M.D. `None` without digits ("Final").
fn version_parts(label: &str) -> Option<Vec<VersionPart>> {
    let token = if let Some(date) = DATE.captures(label) {
        format!("{}.{}.{}", &date[1], &date[2], &date[3])
    } else {
        let mut best: Option<&str> = None;
        for item in VERSION_TOKEN.find_iter(label).map(|m| m.as_str()) {
            // The token with the most parts; the last of equals, as in "Season 2 v1.4".
            if best.is_none_or(|best| item.split('.').count() >= best.split('.').count()) {
                best = Some(item);
            }
        }
        best?.to_string()
    };
    let mut parts = Vec::new();
    for dotted in token.to_lowercase().split('.') {
        // Split between a digit and a following letter: "18c" is 18, "c".
        let mut current = String::new();
        let mut previous_digit = false;
        for c in dotted.chars() {
            if previous_digit && c.is_ascii_lowercase() {
                parts.push(std::mem::take(&mut current));
            }
            previous_digit = c.is_ascii_digit();
            current.push(c);
        }
        parts.push(current);
    }
    Some(
        parts
            .into_iter()
            .map(|part| {
                if !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()) {
                    VersionPart::Number(part.parse().unwrap_or(f64::MAX))
                } else {
                    VersionPart::Text(part)
                }
            })
            .collect(),
    )
}

/// Compares two game version labels; `None` when either has no version number.
pub fn compare_game_versions(a: &str, b: &str) -> Option<Ordering> {
    let mut left = version_parts(a)?;
    let mut right = version_parts(b)?;
    // A date written with a two-digit year ("25.12.19") is the same day as "2025-12-19".
    let year = |parts: &[VersionPart]| match parts {
        [VersionPart::Number(year), VersionPart::Number(_), VersionPart::Number(_), ..] => Some(*year),
        _ => None,
    };
    if let (Some(x), Some(y)) = (year(&left), year(&right)) {
        let full = |year: f64| (1900.0..2100.0).contains(&year);
        if full(x) && y < 100.0 {
            right[0] = VersionPart::Number(x - x % 100.0 + y);
        } else if full(y) && x < 100.0 {
            left[0] = VersionPart::Number(y - y % 100.0 + x);
        }
    }
    for index in 0..left.len().max(right.len()) {
        let (Some(x), Some(y)) = (left.get(index), right.get(index)) else {
            // A label with more parts is newer: 1.0.1 after 1.0, 1.0b after 1.0.
            return Some(if left.len() < right.len() { Ordering::Less } else { Ordering::Greater });
        };
        if x == y {
            continue;
        }
        return Some(match (x, y) {
            (VersionPart::Number(x), VersionPart::Number(y)) => x.partial_cmp(y).unwrap_or(Ordering::Equal),
            _ => compare_text(&part_text(x), &part_text(y)),
        });
    }
    Some(Ordering::Equal)
}

fn part_text(part: &VersionPart) -> String {
    match part {
        VersionPart::Number(n) => n.to_string(),
        VersionPart::Text(text) => text.clone(),
    }
}

/// The linked F95zone thread or itch.io page has a newer version than this copy (both known).
pub fn update_available(game: &Game) -> bool {
    game.update.as_ref().is_some_and(|update| {
        update.installed.as_deref().is_some_and(|installed| {
            !installed.is_empty() && compare_game_versions(&update.latest, installed) == Some(Ordering::Greater)
        })
    })
}

static CONTAINER_FOLDER: LazyLock<Regex> =
    LazyLock::new(|| plain(r"(?i)^(?:www|package\.nw|app\.nw|resources|contents|game)$"));
static FOLDER_VERSION: LazyLock<FancyRegex> = LazyLock::new(|| {
    fancy(
        r"(?i)(?<![a-z0-9])(?:(?:v|ver|version|build|rev)[ ._-]?)?([0-9]+(?:\.[0-9]+)+[a-z]?|[0-9]{4}-[0-9]{2}-[0-9]{2})(?![0-9])|(?<![a-z0-9])(?:v|ver|version|build|rev)[ ._-]?([0-9]+[a-z]?)(?![0-9])",
    )
});

/// Versions written in folder names (`v1.0.4`, `ver1.03`, `1.18c`, `Build.14407700`,
/// `2026-01-31`), lowercase, distinct, string-sorted. A bare number such as `072` is not one.
/// Folders such as `www` or `Contents` are skipped.
pub fn versions_in<S: AsRef<str>>(segments: &[S]) -> Vec<String> {
    let mut versions = std::collections::BTreeSet::new();
    for segment in segments.iter().map(AsRef::as_ref) {
        if CONTAINER_FOLDER.is_match(segment) {
            continue;
        }
        for captures in FOLDER_VERSION.captures_iter(segment).flatten() {
            if let Some(version) = captures.get(1).or_else(|| captures.get(2)) {
                versions.insert(version.as_str().to_lowercase());
            }
        }
    }
    versions.into_iter().collect()
}

/// This copy's version, from the last 3 folder names and the name. When they disagree ("v25.12.19"
/// in the folder, "v2025.12.19" in the name), the one that matches `latest` (the linked thread's
/// version), else the newest.
pub fn installed_version(game: &Game, latest: Option<&str>) -> Option<String> {
    let mut segments: Vec<&str> = game.folder.split('/').collect();
    let start = segments.len().saturating_sub(3);
    segments.drain(..start);
    segments.push(&game.name);
    let versions = versions_in(&segments);
    let same = |version: &&String| {
        latest.is_some_and(|latest| compare_game_versions(version, latest) == Some(Ordering::Equal))
    };
    versions
        .iter()
        .find(same)
        .or_else(|| versions.iter().max_by(|a, b| compare_game_versions(a, b).unwrap_or(Ordering::Equal)))
        .cloned()
}

// ---------------------------------------------------------------------------------------------
// Plays and playtime
// ---------------------------------------------------------------------------------------------

/// Times launched: stored count, else the launch history.
pub fn play_count(game: &Game, launches: &[Launch]) -> i64 {
    game.plays.unwrap_or_else(|| launches.iter().filter(|launch| launch.game_id == game.id).count() as i64)
}

/// Seconds a launch ran; 0 while it runs or when Aperto missed its end.
pub fn launch_seconds(launch: &Launch) -> f64 {
    if launch.outcome == Outcome::Interrupted {
        return 0.0;
    }
    match (launch.ended_at.as_deref().and_then(parse_iso), parse_iso(&launch.started_at)) {
        (Some(end), Some(start)) => ((end - start) as f64 / 1000.0).max(0.0),
        _ => 0.0,
    }
}

/// Seconds played: stored total, else the sum of finished launches.
pub fn playtime(game: &Game, launches: &[Launch]) -> f64 {
    game.playtime
        .unwrap_or_else(|| launches.iter().filter(|launch| launch.game_id == game.id).map(launch_seconds).sum())
}

// ---------------------------------------------------------------------------------------------
// Sorting and filtering the list
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SortOrder {
    #[default]
    Name,
    Plays,
    LastPlayed,
    Added,
}

impl SortOrder {
    pub const ALL: [SortOrder; 4] = [SortOrder::Name, SortOrder::Plays, SortOrder::LastPlayed, SortOrder::Added];

    pub fn label(self) -> &'static str {
        match self {
            SortOrder::Name => "Name",
            SortOrder::Plays => "Times played",
            SortOrder::LastPlayed => "Last played",
            SortOrder::Added => "Date added",
        }
    }

    /// How the order reads: default and reversed.
    pub fn directions(self) -> (&'static str, &'static str) {
        match self {
            SortOrder::Name => ("A–Z", "Z–A"),
            SortOrder::Plays => ("Most first", "Fewest first"),
            SortOrder::LastPlayed | SortOrder::Added => ("Newest first", "Oldest first"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sort {
    pub order: SortOrder,
    pub reversed: bool,
}

/// Favorites first; then the chosen order (A–Z, most played, most recent, newest first) unless
/// reversed. Never-played games stay last under Last played either way; ties go by name.
pub fn sort_games<'a>(games: impl IntoIterator<Item = &'a Game>, sort: Sort, launches: &[Launch]) -> Vec<&'a Game> {
    let key = |game: &Game| -> Option<f64> {
        match sort.order {
            SortOrder::Name => Some(0.0),
            SortOrder::Plays => Some(play_count(game, launches) as f64),
            SortOrder::LastPlayed => game.last_played.as_deref().and_then(parse_iso).map(|ms| ms as f64),
            SortOrder::Added => Some(parse_iso(&game.added_at).map_or(f64::NAN, |ms| ms as f64)),
        }
    };
    let direction = if sort.reversed { -1.0 } else { 1.0 };
    let mut keyed: Vec<(&Game, Option<f64>)> = games.into_iter().map(|game| (game, key(game))).collect();
    keyed.sort_by(|(a, left), (b, right)| {
        let name = compare_text(&a.name, &b.name);
        b.is_favorite()
            .cmp(&a.is_favorite())
            .then_with(|| left.is_none().cmp(&right.is_none()))
            .then_with(|| match (left, right) {
                (Some(left), Some(right)) => ((right - left) * direction).partial_cmp(&0.0).unwrap_or(Ordering::Equal),
                _ => Ordering::Equal,
            })
            .then(if sort.order == SortOrder::Name && sort.reversed { name.reverse() } else { name })
    });
    keyed.into_iter().map(|(game, _)| game).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    Favorite,
    Running,
    Recent,
    Unplayed,
    Missing,
    Update,
}

impl Status {
    pub const ALL: [Status; 6] =
        [Status::Favorite, Status::Running, Status::Recent, Status::Unplayed, Status::Missing, Status::Update];

    pub fn label(self) -> &'static str {
        match self {
            Status::Favorite => "Favorites",
            Status::Running => "Running",
            Status::Recent => "Played in the last 2 weeks",
            Status::Unplayed => "Never played",
            Status::Missing => "Missing files",
            Status::Update => "Update available",
        }
    }
}

/// Library list filters: every tag and status must hold; any one kind. Also a dynamic
/// collection's rule.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Filters {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Games with any of these are hidden.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub excluded_tags: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub kinds: Vec<Kind>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub statuses: Vec<Status>,
}

impl Filters {
    /// The Sort and filter button's count (tags have their own button).
    pub fn count(&self) -> usize {
        self.kinds.len() + self.statuses.len()
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Search text split into `tag:x` / `tag:"two words"` terms and the words left for the name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Search {
    pub name: String,
    pub tags: Vec<String>,
}

static TAG_TERM: LazyLock<Regex> = LazyLock::new(|| plain(r#"(?i)(?:^|\s)tag:(?:"([^"]*)"?|(\S*))"#));

pub fn parse_search(text: &str) -> Search {
    let mut tags = Vec::new();
    let name = TAG_TERM.replace_all(text, |captures: &regex::Captures| {
        let term = captures.get(1).or_else(|| captures.get(2)).map_or("", |m| m.as_str());
        tags.extend(normalize_tags(&[term]));
        " "
    });
    Search { name: SPACES.replace_all(name.trim(), " ").to_lowercase(), tags }
}

/// Whether a game shows in the list. `running`/`missing` come from the snapshot; `now` in ms.
pub fn matches_game(
    game: &Game,
    filters: &Filters,
    search: &str,
    running: &[String],
    missing: &[String],
    now: i64,
) -> bool {
    let query = parse_search(search);
    if !query.name.is_empty() && !game.name.to_lowercase().contains(&query.name) {
        return false;
    }
    // Search terms may be partial while typing, so they match the start of a tag.
    if !query.tags.iter().all(|term| game.tags.iter().any(|tag| tag.starts_with(term.as_str()))) {
        return false;
    }
    if !filters.tags.iter().all(|tag| game.tags.contains(tag)) {
        return false;
    }
    if filters.excluded_tags.iter().any(|tag| game.tags.contains(tag)) {
        return false;
    }
    if !filters.kinds.is_empty() && !filters.kinds.contains(&game.kind()) {
        return false;
    }
    filters.statuses.iter().all(|status| match status {
        Status::Favorite => game.is_favorite(),
        Status::Running => running.contains(&game.id),
        Status::Missing => missing.contains(&game.id),
        Status::Update => update_available(game),
        Status::Unplayed => game.last_played.is_none(),
        Status::Recent => {
            game.last_played.as_deref().and_then(parse_iso).is_some_and(|played| now - played < 14 * 86_400_000)
        }
    })
}

// ---------------------------------------------------------------------------------------------
// Runtimes, flags, arguments, launch options
// ---------------------------------------------------------------------------------------------

/// NW.js runtime order: leading `v` dropped, first 3 numeric parts.
pub fn compare_versions(left: &str, right: &str) -> Ordering {
    let parts = |text: &str| -> Vec<f64> {
        text.strip_prefix('v')
            .unwrap_or(text)
            .split('.')
            .map(|part| {
                let part = part.trim();
                if part.is_empty() { 0.0 } else { part.parse().unwrap_or(f64::NAN) }
            })
            .collect()
    };
    let (a, b) = (parts(left), parts(right));
    for index in 0..3 {
        let difference = a.get(index).copied().unwrap_or(0.0) - b.get(index).copied().unwrap_or(0.0);
        // NaN (a non-numeric part) counts as equal, as in JavaScript.
        if difference > 0.0 {
            return Ordering::Greater;
        }
        if difference < 0.0 {
            return Ordering::Less;
        }
    }
    Ordering::Equal
}

fn lines(input: &str) -> Vec<String> {
    input.split('\n').map(str::trim).filter(|line| !line.is_empty()).map(String::from).collect()
}

/// Arguments for non-NW.js games, one per line.
pub fn parse_arguments(input: &str) -> Result<Vec<String>> {
    let values = lines(input);
    if values.iter().any(|value| value.contains('\0') || value.encode_utf16().count() > 1000) {
        bail!("Each argument must be one line of at most 1000 characters.");
    }
    Ok(values)
}

static FLAG: LazyLock<Regex> = LazyLock::new(|| plain(r"^--[a-z][a-z0-9-]*(?:=[^\r\n\x00]*)?$"));

/// NW.js switches, one per line; Aperto's own and repeated ones are refused.
pub fn parse_flags(input: &str) -> Result<Vec<String>> {
    let flags = lines(input);
    let mut keys = HashSet::new();
    for flag in &flags {
        if !FLAG.is_match(flag) {
            bail!("Use one switch per line, such as --disable-gpu or --use-angle=metal.");
        }
        let key = flag.split('=').next().unwrap_or_default();
        if ["--user-data-dir", "--nwapp", "--url", "--remote-debugging-port", "--remote-debugging-pipe"].contains(&key)
        {
            bail!("{key} is controlled by Aperto.");
        }
        if !keys.insert(key.to_string()) {
            bail!("Specify {key} only once.");
        }
    }
    Ok(flags)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OptionControl {
    Select,
    Switch,
}

#[derive(Debug, PartialEq, Eq)]
pub struct OptionChoice {
    pub label: &'static str,
    pub lines: &'static [&'static str],
}

/// A launch setting backed by lines of the flags text, so control and text always agree. The
/// first choice adds no lines and leaves the setting to the game.
#[derive(Debug, PartialEq, Eq)]
pub struct LaunchOption {
    pub id: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
    pub control: OptionControl,
    /// Switches it owns; with `takes_value` each is followed by its value on the next line.
    pub switches: &'static [&'static str],
    pub takes_value: bool,
    pub choices: &'static [OptionChoice],
}

pub static UNITY_DISPLAY: LaunchOption = LaunchOption {
    id: "unity-display",
    label: "Display",
    hint: "Unity games remember the last mode they ran in. This overrides it at launch.",
    control: OptionControl::Select,
    switches: &["-screen-fullscreen"],
    takes_value: true,
    choices: &[
        OptionChoice { label: "Game's setting", lines: &[] },
        OptionChoice { label: "Fullscreen", lines: &["-screen-fullscreen", "1"] },
        OptionChoice { label: "Windowed", lines: &["-screen-fullscreen", "0"] },
    ],
};

pub static UNITY_GRAPHICS: LaunchOption = LaunchOption {
    id: "unity-graphics",
    label: "Graphics API",
    hint: "Try another one if the game crashes at start or shows a black screen.",
    control: OptionControl::Select,
    switches: &["-force-d3d11", "-force-d3d12", "-force-vulkan", "-force-glcore"],
    takes_value: false,
    choices: &[
        OptionChoice { label: "Game's default", lines: &[] },
        OptionChoice { label: "Direct3D 11", lines: &["-force-d3d11"] },
        OptionChoice { label: "Direct3D 12", lines: &["-force-d3d12"] },
        OptionChoice { label: "Vulkan", lines: &["-force-vulkan"] },
        OptionChoice { label: "OpenGL", lines: &["-force-glcore"] },
    ],
};

pub static NWJS_SOFTWARE: LaunchOption = LaunchOption {
    id: "nwjs-software",
    label: "Software rendering",
    hint: "Draws without the GPU. Slower, but can fix a black or flickering screen.",
    control: OptionControl::Switch,
    switches: &["--disable-gpu"],
    takes_value: false,
    choices: &[OptionChoice { label: "Off", lines: &[] }, OptionChoice { label: "On", lines: &["--disable-gpu"] }],
};

/// The launch settings Aperto knows for a game of this kind and engine.
pub fn launch_options(kind: Kind, engine: Option<Engine>) -> Vec<&'static LaunchOption> {
    match (kind, engine) {
        (Kind::Nwjs, _) => vec![&NWJS_SOFTWARE],
        // The graphics switches name Windows APIs; Mac builds only take the display one.
        (Kind::Windows, Some(Engine::Unity)) => vec![&UNITY_DISPLAY, &UNITY_GRAPHICS],
        (_, Some(Engine::Unity)) => vec![&UNITY_DISPLAY],
        _ => vec![],
    }
}

/// Indexes of the lines that belong to `option`, including malformed `-switch value` ones.
fn owned_lines(option: &LaunchOption, lines: &[&str]) -> Vec<usize> {
    let mut owned = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index].trim();
        if option.switches.contains(&line) {
            owned.push(index);
            let value = lines.get(index + 1).map(|value| value.trim()).unwrap_or_default();
            if option.takes_value && !value.is_empty() && !value.starts_with('-') {
                index += 1;
                owned.push(index);
            }
        } else if option
            .switches
            .iter()
            .any(|name| line.starts_with(&format!("{name} ")) || line.starts_with(&format!("{name}=")))
        {
            owned.push(index);
        }
        index += 1;
    }
    owned
}

/// The choice the flags text makes for `option`, or `None` ("Custom") when it matches none.
pub fn chosen_option(option: &LaunchOption, text: &str) -> Option<usize> {
    let lines: Vec<&str> = text.split('\n').collect();
    let owned: Vec<&str> = owned_lines(option, &lines).into_iter().map(|index| lines[index].trim()).collect();
    option.choices.iter().position(|choice| choice.lines == owned.as_slice())
}

/// The flags text with `option` set to `choice`: its old lines go, the new ones are appended.
pub fn choose_option(option: &LaunchOption, text: &str, choice: usize) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let owned = owned_lines(option, &lines);
    let mut kept: Vec<&str> =
        lines.iter().enumerate().filter(|(index, _)| !owned.contains(index)).map(|(_, line)| *line).collect();
    while kept.last().is_some_and(|line| line.trim().is_empty()) {
        kept.pop();
    }
    kept.extend(option.choices[choice].lines);
    kept.join("\n")
}

/// Games per tag color lookup, for views that render many rows.
pub fn tag_color_map(library: &Library) -> HashMap<String, TagColor> {
    library.tag_colors.as_ref().map(|colors| colors.clone().into_iter().collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(name: &str, tags: &[&str]) -> Game {
        Game {
            id: name.into(),
            folder: format!("/games/{name}"),
            root: format!("/games/{name}"),
            name: name.into(),
            tags: tags.iter().map(|tag| tag.to_string()).collect(),
            added_at: "2026-01-01T00:00:00.000Z".into(),
            ..Game::default()
        }
    }

    fn launch(game_id: &str, minutes: i64, outcome: Outcome) -> Launch {
        let start = parse_iso("2026-10-20T10:00:00.000Z").unwrap();
        let end = chrono::DateTime::from_timestamp_millis(start + minutes * 60_000).unwrap();
        Launch {
            id: "l".into(),
            game_id: game_id.into(),
            runtime: "0.100.0".into(),
            started_at: "2026-10-20T10:00:00.000Z".into(),
            flags: vec![],
            sandboxed: None,
            ended_at: Some(end.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)),
            outcome,
            detail: String::new(),
            log: String::new(),
            extra: Extra::new(),
        }
    }

    const FIXTURE: &str = r#"{
  "version": 1,
  "games": [
    {
      "id": "0c7b4a4e-7d2b-4e43-9c41-3f1f2a6b9d10",
      "folder": "/Games/Moon Road v1.0.2",
      "root": "/Games/Moon Road v1.0.2/www",
      "name": "Moon Road",
      "tags": ["rpg", "horror"],
      "favorite": true,
      "artwork": "aperto-image://0c7b4a4e-7d2b-4e43-9c41-3f1f2a6b9d10/icon.png?v=0123456789abcdef",
      "customIcon": false,
      "runtime": "0.100.0",
      "flags": ["--disable-gpu"],
      "addedAt": "2026-01-01T00:00:00.000Z",
      "lastPlayed": "2026-10-20T10:00:00.000Z",
      "plays": 3,
      "playtime": 5400.25,
      "removed": false,
      "links": { "f95": { "id": "2", "title": "Moon Road" }, "epic": { "id": "x", "title": "Later" } },
      "update": { "installed": "1.0.2", "latest": "v1.1", "checkedAt": "2026-10-27T00:00:00.000Z" },
      "futureGameField": { "nested": [1, 2] }
    },
    {
      "id": "6a1f0d3e-58a4-4d8f-9a55-2b8f8f2b7c11",
      "folder": "/Games/Ember",
      "root": "/Games/Ember",
      "name": "Ember",
      "tags": [],
      "artwork": null,
      "runtime": null,
      "flags": ["-screen-fullscreen", "1"],
      "addedAt": "2026-02-01T00:00:00.000Z",
      "lastPlayed": null,
      "playtime": 120,
      "removed": true,
      "kind": "windows",
      "executable": "/Games/Ember/Ember.exe",
      "wrapper": "Games",
      "steam": { "appId": "20", "bottle": "Steam", "installdir": "Ember", "client": "/b/steam.exe" },
      "highResolution": true,
      "pixelFix": false,
      "sandbox": false
    }
  ],
  "runtimes": [{ "version": "0.100.0", "installedAt": "2026-01-01T00:00:00.000Z", "sha256": "ab" }],
  "launches": [
    {
      "id": "c1",
      "gameId": "0c7b4a4e-7d2b-4e43-9c41-3f1f2a6b9d10",
      "runtime": "0.100.0",
      "startedAt": "2026-10-20T10:00:00.000Z",
      "flags": [],
      "sandboxed": true,
      "endedAt": "2026-10-20T11:00:00.000Z",
      "outcome": "ended",
      "detail": "Process exited with code 0.",
      "log": ""
    }
  ],
  "backups": [{ "gameId": "0c7b4a4e-7d2b-4e43-9c41-3f1f2a6b9d10", "original": "a", "lastWritten": "b", "pending": null }],
  "gamesFolder": "/Games",
  "defaultWrapper": "Games",
  "terminal": "com.mitchellh.ghostty",
  "hooks": { "appStart": "echo hi" },
  "updatesCheckedAt": "2026-10-27T00:00:00.000Z",
  "blockedTags": ["3d"],
  "linkSites": ["steam", "f95"],
  "hiddenAgents": ["pi"],
  "adultContent": true,
  "itchUser": { "id": "1", "name": "me" },
  "tagColors": { "rpg": "red", "horror": "violet" },
  "futureTopLevel": "kept"
}"#;

    #[test]
    fn a_library_round_trips_including_fields_aperto_does_not_know() {
        let library = decode(FIXTURE).unwrap();
        assert_eq!(library.games[1].kind(), Kind::Windows);
        assert!(!library.games[1].sandbox_on() && library.games[0].sandbox_on());
        assert_eq!(library.extra["futureTopLevel"], "kept");
        assert_eq!(library.games[0].extra["futureGameField"]["nested"][1], 2);
        assert_eq!(library.games[0].links.as_ref().unwrap().extra["epic"]["title"], "Later");
        let written = encode(&library);
        assert_eq!(decode(&written).unwrap(), library);
        // Same JSON as the fixture, key for key (no optional nulls in the fixture to drop).
        let expected: Value = serde_json::from_str(FIXTURE).unwrap();
        let actual: Value = serde_json::from_str(&written).unwrap();
        assert_eq!(actual, expected);
        assert!(written.contains("\"playtime\": 120,"), "whole seconds stay integers");
        assert!(!written.ends_with('\n'));
    }

    #[test]
    fn only_version_1_loads() {
        let error = decode(r#"{"version":2,"games":[],"runtimes":[],"launches":[],"backups":[]}"#);
        assert!(error.is_err());
        assert!(decode(r#"{"version":1,"games":[],"runtimes":[],"launches":[],"backups":[]}"#).is_ok());
    }

    #[test]
    fn moves_the_old_source_and_the_update_checks_thread_into_links() {
        let update =
            serde_json::json!({ "installed": "1.0", "latest": "1.1", "checkedAt": "2026-01-01T00:00:00.000Z" });
        let mut with_thread = update.clone();
        with_thread["thread"] = "9".into();
        with_thread["title"] = "Game".into();
        let migrated = migrate_library(serde_json::json!({ "games": [
            { "id": "a", "source": { "site": "steam", "id": "7", "title": "Game" } },
            { "id": "b", "update": with_thread },
            { "id": "c", "source": { "site": "f95", "id": "3", "title": "Old" }, "update": { "thread": "4" } },
            { "id": "d" },
        ]}));
        assert_eq!(
            migrated["games"],
            serde_json::json!([
                { "id": "a", "links": { "steam": { "id": "7", "title": "Game" } } },
                { "id": "b", "update": with_thread, "links": { "f95": { "id": "9", "title": "Game" } } },
                { "id": "c", "update": { "thread": "4" }, "links": { "f95": { "id": "3", "title": "Old" } } },
                { "id": "d" },
            ])
        );
    }

    #[test]
    fn migration_leftovers_are_not_written_back() {
        let text = FIXTURE.replace(
            r#""update": { "installed": "1.0.2""#,
            r#""source": { "site": "steam", "id": "7", "title": "S" }, "update": { "thread": "2", "title": "T", "installed": "1.0.2""#,
        );
        let written = encode(&decode(&text).unwrap());
        assert!(!written.contains("\"source\"") && !written.contains("\"thread\""));
        assert!(written.contains("\"steam\": {\n"));
    }

    #[test]
    fn stores_tags_as_normalized_distinct_values() {
        assert_eq!(normalize_tags(&[" Adventure, unfinished, ADVENTURE, , "]), ["adventure", "unfinished"]);
        assert_eq!(normalize_tags(&["RPG  Maker", "a, b", "rpg maker"]), ["rpg maker", "a", "b"]);
    }

    #[test]
    fn compares_runtime_versions_numerically_and_validates_argument_boundaries() {
        assert_eq!(compare_versions("0.100.0", "0.99.1"), Ordering::Greater);
        assert_eq!(parse_flags("--disable-gpu\n--use-angle=metal").unwrap(), ["--disable-gpu", "--use-angle=metal"]);
        let error = |text| parse_flags(text).unwrap_err().to_string();
        assert_eq!(error("--user-data-dir=/tmp/shared"), "--user-data-dir is controlled by Aperto.");
        assert_eq!(error("--disable-gpu\n--disable-gpu"), "Specify --disable-gpu only once.");
        assert!(error("--disable-gpu && touch /tmp/unwanted").contains("one switch"));
        assert!(parse_arguments(&"x".repeat(1001)).is_err());
        assert_eq!(parse_arguments(" -a \n\n 1 ").unwrap(), ["-a", "1"]);
    }

    fn filtered_names(games: &[Game], filters: &Filters, search: &str) -> Vec<String> {
        let now = parse_iso("2026-10-26T12:00:00.000Z").unwrap();
        let running = vec!["Ember".to_string()];
        let missing = vec!["Grpg Quest".to_string()];
        games
            .iter()
            .filter(|game| matches_game(game, filters, search, &running, &missing, now))
            .map(|game| game.name.clone())
            .collect()
    }

    fn filter_games() -> Vec<Game> {
        let mut moon = game("Moon Road", &["rpg", "horror"]);
        moon.last_played = Some("2026-10-20T00:00:00.000Z".into());
        let mut quest = game("Grpg Quest", &["puzzle"]);
        quest.kind = Some(Kind::Windows);
        quest.favorite = Some(true);
        let mut ember = game("Ember", &["rpg maker", "rpg"]);
        ember.kind = Some(Kind::Mac);
        ember.last_played = Some("2026-01-01T00:00:00.000Z".into());
        vec![moon, quest, ember]
    }

    #[test]
    fn counts_tags_across_the_library_most_used_first() {
        let counts = tag_counts(&filter_games());
        let expected = [("rpg", 2), ("horror", 1), ("puzzle", 1), ("rpg maker", 1)];
        assert_eq!(counts, expected.map(|(tag, n)| (tag.to_string(), n)));
    }

    #[test]
    fn matches_plain_search_words_against_names_only_and_tag_terms_against_tags() {
        let games = filter_games();
        assert_eq!(
            parse_search(r#"moon tag:RPG tag:"rpg maker""#),
            Search { name: "moon".into(), tags: vec!["rpg".into(), "rpg maker".into()] }
        );
        let none = Filters::default();
        assert_eq!(filtered_names(&games, &none, "rpg"), ["Grpg Quest"]);
        assert_eq!(filtered_names(&games, &none, "tag:rpg"), ["Moon Road", "Ember"]);
        assert_eq!(filtered_names(&games, &none, "tag:hor"), ["Moon Road"]);
        assert_eq!(filtered_names(&games, &none, r#"tag:"rpg maker""#), ["Ember"]);
    }

    #[test]
    fn requires_every_tag_and_status_and_any_one_type_and_hides_excluded_tags() {
        let games = filter_games();
        let with = |f: fn(&mut Filters)| {
            let mut filters = Filters::default();
            f(&mut filters);
            filtered_names(&games, &filters, "")
        };
        assert_eq!(with(|f| f.tags = vec!["rpg".into(), "horror".into()]), ["Moon Road"]);
        assert_eq!(with(|f| f.kinds = vec![Kind::Windows, Kind::Mac]), ["Grpg Quest", "Ember"]);
        assert_eq!(with(|f| f.statuses = vec![Status::Recent]), ["Moon Road"]);
        assert_eq!(with(|f| f.statuses = vec![Status::Unplayed, Status::Missing]), ["Grpg Quest"]);
        assert_eq!(with(|f| f.statuses = vec![Status::Favorite]), ["Grpg Quest"]);
        assert_eq!(
            with(|f| {
                f.tags = vec!["rpg".into()];
                f.statuses = vec![Status::Running];
            }),
            ["Ember"]
        );
        assert_eq!(
            with(|f| {
                f.tags = vec!["rpg".into()];
                f.excluded_tags = vec!["horror".into()];
            }),
            ["Ember"]
        );
    }

    #[test]
    fn sorts_favorites_first_then_by_the_chosen_order_with_the_name_breaking_ties() {
        let mut moon = game("Moon Road", &[]);
        moon.last_played = Some("2026-10-20T00:00:00.000Z".into());
        moon.added_at = "2026-03-01T00:00:00.000Z".into();
        let mut quest = game("Grpg Quest", &[]);
        quest.favorite = Some(true);
        let mut ember = game("Ember", &[]);
        ember.last_played = Some("2026-01-01T00:00:00.000Z".into());
        ember.plays = Some(5);
        let games = [moon, quest, ember, game("Ash", &[])];
        let history: Vec<Launch> = (0..6).map(|_| launch("Moon Road", 1, Outcome::Ended)).collect();
        let sorted = |order, reversed, launches: &[Launch]| -> Vec<String> {
            sort_games(&games, Sort { order, reversed }, launches).into_iter().map(|g| g.name.clone()).collect()
        };
        assert_eq!(sorted(SortOrder::Name, false, &[]), ["Grpg Quest", "Ash", "Ember", "Moon Road"]);
        assert_eq!(sorted(SortOrder::LastPlayed, false, &[]), ["Grpg Quest", "Moon Road", "Ember", "Ash"]);
        assert_eq!(sorted(SortOrder::Added, false, &[]), ["Grpg Quest", "Moon Road", "Ash", "Ember"]);
        assert_eq!(sorted(SortOrder::Plays, false, &history), ["Grpg Quest", "Moon Road", "Ember", "Ash"]);
        assert_eq!(sorted(SortOrder::Name, true, &[]), ["Grpg Quest", "Moon Road", "Ember", "Ash"]);
        assert_eq!(sorted(SortOrder::LastPlayed, true, &[]), ["Grpg Quest", "Ember", "Moon Road", "Ash"]);
        assert_eq!(sorted(SortOrder::Plays, true, &history), ["Grpg Quest", "Ash", "Ember", "Moon Road"]);
    }

    #[test]
    fn totals_playtime_from_the_stored_count_or_else_the_finished_launches() {
        let mut running = launch("Ember", 0, Outcome::Running);
        running.ended_at = None;
        let history = [
            launch("Ember", 30, Outcome::Ended),
            launch("Ember", 15, Outcome::Ended),
            launch("Ember", 600, Outcome::Interrupted),
            running,
            launch("Ash", 90, Outcome::Ended),
        ];
        assert_eq!(playtime(&game("Ember", &[]), &history), 45.0 * 60.0);
        let mut stored = game("Ember", &[]);
        stored.playtime = Some(7.0);
        assert_eq!(playtime(&stored, &history), 7.0);
    }

    #[test]
    fn launch_options_follow_the_flags_text_and_keep_other_lines() {
        assert!(launch_options(Kind::Windows, None).is_empty());
        assert_eq!(launch_options(Kind::Mac, Some(Engine::Unity)), [&UNITY_DISPLAY]);
        assert_eq!(launch_options(Kind::Nwjs, None), [&NWJS_SOFTWARE]);
        let (display, graphics) = (&UNITY_DISPLAY, &UNITY_GRAPHICS);
        let mut text = "-popupwindow\n".to_string();
        assert_eq!(chosen_option(display, &text), Some(0));
        text = choose_option(display, &text, 1);
        assert_eq!(text, "-popupwindow\n-screen-fullscreen\n1");
        assert_eq!(chosen_option(display, &text), Some(1));
        text = choose_option(graphics, &text, 3);
        text = choose_option(display, &text, 2);
        assert_eq!(text, "-popupwindow\n-force-vulkan\n-screen-fullscreen\n0");
        assert_eq!(chosen_option(graphics, &text), Some(3));
        text = choose_option(graphics, &choose_option(display, &text, 0), 0);
        assert_eq!(text, "-popupwindow");
        // Unknown values and one-line pairs are custom, and replaced on change.
        assert_eq!(chosen_option(display, "-screen-fullscreen\n2"), None);
        assert_eq!(chosen_option(display, "-screen-fullscreen 0"), None);
        assert_eq!(chosen_option(graphics, "-force-d3d11\n-force-vulkan"), None);
        assert_eq!(choose_option(display, "-screen-fullscreen 0\n-x", 1), "-x\n-screen-fullscreen\n1");
    }

    #[test]
    fn drops_versions_notes_and_release_words_from_search_names() {
        assert_eq!(search_name("Winter Memories v1.08"), "Winter Memories");
        assert_eq!(search_name("Breakthru (Steam - R18)"), "Breakthru");
        assert_eq!(search_name("Five Nights with Maids ver1.03 - EN"), "Five Nights with Maids");
        assert_eq!(
            search_name("That Time I Got Reincarnated as a Demon Hand v2026-01-31"),
            "That Time I Got Reincarnated as a Demon Hand"
        );
        assert_eq!(search_name("Elf Girl Pinball DLC1"), "Elf Girl Pinball");
    }

    #[test]
    fn matches_the_same_title_or_a_store_title_with_a_subtitle_the_name_leaves_out() {
        assert!(title_matches("SummerClover v1.11", "Summer Clover"));
        assert!(title_matches("Take Me To The Dungeon v1.7.6", "Take Me To The Dungeon!!"));
        assert!(title_matches("Nightmare Knight", "Nightmare Knight ~Sacred Maiden & Fallen Magic~"));
        assert!(!title_matches("Lunar Mirror - The Pavilion of Desire", "Lunar Mirror"));
        assert!(!title_matches("Ark Mobius", "Ark"));
    }

    #[test]
    fn compares_the_version_like_part_of_labels() {
        use Ordering::*;
        assert_eq!(compare_game_versions("v2.3", "2.2"), Some(Greater));
        assert_eq!(compare_game_versions("v1.0.10", "1.0.9"), Some(Greater));
        assert_eq!(compare_game_versions("1.18c", "1.18b"), Some(Greater));
        assert_eq!(compare_game_versions("1.0.1", "1.0"), Some(Greater));
        assert_eq!(compare_game_versions("Ch.3 v0.5", "0.5"), Some(Equal));
        assert_eq!(compare_game_versions("2026-02-14", "2026.01.31"), Some(Greater));
        assert_eq!(compare_game_versions("Final", "1.0"), None);
        // The same day with a two-digit year, and words after the version.
        assert_eq!(compare_game_versions("v2025-12-19 + DLC 1-3", "25.12.19"), Some(Equal));
        assert_eq!(compare_game_versions("2025.12.20", "25.12.19"), Some(Greater));
    }

    #[test]
    fn takes_the_copys_version_that_matches_the_thread_else_the_newest() {
        let mut game = game("Handyman Fantasy v2025.12.19", &[]);
        game.folder = "/games/Handyman_Fantasy_v25.12.19".into();
        assert_eq!(installed_version(&game, Some("v2025-12-19 + DLC 1-3")).as_deref(), Some("2025.12.19"));
        game.name = "Moon v1.10".into();
        game.folder = "/games/Moon v1.9".into();
        assert_eq!(installed_version(&game, None).as_deref(), Some("1.10"));
    }

    #[test]
    fn flags_an_update_only_when_both_versions_are_known_and_the_threads_is_newer() {
        let with = |installed: Option<&str>| {
            let mut game = game("A", &[]);
            game.update = Some(Update {
                installed: installed.map(String::from),
                latest: "v2.2".into(),
                checked_at: "2026-10-27T00:00:00.000Z".into(),
                site: None,
            });
            update_available(&game)
        };
        assert!(with(Some("2.1")));
        assert!(!with(Some("2.2")));
        assert!(!with(None));
        assert!(!update_available(&game("A", &[])));
    }

    #[test]
    fn reads_versions_from_folder_names_but_not_catalogue_numbers() {
        assert_eq!(versions_in(&["Rinas_Train-1.18c", "www"]), ["1.18c"]);
        assert_eq!(versions_in(&["072 Moon Road v1.0.4"]), ["1.0.4"]);
        assert_eq!(versions_in(&["Five Nights ver1.03", "Build.14407700"]), ["1.03", "14407700"]);
        assert_eq!(versions_in(&["Demon Hand 2026-01-31"]), ["2026-01-31"]);
        assert!(versions_in(&["072 Moon Road", "Game"]).is_empty());
    }

    #[test]
    fn knows_games_a_steam_client_installed_not_ones_only_linked_to_steam() {
        let mut links = Links::default();
        links.set(Site::Steam, Some(Link { id: "10".into(), title: "Space Game".into() }));
        let mut mac = game("Space", &[]);
        mac.kind = Some(Kind::Mac);
        mac.links = Some(links);
        mac.root = "/Users/me/Library/Application Support/Steam/steamapps/common/Space/Space.app".into();
        assert_eq!(steam_app(&mac).as_deref(), Some("10"));
        mac.root = "/Applications/Space.app".into();
        assert_eq!(steam_app(&mac), None);
        let mut bottle = game("Space", &[]);
        bottle.kind = Some(Kind::Windows);
        bottle.steam = Some(SteamInstall {
            app_id: "20".into(),
            bottle: "Steam".into(),
            installdir: "Space".into(),
            client: "steam.exe".into(),
        });
        assert_eq!(steam_app(&bottle).as_deref(), Some("20"));
    }

    #[test]
    fn hides_f95zone_and_dlsite_until_adult_content_is_on_keeping_the_saved_choice() {
        let mut library = Library::new();
        assert_eq!(available_sites(&library), [Site::Steam, Site::Gog, Site::Itch]);
        library.link_sites = Some(vec![Site::F95, Site::Steam, Site::Dlsite]);
        assert_eq!(shown_sites(&library), [Site::Steam]);
        assert_eq!(shown_stores(&library).len(), 4);
        let mut links = Links::default();
        links.set(Site::F95, Some(Link { id: "1".into(), title: "A".into() }));
        links.set(Site::Steam, Some(Link { id: "2".into(), title: "A".into() }));
        let mut linked = game("A", &[]);
        linked.links = Some(links);
        assert_eq!(linked_sites(&linked, Some(&library)), [Site::Steam]);
        library.adult_content = Some(true);
        assert_eq!(shown_sites(&library), [Site::Steam, Site::F95, Site::Dlsite]);
        assert_eq!(linked_sites(&linked, Some(&library)), [Site::Steam, Site::F95]);
        assert_eq!(shown_stores(&library).len(), 5);
    }

    #[test]
    fn prefers_the_games_own_place_and_hides_hidden_agents() {
        let mut library = Library::new();
        library.default_wrapper = Some("Games".into());
        let mut own = game("A", &[]);
        own.bottle = Some("Steam".into());
        assert_eq!(runs_in(Some(&own), &library).unwrap().label(), "CrossOver · Steam");
        assert_eq!(runs_in(Some(&game("B", &[])), &library).unwrap().label(), "Sikarugir · Games");
        assert_eq!(runs_in(None, &Library::new()), None);
        let agents =
            [Agent { id: "claude".into(), name: "Claude Code".into() }, Agent { id: "pi".into(), name: "Pi".into() }];
        library.hidden_agents = Some(vec!["pi".into()]);
        assert_eq!(shown_agents(&agents, &library), [agents[0].clone()]);
    }

    #[test]
    fn formats_sizes_and_durations_like_the_electron_app() {
        assert_eq!(format_size(1_250_000_000), "1.3 GB");
        assert_eq!(format_size(200_000), "1 MB");
        assert_eq!(format_size(12_400_000), "12 MB");
        assert_eq!(format_seconds(45.4), "45s");
        assert_eq!(format_seconds(12.0 * 60.0), "12m");
        assert_eq!(format_seconds(3.0 * 3600.0 + 5.0 * 60.0), "3h 5m");
    }
}
