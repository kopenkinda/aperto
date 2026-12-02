//! Epic Games through Legendary (spec: stores.md §2 Epic, §4.2). Owner: stores-a. Every
//! Legendary run sets `LEGENDARY_CONFIG_PATH=<data>/legendary`.
//!
//! The account is Legendary's own sign-in, `<data>/legendary/user.json`: Legendary writes it on
//! `auth`, and deletes it itself when Epic refuses the stored refresh token.

use super::{OwnedGame, Platform};
use crate::Aperto;
use crate::accounts::{self, AccountState};
use crate::error::{Context, Result, bail};
use crate::model::{StoreSite, compare_text};
use crate::net;
use crate::task::{Cancel, OnProgress, Progress};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::LazyLock;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

const VERSION: &str = "0.21.1";

/// Legendary 0.21.1, downloaded and verified once into `<data>/legendary-client/0.21.1/legendary`.
pub fn legendary(core: &Aperto) -> Result<PathBuf> {
    let binary = binary_path(core);
    let folder = binary.parent().context("Legendary has no folder")?;
    net::install_once(folder, |partial| {
        let (name, hash) = if cfg!(target_arch = "x86_64") {
            ("legendary_macOS_x64", "3dfab50277284b5bb0104f8710e4ff1d9ff00c992e44f5843fd0c977c5cc99c4")
        } else {
            ("legendary_macOS_arm64", "d87978321dba9cb731fab40c72f0a30bed55baca8b5341ab21024c5733cd837e")
        };
        let url = format!("https://github.com/derrod/legendary/releases/download/{VERSION}/{name}");
        let data = net::fetch_pinned(&url, hash, "Legendary download", Duration::from_secs(300))?;
        fs::create_dir_all(partial)?;
        let mut file =
            fs::OpenOptions::new().write(true).create_new(true).mode(0o755).open(partial.join("legendary"))?;
        std::io::Write::write_all(&mut file, &data)?;
        Ok(String::new())
    })?;
    Ok(binary)
}

/// Legendary's record of the signed-in account; its presence is the Epic credential.
pub fn user_file(core: &Aperto) -> PathBuf {
    config(core).join("user.json")
}

/// The `code` query parameter of Epic's redirect.
pub fn epic_code(url: &str) -> Option<String> {
    let url = url::Url::parse(url).ok()?;
    url.query_pairs().find(|(key, _)| key == "code").map(|(_, code)| code.into_owned()).filter(|code| !code.is_empty())
}

/// `legendary auth --code <code>`, then reads the account name.
pub fn finish_sign_in(core: &Aperto, redirect_url: &str) -> Result<()> {
    let Some(code) = epic_code(redirect_url) else {
        bail!("Epic did not finish signing in. Try again.");
    };
    let binary = legendary(core)?;
    // Legendary keeps a stored sign-in that still works instead of trading the code, so the
    // account signed in now would not be the one Aperto uses.
    remove_user(core)?;
    let output = run(core, &binary, &["auth", "--code", &code]);
    // Legendary reports a refused code in its log but still exits 0; its user file tells.
    if !output.is_ok_and(|output| output.status.success()) || !user_file(core).exists() {
        core.accounts.set(StoreSite::Epic, AccountState::SignedOut);
        bail!("Legendary could not sign in to Epic with that code. Try again.");
    }
    let name = run(core, &binary, &["status", "--json", "--offline"])
        .ok()
        .and_then(|output| account_in(&output.stdout))
        .unwrap_or_else(|| accounts::fallback_name(StoreSite::Epic));
    core.accounts.set(StoreSite::Epic, AccountState::SignedIn { name });
    Ok(())
}

/// Legendary's own sign-in state (not `--offline`, so expired tokens show as Expired).
pub fn verify(core: &Aperto) -> Result<AccountState> {
    let Some(user) = fs::read(user_file(core)).ok().and_then(|data| serde_json::from_slice::<Value>(&data).ok()) else {
        return Ok(AccountState::SignedOut);
    };
    let name = user["displayName"]
        .as_str()
        .filter(|name| !name.is_empty())
        .map_or_else(|| accounts::fallback_name(StoreSite::Epic), str::to_string);
    let binary = binary_path(core);
    if !binary.exists() {
        // Nothing to ask without Legendary; its refresh token says how long the sign-in lasts.
        let expires = user["refresh_expires_at"].as_str().and_then(crate::model::parse_iso);
        let expired = expires.is_some_and(|expires| expires <= crate::model::now_ms());
        return Ok(if expired { AccountState::Expired { name } } else { AccountState::SignedIn { name } });
    }
    let output = run(core, &binary, &["status", "--json"])?;
    if output.status.success()
        && let Some(account) = account_in(&output.stdout)
    {
        return Ok(AccountState::SignedIn { name: account });
    }
    // Legendary deletes the user file when Epic refuses the stored sign-in; any other failure is
    // Epic or the network being unreachable, which leaves the account signed in.
    if !user_file(core).exists() {
        return Ok(AccountState::Expired { name });
    }
    log::warn!("Legendary could not reach Epic: {}", last_line(&output));
    Ok(AccountState::SignedIn { name })
}

