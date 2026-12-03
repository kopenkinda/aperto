//! Ren'Py: what a game needs and the release that runs it (spec: launch.md §4.1). Owner: launch.

use crate::Aperto;
use crate::error::{Result, bail};
use crate::model::compare_versions;
use crate::stores::remote_zip::{RemoteZip, extract_zip};
use crate::task::Cancel;
use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

/// The game's own (or a release's) Apple Silicon build folder under `lib/`.
static APPLE_SILICON: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"^(?:py[23]-)?mac-universal$").unwrap());

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenpyNeeds {
    /// Python 3 build (Ren'Py 8), else 2 (Ren'Py 7).
    pub python3: bool,
    /// Exact `x.y.z` from `vc_version`, when known.
    pub exact: Option<String>,
    /// The game's own Apple Silicon lib folder (`mac-universal`, `py3-mac-universal`).
    pub own: Option<String>,
}

fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .map(|entries| entries.flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    names.sort();
    names
}

/// What a Ren'Py game needs to run: an Apple Silicon build it ships itself, or else its Python
/// generation and, when it records one, its exact Ren'Py version.
pub fn renpy_needs(root: &Path) -> RenpyNeeds {
    static COMPILED_3: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\.cpython-3[0-9]+\.pyc$").unwrap());
    static VERSION: LazyLock<fancy_regex::Regex> =
        LazyLock::new(|| fancy_regex::Regex::new(r"(?<![0-9.])([0-9]+\.[0-9]+\.[0-9]+)\.[0-9]+(?![0-9.])").unwrap());
    let lib = names(&root.join("lib"));
    let cache_folder = root.join("renpy/__pycache__");
    let cache = names(&cache_folder);
    let python3 = cache.iter().any(|name| COMPILED_3.is_match(name))
        || lib.iter().any(|name| name.starts_with("py3-") || name.starts_with("python3"));
    // Ren'Py 8 builds keep `version = '8.5.2.26010301'` in compiled form; sources have it as text.
    let file = match cache.iter().find(|name| name.starts_with("vc_version.")) {
        Some(compiled) => cache_folder.join(compiled),
        None => root.join("renpy/vc_version.py"),
    };
    let text: String = std::fs::read(file).unwrap_or_default().into_iter().map(char::from).collect();
    let exact = VERSION.captures(&text).ok().flatten().and_then(|captures| Some(captures.get(1)?.as_str().to_string()));
    RenpyNeeds { python3, exact, own: lib.into_iter().find(|name| APPLE_SILICON.is_match(name)) }
}

/// What to run: the game's own build or a downloaded release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenpyLaunch {
    /// Launch label: `Ren'Py` or `Ren'Py <v>`.
    pub runtime: String,
    /// Folder the sandbox lets it run from.
    pub folder: PathBuf,
    pub executable: PathBuf,
    pub args: Vec<String>,
}

/// Picks (and downloads once, from renpy.org with range reads) the release a game needs.
pub fn renpy_launch(core: &Aperto, root: &Path, script: &Path, cancel: &Cancel) -> Result<RenpyLaunch> {
    let needs = renpy_needs(root);
    if let Some(own) = needs.own {
        let folder = root.join("lib").join(own);
        return Ok(RenpyLaunch {
            runtime: "Ren'Py".into(),
            executable: folder.join("python"),
            folder,
            args: vec![script.to_string_lossy().into_owned()],
        });
    }
    for version in candidates(&needs) {
        if let Some((folder, python)) = release(&core.data_dir, &version, cancel)? {
            return Ok(RenpyLaunch {
                runtime: format!("Ren'Py {version}"),
                executable: python,
                // The release's own engine runs the game folder, as the Ren'Py SDK runs its projects.
                args: vec![folder.join("renpy.py").to_string_lossy().into_owned(), root.to_string_lossy().into_owned()],
                folder,
            });
        }
    }
    bail!("No Ren'Py release for Apple Silicon could run this game.")
}

