//! GOG account (token exchange and serialized refresh), owned games, installers (spec:
//! stores.md §2 GOG, §4.4). Owner: stores-b. Client id/secret are GOG Galaxy's public ones.

use super::itch::{ByteProgress, basename, download_request, known_name, save};
use super::{OwnedGame, Platform};
use crate::Aperto;
use crate::accounts::{AccountState, GOG_CLIENT_ID, GOG_REDIRECT};
use crate::error::{Context, Result, anyhow, bail};
use crate::model::StoreSite;
use crate::net;
use crate::task::{Cancel, OnProgress, Progress};
use crate::windows::crossover::{Run, WINE, wine_args};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;
use ureq::ResponseExt;
use ureq::config::RedirectAuthHeaders;

// GOG Galaxy's public client, which GOG's login page accepts for desktop apps; Heroic and
// lgogdownloader sign in with it too. Its secret is public, as any desktop app's is, and signs in
// no one by itself, so secret scanners are told to skip it.
const CLIENT_SECRET: &str = "9d85c43b1482497dbbce61f6e4aa173a433796eeae2ca8c5f6129f2dc4de46d9"; // ggignore

const SIGNED_OUT: &str = "GOG signed Aperto out. Sign in again in Settings.";
const UNREACHABLE: &str = "GOG could not be reached. Try again.";
const NOT_SIGNED_IN: &str = "Sign in to GOG in Settings first.";

/// In-memory access token. Refreshes hold `refresh` so two callers never trade the same
/// refresh token (GOG rotates them).
#[derive(Debug, Default)]
pub struct GogSession {
    /// `(access token, expires at unix seconds)`.
    pub access: Mutex<Option<(String, i64)>>,
    pub refresh: Mutex<()>,
}

/// What GOG's token endpoint answers.
#[derive(Debug)]
struct Tokens {
    access: String,
    refresh: String,
    expires_at: i64,
}

/// Exchanges the redirect's `code` (missing: nothing happens), stores the refresh token, signs in.
pub fn finish_sign_in(core: &Aperto, redirect_url: &str) -> Result<()> {
    let code = url::Url::parse(redirect_url)
        .ok()
        .and_then(|url| url.query_pairs().find(|(key, _)| key == "code").map(|(_, code)| code.into_owned()));
    let Some(code) = code else { return Ok(()) };
    let tokens = token(&[("grant_type", "authorization_code"), ("code", &code), ("redirect_uri", GOG_REDIRECT)])?;
    let name = profile(core, None, &tokens.access)?;
    {
        let _refreshing = core.stores.gog.refresh.lock().unwrap();
        core.accounts.set_credential(StoreSite::Gog, Some(&tokens.refresh))?;
        *core.stores.gog.access.lock().unwrap() = Some((tokens.access, tokens.expires_at));
    }
    core.accounts.set(StoreSite::Gog, AccountState::SignedIn { name });
    Ok(())
}

pub fn verify(core: &Aperto) -> Result<AccountState> {
    if core.accounts.credential(StoreSite::Gog)?.is_none() {
        return Ok(AccountState::SignedOut);
    }
    let generation = core.accounts.generation(StoreSite::Gog);
    Ok(match access_token(core, generation).and_then(|access| profile(core, Some(generation), &access)) {
        Ok(name) => AccountState::SignedIn { name },
        Err(error) if error.to_string() == SIGNED_OUT => {
            AccountState::Expired { name: known_name(core, StoreSite::Gog) }
        }
        Err(error) if error.to_string() == NOT_SIGNED_IN => AccountState::SignedOut,
        Err(error) => {
            log::warn!("Could not check the GOG account: {error:#}");
            AccountState::SignedIn { name: known_name(core, StoreSite::Gog) }
        }
    })
}

/// A valid access token, refreshing (serialized) when expired. `generation`: the account's when
/// the request started (see [`crate::accounts::Accounts::expire_since`]).
pub fn access_token(core: &Aperto, generation: u64) -> Result<String> {
    access_with(core, generation, &|refresh| token(&[("grant_type", "refresh_token"), ("refresh_token", refresh)]))
}

