//! DLsite account (cookies), purchases and downloads (spec: stores.md §2 DLsite, §4.5).
//! Owner: stores-b.

use super::itch::{ByteProgress, basename, content_length, header, save};
use super::{OwnedGame, Platform};
use crate::Aperto;
use crate::accounts::{AccountState, CookieJar, SignInResult};
use crate::error::{Context, Result, anyhow, bail};
use crate::model::{StoreSite, compare_text};
use crate::net;
use crate::task::{Cancel, OnProgress};
use serde_json::Value;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;
use std::time::Duration;
use ureq::Body;
use ureq::http::Response;

/// DLsite Play's list of the account's purchases, which answers 401 until signed in.
const PURCHASES: &str = "https://play.dlsite.com/api/v3/content/sales?last=0";
/// DLsite never says who is signed in.
const NAME: &str = "your DLsite account";
const SIGNED_OUT: &str = "DLsite signed Aperto out. Sign in again in Settings.";
const UNREACHABLE: &str = "DLsite could not be reached. Try again.";

/// DLsite's work types for games. Manga, CG, voice, music, video, and tools are left out.
const GAME_TYPES: [&str; 11] = ["ACN", "QIZ", "ADV", "RPG", "TBL", "DNV", "SLN", "TYP", "STG", "PZL", "ETC"];

/// 7-Zip reads split RAR, self-extracting archives, and split ZIP files that tar cannot.
const SEVEN_ZIP: [&str; 4] =
    ["/opt/homebrew/bin/7zz", "/opt/homebrew/bin/7z", "/usr/local/bin/7zz", "/usr/local/bin/7z"];

static WORK: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"^[RVB]J[0-9]{6,8}$").unwrap());

/// Whether these cookies are signed in (the purchases API answers 2xx).
pub fn signed_in(cookies: &CookieJar) -> bool {
    session_get(&mut cookies.clone(), PURCHASES, Some(Duration::from_secs(20)))
        .is_ok_and(|(response, _)| response.status().is_success())
}

/// Stores the cookies after one last check; the name is always "your DLsite account".
pub fn finish_sign_in(core: &Aperto, result: SignInResult) -> Result<()> {
    if !signed_in(&result.cookies) {
        return Ok(());
    }
    core.accounts.set_cookies(StoreSite::Dlsite, Some(&result.cookies))?;
    core.accounts.set(StoreSite::Dlsite, AccountState::SignedIn { name: NAME.into() });
    Ok(())
}

pub fn verify(core: &Aperto) -> Result<AccountState> {
    let Some(mut jar) = core.accounts.cookies(StoreSite::Dlsite)? else { return Ok(AccountState::SignedOut) };
    let read = jar.clone();
    let checked = session_get(&mut jar, PURCHASES, Some(Duration::from_secs(20)));
    core.accounts.keep_refreshed(StoreSite::Dlsite, &read, &jar)?;
    // Anything but a yes or a refusal is inconclusive: the caller keeps the last known state.
    let status = checked?.0.status();
    match status.as_u16() {
        401 | 403 => Ok(AccountState::Expired { name: NAME.into() }),
        _ if status.is_success() => Ok(AccountState::SignedIn { name: NAME.into() }),
        _ => bail!("DLsite's purchases answered HTTP {status}"),
    }
}

/// Work numbers in a purchases response (array, `{works}`, or `{sales}`).
pub fn purchased_works(json: &str) -> Vec<String> {
    let body: Value = serde_json::from_str(json).unwrap_or_default();
    let items = match &body {
        Value::Array(items) => Some(items),
        body => body.get("works").filter(|works| !works.is_null()).or(body.get("sales")).and_then(Value::as_array),
    };
    let mut seen = HashSet::new();
    items
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|item| item.as_str().or_else(|| item["workno"].as_str()))
        .filter(|work| WORK.is_match(work) && seen.insert(*work))
        .map(str::to_string)
        .collect()
}

