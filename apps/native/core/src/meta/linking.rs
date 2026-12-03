//! Searching store pages, linking games, Find tags and Re-add tags (spec: metadata.md §3, §5,
//! §6). Owner: meta. Every F95zone request goes through `stores::f95`.

use super::artwork::{self, ArtworkSource};
use super::updates::shared;
use crate::Aperto;
use crate::error::{Result, anyhow, bail};
use crate::model::{self, Game, Library, Link, Site, Slot};
use crate::{net, stores};
use regex::Regex;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

/// A store page that may be the library game.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MetadataMatch {
    pub site: Site,
    pub id: String,
    pub title: String,
    /// Developer (GOG, itch.io, DLsite).
    pub detail: String,
    /// Current version (F95zone only).
    pub version: Option<String>,
    pub cover: Option<String>,
    /// Wide header image, when the search result has one.
    pub banner: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MetadataDetails {
    /// Normalized.
    pub tags: Vec<String>,
    pub banner: Option<String>,
}

/// What "Link" applies from the link dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApplyMetadata {
    pub id: String,
    pub site: Site,
    pub match_id: String,
    pub title: String,
    /// New tags the user chose (blocked ones are dropped).
    pub tags: Vec<String>,
    /// Banner URL to download and set first.
    pub banner: Option<String>,
    /// F95zone's latest version, for the update record.
    pub version: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AutoTagReport {
    pub tagged: Vec<String>,
    pub unmatched: Vec<String>,
    pub banners: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RefillReport {
    /// `(name, tags added)`.
    pub refilled: Vec<(String, usize)>,
    pub failed: Vec<String>,
}

/// Searches one site, or every site (steam, gog, dlsite, itch). Empty query: `[]`. F95zone is
/// searched only on its own ([`find_metadata`]).
pub fn search(query: &str, site: Option<Site>) -> Vec<MetadataMatch> {
    if query.trim().is_empty() {
        return Vec::new();
    }
    let sites = match site {
        Some(site) => vec![site],
        None => vec![Site::Steam, Site::Gog, Site::Dlsite, Site::Itch],
    };
    parallel(&sites, |site| search_site(*site, query)).into_iter().flatten().collect()
}

fn search_site(site: Site, query: &str) -> Vec<MetadataMatch> {
    match site {
        Site::Steam => search_steam(query),
        Site::Gog => search_gog(query),
        Site::Itch => search_itch(query),
        Site::Dlsite => search_dlsite(query),
        Site::F95 => Vec::new(),
    }
}

/// The link dialog's search: `query`, else `search_name(game.name)`.
pub fn find_metadata(core: &Aperto, id: &str, query: Option<&str>, site: Option<Site>) -> Result<Vec<MetadataMatch>> {
    let game = core.game(id)?;
    let query = query.map(String::from).unwrap_or_else(|| model::search_name(&game.name));
    if site == Some(Site::F95) {
        return search_f95(core, &query);
    }
    Ok(search(&query, site))
}

/// F95zone: the thread of a pasted link, which works signed out too, else its search (signed
/// in only).
fn search_f95(core: &Aperto, query: &str) -> Result<Vec<MetadataMatch>> {
    if let Some(id) = stores::f95::thread_from_link(query) {
        let details = stores::f95::details(core, &id)?;
        return Ok(vec![MetadataMatch {
            site: Site::F95,
            id,
            title: details.name,
            detail: String::new(),
            version: details.version,
            cover: details.cover,
            banner: None,
        }]);
    }
    if query.trim().is_empty() {
        return Ok(Vec::new());
    }
    Ok(stores::f95::search(core, query)?.into_iter().map(f95_hit).collect())
}

/// Tags and banner of a store page.
pub fn details(core: &Aperto, site: Site, id: &str) -> Result<MetadataDetails> {
    match site {
        Site::Steam => steam_details(id),
        Site::Gog => gog_details(id),
        Site::Itch => itch_details(id),
        Site::Dlsite => dlsite_details(id),
        Site::F95 => {
            let details = stores::f95::details(core, id)?;
            Ok(MetadataDetails { tags: details.tags, banner: details.cover })
        }
    }
}

pub fn apply_metadata(core: &Aperto, apply: ApplyMetadata) -> Result<()> {
    let game = core.game(&apply.id)?;
    if let Some(banner) = &apply.banner {
        artwork::save_image(core, &game, Slot::Banner, ArtworkSource::Url(banner.clone()))?;
    }
    core.store.update(|library| {
        let tags = with_tags(library, &apply.id, &apply.tags)?;
        let current = listed_mut(library, &apply.id)?;
        if apply.site == Site::F95 {
            // The thread's version, as automatic matching records it; without one (F95zone's
            // library API off), a different thread's update is stale until the next check.
            let other = current.link(Site::F95).map(|link| link.id.as_str()) != Some(apply.match_id.as_str());
            // A game from itch.io keeps itch.io's version.
            let from_itch = current.update.as_ref().is_some_and(|update| update.site() == Site::Itch);
            if let Some(latest) = apply.version.clone().filter(|_| !from_itch) {
                current.update = Some(super::updates::update_record(current, latest, Site::F95));
            } else if other && !from_itch {
                current.update = None;
            }
            current.extra.remove(F95_UNLINKED);
        }
        current.tags = tags;
        let link = Link { id: apply.match_id.clone(), title: apply.title.clone() };
        current.links.get_or_insert_default().set(apply.site, Some(link));
        Ok(())
    })
}

/// Set on a game whose F95zone link the user removed: it isn't linked again by its name
/// (f95-library-api.md §4.5, §6.2).
const F95_UNLINKED: &str = "f95Unlinked";

pub(super) fn f95_unlinked(game: &Game) -> bool {
    game.extra.contains_key(F95_UNLINKED)
}

/// Removes one link, and the version check that came from it; unlinking F95zone also stops
/// matching it by name.
pub fn unlink(core: &Aperto, id: &str, site: Site) -> Result<()> {
    core.game(id)?;
    core.store.update(|library| {
        let game = listed_mut(library, id)?;
        if let Some(links) = &mut game.links {
            links.set(site, None);
        }
        if game.update.as_ref().is_some_and(|update| update.site() == site) {
            game.update = None;
        }
        if site == Site::F95 {
            game.extra.insert(F95_UNLINKED.into(), true.into());
        }
        Ok(())
    })
}

/// The page URL of a linked site, or "This game is not linked to <Site>." The app opens it.
pub fn open_source(core: &Aperto, id: &str, site: Site) -> Result<String> {
    let game = core.game(id)?;
    let Some(link) = game.link(site) else {
        bail!("This game is not linked to {}.", site.label());
    };
    Ok(model::source_url(site, &link.id))
}

/// "Find tags": links unlinked games by exact title on the shown sites, fills tags and banners.
/// One run at a time; overlapping calls share it.
pub fn auto_tag(core: &Aperto) -> Result<AutoTagReport> {
    shared(&core.updates.tagging, || {
        let mut report = AutoTagReport::default();
        let library = core.library();
        for game in library.listed() {
            let sites = model::linked_sites(game, Some(&library));
            if let Some(&site) = sites.first() {
                tag_linked(core, game, site, &mut report);
                continue;
            }
            let shown = model::shown_sites(&library);
            if shown.is_empty() {
                continue;
            }
            let query = model::search_name(&game.name);
            let matches = parallel(&shown, |site| match site {
                Site::F95 if !f95_unlinked(game) => f95_match(core, &game.name).into_iter().collect(),
                site => search_site(*site, &query),
            });
            // F95zone's match already passed its own exact-name rule.
            let found = matches
                .into_iter()
                .flatten()
                .find(|item| item.site == Site::F95 || model::title_matches(&game.name, &item.title));
            let Some((found, details)) =
                found.and_then(|item| details(core, item.site, &item.id).ok().map(|d| (item, d)))
            else {
                report.unmatched.push(game.name.clone());
                continue;
            };
            // A banner the user chose stays; games without one get the store's.
            if game.banner.is_none()
                && let Some(banner) = details.banner.clone().or(found.banner.clone())
                && banner_from(core, game, banner)
            {
                report.banners.push(game.name.clone());
            }
            let link = Link { id: found.id.clone(), title: found.title.clone() };
            if add_found(core, game, &details.tags, Some((found.site, link, found.version.clone()))) {
                report.tagged.push(game.name.clone());
            }
        }
        Ok(report)
    })
}

/// A linked game: tags from its first linked page when it has none, and that page's banner
/// when it has none. No search.
fn tag_linked(core: &Aperto, game: &Game, site: Site, report: &mut AutoTagReport) {
    let id = &game.link(site).expect("linked").id;
    let mut fetched = None;
    if game.tags.is_empty() {
        fetched = Some(details(core, site, id).ok());
        if let Some(Some(found)) = &fetched
            && !found.tags.is_empty()
            && add_found(core, game, &found.tags, None)
        {
            report.tagged.push(game.name.clone());
        }
    }
    if game.banner.is_some() {
        return;
    }
    let found = fetched.unwrap_or_else(|| details(core, site, id).ok());
    if let Some(banner) = found.and_then(|found| found.banner)
        && banner_from(core, game, banner)
    {
        report.banners.push(game.name.clone());
    }
}

/// The F95zone thread a game links to automatically (signed in only); failures are only logged.
fn f95_match(core: &Aperto, name: &str) -> Option<MetadataMatch> {
    let hit = stores::f95::match_thread(core, name)
        .inspect_err(|error| log::warn!("Could not look up {name} on F95zone: {error:#}"))
        .ok()??;
    Some(f95_hit(hit))
}

fn f95_hit(hit: stores::f95::Hit) -> MetadataMatch {
    MetadataMatch {
        site: Site::F95,
        id: hit.thread_id,
        title: hit.name,
        detail: hit.developer,
        version: hit.version,
        cover: None,
        banner: None,
    }
}

/// Sets a found banner; failures are only logged (Find tags goes on).
fn banner_from(core: &Aperto, game: &Game, url: String) -> bool {
    match artwork::save_image(core, game, Slot::Banner, ArtworkSource::Url(url)) {
        Ok(()) => true,
        Err(error) => {
            log::warn!("Could not set the banner of {}: {error:#}", game.name);
            false
        }
    }
}

/// "Re-add missing tags" from every linked page.
pub fn refill_tags(core: &Aperto) -> Result<RefillReport> {
    shared(&core.updates.refilling, || {
        let mut report = RefillReport::default();
        let library = core.library();
        for game in library.listed() {
            let mut found = Vec::new();
            let mut failed = false;
            for site in model::linked_sites(game, Some(&library)) {
                match details(core, site, &game.link(site).expect("linked").id) {
                    Ok(details) => found.extend(details.tags),
                    Err(_) => failed = true,
                }
            }
            if failed {
                report.failed.push(game.name.clone());
            }
            let added = core.store.read(|library| {
                let current = library.game(&game.id)?;
                let tags = with_tags(library, &game.id, &found).ok()?;
                Some(tags.len().saturating_sub(current.tags.len()))
            });
            let Some(added) = added.filter(|added| *added > 0) else { continue };
            if add_found(core, game, &found, None) {
                report.refilled.push((game.name.clone(), added));
            }
        }
        Ok(report)
    })
}

/// Adds found tags (and a link, with the F95zone version it gave) to a game of a Find tags or
/// Re-add tags run; a game removed meanwhile, or a failed write, is skipped (and logged) so the
/// run goes on.
fn add_found(core: &Aperto, game: &Game, tags: &[String], link: Option<(Site, Link, Option<String>)>) -> bool {
    let added = core.store.update(|library| {
        let tags = with_tags(library, &game.id, tags)?;
        let current = listed_mut(library, &game.id)?;
        current.tags = tags;
        if let Some((site, link, version)) = link {
            if site == Site::F95 && current.update.as_ref().is_none_or(|update| update.site() == Site::F95) {
                current.update = version.map(|latest| super::updates::update_record(current, latest, Site::F95));
            }
            current.links.get_or_insert_default().set(site, Some(link));
        }
        Ok(())
    });
    if let Err(error) = &added {
        log::warn!("Could not add tags to {}: {error:#}", game.name);
    }
    added.is_ok()
}

/// The game's tags plus `more`, through `allowed_tags`.
fn with_tags(library: &Library, id: &str, more: &[String]) -> Result<Vec<String>> {
    let game = library.game(id).ok_or_else(gone)?;
    let all: Vec<&String> = game.tags.iter().chain(more).collect();
    Ok(model::allowed_tags(library, &all))
}

/// A listed game to change inside `store.update`.
pub(super) fn listed_mut<'a>(library: &'a mut Library, id: &str) -> Result<&'a mut Game> {
    library.game_mut(id).filter(|game| !game.removed).ok_or_else(gone)
}

