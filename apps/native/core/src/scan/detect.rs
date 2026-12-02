//! Detection of NW.js, Ren'Py and RPG Maker XP–VX Ace (RGSS) games. Spec: scan.md §3.
//! Owner: scan. (Windows: `windows::detect`; Mac apps: `scan::mac`.)

use super::names::{meaningful_name, readable_name};
use super::{Candidate, names_in};
use crate::error::{Context, Result, anyhow, bail};
use crate::model::Kind;
use crate::store::{atomic_write, home};
use regex::Regex;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// Result of looking at a folder's NW.js application roots.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NwjsInspection {
    pub game: Option<Candidate>,
    /// `"{root relative to folder}: {error}"`.
    pub problems: Vec<String>,
}

/// Where an NW.js game's manifest may sit, in order of preference.
pub(crate) fn application_roots(folder: &Path) -> [PathBuf; 4] {
    [folder.to_path_buf(), folder.join("www"), folder.join("package.nw"), folder.join("Contents/Resources/app.nw")]
}

/// Tries `folder`, `www`, `package.nw`, `Contents/Resources/app.nw`; the first valid root wins.
pub fn inspect_folder(folder: &Path) -> NwjsInspection {
    let folder = match fs::canonicalize(folder) {
        Ok(folder) => folder,
        Err(error) => return NwjsInspection { game: None, problems: vec![format!("{}: {error}", folder.display())] },
    };
    // Deployed MV games often ship both a root and a `www` manifest for the same game.
    let mut problems = Vec::new();
    for root in application_roots(&folder) {
        if !root.join("package.json").exists() {
            continue;
        }
        match inspect_root(&folder, &root) {
            Ok(game) => return NwjsInspection { game: Some(game), problems },
            Err(error) => {
                let place = root.strip_prefix(&folder).ok().filter(|part| !part.as_os_str().is_empty());
                problems.push(format!("{}: {error}", place.unwrap_or(&folder).display()));
            }
        }
    }
    NwjsInspection { game: None, problems }
}

fn read_object(file: &Path) -> Result<Map<String, Value>> {
    if fs::metadata(file)?.len() > 4 * 1024 * 1024 {
        bail!("Metadata is larger than 4 MB.");
    }
    match serde_json::from_slice(&fs::read(file)?)? {
        Value::Object(object) => Ok(object),
        _ => bail!("{} does not hold a JSON object.", file.display()),
    }
}

/// `decodeURIComponent`: fails on a `%` without two hex digits or bytes that are not UTF-8.
fn decode_uri_component(text: &str) -> Result<String> {
    let bytes = text.as_bytes();
    let malformed = bytes.iter().enumerate().any(|(index, byte)| {
        *byte == b'%' && !bytes.get(index + 1..index + 3).is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit))
    });
    if malformed {
        bail!("URI malformed");
    }
    Ok(percent_encoding::percent_decode_str(text).decode_utf8().map_err(|_| anyhow!("URI malformed"))?.into_owned())
}

/// A file inside `root` (resolved, so links out of the folder are refused).
fn local_file(root: &Path, relative: &str) -> Result<PathBuf> {
    static SCHEME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^[a-z][a-z0-9+.-]*:").unwrap());
    if relative.starts_with('/') || SCHEME.is_match(relative) {
        bail!("The application entry must be a local file.");
    }
    let resolved = fs::canonicalize(root.join(relative))?;
    if resolved == root || !resolved.starts_with(root) {
        bail!("The application entry points outside its folder.");
    }
    if !fs::metadata(&resolved)?.is_file() {
        bail!("The application entry is not a file.");
    }
    Ok(resolved)
}

fn meaningful_value(value: Option<&Value>) -> Option<String> {
    meaningful_name(value?.as_str()?)
}