/// [`access_token`] with the refresh exchange passed in (tests fake it). The whole check runs
/// under `refresh`, so a second caller waits and then uses the token the first one got.
fn access_with(core: &Aperto, generation: u64, exchange: &(dyn Fn(&str) -> Result<Tokens> + Sync)) -> Result<String> {
    let session = &core.stores.gog;
    let _refreshing = session.refresh.lock().unwrap();
    let Some(refresh) = core.accounts.credential(StoreSite::Gog)? else {
        // Signed out, perhaps while a download was running.
        *session.access.lock().unwrap() = None;
        bail!(NOT_SIGNED_IN);
    };
    if let Some((access, expires_at)) = session.access.lock().unwrap().clone()
        && expires_at > chrono::Utc::now().timestamp()
    {
        return Ok(access);
    }
    let tokens = exchange(&refresh).inspect_err(|error| {
        if error.to_string() == SIGNED_OUT {
            core.accounts.expire_since(StoreSite::Gog, generation);
        }
    })?;
    core.accounts.set_credential(StoreSite::Gog, Some(&tokens.refresh))?;
    *session.access.lock().unwrap() = Some((tokens.access.clone(), tokens.expires_at));
    Ok(tokens.access)
}

/// Trades the login page's code, or a refresh token, for tokens. Only a refusal reads as signed
/// out; an outage or a GOG server error is "could not be reached".
fn token(grant: &[(&str, &str)]) -> Result<Tokens> {
    let mut url = url::Url::parse("https://auth.gog.com/token")?;
    url.query_pairs_mut()
        .append_pair("client_id", GOG_CLIENT_ID)
        .append_pair("client_secret", CLIENT_SECRET)
        .extend_pairs(grant);
    let Ok(mut response) = net::agent(Duration::from_secs(20)).get(url.as_str()).call() else { bail!(UNREACHABLE) };
    if response.status().is_server_error() {
        bail!(UNREACHABLE);
    }
    let body: Value = response.body_mut().read_json().unwrap_or_default();
    match (body["access_token"].as_str(), body["refresh_token"].as_str()) {
        (Some(access), Some(refresh))
            if response.status().is_success() && !access.is_empty() && !refresh.is_empty() =>
        {
            Ok(Tokens {
                access: access.to_string(),
                refresh: refresh.to_string(),
                // A minute early, so a token never runs out mid-request.
                expires_at: chrono::Utc::now().timestamp() + body["expires_in"].as_i64().unwrap_or(3600) - 60,
            })
        }
        _ => bail!(SIGNED_OUT),
    }
}

/// An API call with an access token. With the account's `generation`, a refused token marks the
/// account expired; a token being checked at sign-in (`None`) leaves the account as it is.
fn call(core: &Aperto, generation: Option<u64>, access: &str, url: &str) -> Result<Value> {
    let Ok(mut response) =
        net::agent(Duration::from_secs(30)).get(url).header("Authorization", format!("Bearer {access}")).call()
    else {
        bail!(UNREACHABLE);
    };
    if matches!(response.status().as_u16(), 401 | 403) {
        if let Some(generation) = generation {
            *core.stores.gog.access.lock().unwrap() = None;
            core.accounts.expire_since(StoreSite::Gog, generation);
        }
        bail!(SIGNED_OUT);
    }
    if !response.status().is_success() {
        bail!(UNREACHABLE);
    }
    response.body_mut().read_json().ok().context(UNREACHABLE)
}

fn profile(core: &Aperto, generation: Option<u64>, access: &str) -> Result<String> {
    let user = call(core, generation, access, "https://embed.gog.com/userData.json")?;
    match user["username"].as_str() {
        Some(name) if !name.is_empty() => Ok(name.to_string()),
        _ => bail!("GOG did not say who is signed in. Try again."),
    }
}

