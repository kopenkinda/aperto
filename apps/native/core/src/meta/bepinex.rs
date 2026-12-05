//! BepInEx, the mod loader for Unity games: adding the build that fits a Windows game, its on/off
//! switch, and its mods. Each folder or `.dll` in `BepInEx/plugins` is one mod. Turning one off
//! renames its `.dll` files to `.dll.disabled`, which BepInEx skips; `.dll.old` (what r2modman
//! writes) also counts as off. Owner: meta.
//!
//! BepInEx starts through the `winhttp.dll` beside the game's exe, which Wine only loads when told
//! to prefer it over its own; launches do that while [`loads`] is true (`windows::crossover`,
//! `windows::sikarugir`).

use crate::Aperto;
use crate::error::{Context, Result, anyhow, bail, ensure};
use crate::model::{Engine, Game, Kind};
use crate::store::atomic_write;
use crate::stores::remote_zip::extract_zip;
use crate::task::Cancel;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mod {
    /// The folder's or file's name in `plugins`, which identifies it.
    pub entry: String,
    /// Shown name: a file's without `.dll` and the off suffix.
    pub name: String,
    pub folder: bool,
    /// Its `.dll` files, on or off.
    pub files: usize,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mods {
    pub plugins: PathBuf,
    pub mods: Vec<Mod>,
    /// Whether BepInEx starts with the game; `None` without a `doorstop_config.ini` to switch.
    pub loader: Option<bool>,
}

/// A game's BepInEx, or for a Unity game without it, what Install would add.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Installed(Mods),
    /// The build Install adds, or why Aperto cannot add one.
    Missing(std::result::Result<Build, String>),
}

/// A BepInEx build Aperto adds to Windows games, pinned by hash. BepInEx 5 runs Mono games;
/// IL2CPP games need BepInEx 6, which only has preview builds (BepInEx's own guide points to
/// them, and they read the metadata of Unity 6 games).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Build {
    /// Shown, as in "BepInEx 5.4.23.6".
    pub name: &'static str,
    pub il2cpp: bool,
    pub x64: bool,
    url: &'static str,
    sha256: &'static str,
}

const BUILDS: [Build; 4] = [
    Build {
        name: "BepInEx 5.4.23.6",
        il2cpp: false,
        x64: true,
        url: "https://github.com/BepInEx/BepInEx/releases/download/v5.4.23.6/BepInEx_win_x64_5.4.23.6.zip",
        sha256: "6c57a714a892efb4e9e1fef63d608a3391f30ec984031c465404e4ee381a0755",
    },
    Build {
        name: "BepInEx 5.4.23.6",
        il2cpp: false,
        x64: false,
        url: "https://github.com/BepInEx/BepInEx/releases/download/v5.4.23.6/BepInEx_win_x86_5.4.23.6.zip",
        sha256: "a4024dafaca5d3784097e34b3c2921415030c0b461e52f30053ed8914be9622d",
    },
    Build {
        name: "BepInEx 6 preview (build 793)",
        il2cpp: true,
        x64: true,
        url: "https://builds.bepinex.dev/projects/bepinex_be/793/BepInEx-Unity.IL2CPP-win-x64-6.0.0-be.793%2Bdbc82f0.zip",
        sha256: "5b63d7d0e92a2448ccd13b738ff95ff1cc1026c6d718555d4df8e6c824953ac4",
    },
    Build {
        name: "BepInEx 6 preview (build 793)",
        il2cpp: true,
        x64: false,
        url: "https://builds.bepinex.dev/projects/bepinex_be/793/BepInEx-Unity.IL2CPP-win-x86-6.0.0-be.793%2Bdbc82f0.zip",
        sha256: "6eb35cec828f16836674231b2ab4ab1db6c9953b7a11b34b8c8badba14218ed2",
    },
];

const OFF: [&str; 2] = [".dll.disabled", ".dll.old"];
const DOORSTOP: &str = "doorstop_config.ini";

