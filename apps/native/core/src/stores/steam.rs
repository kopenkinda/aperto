//! Steam store account, owned games, and installing through the Steam client (spec: stores.md
//! §2 Steam, §4.1). Owner: stores-a.
//!
//! The account is the store's web session: the sign-in window's cookies, sent with every store
//! request. Steam renews its sign-in cookie through redirects, which [`net::session_get`]
//! follows and saves, as a browser would.

use super::{OwnedGame, Platform};
use crate::Aperto;
use crate::accounts::{self, AccountState, CookieJar, SignInResult};
use crate::error::{Context, Result, bail};
use crate::model::{StoreSite, compare_text, format_size};
use crate::net;
use crate::task::{Cancel, OnProgress, Progress};
use crate::windows::crossover;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

const STORE: &str = "https://store.steampowered.com";
/// The account page answers only a signed-in session; others go to the login page.
const ACCOUNT: &str = "https://store.steampowered.com/account/";
const USER_DATA: &str = "https://store.steampowered.com/dynamicstore/userdata/";
const UNREACHABLE: &str = "Steam could not be reached. Try again.";

/// SteamID64: the first 17 digits of the decoded `steamLoginSecure` cookie.
pub fn steam_id_from_cookie(value: &str) -> Option<String> {
    let decoded = percent_encoding::percent_decode_str(value).decode_utf8_lossy();
    let digits: String = decoded.chars().take_while(char::is_ascii_digit).take(17).collect();
    (digits.len() == 17).then_some(digits)
}

/// Owned app ids from `dynamicstore/userdata`; `None` when signed out (both lists empty).
pub fn owned_app_ids(json: &str) -> Option<Vec<u64>> {
    let body: Value = serde_json::from_str(json).ok()?;
    let list = |key: &str| body.get(key).and_then(Value::as_array).filter(|list| !list.is_empty());
    let apps = list("rgOwnedApps");
    if apps.is_none() && list("rgOwnedPackages").is_none() {
        return None;
    }
    Some(apps.map(|apps| apps.iter().filter_map(Value::as_u64).collect()).unwrap_or_default())
}

/// Stores the cookies, reads the persona name ("your Steam account" fallback), signs in.
pub fn finish_sign_in(core: &Aperto, result: SignInResult) -> Result<()> {
    let Some(id) = result.cookies.get("steamLoginSecure", STORE).and_then(steam_id_from_cookie) else {
        bail!("Steam did not finish signing in. Try again.");
    };
    let name = persona(&id).unwrap_or_else(|| accounts::fallback_name(StoreSite::Steam));
    core.accounts.set_cookies(StoreSite::Steam, Some(&result.cookies))?;
    core.accounts.set(StoreSite::Steam, AccountState::SignedIn { name });
    Ok(())
}

/// The account state the stored cookies prove (network errors keep it signed in).
pub fn verify(core: &Aperto) -> Result<AccountState> {
    let known = core.accounts.state(StoreSite::Steam).name().map(str::to_string);
    session(core, |jar| {
        if !signed_in(jar)? {
            return Ok(AccountState::Expired {
                name: known.unwrap_or_else(|| accounts::fallback_name(StoreSite::Steam)),
            });
        }
        let id = jar.get("steamLoginSecure", STORE).and_then(steam_id_from_cookie);
        let name = id.and_then(|id| persona(&id)).or(known);
        Ok(AccountState::SignedIn { name: name.unwrap_or_else(|| accounts::fallback_name(StoreSite::Steam)) })
    })
}

