//! Archived games via Press's 7zz (PLAN "archived games via Press"; spec f95-press.md Part 2).
//! Owner: scan.
//!
//! Archives at the top of the games folder show as archived entries when Press is installed.
//! Unarchiving lists the archive first (rejecting absolute paths, `..`, and links), extracts into
//! a temporary dot-folder inside the games folder with `-snld20`, checks links stay inside, then
//! renames to a free name beside the archive and rescans. Passwords go to 7zz on stdin, never in
//! argv, and are never stored.

use super::detect::is_skipped;
use super::names::{readable_name, versioned_name};
use super::within;
use crate::Aperto;
use crate::error::{Cancelled, Context, Result, anyhow, bail};
use crate::model::{Kind, compare_text};
use crate::store::home;
use crate::task::{Cancel, OnProgress, Progress};
use regex::Regex;
use std::collections::HashSet;
use std::ffi::CString;
use std::fs;
use std::io::{Read as _, Write as _};
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::LazyLock;
use std::time::Duration;

/// `7zz` inside Press.app in `/Applications` or `~/Applications`.
pub fn press_binary() -> Option<PathBuf> {
    [PathBuf::from("/Applications"), home().join("Applications")]
        .into_iter()
        .map(|folder| folder.join("Press.app/Contents/MacOS/7zz"))
        .find(|binary| binary.is_file())
}

/// An archive that can be unarchived (first volume of a multipart set only).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchivedEntry {
    pub path: PathBuf,
    /// Archive stem without volume suffixes, cleaned like a game name.
    pub name: String,
}

static PART: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\.part([0-9]+)\.rar$").unwrap());
static ARCHIVE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(?:\.part[0-9]+\.rar|\.7z\.001|\.zip\.001|\.zip|\.7z|\.rar)$").unwrap());

/// The archive's file name without its extension and volume suffix (`Game.part1.rar`: `Game`).
fn stem(file_name: &str) -> &str {
    ARCHIVE.find(file_name).map_or(file_name, |suffix| &file_name[..suffix.start()])
}

/// Archives at the top level of `games_folder`, minus those a library game records as its source.
pub fn list_archives(core: &Aperto, games_folder: &Path) -> Vec<ArchivedEntry> {
    if press_binary().is_none() {
        return Vec::new();
    }
    let Ok(folder) = fs::canonicalize(games_folder) else { return Vec::new() };
    let sources: HashSet<String> =
        core.store.read(|library| library.games.iter().filter_map(|game| game.source_archive.clone()).collect());
    let mut entries: Vec<ArchivedEntry> = fs::read_dir(&folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let file_name = entry.file_name().to_str()?.to_string();
            let path = folder.join(&file_name);
            let listed = !is_skipped(&file_name) && is_first_volume(&file_name) && path.is_file();
            if !listed || sources.contains(path.to_str()?) {
                return None;
            }
            let stem = stem(&file_name);
            let readable = readable_name(stem);
            let name = if readable.is_empty() { stem.to_string() } else { readable };
            // Named as the game will be once unarchived, version included.
            Some(ArchivedEntry { name: versioned_name(&name, &folder.join(stem), &folder), path })
        })
        .collect();
    entries.sort_by(|a, b| compare_text(&a.name, &b.name));
    entries
}

/// Whether a file name is an archive's first volume (`.zip`, `.7z`, `.rar`, `.7z.001`,
/// `.zip.001`, `.part1.rar`), case-insensitive.
pub fn is_first_volume(file_name: &str) -> bool {
    match PART.captures(file_name) {
        Some(part) => part[1].trim_start_matches('0') == "1",
        None => ARCHIVE.is_match(file_name),
    }
}

/// 7zz needs a password the caller did not give, or the one given was wrong. The UI asks for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PasswordNeeded;

impl std::fmt::Display for PasswordNeeded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("This archive needs a password.")
    }
}

impl std::error::Error for PasswordNeeded {}

