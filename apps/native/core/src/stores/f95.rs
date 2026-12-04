//! Every F95zone request lives here (PLAN: isolated and swappable). Owner: stores-b.
//!
//! F95zone's own "F95zone Library" API (spec: f95-library-api.md). F95zone answers only `status`
//! without a sign-in, so F95zone is an account (CONTRACT "F95zone account"): OIDC with PKCE in
//! the user's browser and a loopback redirect, its tokens kept by [`crate::accounts`].
//! Signed in: `find?name=` (search, automatic matching) and `game?id=` (details, covers,
//! versions), with `status` for feature switches and maintenance.
//! Signed out, or with the API off: versions from `/sam/checker.php` and name and tags from the
//! thread page (spec: f95-press.md §1.6); nothing is searched or matched, and the link dialog
//! takes a pasted thread link.
//! A 429 pauses every F95zone request for its `retry_after`.
//! Failures come back as errors so callers never mistake them for "nothing new".

use crate::Aperto;
use crate::accounts::AccountState;
use crate::error::{Context, Result, anyhow, bail};
use crate::model::{StoreSite, normalize_tags, search_name};
use crate::net;
use crate::scan::names::readable_name;
use crate::task::Cancel;
use base64::Engine as _;
use fancy_regex::Regex as FancyRegex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Digest as _;
use std::collections::{HashMap, HashSet};
use std::io::{Read as _, Write as _};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

const SITE: &str = "https://f95zone.to";
const API: &str = "https://f95zone.to/library-api";
const UNREACHABLE: &str = "F95zone could not be reached. Try again.";
const SLOW_DOWN: &str = "F95zone asked Aperto to slow down. Try again later.";
const NOT_A_GAME: &str = "F95zone doesn't know this thread as a game.";
const SEARCH_OFF: &str = "F95zone search is unavailable right now. Paste the game's thread link instead.";
/// What the link dialog says instead of searching while signed out.
pub const SIGN_IN_TO_SEARCH: &str = "Sign in to F95zone in Settings to search, or paste the game's thread link.";
const SIGNED_OUT: &str = "F95zone signed Aperto out. Sign in again in Settings.";
const NOT_SIGNED_IN: &str = "Sign in to F95zone in Settings first.";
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
    pub developer: Option<String>,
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
/// different name, when matching is off, or signed out (then nothing is asked).
pub fn match_thread(core: &Aperto, name: &str) -> Result<Option<Hit>> {
    let query = clean_name(name);
    if key(&query).chars().count() < 3 || !signed_in_api(core).is_some_and(|api| api.has("find")) {
        return Ok(None);
    }
    Ok(pick(&query, find(core, &query, false)?))
}