/// The games among the account's purchases, with titles, makers, and covers from DLsite's public
/// product API, eight at a time, sorted by title.
pub fn owned_games(core: &Aperto, generation: u64) -> Result<Vec<OwnedGame>> {
    let purchases = session(core, |jar| {
        let (mut response, _) =
            session_get(jar, PURCHASES, Some(Duration::from_secs(30))).map_err(|_| anyhow!(UNREACHABLE))?;
        if matches!(response.status().as_u16(), 401 | 403) {
            core.accounts.expire_since(StoreSite::Dlsite, generation);
            bail!(SIGNED_OUT);
        }
        if !response.status().is_success() {
            bail!(UNREACHABLE);
        }
        response.body_mut().read_to_string().context(UNREACHABLE)
    })?;
    let works = purchased_works(&purchases);
    let mut games = Vec::new();
    for batch in works.chunks(8) {
        let products: Vec<Option<Value>> = std::thread::scope(|scope| {
            let fetches: Vec<_> = batch.iter().map(|work| scope.spawn(|| product(work))).collect();
            fetches.into_iter().map(|fetch| fetch.join().ok().flatten()).collect()
        });
        games.extend(products.iter().flatten().filter_map(owned_game));
    }
    games.sort_by(|a, b| compare_text(&a.title, &b.title));
    Ok(games)
}

fn owned_game(product: &Value) -> Option<OwnedGame> {
    let title = product["work_name"].as_str().filter(|title| !title.is_empty())?;
    if !GAME_TYPES.contains(&product["work_type"].as_str().unwrap_or_default()) {
        return None;
    }
    let work = product["workno"].as_str()?;
    let web = product["file_type"].as_str().is_some_and(|kind| kind.starts_with("HT"));
    Some(OwnedGame {
        site: StoreSite::Dlsite,
        id: work.into(),
        game_id: work.into(),
        title: title.into(),
        page: work.into(),
        cover: product["image_main"]["url"].as_str().filter(|url| !url.is_empty()).map(|url| format!("https:{url}")),
        author: product["maker_name"].as_str().unwrap_or_default().into(),
        platforms: vec![if web { Platform::Web } else { Platform::Windows }],
    })
}

/// Whether `work` is a DLsite work number (`RJ…`, `VJ…`, `BJ…`).
pub(crate) fn is_work(work: &str) -> bool {
    WORK.is_match(work)
}

/// One work's details in English where DLsite has them; `None` when not found or unreachable.
/// Also used by metadata linking.
pub(crate) fn product(work: &str) -> Option<Value> {
    if !is_work(work) {
        return None;
    }
    let url = format!("https://www.dlsite.com/{}/api/=/product.json?workno={work}&locale=en_US", floor(work));
    let mut response = net::agent(Duration::from_secs(20)).get(&url).call().ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body: Value = response.body_mut().read_json().ok()?;
    body.get(0).cloned()
}

/// The part of DLsite a work number belongs to, which its API and pages are under.
fn floor(work: &str) -> &'static str {
    if work.starts_with("VJ") {
        "pro"
    } else if work.starts_with("BJ") {
        "books"
    } else {
        "maniax"
    }
}

/// Downloads a work (one file or numbered parts) into `staging`; returns the files.
pub fn download(
    core: &Aperto,
    game: &OwnedGame,
    staging: &Path,
    cancel: &Cancel,
    on_progress: OnProgress,
) -> Result<Vec<PathBuf>> {
    let generation = core.accounts.generation(StoreSite::Dlsite);
    session(core, |jar| {
        let work = &game.id;
        let base = format!("https://www.dlsite.com/{}/download", floor(work));
        let refused = || anyhow!("DLsite would not send {work}. Check that you are signed in.");
        let mut progress = ByteProgress::new(on_progress);
        let (mut first, url) =
            session_get(jar, &format!("{base}/=/product_id/{work}.html"), None).map_err(|_| refused())?;
        if matches!(first.status().as_u16(), 401 | 403) {
            core.accounts.expire_since(StoreSite::Dlsite, generation);
        }
        if !first.status().is_success() {
            return Err(refused());
        }
        // One file comes straight away; a split work answers with a page instead.
        if !header(&first, "content-type").unwrap_or_default().contains("text/html") {
            let total = content_length(&first);
            let file = save_named(&mut first, &url, staging, &format!("{work}.zip"), cancel, &mut |received| {
                progress.report(received, total)
            })?;
            return Ok(vec![file]);
        }
        drop(first);
        let page =
            match session_get(jar, &format!("{base}/split/=/product_id/{work}.html"), Some(Duration::from_secs(30))) {
                Ok((mut response, _)) if response.status().is_success() => {
                    response.body_mut().read_to_string().unwrap_or_default()
                }
                _ => String::new(),
            };
        let parts = parts(&page);
        if parts.is_empty() {
            bail!("DLsite did not offer a download for {work}.");
        }
        let mut files = Vec::new();
        let mut done = 0;
        for part in parts {
            cancel.check()?;
            let refused = || anyhow!("DLsite would not send part {part} of {work}.");
            let (mut response, url) = session_get(jar, &format!("{base}/=/number/{part}/product_id/{work}.html"), None)
                .map_err(|_| refused())?;
            if !response.status().is_success() {
                return Err(refused());
            }
            let file =
                save_named(&mut response, &url, staging, &format!("{work}.part{part}"), cancel, &mut |received| {
                    progress.report(done + received, None)
                })?;
            done += std::fs::metadata(&file)?.len();
            files.push(file);
        }
        Ok(files)
    })
}