/// Validates one NW.js root's manifest and entry (errors carry the Electron copy, such as
/// "package.json needs a local main entry."). Launch calls this before every NW.js start.
pub fn inspect_root(folder: &Path, root: &Path) -> Result<Candidate> {
    let root = fs::canonicalize(root)?;
    let manifest = read_object(&root.join("package.json"))?;
    // NW.js also needs a name, but games often ship without one; `name_manifest` adds it at launch.
    let Some(main) = manifest.get("main").and_then(Value::as_str).filter(|main| !main.trim().is_empty()) else {
        bail!("package.json needs a local main entry.");
    };
    let main_path = decode_uri_component(main.split(['?', '#']).next().unwrap_or_default())?;
    local_file(&root, &main_path)?;
    let empty = Map::new();
    let window = manifest.get("window").and_then(Value::as_object).unwrap_or(&empty);
    // Deployed MV games keep their data beside the main page, often in `www`.
    let app = root.join(Path::new(&main_path).parent().unwrap_or(Path::new("")));
    let lower = main_path.to_lowercase();
    let confirmed = lower.ends_with(".html")
        || lower.ends_with(".htm")
        || app.join("js/rpg_core.js").exists()
        || app.join("js/rmmz_core.js").exists()
        || folder.join("nw.dll").exists()
        || folder.join("nw_elf.dll").exists()
        || (folder.to_string_lossy().ends_with(".app") && root.to_string_lossy().ends_with("app.nw"));
    let artwork = window.get("icon").and_then(Value::as_str).and_then(|icon| local_file(&root, icon).ok());
    Ok(Candidate {
        kind: Kind::Nwjs,
        executable: None,
        folder: folder.to_path_buf(),
        name: title(&manifest, &root, folder),
        root,
        confirmed,
        artwork,
        steam: None,
        steam_app_id: None,
    })
}

/// An NW.js game's title: `gameTitle` in the System.json beside the main page, the window's title,
/// the manifest's `name`, else the first meaningful folder name; empty without one.
pub(super) fn title(manifest: &Map<String, Value>, root: &Path, folder: &Path) -> String {
    let main = manifest.get("main").and_then(Value::as_str).unwrap_or_default();
    let main = decode_uri_component(main.split(['?', '#']).next().unwrap_or_default()).unwrap_or_default();
    let app = root.join(Path::new(&main).parent().unwrap_or(Path::new("")));
    let system = read_object(&app.join("data/System.json")).unwrap_or_default();
    let window = manifest.get("window");
    let mut name = meaningful_value(system.get("gameTitle"))
        .or_else(|| meaningful_value(window?.get("title")))
        .or_else(|| meaningful_value(manifest.get("name")));
    if name.is_none() {
        let home = home();
        for location in [root, folder, folder.parent().unwrap_or(Path::new("/"))] {
            if location == home || location.parent().is_none() {
                break;
            }
            name = meaningful_name(&location.file_name().unwrap_or_default().to_string_lossy());
            if name.is_some() {
                break;
            }
        }
    }
    name.unwrap_or_default()
}

/// The `name` Aperto gives a manifest without one: the slug of the title the game has without it.
/// It depends only on the game's files, so a scan can tell it from a shipped name.
pub(super) fn launch_name(manifest: &Map<String, Value>, root: &Path, folder: &Path) -> String {
    static NOT_SLUG: LazyLock<Regex> = LazyLock::new(|| Regex::new("[^a-z0-9]+").unwrap());
    let mut unnamed = manifest.clone();
    unnamed.remove("name");
    let slug = NOT_SLUG.replace_all(&title(&unnamed, root, folder).to_lowercase(), "-").trim_matches('-').to_string();
    if slug.is_empty() { "game".to_string() } else { slug }
}

