//! Downloading an owned game into the games folder (spec: stores.md §5). Owner: stores-a.
//! Staging is `<data>/downloads/<uuid>/`, always removed; clean leftovers on startup.

use super::{OwnedGame, dlsite, epic, gog, itch, steam};
use crate::Aperto;
use crate::error::{Cancelled, Result, anyhow, bail};
use crate::meta::artwork::{self, ArtworkSource};
use crate::model::{Kind, Slot, StoreSite, allowed_tags};
use crate::task::{Cancel, OnProgress, Progress};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{LazyLock, Mutex};

/// A download in the toolbar ring and Add games list.
#[derive(Clone, Debug, PartialEq)]
pub struct StoreDownload {
    pub site: StoreSite,
    pub game_id: String,
    pub title: String,
    pub detail: String,
    /// 0..=1, or `None` while the size is unknown or it is unpacking.
    pub progress: Option<f64>,
}

/// Store downloads in progress, in [`Aperto::downloads`].
#[derive(Debug, Default)]
pub struct Downloads {
    pub list: Mutex<Vec<(StoreDownload, Cancel)>>,
}

impl Downloads {
    pub fn list(&self) -> Vec<StoreDownload> {
        self.list.lock().unwrap().iter().map(|(download, _)| download.clone()).collect()
    }

    /// "Stop downloading" (Steam: stop following).
    pub fn stop(&self, site: StoreSite, game_id: &str) {
        for (download, cancel) in self.list.lock().unwrap().iter() {
            if download.site == site && download.game_id == game_id {
                cancel.cancel();
            }
        }
    }

    pub fn cancel_all(&self) {
        for (_, cancel) in self.list.lock().unwrap().iter() {
            cancel.cancel();
        }
    }
}

/// Downloads (or for Steam, installs through Steam) an owned game, adds it to the library, links
/// and tags it, and notifies. Cancelled: returns `Err(Cancelled)` and shows nothing.
pub fn download_owned(core: &Aperto, store: StoreSite, id: &str) -> Result<()> {
    let cached = core
        .stores
        .owned
        .lock()
        .unwrap()
        .get(&store)
        .and_then(|games| games.iter().find(|game| game.id == id).cloned());
    let game = match cached {
        Some(game) => game,
        None => super::owned_games(core, store)?
            .into_iter()
            .find(|game| game.id == id)
            .ok_or_else(|| anyhow!("This game is no longer in your {} library.", store.label()))?,
    };
    let games_folder = core.library().games_folder.map(PathBuf::from);
    if store != StoreSite::Steam && games_folder.is_none() {
        bail!("Choose a games folder in Settings first; downloaded games go there.");
    }
    let cancel = Cancel::new();
    {
        let mut list = core.downloads.list.lock().unwrap();
        if list.iter().any(|(download, _)| download.site == store && download.game_id == game.game_id) {
            bail!("{} is already downloading.", game.title);
        }
        let download = StoreDownload {
            site: store,
            game_id: game.game_id.clone(),
            title: game.title.clone(),
            detail: "Starting…".into(),
            progress: None,
        };
        list.push((download, cancel.clone()));
    }
    core.changed();
    let report = |progress: Progress| {
        let mut list = core.downloads.list.lock().unwrap();
        if let Some((download, _)) =
            list.iter_mut().find(|(download, _)| download.site == store && download.game_id == game.game_id)
        {
            download.detail = progress.detail;
            download.progress = progress.fraction;
        }
        drop(list);
        core.changed();
    };
    // Unpacks or installs beside Aperto's data first, so a scan never sees half a game.
    let staging = core.data_dir.join("downloads").join(uuid::Uuid::new_v4().to_string());
    let result = match &games_folder {
        Some(games_folder) if store != StoreSite::Steam => fetch(core, &game, games_folder, &staging, &cancel, &report),
        _ => steam::install(core, &game, &cancel, &report),
    };
    let _ = fs::remove_dir_all(&staging);
    core.downloads
        .list
        .lock()
        .unwrap()
        .retain(|(download, _)| !(download.site == store && download.game_id == game.game_id));
    core.changed();
    match result {
        // Stopped by the user, which needs no message.
        Err(_) if cancel.is_cancelled() => Err(Cancelled.into()),
        Err(error) if store != StoreSite::Steam => {
            core.notifier.notify(format!("{} could not download", game.title), error.to_string());
            Err(error)
        }
        result => result,
    }
}

