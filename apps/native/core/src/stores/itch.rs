//! itch.io API key account, owned games and downloads (spec: stores.md §2 itch.io, §4.3).
//! Owner: stores-b. Also holds the download helpers GOG and DLsite share, as itch.ts did.

use super::{OwnedGame, Platform};
use crate::Aperto;
use crate::accounts::AccountState;
use crate::error::{Context, Result, anyhow, bail};
use crate::model::{self, StoreSite, format_size};
use crate::net;
use crate::task::{Cancel, OnProgress, Progress};
use serde_json::Value;
use std::cmp::Ordering;
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;
use ureq::Body;
use ureq::http::Response;
use ureq::typestate::WithoutBody;

const API: &str = "https://api.itch.io";
const UNREACHABLE: &str = "itch.io could not be reached. Try again.";
const REFUSED: &str = "itch.io did not accept the API key. Sign in again with a new key.";

/// "Paste the API key from itch.io's API keys page." unless `^[A-Za-z0-9]{20,64}$`; checks the
/// profile, then stores the key.
pub fn sign_in(core: &Aperto, key: &str) -> Result<()> {
    let key = key.trim();
    if !(20..=64).contains(&key.len()) || !key.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        bail!("Paste the API key from itch.io's API keys page.");
    }
    let name = profile(core, key)?;
    core.accounts.set_credential(StoreSite::Itch, Some(key))?;
    core.accounts.set(StoreSite::Itch, AccountState::SignedIn { name });
    core.stores.forget_owned(StoreSite::Itch);
    Ok(())
}

pub fn verify(core: &Aperto) -> Result<AccountState> {
    let Some(key) = core.accounts.credential(StoreSite::Itch)? else { return Ok(AccountState::SignedOut) };
    Ok(match profile(core, &key) {
        Ok(name) => AccountState::SignedIn { name },
        Err(error) if error.to_string() == REFUSED => AccountState::Expired { name: known_name(core, StoreSite::Itch) },
        Err(error) => {
            log::warn!("Could not check the itch.io account: {error:#}");
            AccountState::SignedIn { name: known_name(core, StoreSite::Itch) }
        }
    })
}

pub fn owned_games(core: &Aperto, generation: u64) -> Result<Vec<OwnedGame>> {
    let key = key(core)?;
    let mut games = Vec::new();
    for page in 1..=50 {
        let body = call(core, Some(generation), &key, &format!("/profile/owned-keys?page={page}"))?;
        let (found, last) = owned_page(&body);
        games.extend(found);
        if last {
            break;
        }
    }
    Ok(games)
}

/// The build itch.io offers now of the owned game linked to `page` (`dev.itch.io/game`), picked
/// as [`download`] picks it: the owned game and the build's version, if it says one. `None` when
/// the account does not own a game at that page.
pub fn latest(core: &Aperto, page: &str, first: Option<Platform>) -> Result<Option<(OwnedGame, Option<String>)>> {
    let page = page_id(page);
    let owned = super::owned_games(core, StoreSite::Itch)?;
    let Some(game) = owned.into_iter().find(|game| page_id(&game.page) == page) else { return Ok(None) };
    let generation = core.accounts.generation(StoreSite::Itch);
    let uploads = uploads(core, generation, &game)?;
    // A game with nothing to download has no version to offer either.
    let version = choose_upload(&uploads, &game.title, first).ok().and_then(|upload| upload.version);
    Ok(Some((game, version)))
}

/// A page link without scheme, trailing slash or case.
fn page_id(page: &str) -> String {
    page.trim().trim_start_matches("https://").trim_start_matches("http://").trim_end_matches('/').to_lowercase()
}

fn uploads(core: &Aperto, generation: u64, game: &OwnedGame) -> Result<Value> {
    let key = key(core)?;
    call(core, Some(generation), &key, &format!("/games/{}/uploads?download_key_id={}", game.game_id, game.id))
}