/// Gives a manifest without a `name` one ([`launch_name`]), keeping the file's bytes otherwise.
/// Called at NW.js launch.
pub fn name_manifest(folder: &Path, root: &Path) -> Result<()> {
    static EMPTY_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"("name"\s*:\s*)"""#).unwrap());
    let file = root.join("package.json");
    let mut manifest = read_object(&file)?;
    if manifest.get("name").and_then(Value::as_str).is_some_and(|name| !name.trim().is_empty()) {
        return Ok(());
    }
    let slug = launch_name(&manifest, root, folder);
    // Filling in the empty value keeps the file as it was; a nested "name" could match first, so
    // the result is checked and the whole file rewritten otherwise.
    let text = fs::read_to_string(&file)?;
    let edited = EMPTY_NAME.replace(&text, |captures: &regex::Captures| format!("{}\"{slug}\"", &captures[1]));
    let named = serde_json::from_str::<Value>(&edited).ok().is_some_and(|value| value["name"] == slug.as_str());
    let next = if named {
        edited.into_owned()
    } else {
        manifest.insert("name".into(), Value::String(slug));
        serde_json::to_string_pretty(&manifest)?
    };
    let mode = fs::metadata(&file)?.permissions().mode() & 0o777;
    atomic_write(&file, next.as_bytes(), mode, None).context("The game's package.json could not be saved.")
}

/// Directory entries split into folders and files (links not followed), sorted by name.
fn folders_and_files(folder: &Path) -> (Vec<String>, Vec<String>) {
    let mut folders = Vec::new();
    let mut files = Vec::new();
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let Ok(kind) = entry.file_type() else { continue };
        let name = entry.file_name().to_string_lossy().into_owned();
        if kind.is_dir() {
            folders.push(name);
        } else if kind.is_file() {
            files.push(name);
        }
    }
    folders.sort();
    files.sort();
    (folders, files)
}

/// A Ren'Py game (`renpy/` and `game/` folders plus a launcher `.py`).
pub fn inspect_renpy(folder: &Path) -> Option<Candidate> {
    let folder = fs::canonicalize(folder).ok()?;
    let (folders, files) = folders_and_files(&folder);
    if !folders.iter().any(|name| name == "renpy") || !folders.iter().any(|name| name == "game") {
        return None;
    }
    let has = |name: String| files.contains(&name);
    let scripts: Vec<&str> = files.iter().filter_map(|name| name.strip_suffix(".py")).collect();
    // The launcher script shares its name with the game's .exe or .sh.
    let base = scripts
        .iter()
        .find(|base| has(format!("{base}.exe")) || has(format!("{base}.sh")))
        .or(if scripts.len() == 1 { scripts.first() } else { None })?;
    let icon = folder.join("game/gui/window_icon.png");
    let artwork = if has(format!("{base}.exe")) {
        Some(folder.join(format!("{base}.exe")))
    } else {
        icon.exists().then_some(icon)
    };
    let folder_name = folder.file_name().unwrap_or_default().to_string_lossy().into_owned();
    Some(Candidate {
        kind: Kind::Renpy,
        executable: Some(folder.join(format!("{base}.py"))),
        name: meaningful_name(&readable_name(base)).unwrap_or_else(|| readable_name(&folder_name)),
        root: folder.clone(),
        folder,
        confirmed: true,
        artwork,
        steam: None,
        steam_app_id: None,
    })
}

/// What an RGSS game's `.ini` and data say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RgssGame {
    /// 1 (XP), 2 (VX), 3 (VX Ace).
    pub version: u8,
    /// `Standard`, `RPGVX` or `RPGVXAce` when the game names an RTP.
    pub rtp: Option<String>,
    /// The `.ini`/`.exe` stem.
    pub exec_name: String,
    pub title: Option<String>,
}

