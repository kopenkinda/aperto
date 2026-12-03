//! Downloads Aperto keeps besides NW.js runtimes, and the library's disk use (spec: launch.md
//! §12). Owner: launch.
//!
//! Each download is fetched again the next time it is needed, so all can be removed.

use crate::Aperto;
use crate::error::{Result, bail};
use crate::model::Kind;
use std::path::Path;

/// What a component is needed by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComponentKind {
    Game(Kind),
    Epic,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Component {
    /// Path relative to the data folder, such as `renpy/8.5.2`.
    pub id: String,
    pub name: String,
    pub kind: ComponentKind,
    pub size: u64,
}

/// Subfolder names, leaving out installs in progress.
fn subfolders(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| !name.contains(".partial"))
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

/// Total size of a folder's files, without following symlinks.
fn size(path: &Path) -> u64 {
    let Ok(info) = std::fs::symlink_metadata(path) else { return 0 };
    if !info.is_dir() {
        return info.len();
    }
    std::fs::read_dir(path).map(|entries| entries.flatten().map(|entry| size(&entry.path())).sum()).unwrap_or(0)
}

/// The downloads, without their sizes.
fn find(data_dir: &Path) -> Vec<(String, String, ComponentKind)> {
    let mut found = Vec::new();
    let game = ComponentKind::Game;
    for version in subfolders(&data_dir.join("renpy")) {
        // An empty marker records a release without an Apple Silicon build; nothing else is kept.
        let marker =
            std::fs::read_to_string(data_dir.join("renpy").join(&version).join(".installed")).unwrap_or_default();
        if !marker.is_empty() {
            found.push((format!("renpy/{version}"), format!("Ren'Py {version}"), game(Kind::Renpy)));
        }
    }
    let mkxp = data_dir.join("mkxp-z");
    for folder in subfolders(&mkxp) {
        match folder.as_str() {
            "app" => found.push(("mkxp-z/app".into(), "mkxp-z".into(), game(Kind::Rgss))),
            "kawariki" => {
                for commit in subfolders(&mkxp.join("kawariki")) {
                    found.push((format!("mkxp-z/kawariki/{commit}"), "Kawariki scripts".into(), game(Kind::Rgss)));
                }
            }
            "rtp" => {
                for name in subfolders(&mkxp.join("rtp")) {
                    let label = match name.as_str() {
                        "Standard" => "RPG Maker XP RTP".into(),
                        "RPGVX" => "RPG Maker VX RTP".into(),
                        "RPGVXAce" => "RPG Maker VX Ace RTP".into(),
                        other => format!("{other} RTP"),
                    };
                    found.push((format!("mkxp-z/rtp/{name}"), label, game(Kind::Rgss)));
                }
            }
            // `data` holds each game's mkxp-z settings, not a download.
            _ => {}
        }
    }
    for commit in subfolders(&data_dir.join("cheat-menu")) {
        found.push((format!("cheat-menu/{commit}"), "Cheat menu".into(), game(Kind::Nwjs)));
    }
    for version in subfolders(&data_dir.join("legendary-client")) {
        found.push((format!("legendary-client/{version}"), format!("Legendary {version}"), ComponentKind::Epic));
    }
    found
}

pub fn components(core: &Aperto) -> Result<Vec<Component>> {
    Ok(list(&core.data_dir))
}

fn list(data_dir: &Path) -> Vec<Component> {
    find(data_dir)
        .into_iter()
        .map(|(id, name, kind)| Component { size: size(&data_dir.join(&id)), id, name, kind })
        .collect()
}

/// Removes a listed component; returns the new list.
pub fn remove_component(core: &Aperto, id: &str) -> Result<Vec<Component>> {
    let kind = find(&core.data_dir).into_iter().find(|(found, _, _)| found == id).map(|(_, _, kind)| kind);
    let running = core.sessions.running();
    let in_use = core.store.read(|library| {
        library.games.iter().any(|game| running.contains(&game.id) && kind == Some(ComponentKind::Game(game.kind())))
    });
    if in_use {
        bail!("Close the games that use this download before removing it.");
    }
    remove(&core.data_dir, id)?;
    Ok(list(&core.data_dir))
}

/// Removes one listed component. Only ids the list holds are accepted.
fn remove(data_dir: &Path, id: &str) -> Result<()> {
    if !find(data_dir).iter().any(|(found, _, _)| found == id) {
        bail!("That download is no longer there.");
    }
    std::fs::remove_dir_all(data_dir.join(id))?;
    Ok(())
}

/// Bytes the games' folders take (`du -sk`), which is far faster than walking them here.
/// Folders inside another listed folder are counted once, and missing ones are skipped.
pub fn library_size(core: &Aperto) -> Result<u64> {
    let folders: Vec<String> =
        core.store.read(|library| library.games.iter().map(|game| game.folder.clone()).collect());
    let mut distinct: Vec<&String> = Vec::new();
    for folder in &folders {
        let nested = folders.iter().any(|other| other != folder && folder.starts_with(&format!("{other}/")));
        if !nested && !distinct.contains(&folder) {
            distinct.push(folder);
        }
    }
    if distinct.is_empty() {
        return Ok(0);
    }
    // `du` exits with an error for an unreadable or missing folder but still lists the rest.
    let output = std::process::Command::new("/usr/bin/du")
        .arg("-sk")
        .arg("--")
        .args(&distinct)
        .stderr(std::process::Stdio::null())
        .output()?;
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| line.split_whitespace().next().and_then(|kib| kib.parse::<u64>().ok()).unwrap_or(0) * 1024)
        .sum())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_downloads_with_sizes_and_removes_only_listed_ones() {
        let dir = tempfile::tempdir().unwrap();
        for (name, content) in [
            ("renpy/8.6.0/.installed", "py3-mac-universal".to_string()),
            ("renpy/8.6.0/renpy.py", "x".repeat(1000)),
            // A release without an Apple Silicon build keeps only an empty marker.
            ("renpy/7.3.5/.installed", String::new()),
            ("mkxp-z/app/.installed", String::new()),
            ("mkxp-z/rtp/RPGVXAce/.installed", String::new()),
            ("mkxp-z/data/0d6a3c0e-0000-4000-8000-000000000000/keys.json", "{}".into()),
            ("runtimes/0.117.0/nwjs", String::new()),
            ("legendary-client/0.21.1/legendary", String::new()),
            // Legendary's sign-in, not a download.
            ("legendary/user.json", "{}".into()),
        ] {
            let file = dir.path().join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, content).unwrap();
        }
        let listed = list(dir.path());
        let names: Vec<(&str, &str)> = listed.iter().map(|item| (item.id.as_str(), item.name.as_str())).collect();
        assert_eq!(
            names,
            [
                ("renpy/8.6.0", "Ren'Py 8.6.0"),
                ("mkxp-z/app", "mkxp-z"),
                ("mkxp-z/rtp/RPGVXAce", "RPG Maker VX Ace RTP"),
                ("legendary-client/0.21.1", "Legendary 0.21.1"),
            ]
        );
        assert!(listed[0].size >= 1000);
        remove(dir.path(), "renpy/8.6.0").unwrap();
        assert!(!list(dir.path()).iter().any(|item| item.id == "renpy/8.6.0"));
        assert_eq!(
            remove(dir.path(), "runtimes/0.117.0").unwrap_err().to_string(),
            "That download is no longer there."
        );
        assert!(dir.path().join("runtimes/0.117.0").exists());
    }
}