/// Downloads the best upload (`first`, then Mac, then Windows, then web; no demos) into
/// `staging`; returns the downloaded file.
pub fn download(
    core: &Aperto,
    game: &OwnedGame,
    first: Option<Platform>,
    staging: &Path,
    cancel: &Cancel,
    on_progress: OnProgress,
) -> Result<PathBuf> {
    let generation = core.accounts.generation(StoreSite::Itch);
    let key = key(core)?;
    let upload = choose_upload(&uploads(core, generation, game)?, &game.title, first)?;
    let failed = || anyhow!("{} could not be downloaded from itch.io. Try again.", game.title);
    let mut response = download_request(&format!("{API}/uploads/{}/download?download_key_id={}", upload.id, game.id))
        .header("Authorization", format!("Bearer {key}"))
        .call()
        .map_err(|_| failed())?;
    if matches!(response.status().as_u16(), 401 | 403) {
        core.accounts.expire_since(StoreSite::Itch, generation);
    }
    if !response.status().is_success() {
        return Err(failed());
    }
    let total = content_length(&response).or(upload.size);
    let name = basename(&upload.filename).unwrap_or("download");
    let file = staging.join(name);
    let mut progress = ByteProgress::new(on_progress);
    save(&mut response, &file, cancel, &mut |received| progress.report(received, total))
        .map_err(|error| if crate::error::is_cancelled(&error) { error } else { error.context(failed()) })?;
    Ok(file)
}

/// The stored API key, or "Sign in to itch.io in Settings first."
fn key(core: &Aperto) -> Result<String> {
    core.accounts.credential(StoreSite::Itch)?.context("Sign in to itch.io in Settings first.")
}

/// A call to itch.io's API with `key`. With the stored key's `generation`, a refusal marks the
/// account expired, unless it changed since (see [`crate::accounts::Accounts::expire_since`]);
/// a key being checked (`None`) leaves the account as it is.
fn call(core: &Aperto, generation: Option<u64>, key: &str, path: &str) -> Result<Value> {
    let Ok(mut response) = net::agent(Duration::from_secs(20))
        .get(format!("{API}{path}"))
        .header("Authorization", format!("Bearer {key}"))
        .call()
    else {
        bail!(UNREACHABLE);
    };
    let body: Option<Value> = response.body_mut().read_json().ok();
    let errors: Vec<&str> = body
        .as_ref()
        .and_then(|body| body.get("errors"))
        .and_then(Value::as_array)
        .map(|errors| errors.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if errors.contains(&"invalid key") || matches!(response.status().as_u16(), 401 | 403) {
        if let Some(generation) = generation {
            core.accounts.expire_since(StoreSite::Itch, generation);
        }
        bail!(REFUSED);
    }
    match body {
        Some(body) if response.status().is_success() && body.get("errors").is_none() => Ok(body),
        _ => bail!("{}", errors.first().copied().unwrap_or(UNREACHABLE)),
    }
}

fn profile(core: &Aperto, key: &str) -> Result<String> {
    let body = call(core, None, key, "/profile")?;
    let user = &body["user"];
    let name = user["display_name"].as_str().filter(|name| !name.is_empty()).or(user["username"].as_str());
    Ok(name.context(UNREACHABLE)?.to_string())
}

/// A game's or upload's platforms, from the traits of newer API answers or the flags of older ones.
fn platforms(item: &Value) -> Vec<Platform> {
    let has = |name: &str| {
        item["traits"].as_array().is_some_and(|traits| traits.iter().any(|trait_| trait_ == name)) || item[name] == true
    };
    let mut found: Vec<Platform> =
        [("p_osx", Platform::Mac), ("p_windows", Platform::Windows), ("p_linux", Platform::Linux)]
            .into_iter()
            .filter(|(name, _)| has(name))
            .map(|(_, platform)| platform)
            .collect();
    if item["type"] == "html" {
        found.push(Platform::Web);
    }
    found
}

fn id_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// One page of owned keys: the games (tools, books, and soundtracks left out), and whether it was
/// the last page.
fn owned_page(body: &Value) -> (Vec<OwnedGame>, bool) {
    let keys = body["owned_keys"].as_array().map(Vec::as_slice).unwrap_or_default();
    let per_page = body["per_page"].as_u64().unwrap_or(50);
    let games = keys
        .iter()
        .filter_map(|owned| {
            let game = &owned["game"];
            if game["classification"].as_str().is_some_and(|kind| !kind.is_empty() && kind != "game") {
                return None;
            }
            let user = &game["user"];
            Some(OwnedGame {
                site: StoreSite::Itch,
                id: id_text(&owned["id"]),
                game_id: id_text(&game["id"]),
                title: game["title"].as_str()?.to_string(),
                page: game["url"]
                    .as_str()?
                    .trim_start_matches("https://")
                    .trim_start_matches("http://")
                    .trim_end_matches('/')
                    .to_string(),
                cover: game["cover_url"].as_str().map(str::to_string),
                author: user["display_name"]
                    .as_str()
                    .filter(|name| !name.is_empty())
                    .or(user["username"].as_str())
                    .unwrap_or_default()
                    .to_string(),
                platforms: platforms(game),
            })
        })
        .collect();
    (games, keys.is_empty() || (keys.len() as u64) < per_page)
}

#[derive(Debug, PartialEq)]
struct Upload {
    id: String,
    filename: String,
    size: Option<u64>,
    /// The build's own version, else one written in the file or display name.
    version: Option<String>,
}

/// The upload to download: one for `first` (the platform of the copy being updated), or else a
/// Mac build, or else a Windows one (CrossOver), or else a web one. Demos, soundtracks, and other
/// extras are skipped.
fn choose_upload(body: &Value, title: &str, first: Option<Platform>) -> Result<Upload> {
    let uploads = body["uploads"].as_array().map(Vec::as_slice).unwrap_or_default();
    let usable: Vec<&Value> = uploads
        .iter()
        .filter(|upload| {
            upload["demo"] != true
                && !upload["traits"].as_array().is_some_and(|traits| traits.iter().any(|trait_| trait_ == "demo"))
                && matches!(upload["type"].as_str(), None | Some("" | "default" | "html"))
        })
        .collect();
    let pick = |platform| usable.iter().find(|upload| platforms(upload).contains(&platform));
    let upload = first
        .and_then(pick)
        .or_else(|| pick(Platform::Mac))
        .or_else(|| pick(Platform::Windows))
        .or_else(|| pick(Platform::Web))
        .with_context(|| format!("{title} has no Mac, Windows, or web download on itch.io."))?;
    let filename = upload["filename"].as_str().unwrap_or_default();
    let named = model::versions_in(&[filename, upload["display_name"].as_str().unwrap_or_default()]);
    let version = upload["build"]["user_version"]
        .as_str()
        .map(str::trim)
        .filter(|version| !version.is_empty())
        .map(str::to_string)
        .or_else(|| named.into_iter().max_by(|a, b| model::compare_game_versions(a, b).unwrap_or(Ordering::Equal)));
    Ok(Upload {
        id: id_text(&upload["id"]),
        filename: filename.to_string(),
        size: upload["size"].as_u64().filter(|size| *size > 0),
        version,
    })
}

// --- Download helpers shared by itch.io, GOG and DLsite -------------------------------------

/// A GET for a large download: no overall time limit, but a stalled connection fails after a
/// minute (so Stop takes effect).
pub(super) fn download_request(url: &str) -> ureq::RequestBuilder<WithoutBody> {
    net::agent(Duration::from_secs(30))
        .get(url)
        .config()
        .timeout_global(None)
        .timeout_per_read(Some(Duration::from_secs(60)))
        .build()
}

pub(super) fn header<'a>(response: &'a Response<Body>, name: &str) -> Option<&'a str> {
    response.headers().get(name).and_then(|value| value.to_str().ok())
}