/// `Game.ini` settings, keys lowercased as Windows reads them case-insensitively.
fn read_ini(file: &Path) -> Option<HashMap<String, String>> {
    static LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*([^=;\[\s][^=]*?)\s*=\s*(.*?)\s*$").unwrap());
    // Latin-1: every byte is the character with that code.
    let text: String = fs::read(file).ok()?.into_iter().map(char::from).collect();
    let mut values = HashMap::new();
    for line in text.split('\n') {
        if let Some(found) = LINE.captures(line.strip_suffix('\r').unwrap_or(line)) {
            values.insert(found[1].to_lowercase(), found[2].to_string());
        }
    }
    Some(values)
}

fn rgss_version(extension: &str, kinds: [&str; 3]) -> Option<u8> {
    kinds.iter().position(|kind| extension.eq_ignore_ascii_case(kind)).map(|index| index as u8 + 1)
}

fn extension(name: &str) -> &str {
    Path::new(name).extension().and_then(|extension| extension.to_str()).unwrap_or_default()
}

/// Reads an RGSS game in `root`; `None` when it is not one (WOLF RPG games stay Windows games).
pub fn rgss_game(root: &Path) -> Option<RgssGame> {
    static LIBRARY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)RGSS([0-9])").unwrap());
    let entries = names_in(root);
    let ini = entries.iter().find(|name| {
        let stem = name.len().checked_sub(4).and_then(|end| name.get(..end));
        name.to_lowercase().ends_with(".ini") && stem.is_some_and(|stem| entries.contains(&format!("{stem}.exe")))
    })?;
    let settings = read_ini(&root.join(ini))?;
    let archives = ["rgssad", "rgss2a", "rgss3a"];
    let scripts = ["rxdata", "rvdata", "rvdata2"];
    let version = entries
        .iter()
        .find_map(|name| rgss_version(extension(name), archives))
        .or_else(|| {
            names_in(&root.join("Data"))
                .iter()
                .filter(|name| name.to_lowercase().starts_with("scripts."))
                .find_map(|name| rgss_version(extension(name), scripts))
        })
        .or_else(|| {
            let library = settings.get("library").map(String::as_str).unwrap_or_default();
            LIBRARY.captures(library).and_then(|found| found[1].parse().ok())
        })
        .filter(|version| (1..=3).contains(version))?;
    let named = [settings.get("rtp"), settings.get("rtp1")].into_iter().flatten().any(|value| !value.trim().is_empty());
    Some(RgssGame {
        version,
        rtp: named.then(|| ["Standard", "RPGVX", "RPGVXAce"][version as usize - 1].to_string()),
        exec_name: ini[..ini.len() - 4].to_string(),
        title: settings.get("title").map(|title| title.trim().to_string()).filter(|title| !title.is_empty()),
    })
}

/// An RPG Maker XP–VX Ace game, run natively with mkxp-z.
pub fn inspect_rgss(folder: &Path) -> Option<Candidate> {
    let folder = fs::canonicalize(folder).ok()?;
    let game = rgss_game(&folder)?;
    let folder_name = folder.file_name().unwrap_or_default().to_string_lossy().into_owned();
    Some(Candidate {
        kind: Kind::Rgss,
        executable: Some(folder.join(format!("{}.ini", game.exec_name))),
        artwork: Some(folder.join(format!("{}.exe", game.exec_name))),
        name: game.title.unwrap_or_else(|| readable_name(&folder_name)),
        root: folder.clone(),
        folder,
        confirmed: true,
        steam: None,
        steam_app_id: None,
    })
}

