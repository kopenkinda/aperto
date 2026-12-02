//! Finding a Windows game in a folder (spec: windows.md §3). Owner: windows.

use super::{exe_stem, letters};
use crate::model::Kind;
use crate::scan::Candidate;
use crate::scan::names::{meaningful_name, readable_name};
use regex::Regex;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// Executables that ship next to a game but are not the game.
static HELPERS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:^|[ _.-])(?:unins[0-9]*|uninstall(?:er)?|setup|install(?:er)?|redist|vc_?redist[A-Za-z0-9_]*|dxsetup|dxwebsetup|crashhandler[A-Za-z0-9_]*|unitycrashhandler[A-Za-z0-9_]*|crashpad[A-Za-z0-9_]*|crashreport[A-Za-z0-9_]*|notification_helper|steamerrorreporter[A-Za-z0-9_]*|ue4prereqsetup[A-Za-z0-9_]*|uecrashreport[A-Za-z0-9_]*|python[A-Za-z0-9_]*|pythonw|zsync[A-Za-z0-9_]*|dotnet[A-Za-z0-9_]*|oalinst|7z[A-Za-z0-9_]*|unrar|winrar)(?:$|[ _.-])",
    )
    .unwrap()
});
/// Installer archives beside a setup program (`Game Installer-1.bin`). Only numbered parts count,
/// since Electron and other Chromium games ship `snapshot_blob.bin` beside their executable.
static INSTALLER_PARTS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(?:-[0-9]+\.bin|\.cab|\.msi)$").unwrap());
static IN_APP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\.app(?:/|$)").unwrap());

/// A Windows game: its main `.exe` (Unity first, then the folder-named, then the largest), not
/// installers or helpers, never inside an `.app`.
pub fn inspect_windows(folder: &Path) -> Option<Candidate> {
    let folder = std::fs::canonicalize(folder).ok()?;
    let (executable, unity_data) = main_executable(&folder)?;
    let title = unity_data.and_then(|data| {
        let info = std::fs::read_to_string(data.join("app.info")).unwrap_or_default();
        meaningful_name(info.lines().nth(1)?)
    });
    // A readable folder name ("Lunar Mirror - The Pavilion of Desire") beats a squashed executable
    // or Unity product name ("Lunar MirrorThe Pavilion of Desire"). Versions are stripped here and
    // added back by discovery.
    let home = crate::store::home();
    let mut name = None;
    for location in [Some(folder.as_path()), folder.parent()].into_iter().flatten() {
        let Some(base) = location.file_name().filter(|_| location != home) else { break };
        if let Some(readable) =
            meaningful_name(&readable_name(&base.to_string_lossy())).filter(|name| name.contains(' '))
        {
            name = Some(readable);
            break;
        }
    }
    let exe_name = executable.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let name = name
        .or(title)
        .or_else(|| meaningful_name(&exe_name))
        .unwrap_or_else(|| folder.file_name().unwrap_or_default().to_string_lossy().into_owned());
    Some(Candidate {
        kind: Kind::Windows,
        root: folder.clone(),
        folder,
        executable: Some(executable.clone()),
        name,
        confirmed: true,
        // The icon is extracted from the executable on import.
        artwork: Some(executable),
        steam: None,
        steam_app_id: None,
    })
}