fn gone() -> crate::Error {
    anyhow!("This game is no longer in the library.")
}

// ---------------------------------------------------------------------------------------------
// Requests
// ---------------------------------------------------------------------------------------------

static AGENT: LazyLock<ureq::Agent> = LazyLock::new(|| net::agent(Duration::from_secs(20)));

/// A page's text; `None` on a network error or a non-2xx answer.
fn fetch(url: &str) -> Option<String> {
    let mut response = AGENT.get(url).call().ok()?;
    if !response.status().is_success() {
        return None;
    }
    response.body_mut().read_to_string().ok()
}

/// JSON from a URL; `None` on a network error, a non-2xx answer, or invalid JSON.
fn json(url: &str) -> Option<Value> {
    serde_json::from_str(&fetch(url)?).ok()
}

fn with_query(base: &str, params: &[(&str, &str)]) -> String {
    url::Url::parse_with_params(base, params).expect("valid base URL").into()
}

/// Runs `work` on each item at once, keeping the order.
fn parallel<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let work = &work;
    std::thread::scope(|scope| {
        let handles: Vec<_> = items.iter().map(|item| scope.spawn(move || work(item))).collect();
        handles.into_iter().map(|handle| handle.join().expect("search thread")).collect()
    })
}

/// The HTML entities store pages use in titles and tags.
fn decode(text: &str) -> String {
    text.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

/// A JSON string or number as text.
fn text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid pattern")
}