/// Files the walk should not descend into or report.
pub fn is_skipped(name: &str) -> bool {
    name.starts_with('.') || name == "node_modules" || name == "__MACOSX"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, files: &[(&str, &str)]) {
        for (name, content) in files {
            let file = root.join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, content).unwrap();
        }
    }

    /// The Electron fixture: "The Quiet Valley/www" with an MV manifest named `game`.
    fn quiet_valley() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("The Quiet Valley");
        write(
            &folder.join("www"),
            &[
                ("package.json", r#"{"name":"game","main":"index.html","window":{"title":"Game"}}"#),
                ("index.html", "<!doctype html>"),
                ("js/rpg_core.js", "// MV fixture"),
            ],
        );
        (dir, folder)
    }

    #[test]
    fn finds_an_internal_www_application_skips_generic_metadata_and_prefers_a_real_title() {
        let (_dir, folder) = quiet_valley();
        let www = folder.join("www");
        assert_eq!(inspect_folder(&folder).game.unwrap().name, "The Quiet Valley");
        write(&www, &[("data/System.json", r#"{"gameTitle":"Valley at Night"}"#)]);
        assert_eq!(inspect_folder(&folder).game.unwrap().name, "Valley at Night");
        write(
            &www,
            &[
                ("data/System.json", "invalid"),
                ("package.json", r#"{"name":"game","main":"index.html","window":{"title":"The Game of Seasons"}}"#),
            ],
        );
        assert_eq!(inspect_folder(&folder).game.unwrap().name, "The Game of Seasons");
    }

    #[test]
    fn accepts_a_manifest_without_a_name_and_names_it_for_nwjs() {
        let (_dir, folder) = quiet_valley();
        let manifest = folder.join("package.json");
        let original =
            "{\n    \"name\": \"\",\n    \"main\": \"www/index.html\",\n    \"window\": { \"name\": \"\" }\n}\n";
        fs::write(&manifest, original).unwrap();
        let game = inspect_folder(&folder).game.unwrap();
        assert_eq!(game.root, fs::canonicalize(&folder).unwrap());
        name_manifest(&folder, &game.root).unwrap();
        assert_eq!(
            fs::read_to_string(&manifest).unwrap(),
            original.replacen("\"name\": \"\"", "\"name\": \"the-quiet-valley\"", 1)
        );
        fs::write(&manifest, r#"{"main":"www/index.html","window":{"title":"!!!"}}"#).unwrap();
        name_manifest(&folder, &game.root).unwrap();
        let written: Value = serde_json::from_str(&fs::read_to_string(&manifest).unwrap()).unwrap();
        assert_eq!(written, serde_json::json!({"main": "www/index.html", "window": {"title": "!!!"}, "name": "game"}));
    }

    #[test]
    fn prefers_the_outer_manifest_of_a_deployed_game_and_rejects_escaping_entries() {
        let (dir, folder) = quiet_valley();
        write(&folder, &[("package.json", r#"{"name":"another-game","main":"www/index.html"}"#)]);
        assert_eq!(inspect_folder(&folder).game.unwrap().root, fs::canonicalize(&folder).unwrap());
        fs::remove_file(folder.join("package.json")).unwrap();
        write(&folder, &[("www/package.json", r#"{"name":"game","main":"../../outside.html"}"#)]);
        write(dir.path(), &[("outside.html", "outside")]);
        let review = inspect_folder(&folder);
        assert_eq!(review.game, None);
        assert!(review.problems.join(" ").contains("outside its folder"), "{:?}", review.problems);
    }

    #[test]
    fn reads_the_rgss_version_from_the_archive_the_scripts_or_the_library_and_the_rtp() {
        let dir = tempfile::tempdir().unwrap();
        let ace = dir.path().join("ace");
        write(
            &ace,
            &[
                ("Game.exe", ""),
                ("Game.ini", "[Game]\r\nLibrary=System\\RGSS301.dll\r\nTitle=Ace\r\nRTP=RPGVXAce\r\n"),
                ("Game.rgss3a", ""),
            ],
        );
        let expected =
            RgssGame { version: 3, rtp: Some("RPGVXAce".into()), exec_name: "Game".into(), title: Some("Ace".into()) };
        assert_eq!(rgss_game(&ace), Some(expected));
        let xp = dir.path().join("xp");
        write(
            &xp,
            &[
                ("Game.exe", ""),
                ("Game.ini", "[Game]\nLibrary=RGSS104E.dll\nScripts=Data\\Scripts.rxdata\nRTP1=\n"),
                ("Data/Scripts.rxdata", ""),
            ],
        );
        assert_eq!(rgss_game(&xp), Some(RgssGame { version: 1, rtp: None, exec_name: "Game".into(), title: None }));
        // WOLF RPG games also have a Game.ini, and stay Windows games.
        let wolf = dir.path().join("Wolf Game");
        write(&wolf, &[("Game.exe", ""), ("Game.ini", "Start=0\nSoftModeFlag=0\n"), ("Data/BasicData.wolf", "")]);
        assert_eq!(rgss_game(&wolf), None);
    }
}