/// The game's executable in a resolved folder, with its Unity `_Data` folder when it is a Unity
/// build.
fn main_executable(folder: &Path) -> Option<(PathBuf, Option<PathBuf>)> {
    // An .exe inside a Mac app bundle belongs to that app's own Wine wrapper.
    if IN_APP.is_match(&folder.to_string_lossy()) {
        return None;
    }
    let entries: Vec<String> = std::fs::read_dir(folder)
        .map(|entries| entries.flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    let names: Vec<String> = entries.iter().map(|name| name.to_lowercase()).collect();
    let executables: Vec<(&String, &str)> = entries
        .iter()
        .filter_map(|name| Some((name, exe_stem(name)?)))
        .filter(|(_, stem)| !HELPERS.is_match(stem))
        .collect();
    if executables.is_empty() {
        return None;
    }
    if entries.iter().any(|name| INSTALLER_PARTS.is_match(name))
        && executables.len() < 2
        && !names.iter().any(|name| name == "unityplayer.dll")
    {
        // A lone executable beside installer parts is a setup program, even under another name.
        return None;
    }
    let unity = executables.iter().find_map(|(name, stem)| {
        let data = format!("{stem}_Data");
        let lower = data.to_lowercase();
        let found = names.contains(&lower) || names.contains(&lower.replace(' ', "_"));
        found.then(|| (folder.join(name), Some(folder.join(data))))
    });
    let chosen = unity.unwrap_or_else(|| {
        // Prefer a name that matches the folder, then the largest executable: launchers and tools
        // are usually small, while the game binary carries the engine.
        let base = letters(&folder.file_name().unwrap_or_default().to_string_lossy());
        let mut sized: Vec<(bool, u64, &String)> = executables
            .iter()
            .map(|(name, stem)| {
                let size = std::fs::metadata(folder.join(name)).map(|info| info.len()).unwrap_or(0);
                (base.contains(&letters(stem)), size, *name)
            })
            .collect();
        sized.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
        (folder.join(sized[0].2), None)
    });
    std::fs::metadata(&chosen.0).is_ok_and(|info| info.is_file()).then_some(chosen)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(folder: &Path, files: &[(&str, usize)]) -> PathBuf {
        for (name, size) in files {
            let file = folder.join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "x".repeat(*size)).unwrap();
        }
        std::fs::canonicalize(folder).unwrap()
    }

    fn chosen(folder: &Path) -> Option<String> {
        main_executable(folder).map(|(exe, _)| exe.file_name().unwrap().to_string_lossy().into_owned())
    }

    // Port of library.test "finds Unity and plain Windows games but not installers"; the names
    // part needs scan's name helpers and is covered by scan's discovery tests.
    #[test]
    fn finds_unity_and_plain_windows_games_but_not_installers() {
        let shelf = tempfile::tempdir().unwrap();
        let witch = write(
            &shelf.path().join("Witch_v1.2/Part-Time Witch"),
            &[
                ("PartTimeWitch.exe", 100),
                ("UnityCrashHandler64.exe", 500),
                ("UnityPlayer.dll", 0),
                ("PartTimeWitch_Data/app.info", 5),
            ],
        );
        let (exe, data) = main_executable(&witch).unwrap();
        assert_eq!(exe, witch.join("PartTimeWitch.exe"));
        assert_eq!(data, Some(witch.join("PartTimeWitch_Data")));

        let ember = write(
            &shelf.path().join("Ember Road"),
            &[("EmberRoad.exe", 400), ("Launcher.exe", 10), ("unins000.exe", 900), ("game.pck", 0)],
        );
        assert_eq!(chosen(&ember).as_deref(), Some("EmberRoad.exe"));

        let kenzen =
            write(&shelf.path().join("Kenzen"), &[("Kenzen 3 Installer.exe", 1), ("Kenzen 3 Installer-1.bin", 0)]);
        assert_eq!(chosen(&kenzen), None);
        // Under another name, a lone exe beside numbered installer parts is still a setup program.
        let disguised = write(&shelf.path().join("Disguised"), &[("Disguised.exe", 1), ("data-1.bin", 0)]);
        assert_eq!(chosen(&disguised), None);

        let lantern = write(
            &shelf.path().join("Lantern Bay"),
            &[("Lantern Bay.exe", 1), ("snapshot_blob.bin", 0), ("v8_context_snapshot.bin", 0)],
        );
        assert_eq!(chosen(&lantern).as_deref(), Some("Lantern Bay.exe"));

        let bundle = write(&shelf.path().join("Wrapped.app/Contents/Resources"), &[("Game.exe", 1)]);
        assert_eq!(chosen(&bundle), None);
    }
}
