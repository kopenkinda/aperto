//! Mac app games: app bundles in the games folder, games in the Applications folders, and Mac
//! Steam installs. Spec: scan.md §3 "Mac app" and "Installed outside the games folder".
//! Owner: scan. Read Info.plist with the `plist` crate (not plutil).

use super::Candidate;
use super::names::{meaningful_name, readable_name};
use super::steam::{installed_apps, libraries_of};
use crate::model::Kind;
use crate::store::home;
use regex::Regex;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::SystemTime;

fn ends_with_app(name: &str) -> bool {
    name.len() > 4 && name.get(name.len() - 4..).is_some_and(|end| end.eq_ignore_ascii_case(".app"))
}

/// `path.basename(app, ".app")`.
fn bundle_name(app: &Path) -> String {
    let name = app.file_name().unwrap_or_default().to_string_lossy();
    name.strip_suffix(".app").unwrap_or(&name).to_string()
}

fn info(app: &Path) -> Option<plist::Dictionary> {
    plist::Value::from_file(app.join("Contents/Info.plist")).ok()?.into_dictionary()
}

/// A Mac app game (skips helper apps such as uninstallers and crash reporters).
pub fn inspect_mac(app: &Path) -> Option<Candidate> {
    // Bundles that ship beside a game but are not the game.
    static HELPERS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:^|[ _-])(?:uninstall(?:er)?|install(?:er)?|setup|updater|crash[A-Za-z0-9_]*)(?:$|[ _-])")
            .unwrap()
    });
    if !ends_with_app(&app.to_string_lossy()) || HELPERS.is_match(&bundle_name(app)) {
        return None;
    }
    let app = fs::canonicalize(app).ok()?;
    let info = info(&app)?;
    let text = |key: &str| info.get(key).and_then(plist::Value::as_string);
    let binary = text("CFBundleExecutable")?;
    if !app.join("Contents/MacOS").join(binary).exists() {
        return None;
    }
    let parent = app.parent().and_then(Path::file_name).map(|name| readable_name(&name.to_string_lossy()));
    let name = text("CFBundleDisplayName")
        .and_then(meaningful_name)
        .or_else(|| text("CFBundleName").and_then(meaningful_name))
        .or_else(|| parent.as_deref().and_then(meaningful_name).filter(|name| name.contains(' ')))
        .unwrap_or_else(|| bundle_name(&app));
    let icon = text("CFBundleIconFile").map(|icon| {
        let file = if icon.ends_with(".icns") { icon.to_string() } else { format!("{icon}.icns") };
        app.join("Contents/Resources").join(file)
    });
    Some(Candidate {
        kind: Kind::Mac,
        // The bundle is its own folder, so several apps side by side stay separate games.
        folder: app.clone(),
        root: app.clone(),
        executable: Some(app),
        name,
        confirmed: true,
        artwork: icon.filter(|icon| icon.exists()),
        steam: None,
        steam_app_id: None,
    })
}

/// `*.app` at the top of `folder` and one real folder down (except `skip`).
fn bundles(folder: &Path, skip: impl Fn(&str) -> bool) -> Vec<PathBuf> {
    let mut apps = Vec::new();
    for name in super::names_in(folder) {
        let location = folder.join(&name);
        if ends_with_app(&name) {
            apps.push(location);
        } else if fs::symlink_metadata(&location).is_ok_and(|meta| meta.is_dir()) && !skip(&name) {
            apps.extend(
                super::names_in(&location)
                    .into_iter()
                    .filter(|inner| ends_with_app(inner))
                    .map(|inner| location.join(inner)),
            );
        }
    }
    apps
}

/// Whether an app's Info.plist files it under games. Scans run often, so an Info.plist is read
/// again only when it changes.
fn is_game(app: &Path) -> bool {
    static CATEGORY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^public\.app-category\.(?:[a-z-]+-)?games$").unwrap());
    static KNOWN: LazyLock<Mutex<HashMap<PathBuf, (SystemTime, bool)>>> = LazyLock::new(Default::default);
    let Ok(modified) = fs::metadata(app.join("Contents/Info.plist")).and_then(|meta| meta.modified()) else {
        return false;
    };
    if let Some((at, game)) = KNOWN.lock().unwrap().get(app)
        && *at == modified
    {
        return *game;
    }
    let category = info(app).and_then(|info| info.get("LSApplicationCategoryType")?.as_string().map(str::to_string));
    let game = category.is_some_and(|category| CATEGORY.is_match(&category));
    KNOWN.lock().unwrap().insert(app.to_path_buf(), (modified, game));
    game
}

