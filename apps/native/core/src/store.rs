//! library.json on disk: load, migrate, serialized atomic writes, the revision counter, reloading
//! outside edits, and the game images kept as files beside each game.
//!
//! Every library change goes through [`Store::update`]. It writes `library.json.previous` (the
//! library before this write, compact) and then `library.json` (pretty), both atomically, bumps the
//! revision, and tells the app. A library that cannot be read is never overwritten.

use crate::error::{Context, Result, anyhow, bail};
use crate::model::{self, Game, Kind, Library, Outcome, Slot};
use crate::task::Notifier;
use base64::Engine as _;
use regex::Regex;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, mpsc};
use std::time::Duration;

/// Per-game data folders, named by game id, cleaned up and forgotten together.
pub const GAME_DATA: [&str; 5] = ["artwork", "browser-data", "browser-data-backups", "plugin-backups", "mkxp-z/data"];

/// Aperto's data folder: `$APERTO_DATA_DIR` if set and non-empty, else
/// `~/Library/Application Support/Aperto`. Agents and tests always set `APERTO_DATA_DIR`.
pub fn data_dir() -> PathBuf {
    match std::env::var_os("APERTO_DATA_DIR").filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => home().join("Library/Application Support/Aperto"),
    }
}

/// The user's home folder.
pub fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
}

/// sha256 hex of some bytes.
pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

/// `base/category/id`, refusing ids that are not lowercase UUIDs (keeps paths inside `base`).
pub fn owned_path(base: &Path, category: &str, id: &str) -> Result<PathBuf> {
    static ID: LazyLock<Regex> = LazyLock::new(|| Regex::new("^[a-f0-9-]{36}$").unwrap());
    if !ID.is_match(id) {
        bail!("Invalid game identity.");
    }
    Ok(base.join(category).join(id))
}

/// Writes `file` through a temp file in the same folder (exclusive create, `mode`, fsync), runs
/// `before_rename` (which may refuse by returning an error), then renames over the target. The
/// temp file is always removed.
pub fn atomic_write(file: &Path, data: &[u8], mode: u32, before_rename: Option<&dyn Fn() -> Result<()>>) -> Result<()> {
    let parent = file.parent().ok_or_else(|| anyhow!("{} has no folder", file.display()))?;
    fs::create_dir_all(parent)?;
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let temporary = parent.join(format!("{name}.{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| {
        let mut handle = fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&temporary)?;
        handle.write_all(data)?;
        handle.sync_all()?;
        drop(handle);
        if let Some(check) = before_rename {
            check()?;
        }
        fs::rename(&temporary, file)?;
        Ok(())
    })();
    let _ = fs::remove_file(&temporary);
    result
}

// ---------------------------------------------------------------------------------------------
// Images
// ---------------------------------------------------------------------------------------------

/// Address scheme of game images kept as files.
pub const IMAGE_SCHEME: &str = "aperto-image";

static INLINE_IMAGE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^data:image/(png|jpeg|webp);base64,").unwrap());
static IMAGE_PATH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^/(icon|banner)\.(png|jpg|webp)$").unwrap());