pub(super) fn content_length(response: &Response<Body>) -> Option<u64> {
    header(response, "content-length").and_then(|length| length.parse().ok()).filter(|length| *length > 0)
}

/// The last path segment (`path.basename`), unless it is empty, `.` or `..`.
pub(super) fn basename(name: &str) -> Option<&str> {
    name.trim_end_matches('/').rsplit('/').next().filter(|name| !matches!(*name, "" | "." | ".."))
}

/// Streams a response body into a new file (exclusive, 0600), checking `cancel` between chunks
/// and reporting the bytes received so far. Returns the byte count.
pub(super) fn save(
    response: &mut Response<Body>,
    file: &Path,
    cancel: &Cancel,
    on_bytes: &mut dyn FnMut(u64),
) -> Result<u64> {
    let mut out = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(file)?;
    let mut reader = response.body_mut().as_reader();
    let mut buffer = vec![0; 256 * 1024];
    let mut received = 0;
    loop {
        cancel.check()?;
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            return Ok(received);
        }
        out.write_all(&buffer[..read])?;
        received += read as u64;
        on_bytes(received);
    }
}

/// Download progress, reported only after each further MiB: "<received> of <total>" or
/// "<received>".
pub(super) struct ByteProgress<'a> {
    on_progress: OnProgress<'a>,
    reported: u64,
}

impl<'a> ByteProgress<'a> {
    pub(super) fn new(on_progress: OnProgress<'a>) -> Self {
        Self { on_progress, reported: 0 }
    }

