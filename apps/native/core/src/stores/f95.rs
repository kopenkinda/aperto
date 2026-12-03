//! Every F95zone request lives here (PLAN: isolated and swappable). Owner: stores-b.
//!
//! F95zone's own "F95zone Library" API (spec: f95-library-api.md), guest endpoints only (lead
//! decision: no OIDC sign-in, which would present Aperto as their app):
//! `status` (feature switches, maintenance), `find?name=` (by name), `game?id=` (details).
//! When that API is off, in maintenance or unreachable, versions come from `/sam/checker.php`
//! and tags from the thread page (spec: f95-press.md §1.6), nothing is matched, and the link
//! dialog takes only a pasted thread link.
//! A 429 pauses every F95zone request for its `retry_after`.
//! Failures come back as errors so callers never mistake them for "nothing new".

use crate::error::{Result, anyhow, bail};
use crate::model::{normalize_tags, search_name};
use crate::net;
use crate::scan::names::readable_name;
use fancy_regex::Regex as FancyRegex;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

const API: &str = "https://f95zone.to/library-api";
const UNREACHABLE: &str = "F95zone could not be reached. Try again.";
const SLOW_DOWN: &str = "F95zone asked Aperto to slow down. Try again later.";
const NOT_A_GAME: &str = "F95zone doesn't know this thread as a game.";
const SEARCH_OFF: &str = "F95zone search is unavailable right now. Paste the game's thread link instead.";
/// Space between two F95zone requests.
const GAP: Duration = Duration::from_millis(500);
/// How long one `status` answer is trusted.
const STATUS_FOR: Duration = Duration::from_secs(10 * 60);

/// A game F95zone knows by a name (`find`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub thread_id: String,
    pub name: String,
    pub version: Option<String>,
    pub developer: String,
}