pub fn owned_games(core: &Aperto) -> Result<Vec<OwnedGame>> {
    let ids = session(core, |jar| {
        let response = net::session_get(jar, USER_DATA, Duration::from_secs(30)).context(UNREACHABLE)?;
        if matches!(response.status, 401 | 403) {
            return Ok(None);
        }
        if !(200..300).contains(&response.status) {
            bail!(UNREACHABLE);
        }
        match owned_app_ids(&response.body) {
            Some(ids) => Ok(Some(ids)),
            // Signed out, Steam answers with empty lists, and so it does for an account that owns
            // nothing; the account page tells them apart.
            None => Ok(signed_in(jar).context(UNREACHABLE)?.then(Vec::new)),
        }
    })?;
    let Some(ids) = ids else {
        accounts::refused(core, StoreSite::Steam);
        bail!("Steam signed Aperto out. Sign in again in Settings.");
    };
    let adult = core.library().adult_content == Some(true);
    let agent = net::agent(Duration::from_secs(30));
    let mut games = Vec::new();
    for batch in ids.chunks(100) {
        let input = serde_json::json!({
            "ids": batch.iter().map(|appid| serde_json::json!({ "appid": appid })).collect::<Vec<_>>(),
            "context": { "language": "english", "country_code": "US" },
            "data_request": { "include_assets": true, "include_platforms": true },
        });
        let mut response = agent
            .get("https://api.steampowered.com/IStoreBrowseService/GetItems/v1/")
            .query("input_json", input.to_string())
            .call()
            .context(UNREACHABLE)?;
        if !response.status().is_success() {
            bail!(UNREACHABLE);
        }
        let body = response.body_mut().with_config().limit(64 * 1024 * 1024).read_to_string().context(UNREACHABLE)?;
        games.extend(store_items(&body, adult));
    }
    games.sort_by(|a, b| compare_text(&a.title, &b.title));
    Ok(games)
}

/// Games among GetItems' store items. Apps that are not games are left out, and so are adult
/// games unless `adult` is on.
fn store_items(json: &str, adult: bool) -> Vec<OwnedGame> {
    // Steam's content descriptors for adult sexual content: 3 is adult only, 4 is frequent
    // nudity or sexual content. 1, some nudity, is common in mainstream games and does not count.
    const ADULT: [u64; 2] = [3, 4];
    let body: Value = serde_json::from_str(json).unwrap_or_default();
    let items = body["response"]["store_items"].as_array().cloned().unwrap_or_default();
    items
        .iter()
        .filter_map(|item| {
            let id = item["appid"].as_u64().or(item["id"].as_u64()).filter(|id| *id != 0)?;
            let title = item["name"].as_str().filter(|name| !name.is_empty())?;
            // Type 0 is a game; DLC, soundtracks, and software have other types.
            if item["type"].as_u64() != Some(0) {
                return None;
            }
            let descriptors = item["content_descriptorids"].as_array();
            if !adult && descriptors.is_some_and(|ids| ids.iter().any(|id| id.as_u64().is_some_and(|id| ADULT.contains(&id)))) {
                return None;
            }
            let assets = &item["assets"];
            let art = assets["small_capsule"].as_str().or(assets["header"].as_str()).filter(|art| !art.is_empty());
            let format = assets["asset_url_format"].as_str().filter(|format| !format.is_empty());
            let cover = art.zip(format).map(|(art, format)| {
                format!("https://shared.akamai.steamstatic.com/store_item_assets/{}", format.replacen("${FILENAME}", art, 1))
            });
            let platforms = &item["platforms"];
            let platforms = [("mac", Platform::Mac), ("windows", Platform::Windows), ("steamos_linux", Platform::Linux)]
                .into_iter()
                .filter(|(key, _)| platforms[key].as_bool() == Some(true))
                .map(|(_, platform)| platform)
                .collect();
            Some(OwnedGame {
                site: StoreSite::Steam,
                id: id.to_string(),
                game_id: id.to_string(),
                title: title.into(),
                page: id.to_string(),
                cover,
                author: String::new(),
                platforms,
            })
        })
        .collect()
}