    pub(super) fn report(&mut self, received: u64, total: Option<u64>) {
        if received < self.reported + 1024 * 1024 {
            return;
        }
        self.reported = received;
        let (detail, fraction) = match total {
            Some(total) => (
                format!("{} of {}", format_size(received), format_size(total)),
                Some((received as f64 / total as f64).min(1.0)),
            ),
            None => (format_size(received), None),
        };
        (self.on_progress)(Progress { detail, fraction });
    }
}

/// The account name to show when the store cannot say it right now (offline, refused): the one
/// already shown, else the Electron app's saved name, else "your <Store> account".
pub(super) fn known_name(core: &Aperto, store: StoreSite) -> String {
    core.accounts
        .state(store)
        .name()
        .map(str::to_string)
        .or_else(|| {
            core.store.read(|library| {
                let user = match store {
                    StoreSite::Gog => &library.gog_user,
                    StoreSite::Itch => &library.itch_user,
                    StoreSite::Dlsite => &library.dlsite_user,
                    StoreSite::Steam => &library.steam_user,
                    StoreSite::Epic => &library.epic_user,
                    StoreSite::F95 => return None,
                };
                user.as_ref().map(|user| user.name.clone())
            })
        })
        .unwrap_or_else(|| format!("your {} account", store.label()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn lists_owned_games_and_leaves_out_tools_and_soundtracks() {
        let body = json!({
            "per_page": 50,
            "owned_keys": [
                {"id": 11, "game": {
                    "id": 1, "title": "Lust Quest", "url": "https://dev.itch.io/lust-quest",
                    "classification": "game", "cover_url": "https://img.itch.zone/a.png",
                    "user": {"username": "dev", "display_name": "Dev"}, "traits": ["p_windows", "p_osx"]
                }},
                {"id": 12, "game": {"id": 2, "title": "OST", "url": "https://dev.itch.io/ost", "classification": "soundtrack"}}
            ]
        });
        let (games, last) = owned_page(&body);
        assert!(last);
        assert_eq!(
            games,
            vec![OwnedGame {
                site: StoreSite::Itch,
                id: "11".into(),
                game_id: "1".into(),
                title: "Lust Quest".into(),
                page: "dev.itch.io/lust-quest".into(),
                cover: Some("https://img.itch.zone/a.png".into()),
                author: "Dev".into(),
                platforms: vec![Platform::Mac, Platform::Windows],
            }]
        );
    }

    #[test]
    fn downloads_the_mac_build_first_then_windows_and_skips_demos() {
        let body = json!({"uploads": [
            {"id": 1, "filename": "demo.zip", "type": "default", "traits": ["p_osx", "demo"]},
            {"id": 2, "filename": "win.zip", "type": "default", "traits": ["p_windows"]},
            {"id": 3, "filename": "ost.zip", "type": "soundtrack", "traits": []},
            {"id": 4, "filename": "mac.zip", "type": "default", "p_osx": true}
        ]});
        assert_eq!(choose_upload(&body, "Lust Quest", None).unwrap().filename, "mac.zip");
        let error = choose_upload(
            &json!({"uploads": [{"id": 1, "filename": "a.zip", "demo": true, "p_osx": true}]}),
            "Lust Quest",
            None,
        );
        assert_eq!(error.unwrap_err().to_string(), "Lust Quest has no Mac, Windows, or web download on itch.io.");
    }

    #[test]
    fn reads_the_offered_version_from_the_build_else_the_file_name() {
        let body = json!({"uploads": [
            {"id": 1, "filename": "Magic-Academy-0.8.7-pc.zip", "type": "default", "traits": ["p_windows"]},
            {"id": 2, "filename": "magic-academy-mac.zip", "display_name": "Mac 0.8.6", "type": "default",
                "traits": ["p_osx"], "build": {"id": 9, "user_version": "0.8.7.1"}},
            {"id": 3, "filename": "web.zip", "type": "html"}
        ]});
        let pick = |first| {
            let upload = choose_upload(&body, "Magic Academy", first).unwrap();
            (upload.id, upload.version)
        };
        assert_eq!(pick(None), ("2".into(), Some("0.8.7.1".into())));
        // A Windows copy is compared with, and updated from, the Windows build.
        assert_eq!(pick(Some(Platform::Windows)), ("1".into(), Some("0.8.7".into())));
        assert_eq!(pick(Some(Platform::Web)), ("3".into(), None));
    }
}