/// The game's BepInEx and mods; `None` for a game that has no BepInEx and is not a Unity game.
pub fn mods(core: &Aperto, id: &str) -> Result<Option<State>> {
    let game = core.game(id)?;
    if let Some(base) = home(&game) {
        return Ok(Some(State::Installed(read(&base))));
    }
    // Only Windows games can get it from Aperto, so other Unity games get no Mods tab.
    let unity = game.kind() == Kind::Windows && crate::windows::engine(&game) == Some(Engine::Unity);
    Ok(unity.then(|| State::Missing(build_for(&game))))
}

/// Downloads the build that fits the game and adds it beside its exe; the game must be closed.
pub fn install(core: &Aperto, id: &str) -> Result<Mods> {
    let _lock = core.lock(id)?;
    core.idle(id)?;
    let game = core.game(id)?;
    ensure!(home(&game).is_none(), "This game already has BepInEx.");
    ensure!(crate::windows::engine(&game) == Some(Engine::Unity), "BepInEx works with Unity games only.");
    let build = build_for(&game).map_err(|reason| anyhow!(reason))?;
    let zip = crate::net::fetch_pinned(build.url, build.sha256, "BepInEx files", Duration::from_secs(600))?;
    let root = Path::new(&game.root);
    place(&zip, root)?;
    // Games that clear the scene on load destroy BepInEx 5's manager object, and with it every
    // mod's Update; hiding it keeps mods running. BepInEx fills in the rest of the file.
    if !build.il2cpp {
        fs::create_dir_all(root.join("BepInEx/config"))?;
        fs::write(root.join("BepInEx/config/BepInEx.cfg"), "[Chainloader]\n\nHideManagerGameObject = true\n")?;
    }
    Ok(read(root))
}

/// Turns BepInEx on or off for the game's next launches (`enabled` in `doorstop_config.ini`).
pub fn set_loader(core: &Aperto, id: &str, on: bool) -> Result<Mods> {
    let _lock = core.lock(id)?;
    core.idle(id)?;
    let game = core.game(id)?;
    let Some(base) = home(&game) else { bail!("This game no longer has BepInEx.") };
    let config = base.join(DOORSTOP);
    let text = fs::read_to_string(&config).context("BepInEx's doorstop_config.ini is missing.")?;
    let text = switched(&text, on).context("BepInEx's doorstop_config.ini has no enabled setting.")?;
    atomic_write(&config, text.as_bytes(), 0o644, None)?;
    Ok(read(&base))
}

/// Turns a mod on or off; the game must be closed.
pub fn set_mod(core: &Aperto, id: &str, entry: &str, enabled: bool) -> Result<Mods> {
    let _lock = core.lock(id)?;
    core.idle(id)?;
    let game = core.game(id)?;
    let Some(base) = home(&game) else { bail!("This game no longer has BepInEx.") };
    if entry.contains('/') || entry.starts_with('.') {
        bail!("Invalid mod.");
    }
    toggle(&base.join("BepInEx/plugins").join(entry), enabled)?;
    Ok(read(&base))
}

/// Whether a Windows game starts BepInEx (or another loader using the same file): a `winhttp.dll`
/// beside its exe that `doorstop_config.ini` does not turn off.
pub fn loads(game: &Game) -> bool {
    let root = Path::new(&game.root);
    root.join("winhttp.dll").is_file() && loader(root) != Some(false)
}

/// The build for a Windows game: IL2CPP when it ships `GameAssembly.dll`, else Mono; 32 or 64-bit
/// like its exe, which BepInEx's `winhttp.dll` loads into.
fn build_for(game: &Game) -> std::result::Result<Build, String> {
    if game.kind() != Kind::Windows {
        return Err("Aperto adds BepInEx to Windows games only.".into());
    }
    let machine = game.executable.as_deref().and_then(|exe| crate::windows::exe_icon::pe_machine(Path::new(exe)));
    let x64 = match machine {
        Some(0x8664) => true,
        Some(0x14C) => false,
        _ => return Err("Aperto could not tell whether this game is 32-bit or 64-bit.".into()),
    };
    let il2cpp = Path::new(&game.root).join("GameAssembly.dll").is_file();
    Ok(*BUILDS.iter().find(|build| build.il2cpp == il2cpp && build.x64 == x64).expect("every pair is pinned"))
}