/// What F95zone says about a thread. Without the library API only `name` and `tags` are known
/// (from the thread page).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Details {
    pub name: String,
    pub version: Option<String>,
    /// Normalized.
    pub tags: Vec<String>,
    /// Cover image URL, only on `https://f95zone.to` or a subdomain, no port.
    pub cover: Option<String>,
    /// From the status prefixes; `None` means ongoing (or unknown).
    pub status: Option<GameStatus>,
    pub rating: Option<Rating>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GameStatus {
    Completed,
    OnHold,
    Abandoned,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rating {
    /// `None` below 5 reviews.
    pub score: Option<f64>,
    pub count: u64,
}

// ---------------------------------------------------------------------------------------------
// What callers use
// ---------------------------------------------------------------------------------------------

/// The thread a game name links to automatically: `find?name=<clean name>` must give exactly
/// one game whose name is the clean name (the official app's rule). `None` for several hits, a
/// different name, or when matching is off.
pub fn match_thread(name: &str) -> Result<Option<Hit>> {
    let query = clean_name(name);
    if key(&query).chars().count() < 3 || !library_api().is_some_and(|api| api.has("find")) {
        return Ok(None);
    }
    Ok(pick(&query, find(&query, false)?))
}

/// The link dialog's search: games F95zone knows by this name, else those whose name starts
/// with these words (4 letters or digits at least, as F95zone asks). Fails when F95zone's
/// search is off or unreachable.
pub fn search(query: &str) -> Result<Vec<Hit>> {
    let query = query.trim();
    if !library_api().is_some_and(|api| api.has("find")) {
        bail!(SEARCH_OFF);
    }
    let off = |error: crate::Error| error.context(SEARCH_OFF);
    let hits = find(query, false).map_err(off)?;
    if !hits.is_empty() || key(query).chars().count() < 4 {
        return Ok(hits);
    }
    find(query, true).map_err(off)
}

/// The thread id in a pasted thread link: `https://f95zone.to/threads/<slug>.<id>/` or
/// `https://f95zone.to/threads/<id>/` (also on `www.`, with anything after the id).
pub fn thread_from_link(text: &str) -> Option<String> {
    let url = url::Url::parse(text.trim()).ok()?;
    let ours = matches!(url.host_str()?, "f95zone.to" | "www.f95zone.to");
    if !ours || !matches!(url.scheme(), "https" | "http") {
        return None;
    }
    let mut path = url.path_segments()?;
    if path.next()? != "threads" {
        return None;
    }
    let id = path.next()?.rsplit('.').next()?;
    is_thread_id(id).then(|| id.to_string())
}

/// Latest version per thread id, reporting how many are done. Library API: one `game?id=` per
/// thread. Otherwise `/sam/checker.php`, 100 ids per request. Versions found before a failure
/// are kept; the failure (which ends the check) comes second.
pub fn versions(ids: &[String], progress: &mut dyn FnMut(usize)) -> (HashMap<String, String>, Result<()>) {
    let mut seen = HashSet::new();
    let ids: Vec<&str> = ids.iter().map(String::as_str).filter(|id| is_thread_id(id) && seen.insert(*id)).collect();
    let mut found = HashMap::new();
    if library_api().is_some() {
        for (index, id) in ids.iter().enumerate() {
            progress(index);
            match game(id) {
                Ok(details) => found.extend(details.and_then(|details| Some((id.to_string(), details.version?)))),
                Err(error) => return (found, Err(error)),
            }
        }
    } else {
        for (index, batch) in ids.chunks(100).enumerate() {
            progress(index * 100);
            match checker(batch) {
                Ok(versions) => found.extend(versions),
                Err(error) => return (found, Err(error)),
            }
        }
    }
    (found, Ok(()))
}

/// A thread's details: `game?id=` with the library API, else the thread page (name and tags).
pub fn details(id: &str) -> Result<Details> {
    if !is_thread_id(id) {
        bail!("Invalid game reference.");
    }
    if library_api().is_some() {
        return game(id)?.ok_or_else(|| anyhow!(NOT_A_GAME));
    }
    thread(id)
}

/// A folder or game name as F95zone's `find` wants it (spec §4.1): without versions, brackets,
/// platform and packaging words (Final, Demo, EN, VER, Win, x64, Steam, …) and DLsite codes.
pub fn clean_name(name: &str) -> String {
    static WORDS: LazyLock<FancyRegex> = LazyLock::new(|| {
        FancyRegex::new(
            r"(?i)(?<![\p{L}\p{N}])(?:win|win32|win64|windows|mac|macos|osx|linux|android|x64|x86|64bit|32bit|market|demo|ver|(?:ch|chapter|build)\.?\s?[0-9]+|(?:rj|vj|bj|re)(?:[0-9]{6}|[0-9]{8}))(?![\p{L}\p{N}])",
        )
        .unwrap()
    });
    static SPACES: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\s+").unwrap());
    // `readable_name` turns `Moon_Road` into words; `search_name` drops versions, brackets,
    // and Steam, EN, English, Final, Compressed.
    let name = search_name(&readable_name(name));
    let name = WORDS.replace_all(&name, " ");
    SPACES.replace_all(&name, " ").trim_matches(|c: char| c.is_whitespace() || "-–~:.".contains(c)).to_string()
}

// ---------------------------------------------------------------------------------------------
// Library API
// ---------------------------------------------------------------------------------------------

/// A usable library API (not in maintenance) and its switched-on features.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Api {
    features: Vec<String>,
}

impl Api {
    fn has(&self, feature: &str) -> bool {
        self.features.iter().any(|on| on == feature)
    }
}

/// `status`, asked at most every 10 minutes. `None` when off, in maintenance or unreachable.
fn library_api() -> Option<Api> {
    static LAST: Mutex<Option<(Instant, Option<Api>)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((at, api)) = &*last
        && at.elapsed() < STATUS_FOR
    {
        return api.clone();
    }
    let api = match get(&format!("{API}/status"), true) {
        Ok((200, body)) => parse_status(&body),
        Ok((status, _)) => {
            // 503 is maintenance ("F95zone is in maintenance; checked again later.").
            log::info!("F95zone's library API is off (HTTP {status}); using its older endpoints");
            None
        }
        Err(error) => {
            log::warn!("F95zone's library API status: {error:#}");
            None
        }
    };
    *last = Some((Instant::now(), api.clone()));
    api
}

fn parse_status(json: &str) -> Option<Api> {
    let body: Value = serde_json::from_str(json).ok()?;
    if !body.is_object() || truthy(&body["maintenance"]) {
        return None;
    }
    let features = body["features"].as_array().map(Vec::as_slice).unwrap_or_default();
    Some(Api { features: features.iter().filter_map(|feature| feature.as_str().map(String::from)).collect() })
}