/// Signs Legendary out. `legendary auth --delete` only deletes the user file, which this does
/// without needing Legendary.
pub fn sign_out(core: &Aperto) -> Result<()> {
    remove_user(core)
}

pub fn owned_games(core: &Aperto, generation: u64) -> Result<Vec<OwnedGame>> {
    let binary = legendary(core)?;
    let list = |platform| run(core, &binary, &["list", "--json", "--platform", platform]);
    let (mac, windows) = std::thread::scope(|scope| {
        let mac = scope.spawn(|| list("Mac"));
        let windows = list("Windows");
        (mac.join().unwrap_or_else(|_| bail!("Legendary could not list your Epic games.")), windows)
    });
    let (mac, windows) = (mac?, windows?);
    for output in [&mac, &windows] {
        if !output.status.success() {
            refused_or(core, generation, format!("Legendary could not list your Epic games: {}", last_line(output)))?;
        }
    }
    owned_in(&mac.stdout, &windows.stdout).context("Legendary could not list your Epic games.")
}

/// The account's games from Legendary's Mac and Windows lists, with the platforms each has.
fn owned_in(mac: &[u8], windows: &[u8]) -> Result<Vec<OwnedGame>> {
    let mut games: Vec<OwnedGame> = Vec::new();
    let mut index = HashMap::new();
    for (platform, listed) in [(Platform::Mac, mac), (Platform::Windows, windows)] {
        for game in serde_json::from_slice::<Vec<Value>>(listed)? {
            let Some(app_name) = game["app_name"].as_str() else { continue };
            if let Some(&at) = index.get(app_name) {
                let known: &mut OwnedGame = &mut games[at];
                known.platforms.push(platform);
                continue;
            }
            let images = game["metadata"]["keyImages"].as_array().cloned().unwrap_or_default();
            let image = |kind: &str| images.iter().find(|image| image["type"] == kind);
            let cover = image("DieselGameBox")
                .or_else(|| image("OfferImageWide"))
                .or(images.first())
                .and_then(|image| image["url"].as_str())
                .map(str::to_string);
            index.insert(app_name.to_string(), games.len());
            games.push(OwnedGame {
                site: StoreSite::Epic,
                id: app_name.into(),
                game_id: app_name.into(),
                title: game["app_title"].as_str().unwrap_or(app_name).into(),
                page: app_name.into(),
                cover,
                author: game["metadata"]["developer"].as_str().unwrap_or_default().into(),
                platforms: vec![platform],
            });
        }
    }
    games.sort_by(|a, b| compare_text(&a.title, &b.title));
    Ok(games)
}

/// `"42.50%, 00:00:07 left"` and 0.425 from Legendary's output.
pub fn parse_progress(output: &str) -> Option<(String, f64)> {
    static PERCENT: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"Progress: ([0-9.]+)%").unwrap());
    static ETA: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"ETA: ([0-9:]+)").unwrap());
    let percent = PERCENT.captures_iter(output).last()?.get(1)?.as_str();
    let fraction = percent.parse::<f64>().ok()? / 100.0;
    let detail = match ETA.captures_iter(output).last() {
        Some(eta) => format!("{percent}%, {} left", &eta[1]),
        None => format!("{percent}%"),
    };
    Some((detail, fraction))
}