/// Unpacks a BepInEx zip into the game's folder, without its changelog. Refuses when any of its
/// files is already there, so nothing the user has is replaced.
fn place(zip: &[u8], root: &Path) -> Result<()> {
    // A quit or crash mid-install leaves a hidden staging folder; the next install clears it.
    for entry in fs::read_dir(root).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let ours =
            name.to_string_lossy().strip_prefix(".aperto-bepinex-").is_some_and(|id| uuid::Uuid::parse_str(id).is_ok());
        if ours {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
    // Inside the game folder, so moving the files into place is a rename on the same volume.
    let staging = root.join(format!(".aperto-bepinex-{}", uuid::Uuid::new_v4()));
    let placed = (|| {
        let select = |name: &str| (name != "changelog.txt").then(|| name.to_string());
        extract_zip(std::io::Cursor::new(zip), &staging, &select, &Cancel::new())?;
        let mut names: Vec<_> = fs::read_dir(&staging)?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect::<std::io::Result<_>>()?;
        let taken = names.iter().find(|name| root.join(name).symlink_metadata().is_ok());
        if let Some(taken) = taken {
            bail!("The game folder already has {}, so Aperto did not add BepInEx.", taken.to_string_lossy());
        }
        // winhttp.dll last: the game starts BepInEx only once the rest is in place.
        names.sort_by_key(|name| name == "winhttp.dll");
        for name in names {
            fs::rename(staging.join(&name), root.join(&name))?;
        }
        // BepInEx 5 makes it on first launch; Show in Finder opens it before that.
        fs::create_dir_all(root.join("BepInEx/plugins"))?;
        Ok(())
    })();
    let _ = fs::remove_dir_all(&staging);
    placed
}

/// `enabled` in `doorstop_config.ini` (Doorstop 3 and 4 alike); `None` without the file.
fn loader(base: &Path) -> Option<bool> {
    let text = fs::read_to_string(base.join(DOORSTOP)).ok()?;
    Some(text.lines().find_map(enabled).unwrap_or(true))
}

/// An INI value as Windows reads it: trimmed, without surrounding quotes.
fn unquoted(value: &str) -> &str {
    value.trim().trim_matches(['"', '\''])
}

/// The value of an `enabled = …` line.
fn enabled(line: &str) -> Option<bool> {
    let (key, value) = line.split_once('=')?;
    key.trim().eq_ignore_ascii_case("enabled").then(|| unquoted(value).eq_ignore_ascii_case("true"))
}

/// The config with its first `enabled` line set to `on`; `None` without one.
fn switched(text: &str, on: bool) -> Option<String> {
    let mut found = false;
    let text = text
        .split_inclusive('\n')
        .map(|line| match enabled(line) {
            Some(_) if !found => {
                found = true;
                format!("enabled = {on}{}", &line[line.trim_end().len()..])
            }
            _ => line.to_string(),
        })
        .collect();
    found.then_some(text)
}

/// The folder holding `BepInEx` (with its `core`): the game's folder or where it runs from, or
/// beside a Mac app.
fn home(game: &Game) -> Option<PathBuf> {
    let folder = Path::new(&game.folder);
    let beside_app = (game.kind() == Kind::Mac).then(|| folder.parent()).flatten();
    [Some(folder), Some(Path::new(&game.root)), beside_app]
        .into_iter()
        .flatten()
        .find(|base| base.join("BepInEx/core").is_dir())
        .map(Path::to_path_buf)
}

fn read(base: &Path) -> Mods {
    let plugins = base.join("BepInEx/plugins");
    let mut mods: Vec<Mod> = fs::read_dir(&plugins)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_str()?.to_string();
            let path = entry.path();
            let files = dlls(&path);
            if name.starts_with('.') || files.is_empty() {
                return None;
            }
            let enabled = files
                .iter()
                .any(|file| file.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("dll")));
            let lower = name.to_lowercase();
            let suffix =
                OFF.iter().chain([&".dll"]).find(|suffix| lower.ends_with(**suffix)).map_or(0, |suffix| suffix.len());
            let shown = &name[..name.len() - suffix];
            Some(Mod { name: shown.to_string(), folder: path.is_dir(), files: files.len(), enabled, entry: name })
        })
        .collect();
    mods.sort_by(|a, b| crate::model::compare_text(&a.name, &b.name));
    Mods { plugins, mods, loader: loader(base) }
}