/// `find?name=`, or `find?starts=1&name=` for names starting with `name`'s words.
fn find(name: &str, starts: bool) -> Result<Vec<Hit>> {
    let params = [("starts", "1")].into_iter().filter(|_| starts).chain([("name", name)]);
    let url = url::Url::parse_with_params(&format!("{API}/find"), params).expect("valid URL");
    match get(url.as_str(), true)? {
        (200, body) => parse_find(&body).ok_or_else(|| anyhow!(UNREACHABLE)),
        (404, _) => Ok(Vec::new()),
        (503, _) => {
            // "F95zone's list of games isn't ready yet." Matching waits for the next check.
            log::info!("F95zone's search is off for now");
            Ok(Vec::new())
        }
        _ => bail!(UNREACHABLE),
    }
}

fn parse_find(json: &str) -> Option<Vec<Hit>> {
    let body: Value = serde_json::from_str(json).ok()?;
    let games = body["games"].as_array().map(Vec::as_slice).unwrap_or_default();
    Some(
        games
            .iter()
            .filter_map(|game| {
                Some(Hit {
                    thread_id: text(&game["thread_id"]).filter(|id| is_thread_id(id))?,
                    name: game["name"].as_str().map(decode)?,
                    version: text(&game["version"]),
                    developer: game["developer"].as_str().map(decode).unwrap_or_default(),
                })
            })
            .collect(),
    )
}

/// The one hit to link: exactly one, named like the query.
fn pick(query: &str, hits: Vec<Hit>) -> Option<Hit> {
    match <[Hit; 1]>::try_from(hits) {
        Ok([hit]) if key(&hit.name) == key(query) => Some(hit),
        _ => None,
    }
}

/// A name to compare: lowercase letters and digits only.
fn key(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// `game?id=`; `None` when F95zone doesn't know the thread as a game.
fn game(id: &str) -> Result<Option<Details>> {
    match get(&format!("{API}/game?id={id}"), true)? {
        (200, body) => Ok(parse_game(&body)),
        (404, _) => Ok(None),
        (503, _) => bail!("F95zone isn't answering game details right now. Try again later."),
        _ => bail!(UNREACHABLE),
    }
}

fn parse_game(json: &str) -> Option<Details> {
    let body: Value = serde_json::from_str(json).ok()?;
    // The record may come wrapped in `game` (the nesting was read from the official app, not
    // seen live).
    let game = if body["game"].is_object() { &body["game"] } else { &body };
    let name = [&game["name"], &game["title"]].into_iter().find_map(|name| name.as_str().filter(|n| !n.is_empty()));
    let name = decode(name?);
    let tags: Vec<String> = list(&game["tags"]).iter().filter_map(|tag| tag.as_str().map(decode)).collect();
    let status = list(&game["prefixes"]).iter().find_map(|prefix| {
        match prefix["title"].as_str()?.to_lowercase().replace(' ', "").as_str() {
            "completed" => Some(GameStatus::Completed),
            "onhold" => Some(GameStatus::OnHold),
            "abandoned" => Some(GameStatus::Abandoned),
            _ => None,
        }
    });
    let rating = &game["rating"];
    let rating = rating
        .is_object()
        .then(|| Rating { score: rating["score"].as_f64(), count: rating["count"].as_u64().unwrap_or(0) });
    let cover = &game["cover"];
    Some(Details {
        name,
        version: text(&game["version"]).filter(|version| !version.is_empty()),
        tags: normalize_tags(&tags),
        cover: cover["url"].as_str().or(cover.as_str()).and_then(cover_url),
        status,
        rating,
    })
}

/// A picture URL Aperto downloads: `https`, no port, on `f95zone.to` or a subdomain.
fn cover_url(address: &str) -> Option<String> {
    let url = url::Url::parse(address).ok()?;
    let host = url.host_str()?;
    let ours = host == "f95zone.to" || host.ends_with(".f95zone.to");
    (url.scheme() == "https" && url.port().is_none() && ours).then(|| url.into())
}

// ---------------------------------------------------------------------------------------------
// Older guest endpoints (fallback)
// ---------------------------------------------------------------------------------------------

/// One `/sam/checker.php` request (at most 100 ids). Ids F95zone does not know are left out.
fn checker(ids: &[&str]) -> Result<HashMap<String, String>> {
    let (_, body) = get(&format!("https://f95zone.to/sam/checker.php?threads={}", ids.join(",")), false)?;
    parse_versions(&body)
}

/// Parses one checker.php answer: `{"status":"ok","msg":{"<id>":"<version>"}}`, or "Thread not
/// found" when it knows none of the ids. Anything else (a login or bot page, a 400) is an error.
fn parse_versions(json: &str) -> Result<HashMap<String, String>> {
    let body: Value = serde_json::from_str(json).map_err(|_| anyhow!(UNREACHABLE))?;
    match (body["status"].as_str(), &body["msg"]) {
        (Some("ok"), Value::Object(versions)) => {
            Ok(versions.iter().filter_map(|(id, version)| Some((id.clone(), version.as_str()?.to_string()))).collect())
        }
        (Some("error"), message) if message == "Thread not found" => Ok(HashMap::new()),
        _ => bail!(UNREACHABLE),
    }
}

/// The thread page's name and tags (guests see no pictures there).
fn thread(id: &str) -> Result<Details> {
    match get(&format!("https://f95zone.to/threads/{id}/"), false)? {
        (200..=299, html) => Ok(parse_thread(&html)),
        _ => bail!(UNREACHABLE),
    }
}

fn parse_thread(html: &str) -> Details {
    static TAG: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r#"<a href="/tags/[^"]+"[^>]*class="tagItem[^"]*"[^>]*>\s*([^<]+?)\s*</a>"#).unwrap()
    });
    static H1: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r#"(?s)<h1 class="p-title-value">(.*?)</h1>"#).unwrap());
    static MARKUP: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"<[^>]*>").unwrap());
    static BRACKETS: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(\s*\[[^\]]*\])+\s*$").unwrap());
    let tags: Vec<String> = TAG.captures_iter(html).map(|captures| decode(&captures[1])).collect();
    // The h1 holds the prefix labels (engine, status) in spans, then `Name [version] [developer]`.
    let name = H1
        .captures(html)
        .map(|captures| {
            let text = captures[1].rsplit("</span>").next().unwrap_or_default();
            let text = decode(&MARKUP.replace_all(text, ""));
            BRACKETS.replace(&text, "").trim().to_string()
        })
        .unwrap_or_default();
    Details { name, tags: normalize_tags(&tags), ..Details::default() }
}

