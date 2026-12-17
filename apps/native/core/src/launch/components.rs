//! Downloads Aperto keeps besides NW.js runtimes, and where the library's bytes are on disk (spec: launch.md
//! §12). Owner: launch.
//!
//! Each download is fetched again the next time it is needed, so all can be removed.

use crate::Aperto;
use crate::error::{Result, bail};
use crate::model::Kind;
use std::collections::{HashMap, HashSet};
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

/// Where the library's bytes are: each game's folder, and per disk the games beside Aperto's
/// own data, everything else and the free space.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiskUsage {
    /// Game id and the bytes its folder takes, largest first. Missing folders are left out.
    pub games: Vec<(String, u64)>,
    /// Disks holding games or Aperto's data, the one with the most game bytes first.
    pub disks: Vec<Disk>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Disk {
    /// "This Mac" for the startup disk, else the volume's name in `/Volumes`.
    pub name: String,
    pub capacity: u64,
    /// Space available to the user.
    pub free: u64,
    /// The games' folders on this disk. A folder inside another game's folder counts once.
    pub games: u64,
    /// Aperto's data folder (runtimes, downloads, artwork) when it is on this disk.
    pub aperto: u64,
}

impl DiskUsage {
    /// Bytes all the games take, each counted once.
    pub fn games_total(&self) -> u64 {
        self.disks.iter().map(|disk| disk.games).sum()
    }
}

/// Measures with `du -sk`, which is far faster than walking the folders here. Games in `skip`
/// are left out, so their bytes count as the disk's other files.
pub fn disk_usage(core: &Aperto, skip: &HashSet<String>) -> Result<DiskUsage> {
    let folders: Vec<(String, String)> = core.store.read(|library| {
        let games = library.games.iter().filter(|game| !skip.contains(&game.id));
        games.map(|game| (game.id.clone(), game.folder.clone())).collect()
    });
    measure(&folders, &core.data_dir.to_string_lossy())
}

fn measure(folders: &[(String, String)], data_dir: &str) -> Result<DiskUsage> {
    let mut paths: Vec<&str> = folders.iter().map(|(_, folder)| folder.as_str()).chain([data_dir]).collect();
    paths.sort_unstable();
    paths.dedup();
    // `du` exits with an error for an unreadable or missing folder but still lists the rest.
    let output = std::process::Command::new("/usr/bin/du")
        .arg("-sk")
        .arg("--")
        .args(&paths)
        .stderr(std::process::Stdio::null())
        .output()?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let sizes: HashMap<&str, u64> = stdout
        .lines()
        .filter_map(|line| {
            let (kib, path) = line.split_once('\t')?;
            Some((path, kib.parse::<u64>().ok()? * 1024))
        })
        .collect();
    let mut games: Vec<(String, u64)> =
        folders.iter().filter_map(|(id, folder)| Some((id.clone(), *sizes.get(folder.as_str())?))).collect();
    games.sort_by_key(|(_, bytes)| std::cmp::Reverse(*bytes));
    let mut disks: Vec<(String, Disk)> = Vec::new();
    for (&path, &bytes) in &sizes {
        // A folder inside another measured one is already in that one's bytes.
        let nested = sizes.keys().any(|outer| path.strip_prefix(outer).is_some_and(|rest| rest.starts_with('/')));
        let Some((mount, disk)) = volume(path).filter(|_| !nested) else { continue };
        let index = disks.iter().position(|(seen, _)| *seen == mount).unwrap_or_else(|| {
            disks.push((mount, disk));
            disks.len() - 1
        });
        let disk = &mut disks[index].1;
        if path == data_dir {
            disk.aperto = bytes;
        } else {
            disk.games += bytes;
        }
    }
    let mut disks: Vec<Disk> = disks.into_iter().map(|(_, disk)| disk).collect();
    disks.sort_by_key(|disk| std::cmp::Reverse(disk.games));
    Ok(DiskUsage { games, disks })
}

/// The mount point and an empty [`Disk`] for the volume holding `path`.
fn volume(path: &str) -> Option<(String, Disk)> {
    let path = std::ffi::CString::new(path).ok()?;
    // SAFETY: `statfs` fills the zeroed struct for a valid C string and returns 0 on success.
    let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statfs(path.as_ptr(), &mut stat) } != 0 {
        return None;
    }
    // SAFETY: `f_mntonname` is a NUL-terminated string filled by `statfs`.
    let mount = unsafe { std::ffi::CStr::from_ptr(stat.f_mntonname.as_ptr()) }.to_string_lossy().into_owned();
    let block = u64::from(stat.f_bsize);
    let name = mount.strip_prefix("/Volumes/").unwrap_or("This Mac").to_string();
    let disk = Disk { name, capacity: stat.f_blocks * block, free: stat.f_bavail * block, ..Disk::default() };
    Some((mount, disk))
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

    #[test]
    fn counts_nested_game_folders_once_and_keeps_aperto_data_apart() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        for (name, bytes) in [("games/outer/big", 400_000), ("games/outer/inner/small", 100_000), ("data/x", 50_000)] {
            let file = dir.path().join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, vec![1u8; bytes]).unwrap();
        }
        let folders = [
            ("inner".to_string(), format!("{root}/games/outer/inner")),
            ("outer".to_string(), format!("{root}/games/outer")),
            ("gone".to_string(), format!("{root}/games/gone")),
        ];
        let usage = measure(&folders, &format!("{root}/data")).unwrap();
        let ids: Vec<&str> = usage.games.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(ids, ["outer", "inner"]);
        assert_eq!(usage.disks.len(), 1);
        assert_eq!(usage.games_total(), usage.games[0].1);
        assert!(usage.disks[0].aperto >= 50_000 && usage.disks[0].aperto < 400_000);
    }
}