/// Asks Mac Steam or a bottle's Steam to install the game and follows its manifest until done.
/// Stopping only stops following; Steam goes on installing.
pub fn install(core: &Aperto, game: &OwnedGame, cancel: &Cancel, on_progress: OnProgress) -> Result<()> {
    let title = &game.title;
    let mac = game.platforms.contains(&Platform::Mac);
    let home = crate::store::home();
    let mac_steam = Path::new("/Applications/Steam.app").exists() || home.join("Applications/Steam.app").exists();
    let libraries = if mac && mac_steam {
        let libraries = crate::scan::steam::mac_steam_libraries();
        let status = Command::new("/usr/bin/open").args(["-g", &format!("steam://install/{}", game.id)]).status()?;
        if !status.success() {
            bail!("Install Steam for Mac to install {title}.");
        }
        libraries
    } else {
        let clients = if Path::new(crossover::WINE).exists() { bottle_clients() } else { Vec::new() };
        let default = core.library().default_bottle;
        let client = clients.iter().find(|client| Some(&client.bottle) == default.as_ref()).or(clients.first());
        let Some(client) = client.filter(|_| game.platforms.contains(&Platform::Windows)) else {
            if mac {
                bail!("Install Steam for Mac to install {title}.");
            }
            bail!("{title} is a Windows game, which needs Steam installed in a CrossOver bottle.");
        };
        let args = [client.exe.to_string_lossy().into_owned(), format!("steam://install/{}", game.id)];
        let mut child = Command::new(crossover::WINE)
            .args(crossover::wine_args(&client.bottle, &args, crossover::Run::Game))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        // Steam keeps running after Aperto stops following it; reap it whenever it exits.
        std::thread::spawn(move || child.wait());
        client.libraries.clone()
    };
    on_progress(Progress::step("Confirm the install in Steam…"));
    let asked = Instant::now();
    let mut started = false;
    let mut detail = String::new();
    loop {
        cancel.check()?;
        match crate::scan::steam::install_state(&libraries, &game.id) {
            Some(state) if state.done => break,
            Some(state) => {
                started = true;
                let next = match state.total {
                    Some(total) => format!("{} of {} in Steam", format_size(state.received), format_size(total)),
                    None => "Installing in Steam…".to_string(),
                };
                if next != detail {
                    let fraction = state.total.map(|total| (state.received as f64 / total as f64).min(1.0));
                    on_progress(Progress { detail: next.clone(), fraction });
                    detail = next;
                }
            }
            // The user cancelled the install in Steam, which removes its manifest.
            None if started => bail!("Steam stopped installing {title}."),
            None if asked.elapsed() >= Duration::from_secs(15 * 60) => bail!("Steam did not start installing {title}."),
            None => {}
        }
        for _ in 0..30 {
            cancel.check()?;
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    crate::scan::scan_games_folder(core, true)?;
    core.notifier.notify(format!("{title} is installed"), "Steam finished installing it. It is in your library.");
    Ok(())
}

/// The account's cookies for `work`, which may refresh them; a changed jar is saved, unless a
/// sign-in or sign-out replaced the credential meanwhile.
fn session<T>(core: &Aperto, work: impl FnOnce(&mut CookieJar) -> Result<T>) -> Result<T> {
    let Some(mut jar) = core.accounts.cookies(StoreSite::Steam)? else {
        core.accounts.set(StoreSite::Steam, AccountState::SignedOut);
        bail!("Sign in to Steam in Settings first.");
    };
    let read = jar.clone();
    let result = work(&mut jar);
    if jar != read && core.accounts.cookies(StoreSite::Steam).ok().flatten().as_ref() == Some(&read) {
        core.accounts.set_cookies(StoreSite::Steam, Some(&jar))?;
    }
    result
}

/// Whether the session is signed in. Fails when Steam cannot be asked.
fn signed_in(jar: &mut CookieJar) -> Result<bool> {
    let response = net::session_get(jar, ACCOUNT, Duration::from_secs(30))?;
    if response.url.starts_with("https://store.steampowered.com/account") && (200..300).contains(&response.status) {
        return Ok(true);
    }
    if response.url.contains("/login") || matches!(response.status, 401 | 403) {
        return Ok(false);
    }
    bail!("Steam's account page answered HTTP {}", response.status)
}

/// A Steam profile's public name, or `None` when it cannot be read.
fn persona(id: &str) -> Option<String> {
    static NAME: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"<steamID><!\[CDATA\[(.*?)\]\]></steamID>").unwrap());
    let url = format!("https://steamcommunity.com/profiles/{id}/?xml=1");
    let mut response = net::agent(Duration::from_secs(20)).get(&url).call().ok()?;
    if !response.status().is_success() {
        return None;
    }
    let text = response.body_mut().read_to_string().ok()?;
    NAME.captures(&text).map(|found| found[1].to_string())
}