// ---------------------------------------------------------------------------------------------
// Requests
// ---------------------------------------------------------------------------------------------

/// Paces F95zone requests and holds them while F95zone asked to slow down.
#[derive(Default)]
struct Gate(Mutex<GateState>);

#[derive(Default)]
struct GateState {
    paused_until: Option<Instant>,
    last: Option<Instant>,
}

impl Gate {
    /// Fails while paused; otherwise waits out the gap since the last request.
    fn enter(&self) -> Result<()> {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if state.paused_until.is_some_and(|until| Instant::now() < until) {
            bail!(SLOW_DOWN);
        }
        if let Some(wait) = state.last.and_then(|at| GAP.checked_sub(at.elapsed())) {
            std::thread::sleep(wait);
        }
        state.last = Some(Instant::now());
        Ok(())
    }

    /// A 429: no request for `retry_after` seconds from its JSON body (60 when missing).
    fn pause(&self, body: &str) {
        let seconds = serde_json::from_str::<Value>(body)
            .ok()
            .and_then(|body| body["retry_after"].as_f64().or_else(|| body["retry_after"].as_str()?.parse().ok()))
            .filter(|seconds| seconds.is_finite() && *seconds > 0.0)
            .unwrap_or(60.0)
            .min(86_400.0);
        log::warn!("F95zone asked to slow down for {seconds} s");
        let until = Instant::now() + Duration::from_secs_f64(seconds);
        self.0.lock().unwrap_or_else(PoisonError::into_inner).paused_until = Some(until);
    }
}

static GATE: LazyLock<Gate> = LazyLock::new(Gate::default);

/// A GET through the gate: the HTTP status and body. Network errors and 429 are errors.
fn get(url: &str, json: bool) -> Result<(u16, String)> {
    GATE.enter()?;
    let mut request = net::agent(Duration::from_secs(20)).get(url);
    if json {
        request = request.header("Accept", "application/json");
    }
    let mut response = request.call().map_err(|error| anyhow!(error).context(UNREACHABLE))?;
    let status = response.status().as_u16();
    let body = response.body_mut().read_to_string().map_err(|error| anyhow!(error).context(UNREACHABLE))?;
    if status == 429 {
        GATE.pause(&body);
        bail!(SLOW_DOWN);
    }
    Ok((status, body))
}

fn is_thread_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit())
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Bool(on) => *on,
        Value::String(text) => !text.is_empty(),
        Value::Number(number) => number.as_f64() != Some(0.0),
        Value::Null => false,
        _ => true,
    }
}