/// Downloads, unpacks or installs into `staging`, then moves the game into the games folder,
/// finds it with a scan, and links it to its store page.
fn fetch(
    core: &Aperto,
    game: &OwnedGame,
    games_folder: &Path,
    staging: &Path,
    cancel: &Cancel,
    report: OnProgress,
) -> Result<()> {
    fs::create_dir_all(staging)?;
    let unpacked = staging.join("game");
    let built = match game.site {
        StoreSite::Itch => {
            let file = itch::download(core, game, staging, cancel, report)?;
            cancel.check()?;
            report(Progress::step("Unpacking…"));
            unpack(&file, &unpacked)?;
            unpacked
        }
        StoreSite::Dlsite => {
            let files = dlsite::download(core, game, staging, cancel, report)?;
            cancel.check()?;
            report(Progress::step("Unpacking…"));
            dlsite::unpack_parts(&files, &unpacked)?;
            unpacked
        }
        StoreSite::Epic => {
            report(Progress::step("Getting Legendary…"));
            epic::legendary(core)?;
            epic::install(core, game, staging, cancel, report)?
        }
        StoreSite::Gog => gog::install(core, game, staging, cancel, report)?,
        StoreSite::Steam => bail!("Steam installs its games itself."),
    };
    cancel.check()?;
    // Epic games keep Legendary's folder name, so Legendary can find them to update.
    let legendary_name =
        (game.site == StoreSite::Epic).then(|| built.file_name().unwrap_or_default().to_string_lossy().into_owned());
    let name = legendary_name.clone().unwrap_or_else(|| folder_name(&game.title));
    let destination = move_into(&built, games_folder, &name)?;
    // Legendary records the game at `<games folder>/<its folder name>`; with a " 2" suffix that
    // would be another folder, so it is only told when the name is its own.
    if legendary_name.is_some() && destination.file_name() == Some(name.as_ref()) {
        epic::record_move(core, &game.id, games_folder);
    }
    let report = crate::scan::scan_games_folder(core, true)?;
    let real = fs::canonicalize(&destination)?;
    let mut found: Vec<String> = core.store.read(|library| {
        library.listed().filter(|item| Path::new(&item.folder).starts_with(&real)).map(|item| item.id.clone()).collect()
    });
    // A copy of a game the library already has (often one the user removed but kept on disk):
    // that game comes back and the copy goes to the Trash, so no stray duplicate stays in the
    // games folder. It only looks the same, so it stays recoverable.
    let copy =
        report.iter().flat_map(|report| &report.duplicates).find(|copy| Path::new(&copy.folder).starts_with(&real));
    if found.is_empty()
        && let Some(copy) = copy
    {
        let original = core.store.read(|library| library.game(&copy.id).map(|item| (item.kind(), item.removed)));
        let removed = original.is_some_and(|(_, removed)| removed);
        // Only NW.js and Mac fingerprints hash game data; for the other kinds a newer release can
        // look like a copy, so it is kept and reported rather than deleted (as unarchiving does).
        if !matches!(original, Some((Kind::Nwjs | Kind::Mac, _))) {
            let _ = Command::new("/usr/bin/open").arg("-R").arg(&destination).status();
            let state =
                if removed { "which you removed from your library" } else { "which is already in your library" };
            bail!("{} downloaded to {}, but it looks like {}, {state}.", game.title, destination.display(), copy.of);
        }
        // Restored first: a failure keeps the copy, and download_owned reports it.
        if removed {
            crate::library::restore_game(core, &copy.id)?;
        }
        if let Err(error) = crate::library::move_to_trash(&destination) {
            let _ = Command::new("/usr/bin/open").arg("-R").arg(&destination).status();
            return Err(anyhow!(error).context(format!(
                "{} downloaded to {}, which holds {}, already in your library, but the copy could not be moved to the Trash.",
                game.title,
                destination.display(),
                copy.of
            )));
        }
        found.push(copy.id.clone());
    }
    if found.is_empty() {
        let _ = Command::new("/usr/bin/open").arg("-R").arg(&destination).status();
        bail!("{} downloaded to {}, but Aperto found no game it can run in it.", game.title, destination.display());
    }
    link(core, game, &found);
    core.notifier.notify(
        format!("{} is ready", game.title),
        format!("Downloaded from {} and added to your library.", game.site.label()),
    );
    Ok(())
}