/// A data URL for image bytes (`ext`: png, jpeg or webp). Put it in `artwork`/`banner` inside
/// [`Store::update`]; the store writes the display file and stores its address instead.
pub fn inline_image(bytes: &[u8], ext: &str) -> String {
    format!("data:image/{ext};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// `aperto-image://<id>/<slot>.<ext>?v=<first 16 hex of sha256>`; `?v=` only busts caches.
pub fn image_address(game_id: &str, slot: Slot, ext: &str, bytes: &[u8]) -> String {
    let hash = sha256_hex(bytes);
    format!("{IMAGE_SCHEME}://{game_id}/{}.{ext}?v={}", slot.as_str(), &hash[..16])
}

/// Where a game's artwork copies live, as `(folder, base name)`: `<folder>/.aperto/<slot>` for
/// most games; beside the bundle for Mac apps (`<parent>/.aperto/<App>-<slot>`, since writing
/// inside would break the signature); in `<data>/artwork/<id>/<slot>` for apps in an
/// Applications folder. Files: `<name>.<ext>` = the user's original, `<name>-display.<ext>` =
/// the display image.
pub fn artwork_copy(game: &Game, slot: Slot, data_dir: &Path) -> Result<(PathBuf, String)> {
    let mac = game.kind() == Kind::Mac;
    let folder = Path::new(&game.folder);
    let parent = folder.parent().unwrap_or(Path::new("/"));
    let applications = [PathBuf::from("/Applications"), home().join("Applications")];
    let in_applications =
        [Some(parent), parent.parent()].into_iter().flatten().any(|dir| applications.iter().any(|app| app == dir));
    if mac && in_applications {
        return Ok((owned_path(data_dir, "artwork", &game.id)?, slot.as_str().to_string()));
    }
    if mac {
        let stem = folder.file_stem().unwrap_or_default().to_string_lossy();
        return Ok((parent.join(".aperto"), format!("{stem}-{}", slot.as_str())));
    }
    Ok((folder.join(".aperto"), slot.as_str().to_string()))
}

/// The display file behind an image address, for the game it names; `None` for any other
/// address (wrong scheme, slot, extension, or a host that is not this game's id).
pub fn image_file(address: &str, game: &Game, data_dir: &Path) -> Option<PathBuf> {
    let url = url::Url::parse(address).ok()?;
    let captures = IMAGE_PATH.captures(url.path())?;
    if url.scheme() != IMAGE_SCHEME || url.host_str() != Some(game.id.as_str()) {
        return None;
    }
    let slot = if &captures[1] == "icon" { Slot::Icon } else { Slot::Banner };
    let (folder, name) = artwork_copy(game, slot, data_dir).ok()?;
    Some(folder.join(format!("{name}-display.{}", &captures[2])))
}

fn is_inline(image: Option<&str>) -> bool {
    image.is_some_and(|image| INLINE_IMAGE.is_match(image))
}

// ---------------------------------------------------------------------------------------------
// Store
// ---------------------------------------------------------------------------------------------

struct Inner {
    library: Library,
    /// The text Aperto last read or wrote, so its own writes are not taken for outside edits.
    written: Option<String>,
    revision: u64,
}

/// The one owner of library.json. Shared as `Arc<Store>`; every method is safe from any thread.
pub struct Store {
    dir: PathBuf,
    file: PathBuf,
    inner: Mutex<Inner>,
    notifier: Notifier,
}

impl Store {
    /// Loads `<dir>/library.json` (missing: an empty library), turns sessions Aperto never saw end
    /// into `interrupted`, and moves inline images of older libraries to files. A file that cannot
    /// be read fails with the Electron copy and is left untouched.
    pub fn open(dir: &Path, notifier: Notifier) -> Result<Store> {
        fs::create_dir_all(dir).with_context(|| format!("Could not create {}", dir.display()))?;
        let file = dir.join("library.json");
        let fail = |error: String| {
            anyhow!(
                "The library could not be read. It has not been replaced. Your recovery copy is {}.previous. {error}",
                file.display()
            )
        };
        let (library, written) = match fs::read_to_string(&file) {
            Ok(text) => (model::decode(&text).map_err(|error| fail(error.to_string()))?, Some(text)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (Library::new(), None),
            Err(error) => return Err(fail(error.to_string())),
        };
        let store = Store {
            dir: dir.to_path_buf(),
            file: file.clone(),
            inner: Mutex::new(Inner { library, written, revision: 0 }),
            notifier,
        };
        let (running, inline) = store.read(|library| {
            (
                library.launches.iter().any(|launch| launch.outcome == Outcome::Running),
                library.games.iter().any(|game| Slot::ALL.into_iter().any(|slot| is_inline(game.image(slot)))),
            )
        });
        if running {
            store.update(|library| {
                let now = model::now_iso();
                for launch in library.launches.iter_mut().filter(|launch| launch.outcome == Outcome::Running) {
                    launch.outcome = Outcome::Interrupted;
                    launch.ended_at = Some(now.clone());
                    launch.detail = "Aperto closed before it observed this session ending.".into();
                }
                Ok(())
            })?;
        }
        if inline {
            // Libraries from before image files hold every image inline; saving moves them out.
            store.update(|_| Ok(()))?;
        }
        Ok(store)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// `<data>/library.json`.
    pub fn file(&self) -> &Path {
        &self.file
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// A copy of the current library.
    pub fn library(&self) -> Library {
        self.lock().library.clone()
    }

    /// Reads the current library without copying it. Do not call other store methods inside.
    pub fn read<T>(&self, f: impl FnOnce(&Library) -> T) -> T {
        f(&self.lock().library)
    }

    /// Counts writes and adopted outside edits; the app drops snapshots older than the latest.
    pub fn revision(&self) -> u64 {
        self.lock().revision
    }

    /// Applies `change` to a copy of the library and writes it. Writes are serialized; an error
    /// from `change` writes nothing. Do not call other store methods inside `change`.
    ///
    /// An outside edit the watcher has not taken up yet is taken up first, so this write keeps it;
    /// one that does not read as a library (perhaps half-written), or that lands while `change`
    /// runs, fails the write rather than being overwritten.
    pub fn update<T>(&self, change: impl FnOnce(&mut Library) -> Result<T>) -> Result<T> {
        const UNREADABLE: &str =
            "library.json was changed outside Aperto and cannot be read. Fix or undo that change, then try again.";
        let mut inner = self.lock();
        let Ok(on_disk) = read_if_present(&self.file) else { bail!(UNREADABLE) };
        if let Some(text) = &on_disk
            && inner.written.as_deref() != Some(text)
            && !adopt(&mut inner, text)
        {
            bail!(UNREADABLE);
        }
        let mut next = inner.library.clone();
        let value = change(&mut next)?;
        // Both take effect only once the write succeeded: until then the current library still
        // shows the files they would replace or remove.
        let (unused, pending, failed) = self.store_images(&inner.library, &mut next);
        if failed {
            for (temporary, _) in pending {
                let _ = fs::remove_file(temporary);
            }
            bail!("Aperto could not save the picture. Check that the game's folder can be written to.");
        }
        let text = model::encode(&next);
        let unchanged = || {
            if !matches!(read_if_present(&self.file), Ok(text) if text == on_disk) {
                bail!("library.json was changed outside Aperto while saving. Try again.");
            }
            Ok(())
        };
        let written =
            atomic_write(&self.previous_file(), model::encode_compact(&inner.library).as_bytes(), 0o600, None)
                .and_then(|()| atomic_write(&self.file, text.as_bytes(), 0o600, Some(&unchanged)));
        let mut published = true;
        for (temporary, file) in pending {
            if written.is_err() || fs::rename(&temporary, &file).is_err() {
                published = false;
                let _ = fs::remove_file(temporary);
            }
        }
        written?;
        inner.written = Some(text);
        inner.library = next;
        inner.revision += 1;
        // A new image that could not be put in place leaves the old one as the only picture.
        if published {
            for file in unused {
                let _ = fs::remove_file(file);
            }
        }
        drop(inner);
        self.notifier.changed();
        Ok(value)
    }

    /// `library.json.previous`, the library before the latest write.
    pub fn previous_file(&self) -> PathBuf {
        self.dir.join("library.json.previous")
    }

    /// Takes up an edit made outside Aperto (a coding agent changing a game's flags). Ignores
    /// Aperto's own writes and files that do not decode (half-written). True when adopted.
    pub fn reload_if_edited(&self) -> bool {
        let mut inner = self.lock();
        let Ok(text) = fs::read_to_string(&self.file) else { return false };
        if !adopt(&mut inner, &text) {
            return false;
        }
        drop(inner);
        self.notifier.changed();
        true
    }

    /// Reloads library.json 300 ms after it changes on disk, until the returned watch drops.
    pub fn watch(store: &Arc<Store>) -> Result<StoreWatch> {
        use notify::Watcher as _;
        let (tx, rx) = mpsc::channel::<()>();
        let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            let ours = event.is_ok_and(|event| {
                event.paths.iter().any(|path| path.file_name().is_some_and(|name| name == "library.json"))
            });
            if ours {
                let _ = tx.send(());
            }
        })?;
        watcher.watch(&store.dir, notify::RecursiveMode::NonRecursive)?;
        let store = Arc::downgrade(store);
        std::thread::Builder::new().name("library-watch".into()).spawn(move || {
            // Ends when the watcher (and with it the sender) is dropped.
            while rx.recv().is_ok() {
                while rx.recv_timeout(Duration::from_millis(300)).is_ok() {}
                let Some(store) = store.upgrade() else { return };
                store.reload_if_edited();
            }
        })?;
        Ok(StoreWatch { _watcher: watcher })
    }

    /// The display file behind an image address of a game in the current library.
    pub fn image_path(&self, address: &str) -> Option<PathBuf> {
        let host = url::Url::parse(address).ok()?.host_str()?.to_string();
        self.read(|library| library.game(&host).and_then(|game| image_file(address, game, &self.dir)))
    }

    /// Writes the next library's inline images to files and copies those of a game whose folder
    /// changed; returns the files of `previous` that `next` no longer uses, and the new display
    /// files as `(temporary, file)`: written beside their place, since a replacement usually has
    /// the same path as the file the current library shows. An image that cannot be written, as
    /// on a read-only drive, is never kept inline (it would bloat library.json): true is returned.
    fn store_images(&self, previous: &Library, next: &mut Library) -> (Vec<PathBuf>, Vec<(PathBuf, PathBuf)>, bool) {
        let (mut unused, mut pending, mut failed) = (Vec::new(), Vec::new(), false);
        for game in &mut next.games {
            let old = previous.game(&game.id);
            for slot in Slot::ALL {
                let was = old.and_then(|old| old.image(slot)).map(String::from);
                let from = match (&was, old) {
                    (Some(was), Some(old)) if was.starts_with(IMAGE_SCHEME) => image_file(was, old, &self.dir),
                    _ => None,
                };
                let image = game.image(slot).map(String::from);
                let inline = image
                    .as_deref()
                    .and_then(|image| INLINE_IMAGE.captures(image).map(|c| (c[0].len(), c[1].to_string())));
                if let (Some(image), Some((prefix, kind))) = (&image, inline) {
                    let ext = if kind == "jpeg" { "jpg" } else { kind.as_str() };
                    let staged =
                        base64::engine::general_purpose::STANDARD.decode(&image[prefix..]).ok().and_then(|data| {
                            let address = image_address(&game.id, slot, ext, &data);
                            let file = image_file(&address, game, &self.dir)?;
                            let name = file.file_name().unwrap_or_default().to_string_lossy();
                            let temporary = file.with_file_name(format!("{name}.{}.tmp", uuid::Uuid::new_v4()));
                            atomic_write(&temporary, &data, 0o644, None).ok()?;
                            Some((address, file, temporary))
                        });
                    match staged {
                        Some((address, file, temporary)) => {
                            if let Some(from) = from.filter(|from| *from != file) {
                                unused.push(from);
                            }
                            pending.push((temporary, file));
                            game.set_image(slot, Some(address));
                        }
                        // An inline image the library already held (an old version's) stays as is.
                        None if was.as_deref() == Some(image.as_str()) => {}
                        None => {
                            game.set_image(slot, was.clone());
                            failed = true;
                        }
                    }
                } else if let Some(from) = from {
                    let to = image.as_deref().and_then(|image| image_file(image, game, &self.dir));
                    if image.is_some() && image == was {
                        // Same image, but the game's folder moved (relink): move its file along.
                        if let Some(to) = to.filter(|to| *to != from) {
                            let moved =
                                to.parent().map(fs::create_dir_all).transpose().is_ok() && fs::copy(&from, &to).is_ok();
                            if moved {
                                unused.push(from);
                            }
                        }
                    } else if to.as_ref() != Some(&from) {
                        // Removed or replaced; a new address may already point at this same file.
                        unused.push(from);
                    }
                }
            }
        }
        (unused, pending, failed)
    }
}

/// A file's text; `None` when there is no file.
fn read_if_present(file: &Path) -> std::io::Result<Option<String>> {
    match fs::read_to_string(file) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Takes up `text` read from library.json unless Aperto wrote it or it does not decode
/// (half-written). True when taken up.
fn adopt(inner: &mut Inner, text: &str) -> bool {
    if inner.written.as_deref() == Some(text) {
        return false;
    }
    let Ok(library) = model::decode(text) else { return false };
    inner.library = library;
    inner.written = Some(text.to_string());
    inner.revision += 1;
    true
}

/// Keeps library.json watched while alive.
pub struct StoreWatch {
    _watcher: notify::RecommendedWatcher,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Game, Launch};

    const ID: &str = "0c7b4a4e-7d2b-4e43-9c41-3f1f2a6b9d10";

    fn game(folder: &Path) -> Game {
        Game {
            id: ID.into(),
            folder: folder.to_string_lossy().into(),
            root: folder.to_string_lossy().into(),
            name: "Moon Road".into(),
            added_at: model::now_iso(),
            ..Game::default()
        }
    }

    #[test]
    fn writes_the_library_and_the_previous_copy_and_reads_them_back() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path(), Notifier::default()).unwrap();
        assert_eq!(store.revision(), 0);
        store
            .update(|library| {
                library.games.push(game(&dir.path().join("Moon")));
                Ok(())
            })
            .unwrap();
        store
            .update(|library| {
                library.games[0].tags = vec!["rpg".into()];
                Ok(())
            })
            .unwrap();
        assert_eq!(store.revision(), 2);
        let reopened = Store::open(dir.path(), Notifier::default()).unwrap();
        assert_eq!(reopened.library(), store.library());
        let previous = model::decode(&fs::read_to_string(store.previous_file()).unwrap()).unwrap();
        assert!(previous.games[0].tags.is_empty());
        let mode = fs::metadata(store.file()).unwrap().permissions();
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&mode) & 0o777, 0o600);
    }

    #[test]
    fn a_failed_change_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path(), Notifier::default()).unwrap();
        let result: Result<()> = store.update(|library| {
            library.games_folder = Some("/x".into());
            bail!("Close the game before changing its files or settings.")
        });
        assert_eq!(result.unwrap_err().to_string(), "Close the game before changing its files or settings.");
        assert!(!store.file().exists());
        assert_eq!(store.library().games_folder, None);
    }

    #[test]
    fn a_library_that_cannot_be_read_fails_to_open_and_is_left_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("library.json");
        fs::write(&file, "{ not json").unwrap();
        let error = Store::open(dir.path(), Notifier::default()).err().unwrap().to_string();
        assert!(error.starts_with("The library could not be read. It has not been replaced."), "{error}");
        assert!(error.contains("library.json.previous"));
        assert_eq!(fs::read_to_string(&file).unwrap(), "{ not json");
    }

    #[test]
    fn takes_up_outside_edits_but_ignores_its_own_writes_and_half_written_files() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path(), Notifier::default()).unwrap();
        store
            .update(|library| {
                library.games.push(game(&dir.path().join("Moon")));
                Ok(())
            })
            .unwrap();
        assert!(!store.reload_if_edited(), "own write");
        fs::write(store.file(), "{\"version\": 1, \"games\": [").unwrap();
        assert!(!store.reload_if_edited(), "half-written");
        assert_eq!(store.library().games.len(), 1);
        assert!(store.update(|_| Ok(())).is_err(), "a save does not write over it");
        assert_eq!(fs::read_to_string(store.file()).unwrap(), "{\"version\": 1, \"games\": [");
        let mut edited = store.library();
        edited.games[0].flags = vec!["--disable-gpu".into()];
        fs::write(store.file(), model::encode(&edited)).unwrap();
        assert!(store.reload_if_edited());
        assert_eq!(store.library().games[0].flags, ["--disable-gpu"]);
        // A write before the watcher fires keeps the edit, in both files.
        edited.games[0].flags = vec!["--in-process-gpu".into()];
        fs::write(store.file(), model::encode(&edited)).unwrap();
        store
            .update(|library| {
                library.games[0].tags = vec!["rpg".into()];
                Ok(())
            })
            .unwrap();
        let saved = model::decode(&fs::read_to_string(store.file()).unwrap()).unwrap();
        assert_eq!(saved.games[0].flags, ["--in-process-gpu"]);
        assert_eq!(saved.games[0].tags, ["rpg"]);
        let previous = model::decode(&fs::read_to_string(store.previous_file()).unwrap()).unwrap();
        assert_eq!(previous.games[0].flags, ["--in-process-gpu"]);
    }

    #[test]
    fn marks_sessions_it_never_saw_end_as_interrupted_on_open() {
        let dir = tempfile::tempdir().unwrap();
        let mut library = Library::new();
        library.launches.push(Launch {
            id: "l".into(),
            game_id: ID.into(),
            runtime: "macOS".into(),
            started_at: model::now_iso(),
            flags: vec![],
            sandboxed: None,
            ended_at: None,
            outcome: Outcome::Running,
            detail: String::new(),
            log: String::new(),
            extra: Default::default(),
        });
        fs::write(dir.path().join("library.json"), model::encode(&library)).unwrap();
        let launch = Store::open(dir.path(), Notifier::default()).unwrap().library().launches.remove(0);
        assert_eq!(launch.outcome, Outcome::Interrupted);
        assert_eq!(launch.detail, "Aperto closed before it observed this session ending.");
        assert!(launch.ended_at.is_some());
    }

    #[test]
    fn moves_inline_images_of_older_libraries_to_files_and_removes_them_when_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Moon");
        fs::create_dir_all(&folder).unwrap();
        let png = b"\x89PNG\r\n\x1a\nnot really";
        let mut library = Library::new();
        let mut moon = game(&folder);
        moon.artwork = Some(inline_image(png, "png"));
        library.games.push(moon);
        fs::write(dir.path().join("library.json"), model::encode(&library)).unwrap();

        let store = Store::open(dir.path(), Notifier::default()).unwrap();
        let address = store.library().games[0].artwork.clone().unwrap();
        assert_eq!(address, image_address(ID, Slot::Icon, "png", png));
        let file = store.image_path(&address).unwrap();
        assert_eq!(file, folder.join(".aperto/icon-display.png"));
        assert_eq!(fs::read(&file).unwrap(), png);
        assert!(!fs::read_to_string(store.file()).unwrap().contains("base64"));

        // A new display image at the same path survives; clearing the icon removes the file.
        store
            .update(|library| {
                library.games[0].artwork = Some(inline_image(b"other", "png"));
                Ok(())
            })
            .unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"other");
        // A save an outside edit fails keeps the file the library still shows, even when the
        // replacement has the same path.
        let library_file = store.file().to_path_buf();
        let failed = store.update(|library| {
            library.games[0].artwork = Some(inline_image(b"rejected", "png"));
            fs::write(&library_file, fs::read_to_string(&library_file)? + "\n")?;
            Ok(())
        });
        assert!(failed.is_err());
        assert_eq!(fs::read(&file).unwrap(), b"other");
        assert_eq!(fs::read_dir(folder.join(".aperto")).unwrap().count(), 1, "no temporary file left");
        // A picture that cannot be written fails the change instead of landing in library.json.
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(folder.join(".aperto"), fs::Permissions::from_mode(0o555)).unwrap();
        let shown = store.library().games[0].artwork.clone();
        let unwritable = store.update(|library| {
            library.games[0].artwork = Some(inline_image(b"read-only", "png"));
            Ok(())
        });
        fs::set_permissions(folder.join(".aperto"), fs::Permissions::from_mode(0o755)).unwrap();
        assert!(unwritable.is_err());
        assert_eq!(store.library().games[0].artwork, shown);
        assert!(!fs::read_to_string(store.file()).unwrap().contains("base64"));
        store
            .update(|library| {
                library.games[0].artwork = None;
                Ok(())
            })
            .unwrap();
        assert!(!file.exists());
    }

    #[test]
    fn image_addresses_only_resolve_for_their_own_game() {
        let dir = tempfile::tempdir().unwrap();
        let moon = game(&dir.path().join("Moon"));
        let address = image_address(ID, Slot::Banner, "jpg", b"x");
        assert!(image_file(&address, &moon, dir.path()).unwrap().ends_with("Moon/.aperto/banner-display.jpg"));
        let other = address.replace(ID, "6a1f0d3e-58a4-4d8f-9a55-2b8f8f2b7c11");
        assert_eq!(image_file(&other, &moon, dir.path()), None);
        assert_eq!(image_file("https://example.com/icon.png", &moon, dir.path()), None);
        assert_eq!(image_file(&address.replace("banner.jpg", "../x.jpg"), &moon, dir.path()), None);
    }
}