/// Unpacks a download into `dest`. One file unpacks as any download does. Parts need 7-Zip from
/// Homebrew, which reads from the first part on; without it, the parts are moved in as they are,
/// for the user to join.
pub fn unpack_parts(files: &[PathBuf], dest: &Path) -> Result<()> {
    let first = match files {
        [] => return Ok(()),
        [file] => return super::downloads::unpack(file, dest),
        [first, ..] => first,
    };
    std::fs::create_dir_all(dest)?;
    if let Some(tool) = SEVEN_ZIP.iter().find(|tool| Path::new(tool).exists()) {
        let mut out = std::ffi::OsString::from("-o");
        out.push(dest);
        let output = Command::new(tool).args(["x", "-y"]).arg(out).arg(first).output()?;
        if !output.status.success() {
            bail!("7-Zip could not join the parts of the download: {}", String::from_utf8_lossy(&output.stderr).trim());
        }
        return Ok(());
    }
    for file in files {
        std::fs::rename(file, dest.join(file.file_name().unwrap_or_default()))?;
    }
    Ok(())
}

/// The stored session for `work`, or the copy asking to sign in (DLsite needs adult content on).
/// Cookies DLsite renewed are saved afterward.
fn session<T>(core: &Aperto, work: impl FnOnce(&mut CookieJar) -> Result<T>) -> Result<T> {
    let adult = core.store.read(|library| library.adult());
    let mut jar = core
        .accounts
        .cookies(StoreSite::Dlsite)?
        .filter(|_| adult)
        .context("Turn on adult sexual content and sign in to DLsite in Settings first.")?;
    let read = jar.clone();
    let result = work(&mut jar);
    core.accounts.keep_refreshed(StoreSite::Dlsite, &read, &jar)?;
    result
}

/// A GET with the session's cookies, following redirects by hand so each address gets only the
/// cookies meant for it. `timeout` is the whole request's limit (`None` for downloads: a stalled
/// connection still fails after a minute). Returns the response and its final address.
fn session_get(jar: &mut CookieJar, url: &str, timeout: Option<Duration>) -> Result<(Response<Body>, String)> {
    let mut url = url::Url::parse(url)?;
    for _ in 0..10 {
        let mut request = net::agent(Duration::from_secs(30))
            .get(url.as_str())
            .config()
            .max_redirects(0)
            .max_redirects_will_error(false)
            .timeout_global(timeout)
            .timeout_per_read(Some(Duration::from_secs(60)))
            .build();
        if let Some(cookie) = jar.header(url.as_str()) {
            request = request.header("Cookie", cookie);
        }
        let response = request.call()?;
        // Cookies DLsite renews or sets on a redirect hop, as Electron's session keeps them.
        for set in response.headers().get_all("set-cookie") {
            if let Ok(set) = set.to_str() {
                net::set_cookie(jar, &url, set, chrono::Utc::now().timestamp());
            }
        }
        let location = header(&response, "location").filter(|_| response.status().is_redirection());
        let Some(location) = location else { return Ok((response, url.into())) };
        url = url.join(location)?;
    }
    bail!("DLsite redirected too many times.")
}

/// Saves a download named by its Content-Disposition header, else its address, else `fallback`.
fn save_named(
    response: &mut Response<Body>,
    url: &str,
    folder: &Path,
    fallback: &str,
    cancel: &Cancel,
    on_bytes: &mut dyn FnMut(u64),
) -> Result<PathBuf> {
    let name = file_name(header(response, "content-disposition").unwrap_or_default(), url, fallback);
    let file = folder.join(name);
    if save(response, &file, cancel, on_bytes)? == 0 {
        bail!("DLsite sent an empty download. Try again.");
    }
    Ok(file)
}