/// Games in `/Applications` and `~/Applications` (App Store category "games"), launchers skipped.
pub fn application_games() -> Vec<Candidate> {
    // Apps that launch other games; their games are added on their own where Aperto can run them.
    // Whole words only, so `Steamworld Dig` and `Itchy` stay games.
    static LAUNCHERS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:aperto|xenolauncher|steam|crossover|epic games launcher|gog galaxy|battle\.net|itch|heroic|playcover|whisky|porting kit|wineskin)\b").unwrap()
    });
    // CrossOver's own launchers in `~/Applications/CrossOver` are not games.
    let skip = |name: &str| name.eq_ignore_ascii_case("crossover") || name.eq_ignore_ascii_case("utilities");
    [PathBuf::from("/Applications"), home().join("Applications")]
        .iter()
        .flat_map(|folder| bundles(folder, skip))
        .filter(|app| !LAUNCHERS.is_match(&bundle_name(app)) && is_game(app))
        .filter_map(|app| inspect_mac(&app))
        .collect()
}

/// Mac games installed by Mac Steam, in every Steam library, linked to their Steam app.
pub fn mac_steam_games() -> Vec<Candidate> {
    steam_games_in(&home().join("Library/Application Support/Steam"))
}

fn steam_games_in(steam: &Path) -> Vec<Candidate> {
    let letters = |text: &str| text.to_lowercase().chars().filter(char::is_ascii_alphanumeric).collect::<String>();
    let mut games = Vec::new();
    for app in libraries_of(steam).iter().flat_map(|library| installed_apps(library)) {
        let mut found = bundles(&app.folder, |_| false);
        // The bundle named like the game first, then the one nearest the top.
        let named = |bundle: &PathBuf| letters(&bundle_name(bundle)) == letters(&app.name);
        found.sort_by_key(|bundle| (!named(bundle), bundle.components().count()));
        if let Some(game) = found.iter().find_map(|bundle| inspect_mac(bundle)) {
            games.push(Candidate { name: app.name.clone(), steam_app_id: Some(app.app_id.clone()), ..game });
        }
    }
    games
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(location: &Path, binary: &str, extra: &str) {
        fs::create_dir_all(location.join("Contents/MacOS")).unwrap();
        fs::write(location.join("Contents/MacOS").join(binary), "").unwrap();
        let plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>CFBundleExecutable</key><string>{binary}</string>{extra}</dict></plist>"#
        );
        fs::write(location.join("Contents/Info.plist"), plist).unwrap();
    }

    fn manifest(library: &Path, app_id: &str, name: &str, flags: u32) {
        fs::create_dir_all(library.join("steamapps")).unwrap();
        let text = format!(
            "\"AppState\"\n{{\n\t\"appid\"\t\t\"{app_id}\"\n\t\"name\"\t\t\"{name}\"\n\t\"StateFlags\"\t\t\"{flags}\"\n\t\"installdir\"\t\t\"{name}\"\n}}\n"
        );
        fs::write(library.join(format!("steamapps/appmanifest_{app_id}.acf")), text).unwrap();
    }

    #[test]
    fn finds_installed_mac_games_in_every_steam_library_and_links_them_to_steam() {
        let dir = tempfile::tempdir().unwrap();
        let dir = fs::canonicalize(dir.path()).unwrap();
        let steam = dir.join("Steam");
        let external = dir.join("External");
        fs::create_dir_all(steam.join("steamapps")).unwrap();
        let folders = format!(
            "\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n\t\"1\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n}}\n",
            steam.display(),
            external.display()
        );
        fs::write(steam.join("steamapps/libraryfolders.vdf"), folders).unwrap();
        manifest(&steam, "10", "Space Game", 4);
        // A crash reporter beside the game, which the game's own app wins over.
        let space = steam.join("steamapps/common/Space Game");
        app(&space.join("Reporter.app"), "Reporter", "");
        app(&space.join("SpaceGame.app"), "SpaceGame", "");
        manifest(&external, "20", "Deep", 4);
        app(&external.join("steamapps/common/Deep/Mac/Deep.app"), "Deep", "");
        // Still downloading.
        manifest(&steam, "30", "Later", 1026);
        app(&steam.join("steamapps/common/Later/Later.app"), "Later", "");

        let games: Vec<_> = steam_games_in(&steam)
            .into_iter()
            .map(|game| (game.name, game.executable.unwrap(), game.steam_app_id.unwrap()))
            .collect();
        assert_eq!(
            games,
            [
                ("Space Game".to_string(), space.join("SpaceGame.app"), "10".to_string()),
                ("Deep".to_string(), external.join("steamapps/common/Deep/Mac/Deep.app"), "20".to_string()),
            ]
        );
    }

    #[test]
    fn reads_plists_with_dates_and_skips_helper_apps() {
        let dir = tempfile::tempdir().unwrap();
        let shelf = dir.path().join("Pull-1.0.0-mac");
        let dated =
            "<key>CFBundleName</key><string>Pull House</string><key>Built</key><date>2026-01-31T10:00:00Z</date>";
        app(&shelf.join("Pull.app"), "run", dated);
        app(&shelf.join("Uninstall.app"), "run", "");
        assert_eq!(inspect_mac(&shelf.join("Pull.app")).unwrap().name, "Pull House");
        assert_eq!(inspect_mac(&shelf.join("Uninstall.app")), None);
    }
}
