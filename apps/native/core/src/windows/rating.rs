//! CrossOver ratings from CodeWeavers' compatibility search (spec: windows.md §13). Owner: windows.

use crate::Aperto;
use crate::error::Result;
use std::collections::HashMap;
use std::sync::Mutex;

/// How well CrossOver runs a game, out of five stars.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CrossoverRating {
    pub title: String,
    pub url: String,
    pub stars: u8,
}

/// Ratings looked up this session, by name (failures are not kept), in [`Aperto::ratings`].
#[derive(Debug, Default)]
pub struct Ratings {
    pub cache: Mutex<HashMap<String, Option<CrossoverRating>>>,
}

/// The rating for a game name; at most 2 searches at a time.
pub fn rating(core: &Aperto, name: &str) -> Result<Option<CrossoverRating>> {
    let _ = (core, name);
    todo!("windows")
}

/// Picks the rating for `name` from a search results page.
pub fn parse_ratings(html: &str, name: &str) -> Option<CrossoverRating> {
    let _ = (html, name);
    todo!("windows")
}