/// Extracts `archive` beside it and rescans; returns the new folder. Fails with
/// [`PasswordNeeded`] when a password is needed or wrong; cancel leaves nothing behind.
pub fn unarchive(
    core: &Aperto,
    archive: &Path,
    password: Option<&str>,
    cancel: &Cancel,
    on_progress: OnProgress,
) -> Result<PathBuf> {
    let binary = press_binary().ok_or_else(|| anyhow!("Install Press to unarchive games."))?;
    let archive = fs::canonicalize(archive).context("This archive is no longer there.")?;
    let _lock = core.lock(&format!("archive:{}", archive.display()))?;
    core.scans.unarchiving.lock().unwrap().push((archive.clone(), cancel.clone()));
    let result = unarchive_locked(core, &binary, &archive, password, cancel, on_progress);
    core.scans.unarchiving.lock().unwrap().retain(|(path, _)| *path != archive);
    result
}

/// [`unarchive`] once the archive is locked and counted as busy.
fn unarchive_locked(
    core: &Aperto,
    binary: &Path,
    archive: &Path,
    password: Option<&str>,
    cancel: &Cancel,
    on_progress: OnProgress,
) -> Result<PathBuf> {
    let folder = extract(binary, archive, password, cancel, on_progress)?;
    let report = super::scan_games_folder(core, true)?;
    let (folder_text, archive_text) = (folder.to_string_lossy(), archive.to_string_lossy());
    let name = archive.file_name().unwrap_or_default().to_string_lossy();
    let copy = report.iter().flat_map(|report| &report.duplicates).find(|copy| within(&copy.folder, &folder_text));
    let mut copied = false;
    // The archive's entry is hidden once a game records it as its source.
    let recorded = core.store.update(|library| {
        let games: Vec<_> = library.games.iter_mut().filter(|game| within(&game.folder, &folder_text)).collect();
        if !games.is_empty() {
            for game in games {
                game.source_archive = Some(archive_text.to_string());
            }
            return Ok(folder.clone());
        }
        let Some(copy) = copy else {
            bail!("{name} was unarchived to {folder_text}, but Aperto found no game it can run in it.")
        };
        let original = library
            .game_mut(&copy.id)
            .filter(|game| !game.removed)
            .ok_or_else(|| anyhow!("{name} holds a copy of {}, which you removed from your library.", copy.of))?;
        // Only NW.js and Mac fingerprints hash game data; for the other kinds a newer release can
        // look like a copy, so it is kept and reported rather than deleted.
        if !matches!(original.kind(), Kind::Nwjs | Kind::Mac) {
            bail!(
                "{name} was unarchived to {folder_text}, but it looks like {}, which is already in your library.",
                copy.of
            )
        }
        // A copy of a game already in the library (extracted by hand): that game records the
        // archive instead, and the copy goes to the Trash, so unarchiving again does not pile up
        // copies.
        copied = true;
        // One archive per game: an archive it already records stays hidden, and this one is
        // reported so the user can delete it.
        if let Some(recorded) = original.source_archive.as_deref().filter(|recorded| Path::new(recorded).is_file())
            && recorded != archive_text
        {
            let recorded = Path::new(recorded).file_name().unwrap_or_default().to_string_lossy();
            bail!("{name} holds the same game as {recorded}, which is already in your library.")
        }
        original.source_archive = Some(archive_text.to_string());
        Ok(PathBuf::from(&original.folder))
    });
    // Only once the original records the archive; a copy that looks the same may still differ.
    let recorded = match recorded {
        Ok(original) if copied => crate::library::move_to_trash(&folder).map(|()| original).with_context(|| {
            format!("{name} holds a copy of a game already in your library, but {folder_text} could not be moved to the Trash.")
        }),
        recorded => recorded,
    };
    super::refresh_archives(core);
    recorded
}

/// Startup: removes the temporary folders of unarchives and downloads a quit or crash cut off.
/// They are dot-folders, so nothing else would ever show or remove them.
pub fn clean_temporary(core: &Aperto) {
    let Some(folder) = core.store.read(|library| library.games_folder.clone()) else { return };
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let ours = [".aperto-unarchive-", ".aperto-download-"]
            .iter()
            .any(|prefix| name.strip_prefix(prefix).is_some_and(|rest| uuid::Uuid::try_parse(rest).is_ok()));
        if ours && let Err(error) = fs::remove_dir_all(entry.path()) {
            log::warn!("Could not remove {}: {error}", entry.path().display());
        }
    }
}