/// Releases to try: the game's own, then the newest of its generation. Ren'Py runs games made
/// with older releases of its generation, so the newest stands in when the game's version is
/// unknown or has no Apple Silicon build. Ren'Py 7 runs Python 2 games, Ren'Py 8 Python 3 ones.
fn candidates(needs: &RenpyNeeds) -> Vec<String> {
    let newest = if needs.python3 { "8.6.0" } else { "7.8.7" };
    let mut versions: Vec<String> = Vec::new();
    for version in needs.exact.iter().map(String::as_str).chain([newest]) {
        let generation_3 = compare_versions(version, "8.0.0") != Ordering::Less;
        if generation_3 == needs.python3 && !versions.iter().any(|known| known == version) {
            versions.push(version.to_string());
        }
    }
    versions
}

/// A Ren'Py release's engine and Apple Silicon Python, downloaded once from renpy.org: only those
/// parts of the SDK archive are fetched. `None` when the release has no Apple Silicon build.
fn release(data_dir: &Path, version: &str, cancel: &Cancel) -> Result<Option<(PathBuf, PathBuf)>> {
    static VERSION: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"^[0-9]+\.[0-9]+\.[0-9]+$").unwrap());
    static ENTRY: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^[^/]+/(renpy\.py|renpy/.+|lib/([^/]+)/.*)$").unwrap());
    static STDLIB: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"^python(?:lib)?[0-9.]+$").unwrap());
    if !VERSION.is_match(version) {
        bail!("Invalid Ren'Py version.");
    }
    let folder = data_dir.join("renpy").join(version);
    // The install records the Apple Silicon library folder; an empty record means there is none.
    let lib = crate::net::install_once(&folder, |partial| {
        let found = Mutex::new(String::new());
        let archive = RemoteZip::open(&format!("https://www.renpy.org/dl/{version}/renpy-{version}-sdk.zip"), cancel)?;
        let select = |name: &str| {
            let captures = ENTRY.captures(name)?;
            if let Some(platform) = captures.get(2).map(|platform| platform.as_str()) {
                if APPLE_SILICON.is_match(platform) {
                    *found.lock().unwrap() = platform.to_string();
                } else if !STDLIB.is_match(platform) {
                    return None;
                }
            }
            Some(captures[1].to_string())
        };
        extract_zip(archive, partial, &select, cancel)?;
        let found = found.into_inner().unwrap();
        if !found.is_empty() && !partial.join("lib").join(&found).join("python").exists() {
            bail!("Ren'Py {version} is missing its Python.");
        }
        // Nothing is kept of a release that cannot run here.
        if found.is_empty() {
            let _ = std::fs::remove_dir_all(partial);
        }
        Ok(found)
    })?;
    Ok((!lib.is_empty()).then(|| {
        let python = folder.join("lib").join(&lib).join("python");
        (folder, python)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, files: &[(&str, &[u8])]) {
        for (name, content) in files {
            let file = root.join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, content).unwrap();
        }
    }

    #[test]
    fn reads_the_python_generation_exact_version_and_own_build() {
        let dir = tempfile::tempdir().unwrap();
        let eight = dir.path().join("eight");
        write(
            &eight,
            &[
                ("renpy/__pycache__/vc_version.cpython-312.pyc", b"\xe3\x00\x0e8.5.2.26010301\xda\x07version"),
                ("lib/py3-windows-x86_64/python.exe", b""),
            ],
        );
        let needs = renpy_needs(&eight);
        assert_eq!(needs, RenpyNeeds { python3: true, exact: Some("8.5.2".into()), own: None });
        assert_eq!(candidates(&needs), ["8.5.2", "8.6.0"]);

        let seven = dir.path().join("seven");
        write(
            &seven,
            &[
                ("renpy/vc_version.py", b"vc_version = 6063\n"),
                ("lib/windows-i686/python.exe", b""),
                ("lib/py2-mac-universal/python", b""),
            ],
        );
        assert_eq!(
            renpy_needs(&seven),
            RenpyNeeds { python3: false, exact: None, own: Some("py2-mac-universal".into()) }
        );
    }
}