fn file_name(disposition: &str, url: &str, fallback: &str) -> String {
    static ENCODED: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(?i)filename\*=UTF-8''([^;]+)").unwrap());
    static PLAIN: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r#"(?i)filename="?([^";]+)"?"#).unwrap());
    let name = if let Some(encoded) = ENCODED.captures(disposition) {
        percent_encoding::percent_decode_str(&encoded[1]).decode_utf8_lossy().into_owned()
    } else if let Some(plain) = PLAIN.captures(disposition) {
        plain[1].to_string()
    } else {
        url::Url::parse(url).map(|url| url.path().to_string()).unwrap_or_default()
    };
    basename(&name).unwrap_or(fallback).to_string()
}

/// The part numbers a split page links to, in order.
fn parts(page: &str) -> Vec<u32> {
    static NUMBER: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"/number/([0-9]+)/").unwrap());
    let mut parts: Vec<u32> = NUMBER.captures_iter(page).filter_map(|captures| captures[1].parse().ok()).collect();
    parts.sort_unstable();
    parts.dedup();
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_work_numbers_from_the_purchase_list_in_either_shape() {
        assert_eq!(
            purchased_works(
                r#"[{"workno":"RJ01000001"},{"workno":"VJ012345"},{"workno":"x"},{"workno":"RJ01000001"}]"#
            ),
            ["RJ01000001", "VJ012345"]
        );
        assert_eq!(
            purchased_works(r#"{"works":[{"workno":"RJ01000001"},"RJ01000002"]}"#),
            ["RJ01000001", "RJ01000002"]
        );
        assert_eq!(purchased_works(r#"{"sales":["BJ123456"]}"#), ["BJ123456"]);
        assert!(purchased_works("null").is_empty());
    }

    #[test]
    fn names_downloads_from_the_server_and_fetches_split_parts_in_order() {
        assert_eq!(
            file_name(r#"attachment; filename="RJ01000001.zip""#, "https://dl.dlsite.com/x", "f"),
            "RJ01000001.zip"
        );
        assert_eq!(
            file_name(
                "attachment; filename*=UTF-8''%E3%82%B2%E3%83%BC%E3%83%A0.part1.rar",
                "https://dl.dlsite.com/x",
                "f"
            ),
            "ゲーム.part1.rar"
        );
        assert_eq!(file_name("", "https://dl.dlsite.com/get/RJ01000001.zip", "f"), "RJ01000001.zip");
        assert_eq!(file_name(r#"attachment; filename="../""#, "https://dl.dlsite.com/", "RJ1.zip"), "RJ1.zip");
        let page = r#"<a href="/maniax/download/=/number/2/product_id/RJ01000002.html"></a>
            <a href="/maniax/download/=/number/10/product_id/RJ01000002.html"></a>
            <a href="/maniax/download/=/number/1/product_id/RJ01000002.html"></a>
            <a href="/maniax/download/=/number/2/product_id/RJ01000002.html"></a>"#;
        assert_eq!(parts(page), [1, 2, 10]);
    }

    #[test]
    fn joins_split_archives_with_7_zip() {
        let Some(tool) = SEVEN_ZIP.iter().find(|tool| Path::new(tool).exists()) else { return };
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("Game");
        std::fs::create_dir(&source).unwrap();
        std::fs::write(source.join("Game.exe"), "x".repeat(4096)).unwrap();
        let parts = dir.path().join("parts");
        std::fs::create_dir(&parts).unwrap();
        let made =
            Command::new(tool).args(["a", "-v2k", "-mx0"]).arg(parts.join("game.7z")).arg(&source).output().unwrap();
        assert!(made.status.success());
        let mut files: Vec<PathBuf> = std::fs::read_dir(&parts).unwrap().map(|entry| entry.unwrap().path()).collect();
        files.sort();
        assert!(files.len() > 1);
        unpack_parts(&files, &dir.path().join("out")).unwrap();
        assert_eq!(std::fs::read(dir.path().join("out/Game/Game.exe")).unwrap().len(), 4096);
    }
}
