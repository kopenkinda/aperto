//! Every F95zone request lives here (PLAN: isolated and swappable; spec: f95-press.md Part 1,
//! metadata.md §4). Owner: stores-b. As a guest only `checker.php` (versions) and thread pages
//! (title, tags) work; everything fails quietly (log, return nothing), never blocks.

use std::collections::HashMap;

/// What a thread page says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Thread {
    /// Game name from the `h1`, without the prefix labels and `[version] [developer]`.
    pub title: String,
    /// Normalized tags.
    pub tags: Vec<String>,
}

/// Latest version per thread id from `/sam/checker.php` (100 ids per request); missing ids are
/// left out; any failure gives what was read so far.
pub fn versions(ids: &[String]) -> HashMap<String, String> {
    let _ = ids;
    todo!("stores-b")
}

/// Parses one checker.php answer.
pub fn parse_versions(json: &str) -> HashMap<String, String> {
    let _ = json;
    todo!("stores-b")
}

/// A thread's title and tags; `None` on any failure.
pub fn thread(id: &str) -> Option<Thread> {
    let _ = id;
    todo!("stores-b")
}

/// Parses a thread page.
pub fn parse_thread(html: &str) -> Thread {
    let _ = html;
    todo!("stores-b")
}

/// A search hit (only while `latest_data.php` answers; it needs an account as of 2026-12).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct F95Match {
    pub id: String,
    pub title: String,
    pub creator: String,
    pub version: Option<String>,
    pub cover: Option<String>,
}

/// Title search through `latest_data.php`; `[]` when refused (403 as a guest).
pub fn search(query: &str) -> Vec<F95Match> {
    let _ = query;
    todo!("stores-b")
}