/// Renames a mod's `.dll` files to on (`.dll`) or off (`.dll.disabled`).
fn toggle(path: &Path, enabled: bool) -> Result<()> {
    let files = dlls(path);
    if files.is_empty() {
        bail!("This mod is no longer there.");
    }
    let renames: Vec<(PathBuf, PathBuf)> = files
        .into_iter()
        .filter_map(|file| {
            let name = file.to_string_lossy();
            let off = OFF.iter().find(|off| name.to_lowercase().ends_with(*off));
            let renamed = match (enabled, off) {
                (true, Some(off)) => format!("{}.dll", &name[..name.len() - off.len()]),
                (false, None) => format!("{name}.disabled"),
                _ => return None,
            };
            Some((file.clone(), PathBuf::from(renamed)))
        })
        .collect();
    // An updated copy dropped in beside the switched-off one must not be overwritten.
    // Two switched-off copies of one file (`.dll.old` and `.dll.disabled`) would land on one name.
    // Lowercase, as Mac volumes compare names.
    let mut targets = std::collections::HashSet::new();
    let taken = renames.iter().find(|(_, renamed)| {
        renamed.symlink_metadata().is_ok() || !targets.insert(renamed.to_string_lossy().to_lowercase())
    });
    if let Some((_, taken)) = taken {
        bail!("{} is already there, so Aperto left this mod as it is.", taken.display());
    }
    for (file, renamed) in renames {
        fs::rename(&file, &renamed).with_context(|| format!("Aperto could not rename {}.", file.display()))?;
    }
    Ok(())
}