/// `legendary --yes install` into `staging`; returns the folder Legendary created.
pub fn install(
    core: &Aperto,
    game: &OwnedGame,
    staging: &Path,
    cancel: &Cancel,
    on_progress: OnProgress,
) -> Result<PathBuf> {
    let generation = core.accounts.generation(StoreSite::Epic);
    let title = &game.title;
    let mac = game.platforms.contains(&Platform::Mac);
    if !mac
        && !Path::new(crate::windows::crossover::WINE).exists()
        && crate::windows::sikarugir::list_wrappers().is_empty()
    {
        bail!("{title} only has a Windows version, which needs CrossOver or a Sikarugir wrapper.");
    }
    let binary = legendary(core)?;
    cancel.check()?;
    let mut child = Command::new(&binary)
        // --yes is a global option, so it comes before the command.
        .args(["--yes", "install", &game.id, "--skip-sdl", "--platform", if mac { "Mac" } else { "Windows" }])
        .arg("--base-path")
        .arg(staging)
        .env("LEGENDARY_CONFIG_PATH", config(core))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // Its own process group, so stopping also ends Legendary's download workers.
        .process_group(0)
        .spawn()?;
    let (send, receive) = mpsc::channel::<String>();
    let readers: [Box<dyn Read + Send>; 2] =
        [Box::new(child.stdout.take().context("no stdout")?), Box::new(child.stderr.take().context("no stderr")?)];
    for mut reader in readers {
        let send = send.clone();
        std::thread::spawn(move || {
            let mut buffer = [0; 8192];
            while let Ok(read) = reader.read(&mut buffer)
                && read > 0
            {
                let _ = send.send(String::from_utf8_lossy(&buffer[..read]).into_owned());
            }
        });
    }
    drop(send);
    let mut output = String::new();
    let mut stopped = false;
    loop {
        match receive.recv_timeout(Duration::from_millis(200)) {
            Ok(text) => {
                output.push_str(&text);
                if output.len() > 4000 {
                    let mut cut = output.len() - 4000;
                    while !output.is_char_boundary(cut) {
                        cut += 1;
                    }
                    output.drain(..cut);
                }
                if let Some((detail, fraction)) = parse_progress(&text) {
                    on_progress(Progress { detail, fraction: Some(fraction) });
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if cancel.is_cancelled() && !stopped {
            stopped = true;
            // SAFETY: signals the process group of a child this function spawned.
            unsafe { libc::kill(-(child.id() as i32), libc::SIGTERM) };
        }
    }
    let status = child.wait()?;
    cancel.check()?;
    if !status.success() {
        let line = output.trim().lines().last().unwrap_or_default().to_string();
        refused_or(core, generation, format!("Legendary could not install {title}: {line}"))?;
    }
    let installed = fs::read_dir(staging)?.flatten().next();
    let Some(installed) = installed else { bail!("Legendary installed nothing for {title}.") };
    Ok(installed.path())
}

/// Tells Legendary a game moved into the games folder (errors only logged), so it can update it.
pub fn record_move(core: &Aperto, app_name: &str, games_folder: &Path) {
    let moved = legendary(core).and_then(|binary| {
        let output = run(core, &binary, &["move", app_name, &games_folder.to_string_lossy(), "--skip-move"])?;
        if !output.status.success() {
            bail!("{}", last_line(&output));
        }
        Ok(())
    });
    if let Err(error) = moved {
        log::warn!("Legendary could not record the move: {error:#}");
    }
}

/// A failed Legendary command: "signed out" when Legendary dropped the sign-in Epic refused,
/// else `message`. `generation`: the account's when the command started.
fn refused_or(core: &Aperto, generation: u64, message: String) -> Result<()> {
    if !user_file(core).exists() {
        accounts::refused(core, StoreSite::Epic, generation);
        bail!("Epic signed Aperto out. Sign in again in Settings.");
    }
    bail!(message)
}

fn config(core: &Aperto) -> PathBuf {
    core.data_dir.join("legendary")
}

fn binary_path(core: &Aperto) -> PathBuf {
    core.data_dir.join("legendary-client").join(VERSION).join("legendary")
}

fn remove_user(core: &Aperto) -> Result<()> {
    match fs::remove_file(user_file(core)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

/// Runs Legendary with Aperto's own config, so its sign-in is separate from any other setup.
fn run(core: &Aperto, binary: &Path, args: &[&str]) -> Result<Output> {
    let child = Command::new(binary)
        .args(args)
        .env("LEGENDARY_CONFIG_PATH", config(core))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let pid = child.id() as i32;
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || send.send(child.wait_with_output()));
    match receive.recv_timeout(Duration::from_secs(120)) {
        Ok(output) => Ok(output?),
        Err(_) => {
            // SAFETY: signals a child this function spawned.
            unsafe { libc::kill(pid, libc::SIGTERM) };
            bail!("Legendary did not finish within two minutes.")
        }
    }
}

/// The account `legendary status --json` names, if signed in.
fn account_in(stdout: &[u8]) -> Option<String> {
    let status: Value = serde_json::from_slice(stdout).ok()?;
    status["account"]
        .as_str()
        .filter(|account| !account.is_empty() && *account != "<not logged in>")
        .map(str::to_string)
}

fn last_line(output: &Output) -> String {
    let text = format!("{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    text.trim().lines().last().unwrap_or_default().to_string()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Arc;

    /// A stand-in for Legendary, installed where [`legendary`] finds it.
    pub(crate) fn fake_legendary(core: &Aperto, script: &str) {
        let binary = binary_path(core);
        fs::create_dir_all(binary.parent().unwrap()).unwrap();
        fs::write(binary.parent().unwrap().join(".installed"), "").unwrap();
        fs::write(&binary, format!("#!/bin/sh\n{script}")).unwrap();
        fs::set_permissions(&binary, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    }

    pub(crate) fn signed_in_user(core: &Aperto) {
        fs::create_dir_all(config(core)).unwrap();
        fs::write(user_file(core), r#"{"displayName":"Ada","refresh_expires_at":"2999-01-01T00:00:00.000Z"}"#).unwrap();
    }

    fn open() -> (tempfile::TempDir, Arc<Aperto>) {
        let dir = tempfile::tempdir().unwrap();
        let core = Aperto::open(dir.path()).unwrap();
        (dir, core)
    }

    #[test]
    fn lists_owned_games_with_the_platforms_each_has() {
        let (_dir, core) = open();
        fake_legendary(
            &core,
            r#"[ "$1" = "list" ] || exit 1
if [ "$4" = "Mac" ]; then
  echo '[{"app_name":"Fir","app_title":"Firewatch","metadata":{"developer":"Campo Santo","keyImages":[{"type":"Thumbnail","url":"https://cdn1.epicgames.com/thumb.jpg"},{"type":"DieselGameBox","url":"https://cdn1.epicgames.com/fir.jpg"}]}}]'
else
  echo '[{"app_name":"Fir","app_title":"Firewatch"},{"app_name":"Sal","app_title":"Salt and Sanctuary"}]'
fi"#,
        );
        let games = owned_games(&core, 0).unwrap();
        let summary: Vec<_> = games
            .iter()
            .map(|game| (game.id.as_str(), game.platforms.clone(), game.cover.as_deref(), game.author.as_str()))
            .collect();
        assert_eq!(
            summary,
            [
                (
                    "Fir",
                    vec![Platform::Mac, Platform::Windows],
                    Some("https://cdn1.epicgames.com/fir.jpg"),
                    "Campo Santo"
                ),
                ("Sal", vec![Platform::Windows], None, ""),
            ]
        );
    }

    #[test]
    fn installs_through_legendary_and_reports_its_progress() {
        let (dir, core) = open();
        fake_legendary(
            &core,
            r#"[ "$1" = "--yes" ] && shift
[ "$1" = "install" ] || exit 1
echo "[DLManager] INFO: = Progress: 42.50% (10/20), Running for 00:00:05, ETA: 00:00:07" >&2
mkdir -p "$7/Firewatch" && echo game > "$7/Firewatch/Firewatch.app""#,
        );
        let staging = dir.path().join("staging");
        fs::create_dir_all(&staging).unwrap();
        let game = OwnedGame {
            site: StoreSite::Epic,
            id: "Fir".into(),
            game_id: "Fir".into(),
            title: "Firewatch".into(),
            page: "Fir".into(),
            cover: None,
            author: String::new(),
            platforms: vec![Platform::Mac],
        };
        let reports = std::sync::Mutex::new(Vec::new());
        let folder =
            install(&core, &game, &staging, &Cancel::new(), &|progress| reports.lock().unwrap().push(progress.detail))
                .unwrap();
        assert_eq!(folder, staging.join("Firewatch"));
        assert!(reports.lock().unwrap().contains(&"42.50%, 00:00:07 left".to_string()));
    }

    #[test]
    fn reads_the_code_from_the_address_epic_redirects_to() {
        assert_eq!(epic_code("https://localhost/launcher/authorized?code=abc123").as_deref(), Some("abc123"));
        assert_eq!(epic_code("https://localhost/launcher/authorized"), None);
        assert_eq!(parse_progress("Progress: 3.00% (1/20)"), Some(("3.00%".into(), 0.03)));
    }
}