/// Names each game found in a download after the store's title, adds the store page's tags and
/// banner, and links it to the page (Epic has no page to link).
fn link(core: &Aperto, game: &OwnedGame, found: &[String]) {
    let site = game.site.site();
    let details = site.and_then(|site| crate::meta::linking::details(site, &game.page).ok()).unwrap_or_default();
    for id in found {
        let has_banner = core.store.read(|library| library.game(id).is_some_and(|item| item.banner.is_some()));
        if let Some(banner) = details.banner.clone().filter(|_| !has_banner)
            && let Err(error) = artwork::set_artwork(core, id, Slot::Banner, ArtworkSource::Url(banner))
        {
            log::warn!("Could not set the banner of {}: {error:#}", game.title);
        }
        let changed = core.store.update(|library| {
            let Some(current) = library.game(id) else { return Ok(()) };
            let tags = allowed_tags(library, &[current.tags.clone(), details.tags.clone()].concat());
            let Some(item) = library.game_mut(id) else { return Ok(()) };
            item.name = game.title.chars().take(160).collect();
            item.tags = tags;
            if let Some(site) = site {
                let link = crate::model::Link { id: game.page.clone(), title: game.title.clone() };
                item.links.get_or_insert_default().set(site, Some(link));
            }
            Ok(())
        });
        if let Err(error) = changed {
            log::warn!("Could not link {}: {error:#}", game.title);
        }
    }
}

/// Removes staging folders a quit or crash left in `<data>/downloads` (startup, before any
/// download can start).
pub fn clean_staging(core: &Aperto) {
    match fs::remove_dir_all(core.data_dir.join("downloads")) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            log::warn!("Could not clean up downloads: {error}")
        }
        _ => {}
    }
}

/// A safe folder name for a title (`/ : \` and control chars to spaces, ≤ 100 chars, no leading dot).
pub fn folder_name(title: &str) -> String {
    static UNSAFE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"[/:\\\p{Cc}]").unwrap());
    static SPACES: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\s+").unwrap());
    let name = UNSAFE.replace_all(title, " ");
    let name = SPACES.replace_all(&name, " ");
    // A leading dot would hide the folder.
    let name: String = name.trim().trim_start_matches('.').chars().take(100).collect();
    if name.is_empty() { "itch.io game".into() } else { name }
}

/// Moves a finished game to `games_folder/name` (or `name 2`, … when taken) and returns where.
/// On another drive, where a rename cannot reach, it is copied into a hidden folder there first,
/// so a scan never sees half a game.
fn move_into(from: &Path, games_folder: &Path, name: &str) -> Result<PathBuf> {
    use std::os::unix::fs::MetadataExt as _;
    if fs::metadata(from)?.dev() == fs::metadata(games_folder)?.dev() {
        return crate::scan::archives::publish(from, games_folder, name);
    }
    let hidden = games_folder.join(format!(".aperto-download-{}", uuid::Uuid::new_v4()));
    let result = run("/usr/bin/ditto", &[from.as_os_str(), hidden.as_os_str()])
        .and_then(|()| crate::scan::archives::publish(&hidden, games_folder, name));
    let _ = fs::remove_dir_all(&hidden);
    result
}

/// Unpacks a download into `dest` (`ditto` for zip, `hdiutil` for dmg, `tar` for the rest; other
/// files are moved as is).
pub fn unpack(file: &Path, dest: &Path) -> Result<()> {
    static TAR: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\.(7z|rar|tar|tgz|tbz2?|txz|tar\.(gz|bz2|xz))$").unwrap());
    fs::create_dir_all(dest)?;
    let file_name = file.file_name().unwrap_or_default();
    let name = file_name.to_string_lossy().to_lowercase();
    if name.ends_with(".zip") {
        // ditto keeps Mac apps intact.
        return run("/usr/bin/ditto", &["-x".as_ref(), "-k".as_ref(), file.as_os_str(), dest.as_os_str()]);
    }
    if name.ends_with(".dmg") {
        let mount = tempfile::Builder::new().prefix("mount-").tempdir_in(file.parent().unwrap_or(dest))?;
        let mut attach: Vec<&OsStr> =
            ["attach", "-nobrowse", "-readonly", "-noautoopen", "-mountpoint"].map(OsStr::new).into();
        attach.extend([mount.path().as_os_str(), file.as_os_str()]);
        run("/usr/bin/hdiutil", &attach)?;
        let copied = (|| {
            for entry in fs::read_dir(mount.path())?.flatten() {
                let entry_name = entry.file_name();
                // Disk images often hold a shortcut to /Applications beside the app.
                if entry.file_type()?.is_symlink() || entry_name.to_string_lossy().starts_with('.') {
                    continue;
                }
                run("/usr/bin/ditto", &[entry.path().as_os_str(), dest.join(&entry_name).as_os_str()])?;
            }
            Ok(())
        })();
        let _ = Command::new("/usr/bin/hdiutil").arg("detach").arg(mount.path()).arg("-force").output();
        return copied;
    }
    if TAR.is_match(&name) {
        return run("/usr/bin/tar", &["-xf".as_ref(), file.as_os_str(), "-C".as_ref(), dest.as_os_str()]);
    }
    fs::rename(file, dest.join(file_name))?;
    Ok(())
}