/// Lists, extracts into a temporary folder beside the archive, checks, and publishes the result
/// under a free name. Nothing is left behind on failure or cancel; the archive is never touched.
fn extract(
    binary: &Path,
    archive: &Path,
    password: Option<&str>,
    cancel: &Cancel,
    on_progress: OnProgress,
) -> Result<PathBuf> {
    // 7zz reads one line from stdin; Press refuses longer or multi-line passwords too.
    if password.is_some_and(|password| password.len() > 4096 || password.contains(['\n', '\r'])) {
        return Err(PasswordNeeded.into());
    }
    let parent = archive.parent().ok_or_else(|| anyhow!("This archive is no longer there."))?;
    let file_name = archive.file_name().unwrap_or_default().to_string_lossy().into_owned();
    on_progress(Progress { detail: "Unarchiving…".into(), fraction: Some(0.0) });
    let encrypted = check_listing(binary, archive, password)?;
    if encrypted && password.is_none() {
        return Err(PasswordNeeded.into());
    }
    // A dot-folder, so a scan never picks up a half-extracted game.
    let temporary = parent.join(format!(".aperto-unarchive-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&temporary).context("Aperto could not create a folder beside the archive.")?;
    let result = run_extraction(binary, archive, &temporary, password, cancel, on_progress).and_then(|()| {
        // Links are checked against what is published, which may be one folder inside.
        let source = published_folder(&temporary)?;
        check_links(&source)?;
        publish(&source, parent, stem(&file_name)).context("Aperto could not move the unarchived game into place.")
    });
    let _ = fs::remove_dir_all(&temporary);
    result
}

/// Starts 7zz with the password (or an empty line) on stdin, then closes it: an open stdin at
/// the password prompt makes 7zz wait, and a password in argv is visible to every process.
fn start(binary: &Path, args: &[&std::ffi::OsStr], password: Option<&str>) -> Result<Child> {
    let mut child = Command::new(binary)
        .args(args)
        .env("LANG", "en_US.UTF-8")
        .env("LC_ALL", "en_US.UTF-8")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Press could not be started.")?;
    if let Some(mut stdin) = child.stdin.take() {
        // 7zz may exit before reading; a closed pipe is fine.
        let _ = stdin.write_all(format!("{}\n", password.unwrap_or_default()).as_bytes());
    }
    Ok(child)
}

fn wrong_password(output: &str, password: Option<&str>) -> bool {
    let output = output.to_lowercase();
    output.contains("wrong password") || (password.is_none() && output.contains("enter password"))
}

/// Lists the archive and rejects entries that would land outside the destination. Returns
/// whether any entry is encrypted.
fn check_listing(binary: &Path, archive: &Path, password: Option<&str>) -> Result<bool> {
    let args = ["l", "-slt", "-ba", "-bd", "-sccUTF-8", "--"].map(std::ffi::OsStr::new);
    let mut args = args.to_vec();
    args.push(archive.as_os_str());
    let output = start(binary, &args, password)?.wait_with_output().context("Press could not read this archive.")?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        if wrong_password(&format!("{stdout}\n{stderr}"), password) {
            return Err(PasswordNeeded.into());
        }
        return Err(anyhow!("{}", stderr.trim()).context("Press could not read this archive."));
    }
    let unsafe_archive =
        || anyhow!("This archive holds files that could land outside its folder, so Aperto will not unarchive it.");
    let mut encrypted = false;
    for block in stdout.split("\n\n").filter(|block| !block.trim().is_empty()) {
        let mut seen = HashSet::new();
        let mut path = None;
        for line in block.lines().filter(|line| !line.trim().is_empty() && line.trim() != "Enter password:") {
            let Some((key, value)) = line.split_once(" = ").or_else(|| line.strip_suffix(" =").map(|key| (key, "")))
            else {
                continue;
            };
            // A key twice in one entry makes the listing ambiguous.
            if !seen.insert(key) {
                return Err(unsafe_archive());
            }
            match key {
                "Path" => path = Some(value),
                "Encrypted" => encrypted |= value == "+",
                // 7zz makes a hard link even to a file outside the destination (tar named .zip).
                "Hard Link" if !value.is_empty() => return Err(unsafe_archive()),
                _ => {}
            }
        }
        let Some(path) = path else { continue };
        let escapes =
            path.is_empty() || path.starts_with('/') || path.contains('\\') || path.split('/').any(|part| part == "..");
        if escapes {
            return Err(unsafe_archive());
        }
    }
    Ok(encrypted)
}

/// Runs the extraction, reporting `-bsp1` percentages and killing 7zz on cancel.
fn run_extraction(
    binary: &Path,
    archive: &Path,
    temporary: &Path,
    password: Option<&str>,
    cancel: &Cancel,
    on_progress: OnProgress,
) -> Result<()> {
    let output = std::ffi::OsString::from(format!("-o{}", temporary.display()));
    // `-snld20` keeps the links inside Mac app bundles (`X.framework/X -> Versions/Current/X`),
    // which 7zz otherwise refuses; `check_links` then refuses any that lead outside.
    let switches =
        ["x", "-y", "-aou", "-bb0", "-snld20", "-bsp1", "-bso0", "-bse2", "-sccUTF-8"].map(std::ffi::OsStr::new);
    let mut args = switches.to_vec();
    args.extend([output.as_os_str(), std::ffi::OsStr::new("--"), archive.as_os_str()]);
    let mut child = start(binary, &args, password)?;
    let (mut stdout, mut stderr) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let (status, errors) = std::thread::scope(|scope| {
        scope.spawn(move || {
            // Progress is a stream of `  42% 3 - file` segments overwritten with backspaces.
            static PERCENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^([0-9]+)%").unwrap());
            let mut buffer = [0u8; 4096];
            while let Ok(read) = stdout.read(&mut buffer)
                && read > 0
            {
                for segment in String::from_utf8_lossy(&buffer[..read]).split('\u{8}') {
                    if let Some(percent) =
                        PERCENT.captures(segment.trim()).and_then(|found| found[1].parse::<f64>().ok())
                    {
                        on_progress(Progress {
                            detail: "Unarchiving…".into(),
                            fraction: Some((percent / 100.0).min(1.0)),
                        });
                    }
                }
            }
        });
        let errors = scope.spawn(move || {
            let mut text = String::new();
            let _ = stderr.read_to_string(&mut text);
            text
        });
        let status = loop {
            if cancel.is_cancelled() {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            match child.try_wait() {
                Ok(Some(status)) => break Some(Ok(status)),
                Ok(None) => std::thread::sleep(Duration::from_millis(100)),
                Err(error) => break Some(Err(error)),
            }
        };
        (status, errors.join().unwrap_or_default())
    });
    let Some(status) = status else { return Err(Cancelled.into()) };
    if status.context("Press stopped unexpectedly.")?.success() {
        return Ok(());
    }
    if wrong_password(&errors, password) {
        return Err(PasswordNeeded.into());
    }
    Err(anyhow!("{}", errors.trim()).context("Press could not unarchive this archive."))
}

/// `path` with `.` and `..` worked out on the text alone.
fn lexical(path: &Path) -> PathBuf {
    let mut clean = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                clean.pop();
            }
            Component::CurDir => {}
            part => clean.push(part),
        }
    }
    clean
}

