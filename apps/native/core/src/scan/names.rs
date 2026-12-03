//! Game names from folder, file and manifest names. Spec: scan.md §2. Owner: scan.
//! (`versions_in` lives in `model`, since update checks use it too.)

use crate::model::versions_in;
use fancy_regex::Regex as FancyRegex;
use regex::Regex;
use std::path::{Component, Path};
use std::sync::LazyLock;

static EXTENSION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\.(?:exe|app|nw)$").unwrap());
static PLACEHOLDER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:game(?:[ _-]?[0-9]+)?|rmmv|rmmz|nwjs|nw|node-webkit|www|app|package|index|project[0-9]*|untitled|contents|resources|downloads|desktop|documents|games|bin|binaries|win32|win64|x64|x86)$",
    )
    .unwrap()
});
static REVERSE_DNS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^[a-z]+(?:\.[a-z0-9_-]+){2,}$").unwrap());

// Release labels in download folder names, as in `HeMaidHerFall-0.9.7-mac-Compressed`.
static RELEASE_TAGS: LazyLock<FancyRegex> = LazyLock::new(|| {
    FancyRegex::new(r"(?i)(?:^|[\s\-(])(?:mac|macos|osx|pc|win|win64|compressed|full|final|repack)(?=$|[\s\-)])")
        .unwrap()
});
static VERSION_WORDS: LazyLock<FancyRegex> = LazyLock::new(|| {
    FancyRegex::new(
        r"(?i)(?:^|[\s\-(])(?:v|ver|version|build|rev)?[ .]?(?:[0-9]+(?:\.[0-9]+)+[a-z]?|[0-9]{4}-[0-9]{2}-[0-9]{2})(?=$|[\s\-)])|(?:^|[\s\-(])(?:v|ver|version|build|rev)[ .]?[0-9]+[a-z]?(?=$|[\s\-)])",
    )
    .unwrap()
});
static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());

/// A usable name, or `None` for empty, > 160 chars, placeholders (`game`, `www`, `nwjs`, …), and
/// reverse-DNS ids. Strips a trailing `.exe`/`.app`/`.nw`.
pub fn meaningful_name(value: &str) -> Option<String> {
    let name = EXTENSION.replace(value.trim(), "");
    let unusable = name.is_empty()
        || name.encode_utf16().count() > 160
        || PLACEHOLDER.is_match(&name)
        || REVERSE_DNS.is_match(&name);
    (!unusable).then(|| name.into_owned())
}

/// A folder name as a plain title: `Rinas_Train-1.18c` gives `Rinas Train`.
pub fn readable_name(folder_name: &str) -> String {
    // Versions go first, while their dots still mark them as versions.
    let mut name = VERSION_WORDS.replace_all(&folder_name.replace('_', " "), " ").into_owned();
    if !name.trim().contains(' ') {
        name = name.replace('.', " ");
    }
    let name = RELEASE_TAGS.replace_all(&name, " ");
    let name = SPACES.replace_all(&name, " ");
    name.trim_matches(|c: char| c.is_whitespace() || c == '-' || c == '–').to_string()
}

/// Adds the folder's version to a name that lacks it (`Moon Road v1.0.2`). Both paths resolved.
pub fn versioned_name(name: &str, folder: &Path, scan_root: &Path) -> String {
    // The folder's path below the scan root; parts above it carry no version of this game.
    let shared = folder.components().zip(scan_root.components()).take_while(|(a, b)| a == b).count();
    let segments: Vec<String> = folder
        .components()
        .skip(shared)
        .filter_map(|part| match part {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    let lower = name.to_lowercase();
    let missing: Vec<String> = versions_in(&segments).into_iter().filter(|version| !lower.contains(version)).collect();
    match missing.iter().find(|version| version.contains('.')).or(missing.last()) {
        Some(version) => format!("{name} v{version}"),
        None => name.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_names_become_plain_titles() {
        let cases = [
            ("Rinas_Train-1.18c", "Rinas Train"),
            ("HeMaidHerFall-0.9.7-mac-Compressed", "HeMaidHerFall"),
            ("Moon_Road_v1.0.2", "Moon Road"),
            ("Moonlit_Garden-1.2-pc", "Moonlit Garden"),
            ("Five Nights ver1.03", "Five Nights"),
            ("Game v2", "Game"),
            ("My.Game", "My Game"),
            // Electron parity: the dot before `Build` is not a boundary (scan.md §2 SUSPECT).
            ("Peeping.Dorm.Manager.Build.14407700", "Peeping Dorm Manager Build 14407700"),
        ];
        for (folder, title) in cases {
            assert_eq!(readable_name(folder), title, "{folder}");
        }
    }

    #[test]
    fn adds_the_folder_version_only_when_the_name_lacks_it() {
        let root = Path::new("/games");
        assert_eq!(
            versioned_name("Moon Road", Path::new("/games/Moon_Road_v1.0.2/Moon Road"), root),
            "Moon Road v1.0.2"
        );
        assert_eq!(versioned_name("Moon Road 1.0.2", Path::new("/games/Moon_Road_v1.0.2"), root), "Moon Road 1.0.2");
        // A version above the scan root belongs to something else.
        assert_eq!(
            versioned_name("Moon Road", Path::new("/games/v2.0/Moon Road"), Path::new("/games/v2.0")),
            "Moon Road"
        );
    }
}