fn capture(regex: &Regex, page: &str) -> Option<String> {
    regex.captures(page).map(|captures| captures[1].to_string())
}

static NUMBER: LazyLock<Regex> = LazyLock::new(|| regex("^[0-9]+$"));

// Steam -----------------------------------------------------------------------------------------

fn search_steam(query: &str) -> Vec<MetadataMatch> {
    let url = with_query(
        "https://store.steampowered.com/api/storesearch/",
        &[("term", query), ("l", "english"), ("cc", "US")],
    );
    let body = json(&url).unwrap_or_default();
    body["items"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter(|item| item["type"] == "app")
        .filter_map(|item| {
            Some(MetadataMatch {
                site: Site::Steam,
                id: text(&item["id"])?,
                title: item["name"].as_str()?.to_string(),
                detail: "Steam".into(),
                version: None,
                cover: item["tiny_image"].as_str().map(String::from),
                banner: None,
            })
        })
        .take(5)
        .collect()
}

fn steam_details(id: &str) -> Result<MetadataDetails> {
    if !NUMBER.is_match(id) {
        bail!("Invalid game reference.");
    }
    let input = format!(
        r#"{{"ids":[{{"appid":{id}}}],"context":{{"language":"english","country_code":"US"}},"data_request":{{"include_tag_count":20,"include_assets":true}}}}"#
    );
    let url = with_query("https://api.steampowered.com/IStoreBrowseService/GetItems/v1/", &[("input_json", &input)]);
    let body = json(&url).unwrap_or_default();
    let item = &body["response"]["store_items"][0];
    if item.is_null() {
        bail!("Steam could not be reached. Try again.");
    }
    let names = steam_tags()?;
    let mut tags: Vec<(u64, f64)> = item["tags"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|tag| Some((tag["tagid"].as_u64()?, tag["weight"].as_f64().unwrap_or(0.0))))
        .collect();
    tags.sort_by(|a, b| b.1.total_cmp(&a.1));
    let tags: Vec<&String> = tags.iter().filter_map(|(id, _)| names.get(id)).collect();
    let assets = &item["assets"];
    let hero = ["library_hero_2x", "library_hero", "header"].iter().find_map(|key| assets[key].as_str());
    let banner = match (hero, assets["asset_url_format"].as_str()) {
        (Some(hero), Some(format)) => Some(format!(
            "https://shared.akamai.steamstatic.com/store_item_assets/{}",
            format.replacen("${FILENAME}", hero, 1)
        )),
        _ => None,
    };
    Ok(MetadataDetails { tags: model::normalize_tags(&tags), banner })
}

/// Steam's tag names by id, read once per run; a failure is tried again next time.
fn steam_tags() -> Result<HashMap<u64, String>> {
    static CACHE: Mutex<Option<HashMap<u64, String>>> = Mutex::new(None);
    let mut cache = CACHE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(names) = &*cache {
        return Ok(names.clone());
    }
    let body = json("https://api.steampowered.com/IStoreService/GetTagList/v1/?language=english");
    let Some(tags) = body.as_ref().and_then(|body| body["response"]["tags"].as_array()) else {
        bail!("Steam's tag list could not be read.");
    };
    let names: HashMap<u64, String> =
        tags.iter().filter_map(|tag| Some((tag["tagid"].as_u64()?, tag["name"].as_str()?.to_string()))).collect();
    *cache = Some(names.clone());
    Ok(names)
}

// GOG -------------------------------------------------------------------------------------------

static GOG_SLUG: LazyLock<Regex> = LazyLock::new(|| regex("^[a-z0-9_]+$"));

/// Games, packs and DLC in GOG's public catalog matching a query, best match first.
fn gog_catalog(query: &str) -> Vec<Value> {
    let url = with_query(
        "https://catalog.gog.com/v1/catalog",
        &[
            ("limit", "12"),
            ("query", &format!("like:{query}")),
            ("productType", "in:game,pack,dlc"),
            ("locale", "en-US"),
        ],
    );
    let Some(Value::Array(products)) = json(&url).map(|mut body| body["products"].take()) else {
        return Vec::new();
    };
    products
        .into_iter()
        .filter(|product| product["slug"].as_str().is_some_and(|slug| GOG_SLUG.is_match(slug)))
        .collect()
}

fn search_gog(query: &str) -> Vec<MetadataMatch> {
    gog_catalog(query)
        .iter()
        .filter(|product| product["productType"] != "dlc")
        .take(6)
        .map(|product| MetadataMatch {
            site: Site::Gog,
            id: product["slug"].as_str().unwrap_or_default().to_string(),
            title: product["title"].as_str().unwrap_or_default().to_string(),
            detail: names_in(&product["developers"], None).join(", "),
            version: None,
            cover: product["coverHorizontal"].as_str().map(String::from),
            banner: None,
        })
        .collect()
}

/// Strings of a JSON array, or the `key` field of each of its objects.
fn names_in(list: &Value, key: Option<&str>) -> Vec<String> {
    let items = list.as_array().map(Vec::as_slice).unwrap_or_default();
    items.iter().filter_map(|item| key.map_or(item, |key| &item[key]).as_str().map(String::from)).collect()
}

/// A GOG game's genres and tags and its wide background. The catalog, which has all of a game's
/// tags, cannot find one by slug, and an old slug can outlive its title, so the store page gives
/// the game's id and title to search the catalog with; its own five tags are the fallback.
fn gog_details(slug: &str) -> Result<MetadataDetails> {
    static PAGE_TAG: LazyLock<Regex> = LazyLock::new(|| {
        regex(r#"class="details__link details__link--tag"><span class="details__link-text">([^<]+)<"#)
    });
    static PRODUCT: LazyLock<Regex> = LazyLock::new(|| regex(r#"card-product="([0-9]+)""#));
    static OG_IMAGE: LazyLock<Regex> = LazyLock::new(|| regex(r#"<meta property="og:image" content="([^"]+)""#));
    if !GOG_SLUG.is_match(slug) {
        bail!("Invalid game reference.");
    }
    let page = fetch(&format!("https://www.gog.com/en/game/{slug}"))
        .ok_or_else(|| anyhow!("GOG could not be reached. Try again."))?;
    let page_tags: Vec<String> = PAGE_TAG.captures_iter(&page).map(|tag| decode(tag[1].trim())).collect();
    let id = capture(&PRODUCT, &page);
    let product = id.as_ref().and_then(|id| json(&format!("https://api.gog.com/v2/games/{id}?locale=en-US")));
    let product = product.unwrap_or_default();
    let listed = product["_embedded"]["product"]["title"]
        .as_str()
        .and_then(|title| gog_catalog(title).into_iter().find(|item| text(&item["id"]) == id));
    let tags = listed
        .map(|listed| [names_in(&listed["genres"], Some("name")), names_in(&listed["tags"], Some("name"))].concat())
        .unwrap_or_default();
    let links = &product["_links"];
    let banner = links["galaxyBackgroundImage"]["href"]
        .as_str()
        .or(links["backgroundImage"]["href"].as_str())
        .map(String::from)
        .or_else(|| capture(&OG_IMAGE, &page));
    Ok(MetadataDetails { tags: model::normalize_tags(if tags.is_empty() { &page_tags } else { &tags }), banner })
}

// itch.io ---------------------------------------------------------------------------------------

static ITCH_PAGE: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)^[a-z0-9-]+\.itch\.io/[a-z0-9_-]+$"));

/// itch.io's search, read from its results page; it lists adult games without an account.
fn search_itch(query: &str) -> Vec<MetadataMatch> {
    static CELL: LazyLock<Regex> = LazyLock::new(|| regex(r#"<div class="game_cell\b"#));
    static TITLE: LazyLock<[Regex; 2]> = LazyLock::new(|| {
        [
            regex(r#"<a[^>]*class="title game_link"[^>]*href="https://([^"]+)"[^>]*>([^<]+)"#),
            regex(r#"<a[^>]*href="https://([^"]+)"[^>]*class="title game_link"[^>]*>([^<]+)"#),
        ]
    });
    static AUTHOR: LazyLock<Regex> = LazyLock::new(|| regex(r#"<div class="game_author"><a[^>]*>([^<]+)"#));
    static COVER: LazyLock<Regex> = LazyLock::new(|| regex(r#"data-lazy_src="([^"]+)""#));
    let page = fetch(&with_query("https://itch.io/search", &[("q", query)])).unwrap_or_default();
    CELL.split(&page)
        .skip(1)
        .filter_map(|cell| {
            let title = TITLE.iter().find_map(|regex| regex.captures(cell))?;
            if !ITCH_PAGE.is_match(&title[1]) {
                return None;
            }
            Some(MetadataMatch {
                site: Site::Itch,
                id: title[1].to_string(),
                title: decode(title[2].trim()),
                detail: capture(&AUTHOR, cell).map(|author| decode(&author)).unwrap_or_default(),
                version: None,
                cover: capture(&COVER, cell),
                banner: None,
            })
        })
        .take(6)
        .collect()
}

/// A game's genre and tags from its itch.io page, and a banner: its first screenshot, which is
/// usually wide, or else the page's header image, often only a title, or else its cover.
fn itch_details(id: &str) -> Result<MetadataDetails> {
    static TAG: LazyLock<Regex> =
        LazyLock::new(|| regex(r#"<a href="https://itch\.io/games/(?:genre|tag)-[^"]+">([^<]+)</a>"#));
    static AI: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)generative AI"));
    static BANNERS: LazyLock<[Regex; 3]> = LazyLock::new(|| {
        [
            regex(r#"screenshot_list"><a href="([^"]+)""#),
            regex(r#"id="header"[^>]*>\s*(?:<a[^>]*>\s*)?<img[^>]*src="([^"]+)""#),
            regex(r#"og:image" content="([^"]+)""#),
        ]
    });
    if !ITCH_PAGE.is_match(id) {
        bail!("Invalid game reference.");
    }
    let page = fetch(&format!("https://{id}")).ok_or_else(|| anyhow!("itch.io could not be reached. Try again."))?;
    // itch.io lists its AI disclosure among the tags.
    let tags: Vec<String> =
        TAG.captures_iter(&page).map(|tag| decode(&tag[1])).filter(|tag| !AI.is_match(tag)).collect();
    let banner = BANNERS.iter().find_map(|regex| capture(regex, &page));
    Ok(MetadataDetails { tags: model::normalize_tags(&tags), banner })
}

// DLsite ----------------------------------------------------------------------------------------

/// DLsite's doujin and commercial works matching a query. The store search answers with its
/// results page, from which the work numbers are read, then each work's details.
fn search_dlsite(query: &str) -> Vec<MetadataMatch> {
    static WORK: LazyLock<Regex> = LazyLock::new(|| regex(r#"data-list_item_product_id="([RVB]J[0-9]{6,8})""#));
    let keyword = keyword(query);
    let pages = parallel(&["maniax", "pro"], |floor| {
        json(&format!("https://www.dlsite.com/{floor}/fsr/ajax/=/language/jp/keyword/{keyword}/"))
    });
    let mut works: Vec<String> = Vec::new();
    for page in pages.iter().flatten() {
        for work in WORK.captures_iter(page["search_result"].as_str().unwrap_or_default()) {
            if !works.iter().any(|known| *known == work[1]) {
                works.push(work[1].to_string());
            }
        }
    }
    works.truncate(6);
    parallel(&works, |work| stores::dlsite::product(work))
        .into_iter()
        .flatten()
        .filter_map(|product| dlsite_match(&product))
        .collect()
}

/// `encodeURIComponent` of the query with whitespace runs as `+`.
fn keyword(query: &str) -> String {
    use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
    const COMPONENT: &AsciiSet = &NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'!')
        .remove(b'~')
        .remove(b'*')
        .remove(b'\'')
        .remove(b'(')
        .remove(b')');
    static SPACE: LazyLock<Regex> = LazyLock::new(|| regex(r"\s+"));
    let joined = SPACE.replace_all(query.trim(), "+");
    utf8_percent_encode(&joined, COMPONENT).to_string().replace("%2B", "+")
}

fn dlsite_match(product: &Value) -> Option<MetadataMatch> {
    let title = product["work_name"].as_str().filter(|name| !name.is_empty())?;
    Some(MetadataMatch {
        site: Site::Dlsite,
        id: product["workno"].as_str()?.to_string(),
        title: decode(title),
        detail: product["maker_name"].as_str().map(decode).unwrap_or_default(),
        version: None,
        cover: product["image_main"]["url"].as_str().filter(|url| !url.is_empty()).map(|url| format!("https:{url}")),
        banner: None,
    })
}

/// A DLsite work's genres as tags. Its main image is a cover, not a wide banner.
fn dlsite_details(work: &str) -> Result<MetadataDetails> {
    if !stores::dlsite::is_work(work) {
        bail!("Invalid game reference.");
    }
    let product = stores::dlsite::product(work)
        .ok_or_else(|| anyhow!("DLsite could not be reached or no longer lists this work."))?;
    let genres = names_in(&product["genres"], Some("name"));
    Ok(MetadataDetails { tags: model::normalize_tags(&genres), banner: None })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Game, Kind, TagColor};

    const ID: &str = "0c7b4a4e-7d2b-4e43-9c41-3f1f2a6b9d10";

    fn add_game(core: &Aperto, tags: &[&str]) {
        core.store
            .update(|library| {
                library.games.push(Game {
                    id: ID.into(),
                    folder: "/games/Lifeguard Holic".into(),
                    root: "/games/Lifeguard Holic".into(),
                    name: "Lifeguard Holic".into(),
                    tags: tags.iter().map(|tag| tag.to_string()).collect(),
                    kind: Some(Kind::Windows),
                    added_at: model::now_iso(),
                    ..Game::default()
                });
                Ok(())
            })
            .unwrap();
    }

    fn apply(site: Site, match_id: &str, tags: &[&str]) -> ApplyMetadata {
        ApplyMetadata {
            id: ID.into(),
            site,
            match_id: match_id.into(),
            title: "Lifeguard Holic".into(),
            tags: tags.iter().map(|tag| tag.to_string()).collect(),
            banner: None,
            version: None,
        }
    }

    #[test]
    fn adds_normalized_tags_and_the_link_and_unlinks_one_site() {
        let dir = tempfile::tempdir().unwrap();
        let core = Aperto::open(dir.path()).unwrap();
        add_game(&core, &["nice"]);
        apply_metadata(&core, apply(Site::F95, "289735", &["2dcg", "Nice", "sandbox"])).unwrap();
        let game = core.game(ID).unwrap();
        assert_eq!(game.tags, ["nice", "2dcg", "sandbox"]);
        assert_eq!(game.link(Site::F95).unwrap().id, "289735");

        apply_metadata(&core, apply(Site::Steam, "1", &[])).unwrap();
        unlink(&core, ID, Site::F95).unwrap();
        let links = core.game(ID).unwrap().links.unwrap();
        assert!(links.f95.is_none());
        assert_eq!(links.steam, Some(Link { id: "1".into(), title: "Lifeguard Holic".into() }));
        assert_eq!(open_source(&core, ID, Site::Steam).unwrap(), "https://store.steampowered.com/app/1/");
        assert_eq!(open_source(&core, ID, Site::F95).unwrap_err().to_string(), "This game is not linked to F95zone.");
        // Update checks and Find tags don't link it again by name until the user links it.
        assert!(f95_unlinked(&core.game(ID).unwrap()));
        apply_metadata(&core, apply(Site::F95, "289735", &[])).unwrap();
        assert!(!f95_unlinked(&core.game(ID).unwrap()));
    }

    #[test]
    fn linking_f95zone_records_its_version_as_the_update() {
        let dir = tempfile::tempdir().unwrap();
        let core = Aperto::open(dir.path()).unwrap();
        add_game(&core, &[]);
        core.store
            .update(|library| {
                library.game_mut(ID).unwrap().folder = "/games/Lifeguard Holic v0.4".into();
                Ok(())
            })
            .unwrap();
        // What the dialog applies from `stores::f95::details`: tags and the latest version.
        let details = stores::f95::Details {
            name: "Lifeguard Holic".into(),
            version: Some("v0.5".into()),
            tags: vec!["2dcg".into(), "sandbox".into()],
            ..Default::default()
        };
        let link = ApplyMetadata { tags: details.tags, version: details.version, ..apply(Site::F95, "289735", &[]) };
        apply_metadata(&core, link).unwrap();
        let game = core.game(ID).unwrap();
        assert_eq!(game.link(Site::F95).unwrap().id, "289735");
        assert_eq!(game.tags, ["2dcg", "sandbox"]);
        let update = game.update.unwrap();
        assert_eq!((update.installed.as_deref(), update.latest.as_str()), (Some("0.4"), "v0.5"));
    }

    #[test]
    fn blocked_tags_are_never_added_from_a_link() {
        let dir = tempfile::tempdir().unwrap();
        let core = Aperto::open(dir.path()).unwrap();
        add_game(&core, &["nice", "voiced"]);
        super::super::tags::set_tag_color(&core, "voiced", Some(TagColor::Blue)).unwrap();
        super::super::tags::set_blocked_tags(&core, &["Voiced".into(), "2dcg".into()]).unwrap();
        assert_eq!(core.game(ID).unwrap().tags, ["nice"]);
        assert_eq!(core.library().blocked_tags.unwrap(), ["voiced", "2dcg"]);
        assert_eq!(core.library().tag_color("voiced"), None);
        apply_metadata(&core, apply(Site::Steam, "1", &["2dcg", "rpg"])).unwrap();
        assert_eq!(core.game(ID).unwrap().tags, ["nice", "rpg"]);
    }
}
