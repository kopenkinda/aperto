//! Searching store pages, linking games, Find tags and Re-add tags (spec: metadata.md §3, §5,
//! §6). Owner: meta. No F95 search UI in the rewrite; F95 details come from `stores::f95`.

use crate::Aperto;
use crate::error::Result;
use crate::model::Site;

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

/// Searches one site, or every site (f95, steam, gog, dlsite, itch). Empty query: `[]`.
pub fn search(query: &str, site: Option<Site>) -> Vec<MetadataMatch> {
    let _ = (query, site);
    todo!("meta")
}

/// The link dialog's search: `query`, else `search_name(game.name)`.
pub fn find_metadata(core: &Aperto, id: &str, query: Option<&str>, site: Option<Site>) -> Result<Vec<MetadataMatch>> {
    let _ = (core, id, query, site);
    todo!("meta")
}

/// Tags and banner of a store page.
pub fn details(site: Site, id: &str) -> Result<MetadataDetails> {
    let _ = (site, id);
    todo!("meta")
}

pub fn apply_metadata(core: &Aperto, apply: ApplyMetadata) -> Result<()> {
    let _ = (core, apply);
    todo!("meta")
}

/// Removes one link; unlinking F95zone also drops `update`.
pub fn unlink(core: &Aperto, id: &str, site: Site) -> Result<()> {
    let _ = (core, id, site);
    todo!("meta")
}

/// The page URL of a linked site, or "This game is not linked to <Site>." The app opens it.
pub fn open_source(core: &Aperto, id: &str, site: Site) -> Result<String> {
    let _ = (core, id, site);
    todo!("meta")
}

/// "Find tags": links unlinked games by exact title on the shown sites, fills tags and banners.
/// One run at a time; overlapping calls share it.
pub fn auto_tag(core: &Aperto) -> Result<AutoTagReport> {
    let _ = core;
    todo!("meta")
}

/// "Re-add missing tags" from every linked page.
pub fn refill_tags(core: &Aperto) -> Result<RefillReport> {
    let _ = core;
    todo!("meta")
}