/// The link dialog's search: games F95zone knows by this name, else those whose name starts
/// with these words (4 letters or digits at least, as F95zone asks). Fails when signed out
/// (without asking), or when F95zone's search is off or unreachable.
pub fn search(core: &Aperto, query: &str) -> Result<Vec<Hit>> {
    let query = query.trim();
    if !signed_in(core) {
        bail!(SIGN_IN_TO_SEARCH);
    }
    if !library_api().is_some_and(|api| api.has("find")) {
        bail!(SEARCH_OFF);
    }
    let off = |error: crate::Error| if error.to_string() == SIGNED_OUT { error } else { error.context(SEARCH_OFF) };
    let hits = find(core, query, false).map_err(off)?;
    if !hits.is_empty() || key(query).chars().count() < 4 {
        return Ok(hits);
    }
    find(core, query, true).map_err(off)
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

/// Latest version per thread id, reporting how many are done. Signed in with the library API:
/// one `game?id=` per thread. Otherwise `/sam/checker.php`, 100 ids per request. Versions found
/// before a failure are kept; the failure (which ends the check) comes second.
pub fn versions(
    core: &Aperto,
    ids: &[String],
    progress: &mut dyn FnMut(usize, Option<&str>),
) -> (HashMap<String, String>, Result<()>) {
    let mut seen = HashSet::new();
    let ids: Vec<&str> = ids.iter().map(String::as_str).filter(|id| is_thread_id(id) && seen.insert(*id)).collect();
    let mut found = HashMap::new();
    if signed_in_api(core).is_some() {
        for (index, id) in ids.iter().enumerate() {
            progress(index, Some(id));
            match game(core, id) {
                Ok(details) => found.extend(details.and_then(|details| Some((id.to_string(), details.version?)))),
                Err(error) => return (found, Err(error)),
            }
        }
    } else {
        for (index, batch) in ids.chunks(100).enumerate() {
            progress(index * 100, None);
            match checker(batch) {
                Ok(versions) => found.extend(versions),
                Err(error) => return (found, Err(error)),
            }
        }
    }
    (found, Ok(()))
}

/// A thread's details: `game?id=` signed in with the library API, else the thread page (name
/// and tags).
pub fn details(core: &Aperto, id: &str) -> Result<Details> {
    if !is_thread_id(id) {
        bail!("Invalid game reference.");
    }
    if signed_in_api(core).is_some() {
        return game(core, id)?.ok_or_else(|| anyhow!(NOT_A_GAME));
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
    /// The client id to sign in with; `None` while F95zone has signing in switched off.
    sign_in: Option<String>,
}

impl Api {
    fn has(&self, feature: &str) -> bool {
        self.features.iter().any(|on| on == feature)
    }
}

/// Whether the F95zone account is signed in (`Checking` is not yet).
fn signed_in(core: &Aperto) -> bool {
    core.accounts.state(StoreSite::F95).is_signed_in()
}

/// The library API, signed in. Signed out, `status` is not asked either.
fn signed_in_api(core: &Aperto) -> Option<Api> {
    signed_in(core).then(library_api).flatten()
}

/// `status`, asked at most every 10 minutes. `None` when off, in maintenance or unreachable; a
/// network error is not remembered, so the next call asks again.
fn library_api() -> Option<Api> {
    static LAST: Mutex<Option<(Instant, Option<Api>)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((at, api)) = &*last
        && at.elapsed() < STATUS_FOR
    {
        return api.clone();
    }
    let api = match get(&format!("{API}/status"), true, None) {
        Ok((200, body)) => parse_status(&body),
        Ok((status, _)) => {
            // 503 is maintenance ("F95zone is in maintenance; checked again later.").
            log::info!("F95zone's library API is off (HTTP {status}); using its older endpoints");
            None
        }
        Err(error) => {
            log::warn!("F95zone's library API status: {error:#}");
            return None;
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
    Some(Api {
        features: features.iter().filter_map(|feature| feature.as_str().map(String::from)).collect(),
        sign_in: body["sign_in"].as_str().filter(|id| !id.is_empty()).map(String::from),
    })
}

/// `find?name=`, or `find?starts=1&name=` for names starting with `name`'s words.
fn find(core: &Aperto, name: &str, starts: bool) -> Result<Vec<Hit>> {
    let params = [("starts", "1")].into_iter().filter(|_| starts).chain([("name", name)]);
    let url = url::Url::parse_with_params(&format!("{API}/find"), params).expect("valid URL");
    match api_get(core, url.as_str())? {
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
fn game(core: &Aperto, id: &str) -> Result<Option<Details>> {
    match api_get(core, &format!("{API}/game?id={id}"))? {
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
        developer: game["developer"].as_str().map(decode).filter(|developer| !developer.is_empty()),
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
    let (_, body) = get(&format!("{SITE}/sam/checker.php?threads={}", ids.join(",")), false, None)?;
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
    match get(&format!("{SITE}/threads/{id}/"), false, None)? {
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
// Sign-in (OIDC public client with PKCE, spec §1)
// ---------------------------------------------------------------------------------------------

const SCOPE: &str = "openid profile library";
/// How long a sign-in waits for the browser to come back.
const SIGN_IN_WAIT: Duration = Duration::from_secs(5 * 60);
const NOT_ACCEPTED: &str = "F95zone didn't accept the sign-in. Try again.";

/// The F95zone credential, kept as JSON by [`crate::accounts`]. `client_id` is the client the
/// tokens were issued to, which renewing and revoking them must name (F95zone hands the id out
/// in `status` and may change it).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Tokens {
    access_token: String,
    refresh_token: String,
    /// Unix seconds, a minute early so a token never runs out mid-request.
    expires_at: i64,
    client_id: String,
}

/// F95zone's `/oidc/discovery`.
#[derive(Clone, Debug, Deserialize)]
struct Endpoints {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    userinfo_endpoint: String,
    #[serde(default)]
    revocation_endpoint: Option<String>,
}

/// What one sign-in asked for, to check its answer against.
#[derive(Debug)]
struct AuthRequest {
    client_id: String,
    redirect_uri: String,
    state: String,
    nonce: String,
    verifier: String,
    endpoints: Endpoints,
}

/// A sign-in waiting for F95zone: the user's browser opens `url`, and F95zone sends it back to
/// the loopback port only this sign-in listens on.
pub struct SignIn {
    pub url: String,
    listener: TcpListener,
    request: AuthRequest,
}

/// Starts a sign-in: the client id from `status`, the endpoints, a loopback port, and the page
/// to open.
pub fn begin_sign_in() -> Result<SignIn> {
    let Some(api) = library_api() else {
        bail!("F95zone could not be reached or is in maintenance. Try again later.");
    };
    let Some(client_id) = api.sign_in else {
        bail!("Signing in with F95zone isn't switched on right now. Try again later.");
    };
    let endpoints = endpoints()?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .context("Aperto couldn't open a port on this Mac for F95zone's answer.")?;
    let redirect_uri = format!("http://127.0.0.1:{}/callback", listener.local_addr()?.port());
    let random = || uuid::Uuid::new_v4().simple().to_string();
    let request = AuthRequest {
        client_id,
        redirect_uri,
        state: random(),
        nonce: random(),
        verifier: random() + &random(),
        endpoints,
    };
    Ok(SignIn { url: authorize_url(&request)?, listener, request })
}

/// Waits (5 minutes at most, or until `cancel`) for the browser to come back, trades the code
/// for tokens, reads who signed in, keeps the tokens and signs in. The browser gets a short page
/// saying how it went.
pub fn finish_sign_in(core: &Aperto, sign_in: SignIn, cancel: &Cancel) -> Result<()> {
    let SignIn { listener, request, .. } = sign_in;
    let (mut browser, target) = wait_for_callback(&listener, cancel, SIGN_IN_WAIT)?;
    let result = read_callback(&target, &request).and_then(|code| sign_in_with(core, &request, &code));
    let page = match &result {
        Ok(()) => "Signed in to Aperto. You can close this tab.".to_string(),
        Err(error) => format!("Aperto isn't signed in. {error}"),
    };
    reply(&mut browser, 200, &page);
    result
}

/// Checks the stored sign-in with F95zone (`userinfo`). A network error is an error, so the
/// account keeps its last state.
pub fn verify(core: &Aperto) -> Result<AccountState> {
    let generation = core.accounts.generation(StoreSite::F95);
    let name = with_token(core, generation, &|access| get(&endpoints()?.userinfo_endpoint, true, Some(access)), &renew)
        .and_then(user_name);
    match name {
        Ok(name) => Ok(AccountState::SignedIn { name }),
        Err(error) if error.to_string() == SIGNED_OUT => {
            Ok(AccountState::Expired { name: super::itch::known_name(core, StoreSite::F95) })
        }
        Err(error) if error.to_string() == NOT_SIGNED_IN => Ok(AccountState::SignedOut),
        Err(error) => Err(error),
    }
}

/// Deletes the tokens, then asks F95zone to revoke them in the background (best effort).
pub fn sign_out(core: &Aperto) -> Result<()> {
    let tokens = {
        // A renewal in flight would write new tokens back after the sign-out.
        let _turn = renewing();
        let tokens = stored(core).ok().flatten();
        core.accounts.set_credential(StoreSite::F95, None)?;
        tokens
    };
    if let Some(tokens) = tokens {
        std::thread::spawn(move || {
            if let Err(error) = revoke(&tokens) {
                log::warn!("Could not revoke the F95zone sign-in: {error:#}");
            }
        });
    }
    Ok(())
}

/// The page that asks the user to sign in: code flow with an S256 PKCE challenge.
fn authorize_url(request: &AuthRequest) -> Result<String> {
    let challenge =
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(request.verifier.as_bytes()));
    let params = [
        ("response_type", "code"),
        ("client_id", &request.client_id),
        ("redirect_uri", &request.redirect_uri),
        ("scope", SCOPE),
        ("state", &request.state),
        ("nonce", &request.nonce),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
        ("prompt", "consent"),
    ];
    Ok(url::Url::parse_with_params(&request.endpoints.authorization_endpoint, params)?.into())
}

/// The code in the browser's `/callback` request, after checking it answers this sign-in, from
/// F95zone (RFC 9207 `iss`).
fn read_callback(target: &str, request: &AuthRequest) -> Result<String> {
    let url = url::Url::parse(&format!("http://127.0.0.1{target}")).context(UNREACHABLE)?;
    let param = |name: &str| url.query_pairs().find(|(key, _)| key == name).map(|(_, value)| value.into_owned());
    if param("state").as_deref() != Some(request.state.as_str()) {
        bail!("This answer didn't come from Aperto's sign-in. Nothing was saved.");
    }
    if let Some(error) = param("error") {
        if error == "access_denied" {
            bail!("You cancelled signing in.");
        }
        bail!("F95zone didn't sign you in: {}", param("error_description").unwrap_or(error));
    }
    if param("iss").as_deref() != Some(request.endpoints.issuer.as_str()) {
        bail!("This answer didn't come from F95zone. Nothing was saved.");
    }
    param("code").filter(|code| !code.is_empty()).context("F95zone didn't send a code. Try again.")
}

fn sign_in_with(core: &Aperto, request: &AuthRequest, code: &str) -> Result<()> {
    let refused = |error: crate::Error| if error.to_string() == SIGNED_OUT { anyhow!(NOT_ACCEPTED) } else { error };
    let grant = [
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", &request.redirect_uri),
        ("client_id", &request.client_id),
        ("code_verifier", &request.verifier),
    ];
    let answer = post_form(&request.endpoints.token_endpoint, &grant)?;
    let tokens = token_answer(answer, &request.client_id, None, chrono::Utc::now().timestamp()).map_err(refused)?;
    let name =
        user_name(get(&request.endpoints.userinfo_endpoint, true, Some(&tokens.access_token))?).map_err(refused)?;
    {
        let _turn = renewing();
        save(core, &tokens)?;
    }
    core.accounts.set(StoreSite::F95, AccountState::SignedIn { name });
    Ok(())
}

/// The token endpoint's answer. A refusal (4xx) reads as signed out; anything else that isn't
/// tokens is "could not be reached". A renewal without a new refresh token keeps `refresh`.
fn token_answer((status, body): (u16, String), client_id: &str, refresh: Option<&str>, now: i64) -> Result<Tokens> {
    if (400..500).contains(&status) {
        bail!(SIGNED_OUT);
    }
    let json: Value = serde_json::from_str(&body).ok().filter(|_| status == 200).context(UNREACHABLE)?;
    let access = json["access_token"].as_str().filter(|access| !access.is_empty());
    let access = access.context("F95zone didn't send a sign-in key. Try again.")?;
    let fresh = json["refresh_token"].as_str().filter(|refresh| !refresh.is_empty());
    Ok(Tokens {
        access_token: access.to_string(),
        refresh_token: fresh.or(refresh).unwrap_or_default().to_string(),
        expires_at: now + json["expires_in"].as_i64().unwrap_or(3600) - 60,
        client_id: client_id.to_string(),
    })
}

/// The account name in a `userinfo` answer.
fn user_name((status, body): (u16, String)) -> Result<String> {
    match status {
        200 => {}
        401 | 403 => bail!(SIGNED_OUT),
        _ => bail!(UNREACHABLE),
    }
    let json: Value = serde_json::from_str(&body).context(UNREACHABLE)?;
    let name = [&json["preferred_username"], &json["name"]].into_iter().find_map(|name| name.as_str());
    match name.map(str::trim) {
        Some(name) if !name.is_empty() => Ok(decode(name)),
        _ => bail!("F95zone didn't say who signed in. Try again."),
    }
}

/// A library API GET with the account's access token (see [`with_token`]).
fn api_get(core: &Aperto, url: &str) -> Result<(u16, String)> {
    let generation = core.accounts.generation(StoreSite::F95);
    with_token(core, generation, &|access| get(url, true, Some(access)), &renew)
}

/// `send` with the access token. A 401 renews the token once and sends again; refused again, or
/// a refused renewal, expires the account, but only the one `generation` (read when the request
/// started) belongs to.
fn with_token(
    core: &Aperto,
    generation: u64,
    send: &dyn Fn(&str) -> Result<(u16, String)>,
    renew: &dyn Fn(&Tokens) -> Result<Tokens>,
) -> Result<(u16, String)> {
    let access = access_token(core, generation, None, renew)?;
    let answer = send(&access)?;
    if answer.0 != 401 {
        return Ok(answer);
    }
    let access = access_token(core, generation, Some(&access), renew)?;
    let answer = send(&access)?;
    if answer.0 == 401 {
        core.accounts.expire_since(StoreSite::F95, generation);
        bail!(SIGNED_OUT);
    }
    Ok(answer)
}

/// The stored access token, renewed first when it ran out or is `stale` (refused). One renewal
/// at a time: a caller that waited finds the token the first one got and uses it.
fn access_token(
    core: &Aperto,
    generation: u64,
    stale: Option<&str>,
    renew: &dyn Fn(&Tokens) -> Result<Tokens>,
) -> Result<String> {
    let _turn = renewing();
    let Some(tokens) = stored(core)? else { bail!(NOT_SIGNED_IN) };
    if tokens.expires_at > chrono::Utc::now().timestamp() && Some(tokens.access_token.as_str()) != stale {
        return Ok(tokens.access_token);
    }
    let renewed = renew(&tokens).inspect_err(|error| {
        if error.to_string() == SIGNED_OUT {
            core.accounts.expire_since(StoreSite::F95, generation);
        }
    })?;
    save(core, &renewed)?;
    Ok(renewed.access_token)
}

fn renew(tokens: &Tokens) -> Result<Tokens> {
    let grant =
        [("grant_type", "refresh_token"), ("refresh_token", &tokens.refresh_token), ("client_id", &tokens.client_id)];
    let answer = post_form(&endpoints()?.token_endpoint, &grant)?;
    token_answer(answer, &tokens.client_id, Some(&tokens.refresh_token), chrono::Utc::now().timestamp())
}

fn revoke(tokens: &Tokens) -> Result<()> {
    let Some(url) = endpoints()?.revocation_endpoint else { return Ok(()) };
    let token = if tokens.refresh_token.is_empty() { &tokens.access_token } else { &tokens.refresh_token };
    post_form(&url, &[("token", token), ("client_id", &tokens.client_id)])?;
    Ok(())
}

/// Held while tokens are read and renewed, written at sign-in or deleted at sign-out.
fn renewing() -> MutexGuard<'static, ()> {
    static RENEWING: Mutex<()> = Mutex::new(());
    RENEWING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The stored tokens; an unreadable credential counts as none (signing in replaces it).
fn stored(core: &Aperto) -> Result<Option<Tokens>> {
    let Some(text) = core.accounts.credential(StoreSite::F95)? else { return Ok(None) };
    Ok(serde_json::from_str(&text).inspect_err(|error| log::warn!("The F95zone sign-in is unreadable: {error}")).ok())
}

fn save(core: &Aperto, tokens: &Tokens) -> Result<()> {
    core.accounts.set_credential(StoreSite::F95, Some(&serde_json::to_string(tokens)?))
}

/// `/oidc/discovery`, read once per run. Every endpoint must be F95zone's own.
fn endpoints() -> Result<Endpoints> {
    static KNOWN: Mutex<Option<Endpoints>> = Mutex::new(None);
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(endpoints) = &*known {
        return Ok(endpoints.clone());
    }
    let (status, body) = get(&format!("{SITE}/oidc/discovery"), true, None)?;
    let endpoints: Endpoints = serde_json::from_str(&body).ok().filter(|_| status == 200).context(UNREACHABLE)?;
    let ours = |url: &str| url.starts_with(&format!("{SITE}/"));
    let urls = [&endpoints.authorization_endpoint, &endpoints.token_endpoint, &endpoints.userinfo_endpoint];
    if !urls.into_iter().chain(&endpoints.revocation_endpoint).all(|url| ours(url)) {
        bail!(UNREACHABLE);
    }
    *known = Some(endpoints.clone());
    Ok(endpoints)
}

/// The browser's first request for `/callback` and its target. Anything else (a favicon) gets a
/// 404 and the wait goes on.
fn wait_for_callback(listener: &TcpListener, cancel: &Cancel, wait: Duration) -> Result<(TcpStream, String)> {
    listener.set_nonblocking(true)?;
    let deadline = Instant::now() + wait;
    loop {
        cancel.check()?;
        match listener.accept() {
            Ok((mut stream, _)) => {
                // Accepted sockets inherit the listener's non-blocking mode on macOS.
                stream.set_nonblocking(false)?;
                stream.set_read_timeout(Some(Duration::from_secs(5)))?;
                let Some(target) = request_target(&mut stream) else { continue };
                if target.split('?').next() == Some("/callback") {
                    return Ok((stream, target));
                }
                reply(&mut stream, 404, "Not found.");
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() > deadline {
                    bail!("F95zone didn't answer within 5 minutes. Sign in again.");
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(error) => return Err(error.into()),
        }
    }
}

/// The target of a `GET` request (`/callback?code=…`).
fn request_target(stream: &mut TcpStream) -> Option<String> {
    let mut head = Vec::new();
    let mut chunk = [0u8; 2048];
    while !head.windows(4).any(|end| end == b"\r\n\r\n") && head.len() < 16 * 1024 {
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 {
            break;
        }
        head.extend_from_slice(&chunk[..read]);
    }
    let head = String::from_utf8_lossy(&head);
    let mut line = head.lines().next()?.split(' ');
    (line.next()? == "GET").then(|| line.next().map(String::from)).flatten()
}

/// A tiny page for the browser.
fn reply(stream: &mut TcpStream, status: u16, text: &str) {
    let text = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let body = format!(
        r#"<!doctype html><meta charset="utf-8"><title>Aperto</title><p style="font:15px -apple-system,sans-serif;max-width:32em;margin:4em auto;text-align:center">{text}</p>"#
    );
    let reason = if status == 200 { "OK" } else { "Not Found" };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(format!("{head}{body}").as_bytes());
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
fn get(url: &str, json: bool, bearer: Option<&str>) -> Result<(u16, String)> {
    let mut request = net::agent(Duration::from_secs(20)).get(url);
    if json {
        request = request.header("Accept", "application/json");
    }
    if let Some(access) = bearer {
        request = request.header("Authorization", format!("Bearer {access}"));
    }
    through_gate(|| request.call())
}

/// A form POST through the gate (the OIDC token and revoke endpoints).
fn post_form(url: &str, form: &[(&str, &str)]) -> Result<(u16, String)> {
    let request = net::agent(Duration::from_secs(20)).post(url).header("Accept", "application/json");
    through_gate(|| request.send_form(form.iter().copied()))
}

fn through_gate(
    send: impl FnOnce() -> std::result::Result<ureq::http::Response<ureq::Body>, ureq::Error>,
) -> Result<(u16, String)> {
    #[cfg(test)]
    tests::REQUESTS.with(|count| count.set(count.get() + 1));
    GATE.enter()?;
    let mut response = send().map_err(|error| anyhow!(error).context(UNREACHABLE))?;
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
    use std::cell::Cell;
    use std::sync::Arc;

    thread_local! {
        /// Requests this test thread sent (or tried to).
        pub(super) static REQUESTS: Cell<usize> = const { Cell::new(0) };
    }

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
                developer: Some("Hreinn Games".into()),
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

    // Sign-in

    fn request() -> AuthRequest {
        AuthRequest {
            client_id: "client-1".into(),
            redirect_uri: "http://127.0.0.1:4567/callback".into(),
            state: "state-1".into(),
            nonce: "nonce-1".into(),
            verifier: "dBjftJeZ4CVP-mJ92K1o3GfYEn2cTkGdiFi7MB9Mm6k".into(),
            endpoints: Endpoints {
                issuer: "https://f95zone.to/oidc".into(),
                authorization_endpoint: "https://f95zone.to/oidc/authorize".into(),
                token_endpoint: "https://f95zone.to/oidc/token".into(),
                userinfo_endpoint: "https://f95zone.to/oidc/userinfo".into(),
                revocation_endpoint: Some("https://f95zone.to/oidc/revoke".into()),
            },
        }
    }

    #[test]
    fn asks_for_a_code_with_an_s256_challenge() {
        let url = url::Url::parse(&authorize_url(&request()).unwrap()).unwrap();
        assert_eq!(url.as_str().split('?').next(), Some("https://f95zone.to/oidc/authorize"));
        let params: Vec<(String, String)> = url.query_pairs().into_owned().collect();
        let expected = [
            ("response_type", "code"),
            ("client_id", "client-1"),
            ("redirect_uri", "http://127.0.0.1:4567/callback"),
            ("scope", "openid profile library"),
            ("state", "state-1"),
            ("nonce", "nonce-1"),
            // base64url(sha256(verifier)), worked out with openssl.
            ("code_challenge", "B6ZjoRalE-feBkc4mYxFKXfkGqbBuovnck9p5GkFFrY"),
            ("code_challenge_method", "S256"),
            ("prompt", "consent"),
        ];
        assert_eq!(params, expected.map(|(key, value)| (key.to_string(), value.to_string())));
    }

    #[test]
    fn takes_only_the_answer_to_this_sign_in_from_f95zone() {
        let request = request();
        let read = |target: &str| read_callback(target, &request).map_err(|error| error.to_string());
        let ok = "/callback?code=abc&state=state-1&iss=https%3A%2F%2Ff95zone.to%2Foidc";
        assert_eq!(read(ok), Ok("abc".into()));
        assert!(
            read("/callback?code=abc&state=other&iss=https%3A%2F%2Ff95zone.to%2Foidc")
                .unwrap_err()
                .contains("Nothing was saved")
        );
        assert!(
            read("/callback?code=abc&state=state-1&iss=https%3A%2F%2Fevil.example")
                .unwrap_err()
                .contains("Nothing was saved")
        );
        assert_eq!(read("/callback?error=access_denied&state=state-1"), Err("You cancelled signing in.".into()));
        assert_eq!(
            read("/callback?error=server_error&error_description=Try+later&state=state-1"),
            Err("F95zone didn't sign you in: Try later".into())
        );
    }

    #[test]
    fn waits_for_the_callback_and_answers_other_requests_with_404() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let browser = std::thread::spawn(move || {
            let ask = |path: &str| {
                let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
                write!(stream, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
                let mut answer = String::new();
                stream.read_to_string(&mut answer).unwrap();
                answer
            };
            (ask("/favicon.ico"), ask("/callback?code=abc&state=s"))
        });
        let (mut stream, target) = wait_for_callback(&listener, &Cancel::new(), Duration::from_secs(10)).unwrap();
        assert_eq!(target, "/callback?code=abc&state=s");
        reply(&mut stream, 200, "Signed in to Aperto. You can close this tab.");
        drop(stream);
        let (favicon, callback) = browser.join().unwrap();
        assert!(favicon.starts_with("HTTP/1.1 404"));
        assert!(callback.starts_with("HTTP/1.1 200") && callback.contains("Signed in to Aperto."));

        let cancel = Cancel::new();
        cancel.cancel();
        assert!(crate::error::is_cancelled(
            &wait_for_callback(&listener, &cancel, Duration::from_secs(10)).unwrap_err()
        ));
    }

    #[test]
    fn reads_tokens_and_when_they_run_out() {
        let tokens = token_answer(
            (
                200,
                r#"{"access_token":"a","refresh_token":"r","expires_in":7200,"scope":"openid profile library"}"#.into(),
            ),
            "client-1",
            None,
            1_000,
        )
        .unwrap();
        assert_eq!(
            tokens,
            Tokens {
                access_token: "a".into(),
                refresh_token: "r".into(),
                expires_at: 8_140,
                client_id: "client-1".into()
            }
        );
        // A renewal without a new refresh token keeps the old one; no expiry means an hour.
        let renewed = token_answer((200, r#"{"access_token":"b"}"#.into()), "client-1", Some("r"), 0).unwrap();
        assert_eq!((renewed.refresh_token.as_str(), renewed.expires_at), ("r", 3_540));
        let refused = token_answer((400, r#"{"error":"invalid_grant"}"#.into()), "client-1", Some("r"), 0);
        assert_eq!(refused.unwrap_err().to_string(), SIGNED_OUT);
        let outage = token_answer((502, "Bad gateway".into()), "client-1", Some("r"), 0);
        assert_eq!(outage.unwrap_err().to_string(), UNREACHABLE);
        assert!(token_answer((200, "{}".into()), "client-1", None, 0).is_err());
    }

    fn signed_in_core(access: &str) -> (tempfile::TempDir, Arc<Aperto>) {
        let dir = tempfile::tempdir().unwrap();
        let core = Aperto::open(dir.path()).unwrap();
        let tokens = Tokens {
            access_token: access.into(),
            refresh_token: "refresh-1".into(),
            expires_at: i64::MAX,
            client_id: "client-1".into(),
        };
        save(&core, &tokens).unwrap();
        core.accounts.set(StoreSite::F95, AccountState::SignedIn { name: "dk".into() });
        (dir, core)
    }

    fn renewed(access: &str) -> Tokens {
        Tokens {
            access_token: access.into(),
            refresh_token: "refresh-2".into(),
            expires_at: chrono::Utc::now().timestamp() + 3600,
            client_id: "client-1".into(),
        }
    }

    #[test]
    fn a_401_renews_the_token_once_and_asks_again() {
        let (_dir, core) = signed_in_core("access-1");
        let sent = Mutex::new(Vec::new());
        let renewals = Cell::new(0);
        let send = |access: &str| {
            sent.lock().unwrap().push(access.to_string());
            Ok(if access == "access-2" { (200, "{}".to_string()) } else { (401, r#"{"error":"sign_in"}"#.to_string()) })
        };
        let renew = |tokens: &Tokens| {
            renewals.set(renewals.get() + 1);
            assert_eq!(tokens.refresh_token, "refresh-1");
            Ok(renewed("access-2"))
        };
        let generation = core.accounts.generation(StoreSite::F95);
        assert_eq!(with_token(&core, generation, &send, &renew).unwrap().0, 200);
        assert_eq!(*sent.lock().unwrap(), ["access-1", "access-2"]);
        assert_eq!(renewals.get(), 1);
        assert_eq!(stored(&core).unwrap().unwrap().refresh_token, "refresh-2");
        assert!(core.accounts.state(StoreSite::F95).is_signed_in());
    }

    #[test]
    fn a_refusal_expires_only_the_account_the_request_was_for() {
        let (_dir, core) = signed_in_core("access-1");
        let refused = |_: &str| Ok((401, r#"{"error":"sign_in"}"#.to_string()));
        let started = core.accounts.generation(StoreSite::F95);
        // Signed in again (as someone else) while the request ran: that account stays.
        core.accounts.set(StoreSite::F95, AccountState::SignedIn { name: "sol".into() });
        let error = with_token(&core, started, &refused, &|_| bail!(SIGNED_OUT)).unwrap_err();
        assert_eq!(error.to_string(), SIGNED_OUT);
        assert_eq!(core.accounts.state(StoreSite::F95), AccountState::SignedIn { name: "sol".into() });

        // The current account's renewal refused: expired.
        let current = core.accounts.generation(StoreSite::F95);
        with_token(&core, current, &refused, &|_| bail!(SIGNED_OUT)).unwrap_err();
        assert_eq!(core.accounts.state(StoreSite::F95), AccountState::Expired { name: "sol".into() });

        // Renewed, then refused again: expired too.
        core.accounts.set(StoreSite::F95, AccountState::SignedIn { name: "sol".into() });
        let current = core.accounts.generation(StoreSite::F95);
        with_token(&core, current, &refused, &|_| Ok(renewed("access-3"))).unwrap_err();
        assert_eq!(core.accounts.state(StoreSite::F95), AccountState::Expired { name: "sol".into() });
    }

    #[test]
    fn signed_out_searches_and_matches_nothing_without_asking() {
        let dir = tempfile::tempdir().unwrap();
        let core = Aperto::open(dir.path()).unwrap();
        core.accounts.set(StoreSite::F95, AccountState::SignedOut);
        REQUESTS.with(|count| count.set(0));
        assert_eq!(search(&core, "Noxian Nights").unwrap_err().to_string(), SIGN_IN_TO_SEARCH);
        assert_eq!(match_thread(&core, "Noxian Nights").unwrap(), None);
        assert_eq!(REQUESTS.with(Cell::get), 0);
    }
}