/// Refuses links that lead outside `folder`, and special files.
fn check_links(folder: &Path) -> Result<()> {
    let refuse = || anyhow!("This archive holds links that lead outside its folder, so Aperto will not unarchive it.");
    for entry in walkdir::WalkDir::new(folder).min_depth(1) {
        let entry = entry.context("Aperto could not check the unarchived files.")?;
        let kind = entry.file_type();
        if kind.is_symlink() {
            let target = fs::read_link(entry.path())?;
            let resolved = fs::canonicalize(entry.path())
                .unwrap_or_else(|_| lexical(&entry.path().parent().unwrap_or(folder).join(&target)));
            if target.is_absolute() || !resolved.starts_with(folder) {
                return Err(refuse());
            }
        } else if !kind.is_dir() && !kind.is_file() {
            return Err(refuse());
        }
    }
    Ok(())
}

/// The folder to publish: a lone folder inside (most game archives hold one), so the game does
/// not sit one folder deeper than needed, else the extracted folder itself. A lone app bundle
/// keeps its folder, so it stays an app.
fn published_folder(temporary: &Path) -> Result<PathBuf> {
    let entries: Vec<PathBuf> = fs::read_dir(temporary)?
        .flatten()
        .filter(|entry| !matches!(entry.file_name().to_str(), Some("__MACOSX" | ".DS_Store")))
        .map(|entry| entry.path())
        .collect();
    Ok(match entries.as_slice() {
        [only]
            if only.is_dir()
                && !only.is_symlink()
                && !only.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("app")) =>
        {
            only.clone()
        }
        _ => temporary.to_path_buf(),
    })
}