/// Games the account owns, in GOG's order (by title). Movies are left out by asking for games.
pub fn owned_games(core: &Aperto, generation: u64) -> Result<Vec<OwnedGame>> {
    let mut games = Vec::new();
    let mut pages = 1;
    let mut page = 1;
    while page <= pages && page <= 100 {
        let access = access_token(core, generation)?;
        let url = format!("https://embed.gog.com/account/getFilteredProducts?mediaType=1&sortBy=title&page={page}");
        let body = call(core, Some(generation), &access, &url)?;
        pages = body["totalPages"].as_u64().unwrap_or(1);
        games.extend(products(&body));
        page += 1;
    }
    Ok(games)
}

fn products(body: &Value) -> Vec<OwnedGame> {
    let products = body["products"].as_array().map(Vec::as_slice).unwrap_or_default();
    products
        .iter()
        .filter_map(|product| {
            let slug = product["slug"].as_str().or_else(|| product["url"].as_str()?.rsplit('/').next())?;
            if slug.is_empty() {
                return None;
            }
            let id = match &product["id"] {
                Value::String(id) => id.clone(),
                id => id.to_string(),
            };
            let works_on = &product["worksOn"];
            Some(OwnedGame {
                site: StoreSite::Gog,
                id: id.clone(),
                game_id: id,
                title: product["title"].as_str().unwrap_or_default().to_string(),
                page: slug.to_string(),
                cover: product["image"]
                    .as_str()
                    .filter(|image| !image.is_empty())
                    .map(|image| format!("https:{image}_392.jpg")),
                author: String::new(),
                platforms: [("Mac", Platform::Mac), ("Windows", Platform::Windows), ("Linux", Platform::Linux)]
                    .into_iter()
                    .filter(|(name, _)| works_on[name] == true)
                    .map(|(_, platform)| platform)
                    .collect(),
            })
        })
        .collect()
}

/// Sum of GOG sizes such as `"1.5 GB"` (1024 powers).
pub fn size_of(sizes: &[&str]) -> u64 {
    static SIZE: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"(?i)([0-9.]+)\s*(B|KB|MB|GB|TB)").unwrap());
    let bytes: f64 = sizes
        .iter()
        .filter_map(|size| {
            let captures = SIZE.captures(size)?;
            let number: f64 = captures[1].parse().ok()?;
            let power = ["B", "KB", "MB", "GB", "TB"].iter().position(|unit| captures[2].eq_ignore_ascii_case(unit))?;
            Some(number * 1024f64.powi(power as i32))
        })
        .sum();
    bytes.round() as u64
}

/// One installer file.
#[derive(Clone, Debug, PartialEq)]
struct Installer {
    manual_url: String,
    size: String,
}

