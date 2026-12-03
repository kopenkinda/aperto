//! Steam's manifest formats and install state, shared by Mac Steam, bottle Steam (windows) and
//! "Install with Steam" (stores::steam). Spec: scan.md §3 "Steam manifests". Owner: scan.

use regex::Regex;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// Every `"key" "value"` pair of a VDF/ACF file: keys lowercased, nesting flattened, values in
/// order, `\\` unescaped.
pub fn steam_values(text: &str) -> HashMap<String, Vec<String>> {
    static PAIR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#""([^"]+)"\s+"((?:[^"\\]|\\.)*)""#).unwrap());
    let mut values: HashMap<String, Vec<String>> = HashMap::new();
    for pair in PAIR.captures_iter(text) {
        values.entry(pair[1].to_lowercase()).or_default().push(pair[2].replace(r"\\", r"\"));
    }
    values
}

fn first<'a>(values: &'a HashMap<String, Vec<String>>, key: &str) -> Option<&'a str> {
    values.get(key)?.first().map(String::as_str)
}

/// A manifest number as JavaScript's `Number(x) || 0` reads it.
fn number(values: &HashMap<String, Vec<String>>, key: &str) -> u64 {
    first(values, key).and_then(|value| value.trim().parse().ok()).unwrap_or(0)
}

/// An installed Steam app (`StateFlags & 4`), skipping redistributables, tools and soundtracks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SteamApp {
    pub app_id: String,
    pub name: String,
    pub installdir: String,
    /// realpath of `steamapps/common/<installdir>`.
    pub folder: PathBuf,
}

/// Installed apps of one Steam library folder.
pub fn installed_apps(library: &Path) -> Vec<SteamApp> {
    static MANIFEST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^appmanifest_[0-9]+\.acf$").unwrap());
    // Steam's own runtimes and redistributables have manifests too, but are not games.
    static TOOLS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)redistributable|steamworks|proton|steam linux runtime|directx|visual c\+\+|vc\+\+|dedicated server|soundtrack|sdk").unwrap()
    });
    let steamapps = library.join("steamapps");
    let mut apps = Vec::new();
    for manifest in super::names_in(&steamapps).into_iter().filter(|name| MANIFEST.is_match(name)) {
        let values = steam_values(&fs::read_to_string(steamapps.join(manifest)).unwrap_or_default());
        let (Some(app_id), Some(name), Some(installdir)) =
            (first(&values, "appid"), first(&values, "name"), first(&values, "installdir"))
        else {
            continue;
        };
        // Flag 4 means fully installed; others mean downloading or uninstalled.
        if number(&values, "stateflags") & 4 == 0 || TOOLS.is_match(name) {
            continue;
        }
        if let Ok(folder) = fs::canonicalize(steamapps.join("common").join(installdir)) {
            apps.push(SteamApp { app_id: app_id.into(), name: name.into(), installdir: installdir.into(), folder });
        }
    }
    apps
}

/// Mac Steam's folder (`~/Library/Application Support/Steam`) and every library it lists.
pub fn mac_steam_libraries() -> Vec<PathBuf> {
    libraries_of(&crate::store::home().join("Library/Application Support/Steam"))
}

/// A Steam client's own folder plus the libraries its `libraryfolders.vdf` lists, deduplicated.
pub(crate) fn libraries_of(steam: &Path) -> Vec<PathBuf> {
    let folders = fs::read_to_string(steam.join("steamapps/libraryfolders.vdf")).unwrap_or_default();
    let mut libraries = vec![steam.to_path_buf()];
    for path in steam_values(&folders).remove("path").unwrap_or_default() {
        let path = PathBuf::from(path);
        if !libraries.contains(&path) {
            libraries.push(path);
        }
    }
    libraries
}

/// Progress of a Steam install, from its app manifest in the first library that has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallState {
    /// Flag 4 set and flag 1024 clear.
    pub done: bool,
    pub received: u64,
    pub total: Option<u64>,
}

pub fn install_state(libraries: &[PathBuf], app_id: &str) -> Option<InstallState> {
    libraries.iter().find_map(|library| {
        let text = fs::read_to_string(library.join(format!("steamapps/appmanifest_{app_id}.acf"))).ok()?;
        let values = steam_values(&text);
        let flags = number(&values, "stateflags");
        let total = number(&values, "bytestodownload");
        // Flag 1024 is an update or download still running.
        Some(InstallState {
            done: flags & 4 != 0 && flags & 1024 == 0,
            received: number(&values, "bytesdownloaded"),
            total: (total != 0).then_some(total),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_app_manifests_and_library_folders_including_windows_paths() {
        let manifest = steam_values(
            "\"AppState\"\n{\n\t\"appid\"\t\t\"2225070\"\n\t\"name\"\t\t\"Trackmania\"\n\t\"StateFlags\"\t\t\"1030\"\n}\n",
        );
        assert_eq!(manifest["appid"], ["2225070"]);
        assert_eq!(manifest["stateflags"], ["1030"]);
        let folders = steam_values(
            r#""libraryfolders" { "0" { "path"		"C:\\Program Files (x86)\\Steam" } "1" { "path" "D:\\SteamLibrary" } }"#,
        );
        assert_eq!(folders["path"], [r"C:\Program Files (x86)\Steam", r"D:\SteamLibrary"]);
    }

    #[test]
    fn follows_an_install_through_its_manifest_in_any_library() {
        let dir = tempfile::tempdir().unwrap();
        let library = dir.path().join("Library");
        fs::create_dir_all(library.join("steamapps")).unwrap();
        let manifest = |flags: u32, received: u32| {
            let text = format!(
                "\"AppState\"\n{{\n\t\"appid\"\t\t\"10\"\n\t\"StateFlags\"\t\t\"{flags}\"\n\t\"BytesToDownload\"\t\t\"2000\"\n\t\"BytesDownloaded\"\t\t\"{received}\"\n}}\n"
            );
            fs::write(library.join("steamapps/appmanifest_10.acf"), text).unwrap();
        };
        let libraries = [dir.path().join("Empty"), library.clone()];
        assert_eq!(install_state(&libraries, "10"), None);
        manifest(1026, 500);
        assert_eq!(
            install_state(&libraries, "10"),
            Some(InstallState { done: false, received: 500, total: Some(2000) })
        );
        manifest(4, 2000);
        assert!(install_state(&libraries, "10").unwrap().done);
    }
}