/// Runs a tool to the end; a failure carries its last error line.
fn run(program: &str, args: &[&OsStr]) -> Result<()> {
    let output = Command::new(program).args(args).output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("{program} failed: {}", stderr.trim().lines().last().unwrap_or_default());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_names_are_safe_and_free() {
        assert_eq!(folder_name("  ..Half: Life/2\\Episode\u{7}One  "), "Half Life 2 Episode One");
        assert_eq!(folder_name("..."), "itch.io game");
        assert_eq!(folder_name(&"a".repeat(150)).len(), 100);
        // An empty folder of the same name is not replaced (a rename would).
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("staging/game")).unwrap();
        fs::create_dir(dir.path().join("Game")).unwrap();
        fs::write(dir.path().join("Game 2"), "").unwrap();
        let moved = move_into(&dir.path().join("staging/game"), dir.path(), "Game").unwrap();
        assert_eq!(moved, dir.path().join("Game 3"));
        assert!(moved.is_dir());
    }

    #[test]
    fn unpacks_zips_with_ditto_and_moves_other_files_as_they_are() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source/Game.app/Contents");
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("Info.plist"), "plist").unwrap();
        let zip = dir.path().join("Game.ZIP");
        run("/usr/bin/ditto", &["-c".as_ref(), "-k".as_ref(), dir.path().join("source").as_os_str(), zip.as_os_str()])
            .unwrap();
        unpack(&zip, &dir.path().join("out")).unwrap();
        assert_eq!(fs::read_to_string(dir.path().join("out/Game.app/Contents/Info.plist")).unwrap(), "plist");

        let exe = dir.path().join("setup.exe");
        fs::write(&exe, "MZ").unwrap();
        unpack(&exe, &dir.path().join("other")).unwrap();
        assert!(dir.path().join("other/setup.exe").exists() && !exe.exists());
    }

    #[test]
    fn a_stopped_download_shows_nothing_and_leaves_no_staging() {
        let dir = tempfile::tempdir().unwrap();
        let core = Aperto::open(dir.path()).unwrap();
        let games = dir.path().join("games");
        fs::create_dir_all(&games).unwrap();
        core.store
            .update(|library| {
                library.games_folder = Some(games.to_string_lossy().into());
                Ok(())
            })
            .unwrap();
        epic::tests::signed_in_user(&core);
        // Legendary that runs until it is stopped.
        epic::tests::fake_legendary(&core, "sleep 30");
        let game = OwnedGame {
            site: StoreSite::Epic,
            id: "Fir".into(),
            game_id: "Fir".into(),
            title: "Firewatch".into(),
            page: "Fir".into(),
            cover: None,
            author: String::new(),
            platforms: vec![super::super::Platform::Mac],
        };
        core.stores.owned.lock().unwrap().insert(StoreSite::Epic, vec![game]);
        let notified = std::sync::Arc::new(Mutex::new(Vec::new()));
        let seen = notified.clone();
        core.listen(move |event| {
            if let crate::Event::Notify { title, .. } = event {
                seen.lock().unwrap().push(title);
            }
        });
        let stopper = std::thread::spawn({
            let core = core.clone();
            move || {
                while core.downloads.list().is_empty() {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                core.downloads.stop(StoreSite::Epic, "Fir");
            }
        });
        let error = download_owned(&core, StoreSite::Epic, "Fir").unwrap_err();
        stopper.join().unwrap();
        assert!(crate::error::is_cancelled(&error));
        assert!(notified.lock().unwrap().is_empty());
        assert!(core.downloads.list().is_empty());
        assert_eq!(fs::read_dir(dir.path().join("downloads")).unwrap().count(), 0);
    }
}