/// A JSON string or number as text.
fn text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(decode(text)),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn decode(text: &str) -> String {
    text.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

#[cfg(test)]
mod tests {
    use super::*;

    // Fixtures follow the field names in spec/f95-library-api.md §3 (read from the official
    // app, not seen live).

    #[test]
    fn reads_status_and_treats_maintenance_as_off() {
        let api = parse_status(r#"{"message":null,"sign_in":null,"features":["find","overview"],"maintenance":false}"#);
        assert!(api.as_ref().is_some_and(|api| api.has("find") && !api.has("check")));
        assert_eq!(parse_status(r#"{"features":["find"],"maintenance":true}"#), None);
        assert_eq!(parse_status(r#"{"features":["find"],"maintenance":"Back at 18:00"}"#), None);
        assert_eq!(parse_status("<!DOCTYPE html><title>Just a moment...</title>"), None);
    }

    #[test]
    fn reads_find_hits() {
        let hits = parse_find(
            r#"{"games":[{"thread_id":2,"name":"Noxian Nights &amp; Days","version":"v1.2.4","developer":"Hreinn Games"},{"thread_id":"x","name":"Bad id"}]}"#,
        )
        .unwrap();
        assert_eq!(
            hits,
            [Hit {
                thread_id: "2".into(),
                name: "Noxian Nights & Days".into(),
                version: Some("v1.2.4".into()),
                developer: "Hreinn Games".into(),
            }]
        );
        assert_eq!(parse_find(r#"{"games":[]}"#), Some(Vec::new()));
    }

    #[test]
    fn links_only_one_exact_hit() {
        let hit = |id: &str, name: &str| Hit {
            thread_id: id.into(),
            name: name.into(),
            version: None,
            developer: String::new(),
        };
        let query = clean_name("Noxian_Nights-v1.2.4-Final-EN");
        assert_eq!(query, "Noxian Nights");
        assert_eq!(pick(&query, vec![hit("2", "Noxian Nights")]).unwrap().thread_id, "2");
        // Case and punctuation do not matter.
        assert!(pick("noxian nights", vec![hit("2", "Noxian Nights!")]).is_some());
        // Several hits, even exact ones, are never linked.
        assert_eq!(pick(&query, vec![hit("2", "Noxian Nights"), hit("3", "Noxian Nights")]), None);
        // A hit with a different name (a sequel, a longer title) is not linked.
        assert_eq!(pick(&query, vec![hit("4", "Noxian Nights 2")]), None);
        assert_eq!(pick(&query, Vec::new()), None);
    }

    #[test]
    fn cleans_folder_names_for_find() {
        let cases = [
            ("Moon Road [v0.5] Win x64 Demo", "Moon Road"),
            ("RJ01234567 Lifeguard Holic EN VER", "Lifeguard Holic"),
            ("Summer Days Ch.3 64bit Steam", "Summer Days"),
            ("Haunted House Chapter 2 Compressed", "Haunted House"),
            ("Eternum", "Eternum"),
        ];
        for (folder, name) in cases {
            assert_eq!(clean_name(folder), name, "{folder}");
        }
    }

    #[test]
    fn reads_a_game_record() {
        let details = parse_game(
            r#"{"thread_id":2,"title":"Noxian Nights","name":"Noxian Nights","version":"v1.2.4","developer":"Hreinn Games",
                "prefixes":[{"id":2,"title":"RPGM"},{"id":18,"title":"Completed"}],
                "tags":["2d game","Point &amp; Click","2d game"],
                "rating":{"score":4.6,"count":120,"this_version":{"version":"v1.2.4","score":null,"count":3}},
                "cover":{"url":"https://attachments.f95zone.to/2020/01/1_cover.png","y":30},
                "posted_at":1580000000,"updated_at":1700000000}"#,
        )
        .unwrap();
        assert_eq!(
            details,
            Details {
                name: "Noxian Nights".into(),
                version: Some("v1.2.4".into()),
                tags: vec!["2d game".into(), "point & click".into()],
                cover: Some("https://attachments.f95zone.to/2020/01/1_cover.png".into()),
                status: Some(GameStatus::Completed),
                rating: Some(Rating { score: Some(4.6), count: 120 }),
            }
        );
        let on_hold = parse_game(
            r#"{"game":{"title":"Other","prefixes":[{"title":"On hold"}],"rating":{"score":null,"count":2}}}"#,
        );
        let on_hold = on_hold.unwrap();
        assert_eq!((on_hold.name.as_str(), on_hold.status), ("Other", Some(GameStatus::OnHold)));
        assert_eq!(on_hold.rating, Some(Rating { score: None, count: 2 }));
        // An empty answer means F95zone doesn't know the thread as a game.
        assert_eq!(parse_game("{}"), None);
    }

    #[test]
    fn covers_come_only_from_f95zone_over_https() {
        assert!(cover_url("https://f95zone.to/a.png").is_some());
        assert!(cover_url("https://attachments.f95zone.to/2020/01/a.png").is_some());
        assert_eq!(cover_url("http://attachments.f95zone.to/a.png"), None);
        assert_eq!(cover_url("https://attachments.f95zone.to:8443/a.png"), None);
        assert_eq!(cover_url("https://evilf95zone.to/a.png"), None);
        assert_eq!(cover_url("https://f95zone.to.example.com/a.png"), None);
    }

    #[test]
    fn a_429_holds_every_request_for_retry_after() {
        let gate = Gate::default();
        gate.enter().unwrap();
        gate.pause(r#"{"retry_after":120}"#);
        assert_eq!(gate.enter().unwrap_err().to_string(), SLOW_DOWN);
        let until = gate.0.lock().unwrap().paused_until.unwrap();
        assert!(until > Instant::now() + Duration::from_secs(110));
        // Without `retry_after` it waits a minute.
        gate.pause("Too Many Requests");
        let until = gate.0.lock().unwrap().paused_until.unwrap();
        assert!(until > Instant::now() + Duration::from_secs(50) && until < Instant::now() + Duration::from_secs(61));
        // Once the time is up, requests go again.
        gate.0.lock().unwrap().paused_until = Some(Instant::now());
        assert!(gate.enter().is_ok());
    }

    #[test]
    fn reads_checker_versions_and_tells_failures_apart_from_unknown_threads() {
        let versions = parse_versions(r#"{"status":"ok","msg":{"2":"v1.2.4","326078":"Final"}}"#).unwrap();
        assert_eq!(versions.len(), 2);
        assert_eq!(versions["2"], "v1.2.4");
        assert!(parse_versions(r#"{"status":"error","msg":"Thread not found"}"#).unwrap().is_empty());
        assert!(parse_versions(r#"{"status":"error","msg":"Invalid threads data or >100"}"#).is_err());
        assert!(
            parse_versions(r#"{"status":"error","msg":"You have to be logged in to see Latest Updates."}"#).is_err()
        );
        assert!(parse_versions("<!DOCTYPE html><title>Just a moment...</title>").is_err());
    }

    #[test]
    fn reads_the_thread_id_from_a_pasted_link() {
        let id = |text: &str| thread_from_link(text);
        assert_eq!(id("https://f95zone.to/threads/noxian-nights-v1-2-4-hreinn-games.2/").as_deref(), Some("2"));
        assert_eq!(id(" https://f95zone.to/threads/214587/ ").as_deref(), Some("214587"));
        assert_eq!(id("https://www.f95zone.to/threads/moon-road.214587/page-3#post-1").as_deref(), Some("214587"));
        assert_eq!(id("https://f95zone.to/threads/moon-road/"), None);
        assert_eq!(id("https://f95zone.to.example.com/threads/moon-road.2/"), None);
        assert_eq!(id("https://f95zone.to/forums/games.2/"), None);
        assert_eq!(id("Moon Road"), None);
    }

    #[test]
    fn reads_the_name_and_tags_from_a_thread_page() {
        let html = r#"<h1 class="p-title-value"><span class="p-title-prefix"><a href="/forums/games.2/?prefix_id=2" class="labelLink" rel="nofollow"><span class="label label--blue" dir="auto">RPGM</span></a><span class="label-append">&nbsp;</span><a href="/forums/games.2/?prefix_id=18" class="labelLink" rel="nofollow"><span class="label label--blue" dir="auto">Completed</span></a><span class="label-append">&nbsp;</span></span>Noxian Nights &amp; Days [v1.2.4] [Hreinn Games]</h1>
            <span class="js-tagList">
                <a href="/tags/2d-game/" class="tagItem tagItem--tag_2d-game" dir="auto">
                    2d game
                </a>
                <a href="/tags/point-click/" class="tagItem tagItem--tag_point-click" dir="auto">
                    Point &amp; Click
                </a>
            </span>"#;
        let details = parse_thread(html);
        assert_eq!(details.name, "Noxian Nights & Days");
        assert_eq!(details.tags, ["2d game", "point & click"]);
    }
}