/// Steam installed in a CrossOver bottle.
struct BottleSteam {
    bottle: String,
    exe: PathBuf,
    libraries: Vec<PathBuf>,
}

fn bottle_clients() -> Vec<BottleSteam> {
    let mut clients = Vec::new();
    for bottle in crossover::list_bottles().unwrap_or_default() {
        let drive = crossover::bottles_folder().join(&bottle).join("drive_c");
        for programs in ["Program Files (x86)", "Program Files"] {
            let client = drive.join(programs).join("Steam");
            if !client.join("steam.exe").exists() {
                continue;
            }
            let folders = std::fs::read_to_string(client.join("steamapps/libraryfolders.vdf")).unwrap_or_default();
            let mut libraries = vec![client.clone()];
            for location in crate::scan::steam::steam_values(&folders).remove("path").unwrap_or_default() {
                if let Some(library) = crossover::bottle_path(&bottle, &location)
                    && !libraries.contains(&library)
                {
                    libraries.push(library);
                }
            }
            clients.push(BottleSteam { bottle: bottle.clone(), exe: client.join("steam.exe"), libraries });
        }
    }
    clients
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::Cookie;

    #[test]
    fn reads_owned_apps_and_knows_a_signed_out_answer() {
        assert_eq!(owned_app_ids(r#"{"rgOwnedApps":[10,20],"rgOwnedPackages":[1]}"#), Some(vec![10, 20]));
        assert_eq!(owned_app_ids(r#"{"rgOwnedApps":[],"rgOwnedPackages":[]}"#), None);
        assert_eq!(owned_app_ids(""), None);
        assert_eq!(steam_id_from_cookie("76561197960287930%7C%7CeyJhbGciOi").as_deref(), Some("76561197960287930"));
    }

    #[test]
    fn owned_games_leave_out_apps_that_are_not_games_and_adult_games_when_asked() {
        let json = r#"{"response":{"store_items":[
            {"appid":20,"name":"Zeta","type":0,"platforms":{"windows":true},
             "assets":{"asset_url_format":"steam/apps/20/${FILENAME}","header":"h.jpg"}},
            {"appid":10,"name":"Alpha","type":0,"platforms":{"windows":true,"mac":true}},
            {"appid":30,"name":"Alpha Soundtrack","type":4},
            {"appid":40,"name":"Beta Date","type":0,"content_descriptorids":[1,3,4]},
            {"appid":50,"name":"Gamma","type":0,"content_descriptorids":[1]}]}}"#;
        assert!(store_items(json, true).iter().any(|game| game.id == "40"));
        let games = store_items(json, false);
        let ids: Vec<_> = games.iter().map(|game| game.id.as_str()).collect();
        assert_eq!(ids, ["20", "10", "50"]);
        assert_eq!(games[0].platforms, [Platform::Windows]);
        assert_eq!(games[1].platforms, [Platform::Mac, Platform::Windows]);
        assert_eq!(
            games[0].cover.as_deref(),
            Some("https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/20/h.jpg")
        );
        assert_eq!(games[1].cover, None);
    }

    #[test]
    fn a_sign_in_without_the_login_cookie_stores_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let core = Aperto::open(dir.path()).unwrap();
        let cookies = CookieJar(vec![Cookie {
            name: "sessionid".into(),
            value: "x".into(),
            domain: "store.steampowered.com".into(),
            path: "/".into(),
            ..Cookie::default()
        }]);
        let error = finish_sign_in(&core, SignInResult { url: ACCOUNT.into(), cookies }).unwrap_err();
        assert_eq!(error.to_string(), "Steam did not finish signing in. Try again.");
        assert_eq!(core.accounts.credential(StoreSite::Steam).unwrap(), None);
        assert_eq!(core.accounts.state(StoreSite::Steam), AccountState::Checking);
    }
}