/// Moves `source` to `parent/name`, `name 2`, …, never replacing or merging into a folder.
pub(crate) fn publish(source: &Path, parent: &Path, name: &str) -> Result<PathBuf> {
    let from = CString::new(source.as_os_str().as_bytes())?;
    for number in 1.. {
        let target = parent.join(if number == 1 { name.to_string() } else { format!("{name} {number}") });
        let to = CString::new(target.as_os_str().as_bytes())?;
        // SAFETY: both are valid NUL-terminated paths for the duration of the call.
        if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) } == 0 {
            return Ok(target);
        }
        let error = std::io::Error::last_os_error();
        if error.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(error.into());
        }
    }
    unreachable!("some name is free")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_only_the_first_volume_of_a_set() {
        for name in
            ["Game.zip", "Game.7z", "Game.RAR", "Game.7z.001", "Game.zip.001", "Game.part1.rar", "Game.part01.rar"]
        {
            assert!(is_first_volume(name), "{name}");
        }
        for name in
            ["Game.7z.002", "Game.z01", "Game.r00", "Game.part2.rar", "Game.part10.rar", "Game.exe", "Game.tar.gz"]
        {
            assert!(!is_first_volume(name), "{name}");
        }
        assert_eq!(stem("Moon_Road-1.2.part01.rar"), "Moon_Road-1.2");
        assert_eq!(stem("multi.7z.001"), "multi");
    }

    /// Press's 7zz, or `None` to skip a test on Macs without Press.
    fn press() -> Option<PathBuf> {
        let binary = press_binary();
        if binary.is_none() {
            eprintln!("Press is not installed; skipping");
        }
        binary
    }

    fn never() -> &'static (dyn Fn(Progress) + Send + Sync) {
        &|_| {}
    }

    /// A zip with the given files and links, built with the zip crate so entries can be unsafe.
    fn zip(path: &Path, files: &[(&str, &str)], links: &[(&str, &str)]) {
        let mut writer = zip::ZipWriter::new(fs::File::create(path).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        for (name, content) in files {
            writer.start_file(*name, options).unwrap();
            writer.write_all(content.as_bytes()).unwrap();
        }
        for (name, target) in links {
            writer.add_symlink(*name, *target, options).unwrap();
        }
        writer.finish().unwrap();
    }

    #[test]
    fn refuses_entries_that_leave_the_folder_and_writes_nothing() {
        let Some(binary) = press() else { return };
        let dir = tempfile::tempdir().unwrap();
        let games = fs::canonicalize(dir.path()).unwrap();
        for (name, entry) in [
            ("traversal.zip", "../evil.txt"),
            ("absolute.zip", "/tmp/aperto-evil.txt"),
            ("backslash.zip", "..\\evil.txt"),
        ] {
            let archive = games.join(name);
            zip(&archive, &[("ok.txt", "fine"), (entry, "escaped")], &[]);
            let error = extract(&binary, &archive, None, &Cancel::new(), never()).unwrap_err();
            assert!(error.to_string().contains("will not unarchive"), "{name}: {error:#}");
        }
        // A hard link can point anywhere, even in a tar that 7zz opens despite its name.
        let source = games.join("src");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("a.txt"), "shared").unwrap();
        fs::hard_link(source.join("a.txt"), source.join("b.txt")).unwrap();
        let tar = games.join("hard.zip");
        let made =
            Command::new("/usr/bin/tar").current_dir(&source).arg("-cf").arg(&tar).args(["a.txt", "b.txt"]).status();
        assert!(made.unwrap().success());
        fs::remove_dir_all(&source).unwrap();
        let error = extract(&binary, &tar, None, &Cancel::new(), never()).unwrap_err();
        assert!(error.to_string().contains("will not unarchive"), "{error:#}");
        assert_eq!(crate::scan::names_in(&games), ["absolute.zip", "backslash.zip", "hard.zip", "traversal.zip"]);
    }

    #[test]
    fn keeps_links_inside_app_bundles_and_refuses_links_that_escape() {
        let Some(binary) = press() else { return };
        let dir = tempfile::tempdir().unwrap();
        let games = fs::canonicalize(dir.path()).unwrap();
        let framework = "Game.app/Contents/Frameworks/X.framework";
        let app = games.join("Mac Game.zip");
        zip(
            &app,
            &[(&format!("{framework}/Versions/A/X"), "binary")],
            &[(&format!("{framework}/Versions/Current"), "A"), (&format!("{framework}/X"), "Versions/Current/X")],
        );
        let folder = extract(&binary, &app, None, &Cancel::new(), never()).unwrap();
        assert_eq!(folder, games.join("Mac Game"));
        assert_eq!(fs::read_to_string(folder.join(framework).join("X")).unwrap(), "binary");
        // `Game/up -> ..` stays inside the extracted folder, but only `Game` is published.
        for (name, folder, link) in [("escape.zip", "", "../.."), ("lone.zip", "Game/", "..")] {
            let escape = games.join(name);
            zip(&escape, &[(&format!("{folder}ok.txt"), "fine")], &[(&format!("{folder}up"), link)]);
            let error = extract(&binary, &escape, None, &Cancel::new(), never()).unwrap_err();
            assert!(error.to_string().contains("lead outside"), "{name}: {error:#}");
        }
        assert_eq!(crate::scan::names_in(&games), ["Mac Game", "Mac Game.zip", "escape.zip", "lone.zip"]);
    }

    #[test]
    fn asks_for_a_password_and_leaves_nothing_after_a_wrong_one() {
        let Some(binary) = press() else { return };
        let dir = tempfile::tempdir().unwrap();
        let games = fs::canonicalize(dir.path()).unwrap();
        fs::create_dir_all(games.join("src/Secret Game")).unwrap();
        fs::write(games.join("src/Secret Game/game.txt"), "hidden").unwrap();
        let archive = games.join("Secret Game.7z");
        let made = Command::new(&binary)
            .current_dir(games.join("src"))
            .args(["a", "-bd", "-mhe=on", "-psecret"])
            .arg(&archive)
            .arg("Secret Game")
            .output()
            .unwrap();
        assert!(made.status.success());
        fs::remove_dir_all(games.join("src")).unwrap();
        for password in [None, Some("wrong")] {
            let error = extract(&binary, &archive, password, &Cancel::new(), never()).unwrap_err();
            assert!(error.is::<PasswordNeeded>(), "{error:#}");
        }
        assert_eq!(crate::scan::names_in(&games), ["Secret Game.7z"]);
        let folder = extract(&binary, &archive, Some("secret"), &Cancel::new(), never()).unwrap();
        assert_eq!(fs::read_to_string(folder.join("game.txt")).unwrap(), "hidden");
    }

    #[test]
    fn publishes_beside_the_archive_under_a_free_name_and_keeps_the_archive() {
        let Some(binary) = press() else { return };
        let dir = tempfile::tempdir().unwrap();
        let games = fs::canonicalize(dir.path()).unwrap();
        let archive = games.join("Moon Road.zip");
        zip(&archive, &[("Moon Road/game.txt", "one"), ("__MACOSX/._x", "")], &[]);
        fs::create_dir(games.join("Moon Road")).unwrap();
        let folder = extract(&binary, &archive, None, &Cancel::new(), never()).unwrap();
        assert_eq!(folder, games.join("Moon Road 2"));
        assert_eq!(fs::read_to_string(folder.join("game.txt")).unwrap(), "one");
        assert_eq!(crate::scan::names_in(&games), ["Moon Road", "Moon Road 2", "Moon Road.zip"]);
    }

    #[test]
    fn cancelling_leaves_no_folder_behind() {
        let Some(binary) = press() else { return };
        let dir = tempfile::tempdir().unwrap();
        let games = fs::canonicalize(dir.path()).unwrap();
        let archive = games.join("Moon Road.zip");
        zip(&archive, &[("Moon Road/game.txt", "one")], &[]);
        let cancel = Cancel::new();
        cancel.cancel();
        let error = extract(&binary, &archive, None, &cancel, never()).unwrap_err();
        assert!(crate::error::is_cancelled(&error));
        assert_eq!(crate::scan::names_in(&games), ["Moon Road.zip"]);
    }
}