/// The `.dll` files of a mod, on or off: the file itself, or every one inside its folder.
fn dlls(path: &Path) -> Vec<PathBuf> {
    let is_dll = |path: &Path| {
        let name = path.to_string_lossy().to_lowercase();
        name.ends_with(".dll") || OFF.iter().any(|off| name.ends_with(off))
    };
    if path.is_file() {
        return if is_dll(path) { vec![path.to_path_buf()] } else { Vec::new() };
    }
    let mut found = Vec::new();
    for entry in fs::read_dir(path).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(dlls(&path));
        } else if is_dll(&path) {
            found.push(path);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_folder_and_file_mods_and_turns_one_off_and_on() {
        let dir = tempfile::tempdir().unwrap();
        let plugins = dir.path().join("BepInEx/plugins");
        fs::create_dir_all(plugins.join("Translator/Sub")).unwrap();
        fs::write(plugins.join("Translator/Sub/Core.dll"), "").unwrap();
        fs::write(plugins.join("Cheats.dll"), "").unwrap();
        fs::write(plugins.join("Old.dll.old"), "").unwrap();
        fs::write(plugins.join("README.md"), "").unwrap();
        let mods = read(dir.path()).mods;
        let names: Vec<(&str, bool)> = mods.iter().map(|found| (found.name.as_str(), found.enabled)).collect();
        assert_eq!(names, [("Cheats", true), ("Old", false), ("Translator", true)]);

        toggle(&plugins.join("Translator"), false).unwrap();
        assert!(plugins.join("Translator/Sub/Core.dll.disabled").is_file());
        toggle(&plugins.join("Old.dll.old"), true).unwrap();
        let mods = read(dir.path()).mods;
        let names: Vec<(&str, bool)> = mods.iter().map(|found| (found.name.as_str(), found.enabled)).collect();
        assert_eq!(names, [("Cheats", true), ("Old", true), ("Translator", false)]);
        assert!(plugins.join("Old.dll").is_file());

        // An updated copy beside the switched-off one is not overwritten.
        fs::write(plugins.join("Translator/Sub/Core.dll"), "new").unwrap();
        assert!(toggle(&plugins.join("Translator"), true).is_err());
        assert_eq!(fs::read_to_string(plugins.join("Translator/Sub/Core.dll")).unwrap(), "new");
        // Nor does one switched-off copy replace another.
        fs::create_dir(plugins.join("Twice")).unwrap();
        fs::write(plugins.join("Twice/Twice.dll.old"), "").unwrap();
        fs::write(plugins.join("Twice/twice.DLL.disabled"), "").unwrap();
        assert!(toggle(&plugins.join("Twice"), true).is_err());
    }

    fn windows_game(root: &Path) -> Game {
        let executable = root.join("Game.exe").to_string_lossy().into_owned();
        Game {
            kind: Some(Kind::Windows),
            root: root.to_string_lossy().into_owned(),
            folder: root.to_string_lossy().into_owned(),
            executable: Some(executable),
            ..Default::default()
        }
    }

    #[test]
    fn picks_bepinex_6_for_il2cpp_games_and_the_exes_bitness() {
        let dir = tempfile::tempdir().unwrap();
        let game = windows_game(dir.path());
        let exe = |machine: u16| {
            let mut bytes = vec![0; 64];
            bytes[..2].copy_from_slice(b"MZ");
            bytes[0x3C] = 64;
            bytes.extend(b"PE\0\0");
            bytes.extend(machine.to_le_bytes());
            fs::write(dir.path().join("Game.exe"), bytes).unwrap();
        };
        let picked = || build_for(&game).map(|build| (build.il2cpp, build.x64));
        exe(0x14C);
        assert_eq!(picked(), Ok((false, false)));
        exe(0x8664);
        fs::write(dir.path().join("GameAssembly.dll"), "").unwrap();
        assert_eq!(picked(), Ok((true, true)));
        exe(0xAA64);
        assert!(picked().is_err());
    }

    #[test]
    fn installs_without_replacing_files_and_switches_the_loader() {
        use std::io::Write as _;
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let config = "[General]\r\nenabled = true\r\ntarget_assembly = BepInEx\\core\\BepInEx.Preloader.dll\r\n";
        for (name, data) in [
            ("changelog.txt", ""),
            ("doorstop_config.ini", config),
            ("winhttp.dll", "MZ"),
            ("BepInEx/core/BepInEx.dll", "MZ"),
        ] {
            zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(data.as_bytes()).unwrap();
        }
        let zip = zip.finish().unwrap().into_inner();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let game = windows_game(root);

        place(&zip, root).unwrap();
        assert!(!root.join("changelog.txt").exists());
        assert!(root.join("BepInEx/plugins").is_dir());
        assert_eq!(home(&game).as_deref(), Some(root));
        assert!(loads(&game));

        let off = switched(&fs::read_to_string(root.join(DOORSTOP)).unwrap(), false).unwrap();
        assert_eq!(off, config.replace("enabled = true", "enabled = false"));
        fs::write(root.join(DOORSTOP), off).unwrap();
        assert_eq!(read(root).loader, Some(false));
        assert!(!loads(&game));

        // A second install finds the files and leaves them, and its staging folder, alone.
        fs::write(root.join(DOORSTOP), "edited").unwrap();
        assert!(place(&zip, root).is_err());
        assert_eq!(fs::read_to_string(root.join(DOORSTOP)).unwrap(), "edited");
        let names: Vec<_> = fs::read_dir(root).unwrap().flatten().map(|entry| entry.file_name()).collect();
        assert_eq!(names.len(), 3, "{names:?}");

        // Without the BepInEx folder, the loader's files beside the exe still block it.
        fs::remove_dir_all(root.join("BepInEx")).unwrap();
        assert!(place(&zip, root).is_err());
        assert_eq!(fs::read_to_string(root.join(DOORSTOP)).unwrap(), "edited");
    }
}