/// The installer files for a game, in English when GOG has it, else the first language: the Mac
/// installer when there is one, else the Windows one (only with CrossOver and a default bottle).
/// Big Windows installers come in parts that must sit side by side.
fn choose_installer(details: &Value, title: &str, windows: bool) -> Result<(Platform, Vec<Installer>)> {
    let languages = details["downloads"].as_array().map(Vec::as_slice).unwrap_or_default();
    let english = languages
        .iter()
        .find(|language| language[0].as_str().is_some_and(|name| name.to_lowercase().contains("english")));
    let chosen = english.or(languages.first()).map(|language| &language[1]);
    let files = |platform: &str| -> Vec<Installer> {
        chosen
            .and_then(|chosen| chosen[platform].as_array())
            .map(|files| {
                files
                    .iter()
                    .filter_map(|file| {
                        Some(Installer {
                            manual_url: file["manualUrl"].as_str()?.to_string(),
                            size: file["size"].as_str().unwrap_or_default().to_string(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let mac = files("mac");
    if !mac.is_empty() {
        return Ok((Platform::Mac, mac));
    }
    let windows_files = files("windows");
    if !windows_files.is_empty() {
        if !windows {
            bail!(
                "{title} only has a Windows installer on GOG, which needs CrossOver and a default bottle in Settings."
            );
        }
        return Ok((Platform::Windows, windows_files));
    }
    bail!("{title} has no Mac or Windows installer on GOG.")
}

/// Downloads the installer files and installs (Mac pkg expanded, never run; Windows Inno Setup
/// in the default bottle) into `staging`; returns the game folder.
pub fn install(
    core: &Aperto,
    game: &OwnedGame,
    staging: &Path,
    cancel: &Cancel,
    on_progress: OnProgress,
) -> Result<PathBuf> {
    let bottle = core.library().default_bottle.filter(|_| Path::new(WINE).exists());
    let generation = core.accounts.generation(StoreSite::Gog);
    let access = access_token(core, generation)?;
    let details =
        call(core, Some(generation), &access, &format!("https://embed.gog.com/account/gameDetails/{}.json", game.id))?;
    let (platform, installers) = choose_installer(&details, &game.title, bottle.is_some())?;
    let sizes: Vec<&str> = installers.iter().map(|installer| installer.size.as_str()).collect();
    let total = Some(size_of(&sizes)).filter(|total| *total > 0);
    let mut progress = ByteProgress::new(on_progress);
    let mut files = Vec::new();
    let mut done = 0;
    for installer in &installers {
        let (file, bytes) = download_file(core, generation, installer, staging, cancel, &mut |received| {
            progress.report(done + received, total)
        })?;
        done += bytes;
        files.push(file);
    }
    cancel.check()?;
    on_progress(Progress::step(if platform == Platform::Mac { "Unpacking…" } else { "Installing in CrossOver…" }));
    let destination = staging.join("game");
    install_files(platform, &files, &destination, bottle.as_deref())?;
    Ok(destination)
}

/// Downloads one installer file into `folder`, named as GOG's download server names it.
fn download_file(
    core: &Aperto,
    generation: u64,
    installer: &Installer,
    folder: &Path,
    cancel: &Cancel,
    on_bytes: &mut dyn FnMut(u64),
) -> Result<(PathBuf, u64)> {
    let failed = || anyhow!("GOG could not send the installer. Try again.");
    // A fresh token per file: a big installer can outlast one.
    let access = access_token(core, generation)?;
    let mut response = download_request(&format!("https://embed.gog.com{}", installer.manual_url))
        .config()
        .redirect_auth_headers(RedirectAuthHeaders::SameHost)
        .build()
        .header("Authorization", format!("Bearer {access}"))
        .call()
        .map_err(|_| failed())?;
    if !response.status().is_success() {
        return Err(failed());
    }
    let served = percent_encoding::percent_decode_str(basename(response.get_uri().path()).unwrap_or_default())
        .decode_utf8_lossy()
        .into_owned();
    let name = basename(&served)
        .or_else(|| basename(&installer.manual_url))
        .context("GOG could not send the installer. Try again.")?;
    let file = folder.join(name);
    let bytes = save(&mut response, &file, cancel, on_bytes)
        .map_err(|error| if crate::error::is_cancelled(&error) { error } else { error.context(failed()) })?;
    Ok((file, bytes))
}

/// Installs downloaded GOG files into `destination`. Mac packages are expanded without running
/// them, so nothing needs an administrator and nothing lands in /Applications; the game's app
/// moves in. Windows installers (Inno Setup) run silently in the bottle and install into the
/// folder through the bottle's Z: drive, which is the Mac's whole disk.
fn install_files(platform: Platform, files: &[PathBuf], destination: &Path, bottle: Option<&str>) -> Result<()> {
    let first = files.first().context("GOG could not send the installer. Try again.")?;
    std::fs::create_dir_all(destination)?;
    if platform == Platform::Mac {
        let is_pkg = first.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("pkg"));
        if !is_pkg {
            return super::downloads::unpack(first, destination);
        }
        let parent = first.parent().context("The GOG installer held no Mac app.")?;
        let expanded = tempfile::Builder::new().prefix("pkg-").tempdir_in(parent)?;
        // pkgutil wants a folder that does not exist yet; the TempDir still removes what it makes.
        std::fs::remove_dir(expanded.path())?;
        let output = Command::new("/usr/sbin/pkgutil").arg("--expand-full").arg(first).arg(expanded.path()).output()?;
        if !output.status.success() {
            bail!("The GOG installer could not be unpacked: {}", String::from_utf8_lossy(&output.stderr).trim());
        }
        // A game ships as one app; a second is usually a GOG helper beside it.
        let app = apps_in(expanded.path(), 0).into_iter().next().context("The GOG installer held no Mac app.")?;
        std::fs::rename(&app, destination.join(app.file_name().unwrap_or_default()))?;
        return Ok(());
    }
    let bottle = bottle.context("Choose a default CrossOver bottle in Settings first.")?;
    let setup = files
        .iter()
        .find(|file| file.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("exe")))
        .context("The GOG installer has no setup program.")?;
    let args: Vec<String> = [
        setup.to_string_lossy().into_owned(),
        "/VERYSILENT".into(),
        "/SUPPRESSMSGBOXES".into(),
        "/NORESTART".into(),
        "/SP-".into(),
        "/NOICONS".into(),
        format!("/DIR=Z:{}", destination.to_string_lossy().replace('/', "\\")),
    ]
    .into();
    let status = Command::new(WINE)
        .args(wine_args(bottle, &args, Run::Game))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if !status.success() {
        let code = status.code().map_or_else(|| "unknown".to_string(), |code| code.to_string());
        bail!("The GOG installer stopped with code {code} in CrossOver.");
    }
    Ok(())
}

/// Mac apps under `folder`, shallowest first, without looking inside an app.
fn apps_in(folder: &Path, depth: usize) -> Vec<PathBuf> {
    if depth > 6 {
        return Vec::new();
    }
    let mut entries: Vec<_> = std::fs::read_dir(folder)
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
                .map(|entry| entry.path())
                .collect()
        })
        .unwrap_or_default();
    entries.sort();
    let (mut found, deeper): (Vec<PathBuf>, Vec<PathBuf>) = entries
        .into_iter()
        .partition(|path| path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("app")));
    for path in deeper {
        found.extend(apps_in(&path, depth + 1));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn tokens(access: &str, refresh: &str) -> Tokens {
        Tokens { access: access.into(), refresh: refresh.into(), expires_at: chrono::Utc::now().timestamp() + 3600 }
    }

    #[test]
    fn two_callers_trade_the_rotating_refresh_token_only_once() {
        let dir = tempfile::tempdir().unwrap();
        let core = Aperto::open(dir.path()).unwrap();
        core.accounts.set_credential(StoreSite::Gog, Some("refresh-1")).unwrap();
        let trades = AtomicUsize::new(0);
        let exchange = |refresh: &str| {
            trades.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(50));
            // GOG refuses a refresh token that was already traded.
            if refresh != "refresh-1" {
                bail!(SIGNED_OUT);
            }
            Ok(tokens("access-2", "refresh-2"))
        };
        std::thread::scope(|scope| {
            let callers: Vec<_> = (0..2)
                .map(|_| scope.spawn(|| access_with(&core, core.accounts.generation(StoreSite::Gog), &exchange)))
                .collect();
            for caller in callers {
                assert_eq!(caller.join().unwrap().unwrap(), "access-2");
            }
        });
        assert_eq!(trades.load(Ordering::SeqCst), 1);
        assert_eq!(core.accounts.credential(StoreSite::Gog).unwrap().as_deref(), Some("refresh-2"));
    }

    #[test]
    fn a_refused_refresh_marks_the_account_expired() {
        let dir = tempfile::tempdir().unwrap();
        let core = Aperto::open(dir.path()).unwrap();
        core.accounts.set_credential(StoreSite::Gog, Some("revoked")).unwrap();
        core.accounts.set(StoreSite::Gog, AccountState::SignedIn { name: "dk".into() });
        let started = core.accounts.generation(StoreSite::Gog);
        let error = access_with(&core, started, &|_| bail!(SIGNED_OUT)).unwrap_err();
        assert_eq!(error.to_string(), SIGNED_OUT);
        assert_eq!(core.accounts.state(StoreSite::Gog), AccountState::Expired { name: "dk".into() });

        // A refusal of a request started before another sign-in leaves that account signed in.
        core.accounts.set(StoreSite::Gog, AccountState::SignedIn { name: "sol".into() });
        access_with(&core, started, &|_| bail!(SIGNED_OUT)).unwrap_err();
        assert_eq!(core.accounts.state(StoreSite::Gog), AccountState::SignedIn { name: "sol".into() });

        // Signed out meanwhile: the cached token is dropped, not used.
        *core.stores.gog.access.lock().unwrap() = Some(("access".into(), i64::MAX));
        core.accounts.set_credential(StoreSite::Gog, None).unwrap();
        assert_eq!(
            access_with(&core, core.accounts.generation(StoreSite::Gog), &|_| Ok(tokens("a", "r")))
                .unwrap_err()
                .to_string(),
            NOT_SIGNED_IN
        );
    }

    #[test]
    fn lists_owned_games_with_their_slugs_covers_and_platforms() {
        let page = json!({"totalPages": 2, "products": [
            {"id": 1, "title": "Old Game", "image": "//images-1.gog-statics.com/abc", "url": "/en/game/old_game",
             "worksOn": {"Windows": true, "Mac": true}},
            {"id": 2, "title": "New Game", "slug": "new_game", "worksOn": {"Windows": true}}
        ]});
        let games = products(&page);
        assert_eq!(games[0].page, "old_game");
        assert_eq!(games[0].cover.as_deref(), Some("https://images-1.gog-statics.com/abc_392.jpg"));
        assert_eq!(games[0].platforms, vec![Platform::Mac, Platform::Windows]);
        assert_eq!((games[1].id.as_str(), games[1].page.as_str(), games[1].cover.as_deref()), ("2", "new_game", None));
    }

    #[test]
    fn takes_the_english_mac_installer_first_and_windows_only_with_crossover() {
        let details = json!({"downloads": [
            ["Deutsch", {"mac": [{"manualUrl": "/downloads/old_game/de2installer0"}]}],
            ["English", {"windows": [
                {"manualUrl": "/downloads/old_game/en1installer0", "size": "1 GB"},
                {"manualUrl": "/downloads/old_game/en1installer1", "size": "512 MB"}
            ]}]
        ]});
        let (platform, files) = choose_installer(&details, "Old Game", true).unwrap();
        assert_eq!((platform, files.len()), (Platform::Windows, 2));
        let error = choose_installer(&details, "Old Game", false).unwrap_err().to_string();
        assert!(error.contains("CrossOver"), "{error}");
        assert_eq!(size_of(&["1 GB", "512 MB"]), 3 * 1024 * 1024 * 1024 / 2);
    }

    #[test]
    fn unpacks_the_app_from_a_mac_installer_package_without_installing_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        std::fs::create_dir_all(root.join("Old Game.app/Contents/MacOS")).unwrap();
        std::fs::write(root.join("Old Game.app/Contents/MacOS/game"), "game").unwrap();
        let pkg = dir.path().join("old_game.pkg");
        let built = Command::new("/usr/bin/pkgbuild")
            .args(["--quiet", "--root"])
            .arg(&root)
            .args(["--identifier", "com.gog.oldgame", "--install-location", "/Applications"])
            .arg(&pkg)
            .status()
            .unwrap();
        assert!(built.success());
        let destination = dir.path().join("game");
        install_files(Platform::Mac, &[pkg], &destination, None).unwrap();
        assert_eq!(std::fs::read_to_string(destination.join("Old Game.app/Contents/MacOS/game")).unwrap(), "game");
        // The expanded package is gone; only the inputs and the game remain.
        let mut left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        left.sort();
        assert_eq!(left, ["game", "old_game.pkg", "root"]);
    }
}
