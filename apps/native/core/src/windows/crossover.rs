//! CrossOver: bottles, the exact wine arguments, the high resolution rule, running and stopping
//! games, and Steam inside bottles (spec: windows.md §1, §4, §6, §7, §9). Owner: windows.

use super::{letters, spawn_detached};
use crate::Aperto;
use crate::error::{Context, Result, bail, ensure};
use crate::launch::sessions::{self, FollowOptions, StartOptions};
use crate::model::{Game, Kind, Place, PlaceApp, SteamInstall};
use crate::scan::Candidate;
use crate::scan::steam::{installed_apps, steam_values};
use regex::Regex;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

/// CrossOver's wine; its existence is the only "CrossOver installed" test.
pub const WINE: &str = "/Applications/CrossOver.app/Contents/SharedSupport/CrossOver/bin/wine";

/// `~/Library/Application Support/CrossOver/Bottles`.
pub fn bottles_folder() -> PathBuf {
    crate::store::home().join("Library/Application Support/CrossOver/Bottles")
}

/// Bottle names (folders with `cxbottle.conf`), locale-sorted; `None` without CrossOver.
pub fn list_bottles() -> Option<Vec<String>> {
    if !Path::new(WINE).exists() {
        return None;
    }
    let mut bottles: Vec<String> = std::fs::read_dir(bottles_folder())
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| entry.path().join("cxbottle.conf").exists())
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    bottles.sort_by(|a, b| crate::model::compare_text(a, b));
    Some(bottles)
}

/// Whether wine runs a game or a tool (`reg.exe`, `taskkill.exe`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Run {
    Game,
    /// A game that starts BepInEx, so Wine prefers the `winhttp.dll` beside it to its own.
    GameWithBepInEx,
    Tool,
}

/// `--bottle B --no-update` + game: `--dll winemenubuilder.exe=d` / tool: `--no-gui --cx-app`, then `args`.
///
/// `--no-update` because updating a bottle resyncs CrossOver's Mac launchers in
/// `~/Applications/CrossOver`, which macOS blocks as Aperto modifying other apps. A game keeps
/// winemenubuilder off so it cannot add shortcuts or file associations to the bottle and the Mac.
/// Overrides go in one `--dll` as a WINEDLLOVERRIDES list.
pub fn wine_args(bottle: &str, args: &[String], run: Run) -> Vec<String> {
    let mode: &[&str] = match run {
        Run::Game => &["--dll", "winemenubuilder.exe=d"],
        Run::GameWithBepInEx => &["--dll", "winemenubuilder.exe=d;winhttp=n,b"],
        Run::Tool => &["--no-gui", "--cx-app"],
    };
    ["--bottle", bottle, "--no-update"]
        .iter()
        .chain(mode)
        .map(|arg| arg.to_string())
        .chain(args.iter().cloned())
        .collect()
}

/// CrossOver is installed and the bottle is still there.
fn check_bottle(bottle: &str) -> Result<()> {
    if !Path::new(WINE).exists() {
        bail!("CrossOver is not installed in /Applications.");
    }
    if !bottles_folder().join(bottle).join("cxbottle.conf").exists() {
        bail!("The CrossOver bottle \"{bottle}\" no longer exists. Choose another one.");
    }
    Ok(())
}

/// Checks CrossOver and the bottle, refuses a Retina conflict with another running game, clears
/// what a dead Wine server left behind, and switches the bottle's high resolution mode when needed.
pub fn prepare_bottle(core: &Aperto, game: &Game, bottle: &str) -> Result<()> {
    check_bottle(bottle)?;
    // Wine reads the mode once per bottle, not per program, so games sharing a bottle share it.
    let wanted = game.high_resolution.unwrap_or(false);
    let place = Place { app: PlaceApp::Crossover, name: bottle.to_string() };
    let conflict =
        super::sharing(core, game, &place).into_iter().find(|other| other.high_resolution.unwrap_or(false) != wanted);
    if let Some(other) = conflict {
        bail!("Close {} first. High resolution mode applies to the whole \"{bottle}\" bottle.", other.name);
    }
    if let Err(error) = end_orphans(&bottles_folder().join(bottle)) {
        log::warn!("Could not clear old processes from the \"{bottle}\" bottle: {error:#}");
    }
    // The saved registry is checked first, so most launches skip starting Wine for it.
    if retina_mode_in(&read_text(&bottles_folder().join(bottle).join("user.reg"))) == wanted {
        return Ok(());
    }
    let value = if wanted { "y" } else { "n" };
    let change =
        ["reg.exe", "add", "HKCU\\Software\\Wine\\Mac Driver", "/v", "RetinaMode", "/t", "REG_SZ", "/d", value, "/f"];
    if !run_tool(&wine_args(bottle, &change.map(String::from), Run::Tool), Duration::from_secs(60)) {
        bail!("CrossOver could not change the bottle's high resolution mode.");
    }
    Ok(())
}

/// Runs CrossOver's wine to the end; false when it fails or outlives `timeout` (then it is killed).
fn run_tool(args: &[String], timeout: Duration) -> bool {
    let spawned =
        Command::new(WINE).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    let Ok(mut child) = spawned else { return false };
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(100)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

/// A text file as UTF-8 (invalid bytes replaced); "" when it cannot be read.
fn read_text(file: &Path) -> String {
    std::fs::read(file).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default()
}

/// Whether `user.reg` text has Retina mode on in the Mac Driver section.
pub fn retina_mode_in(user_reg: &str) -> bool {
    static VALUE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?m)^"RetinaMode"="([^"]*)""#).unwrap());
    let Some(section) = registry_section(user_reg, r"[Software\\Wine\\Mac Driver]") else { return false };
    // Wine reads the first letter: y, t, or 1 means on.
    VALUE.captures(section).is_some_and(|value| value[1].starts_with(['y', 'Y', 't', 'T', '1']))
}

/// The value lines under a `user.reg` section header, which end at a blank line or the next header.
fn registry_section<'a>(user_reg: &'a str, header: &str) -> Option<&'a str> {
    static SECTION_END: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n(?:\s*\n|\[)").unwrap());
    let start = user_reg.find(header)?;
    let line_end = user_reg[start..].find('\n')?;
    let body = &user_reg[start + line_end + 1..];
    Some(SECTION_END.find(body).map_or(body, |end| &body[..end.start()]))
}

/// Has the bottle prefer the `winhttp.dll` beside the game's exe, as CrossOver's Wine
/// Configuration does per program. A Steam game is started by the bottle's Steam, which may
/// already be running and never sees a launch's `--dll`, so this lives in the registry.
fn prefer_game_winhttp(bottle: &str, game: &Game) -> Result<()> {
    let executable = super::executable(game)?;
    let name = executable.file_name().unwrap_or_default().to_string_lossy();
    let key = format!("Software\\Wine\\AppDefaults\\{name}\\DllOverrides");
    let header = format!("[{}]", key.replace('\\', "\\\\")).to_lowercase();
    let user_reg = read_text(&bottles_folder().join(bottle).join("user.reg")).to_lowercase();
    if registry_section(&user_reg, &header).is_some_and(|section| section.contains(r#""winhttp"="native,builtin""#)) {
        return Ok(());
    }
    let change =
        ["reg.exe", "add", &format!("HKCU\\{key}"), "/v", "winhttp", "/t", "REG_SZ", "/d", "native,builtin", "/f"];
    if !run_tool(&wine_args(bottle, &change.map(String::from), Run::Tool), Duration::from_secs(60)) {
        bail!("CrossOver could not set up BepInEx for this game.");
    }
    Ok(())
}

/// Runs a Windows game's .exe in a bottle as a tracked session (CrossOver "Run Command" style).
/// A path as the first argument runs that file (`--cx-app` would look it up in the bottle), and
/// nothing is registered in the bottle.
pub fn launch_in_bottle(core: &Aperto, game: &Game, bottle: &str) -> Result<()> {
    let executable = super::executable(game)?;
    prepare_bottle(core, game, bottle)?;
    let mut args = vec!["--workdir".to_string(), game.root.clone(), executable.to_string_lossy().into_owned()];
    args.extend(game.flags.iter().cloned());
    let (stop_bottle, root) = (bottle.to_string(), PathBuf::from(&game.root));
    sessions::start(
        core,
        game,
        StartOptions {
            runtime: bottle.to_string(),
            program: PathBuf::from(WINE),
            args: wine_args(
                bottle,
                &args,
                if crate::meta::bepinex::loads(game) { Run::GameWithBepInEx } else { Run::Game },
            ),
            env: Vec::new(),
            sandbox: None,
            flags: None,
            place: Some(Place { app: PlaceApp::Crossover, name: bottle.to_string() }),
            exit_code: None,
            // CrossOver's launcher waits on the game through Wine, which is forever once the
            // bottle's Wine server has died, so the launcher is ended along with the game.
            stop: Some(Box::new(move |pid| {
                if let Err(error) = end_programs_in(&stop_bottle, &root) {
                    log::warn!("Could not end the game: {error:#}");
                }
                if let Ok(pid) = i32::try_from(pid) {
                    kill(pid);
                }
            })),
        },
    )
}

/// `<letter>:\<path>\` names of a Mac folder in a bottle, one per drive that contains it.
pub fn windows_folders(bottle: &str, folder: &Path) -> Vec<String> {
    windows_folders_in(&bottles_folder().join(bottle).join("dosdevices"), folder)
}

/// [`windows_folders`] for a `dosdevices` folder. The trailing `\` keeps `My Game 2` from
/// matching `My Game`. Drive `z:` is `/`, so every folder has at least a `z:\…\` name.
fn windows_folders_in(drives: &Path, folder: &Path) -> Vec<String> {
    let Ok(drives) = std::fs::read_dir(drives) else { return Vec::new() };
    drives
        .flatten()
        .filter_map(|entry| {
            let letter = entry.file_name().to_string_lossy().into_owned();
            if !matches!(letter.as_bytes(), [b'a'..=b'z', b':']) {
                return None;
            }
            let drive = std::fs::canonicalize(entry.path()).ok()?;
            let inside: Vec<_> = folder.strip_prefix(&drive).ok()?.iter().map(|part| part.to_string_lossy()).collect();
            (!inside.is_empty()).then(|| format!("{letter}\\{}\\", inside.join("\\")))
        })
        .collect()
}

/// Pids in `ps -axo pid=,command=` output whose lowercased command (a leading quote dropped)
/// passes `matches`.
fn pids(processes: &str, matches: impl Fn(&str) -> bool) -> Vec<i32> {
    static LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^\s*([0-9]+)\s+"?(.*)"#).unwrap());
    processes
        .lines()
        .filter_map(|line| {
            let line = line.to_lowercase();
            let found = LINE.captures(&line)?;
            if matches(&found[2]) { found[1].parse().ok() } else { None }
        })
        .collect()
}

/// The Windows programs running from one of `folders`. Wine shows a program under its Windows
/// path, in whatever case it was given.
fn programs_in(processes: &str, folders: &[String]) -> Vec<i32> {
    let folders: Vec<String> = folders.iter().map(|folder| folder.to_lowercase()).collect();
    pids(processes, |command| folders.iter().any(|folder| command.starts_with(folder.as_str())))
}

/// SIGKILL; a process that already ended gives ESRCH, which is fine.
fn kill(pid: i32) {
    // SAFETY: kill(2) takes plain values and touches no memory.
    unsafe { libc::kill(pid, libc::SIGKILL) };
}

/// SIGKILLs every Mac process whose command line starts with a Windows name of `folder`. Asking
/// Wine instead, as `taskkill.exe` does, does nothing when the game hangs or the bottle's Wine
/// server has died.
pub fn end_programs_in(bottle: &str, folder: &Path) -> Result<()> {
    let folders = windows_folders(bottle, folder);
    programs_in(&super::ps("pid=,command=")?, &folders).into_iter().for_each(kill);
    Ok(())
}

/// SIGKILLs the programs left in a bottle whose Wine server has died. They cannot work without it,
/// Wine does not end them, and a signal such as SIGINT puts one at 100% CPU for good.
fn end_orphans(bottle: &Path) -> Result<()> {
    let processes = super::ps("pid=,command=")?;
    let programs = pids(&processes, |command| command.contains(".exe"));
    if programs.is_empty() {
        return Ok(());
    }
    let servers = pids(&processes, |command| command.trim_end().ends_with("/wineserver"));
    // Wine names a server's folder in /tmp after the bottle folder's device and inode.
    let info = std::fs::metadata(bottle)?;
    let folder = format!("/server-{:x}-{:x}", info.dev(), info.ino());
    let wine: Vec<String> = programs.iter().chain(&servers).map(i32::to_string).collect();
    // Working directories and mapped files only. lsof also exits with 1 when a process has ended
    // meanwhile, so only its output counts.
    let files = Command::new("/usr/sbin/lsof")
        .args(["-w", "-a", "-d", "cwd,txt", "-Fpn", "-p", &wine.join(",")])
        .stderr(Stdio::null())
        .output()?;
    orphans(&String::from_utf8_lossy(&files.stdout), &servers, &folder).into_iter().for_each(kill);
    Ok(())
}

/// The programs of the Wine server that works in `folder`, by `lsof -d cwd,txt -Fpn` output: each has memory
/// mapped from a file in it. Command lines and working directories cannot tell bottles apart. None
/// while that server runs, or when the folder of one of `servers` is unknown.
fn orphans(files: &str, servers: &[i32], folder: &str) -> Vec<i32> {
    let processes: Vec<(i32, &str)> = files
        .split("\np")
        .filter_map(|process| {
            let (pid, files) = process.split_once('\n')?;
            Some((pid.trim_start_matches('p').parse().ok()?, files))
        })
        .collect();
    let known = |server: &i32| processes.iter().any(|(pid, files)| pid == server && files.contains("/server-"));
    if !servers.iter().all(known) || files.lines().any(|file| file.ends_with(folder)) {
        return Vec::new();
    }
    let mapped = format!("{folder}/");
    processes.iter().filter(|(_, files)| files.contains(&mapped)).map(|(pid, _)| *pid).collect()
}

/// Steam installed in a CrossOver bottle: its `steam.exe` and its resolved library folders.
pub struct BottleSteam {
    pub bottle: String,
    pub exe: PathBuf,
    pub libraries: Vec<PathBuf>,
}

/// Every bottle's Steam client.
pub fn bottle_steam_clients() -> Vec<BottleSteam> {
    let mut clients = Vec::new();
    for bottle in list_bottles().unwrap_or_default() {
        for programs in ["Program Files (x86)", "Program Files"] {
            let client = bottles_folder().join(&bottle).join("drive_c").join(programs).join("Steam");
            if !client.join("steam.exe").exists() {
                continue;
            }
            let folders = read_text(&client.join("steamapps/libraryfolders.vdf"));
            // Resolved like the listed libraries, so a symlinked bottles path does not list the
            // same library twice.
            let mut libraries = vec![std::fs::canonicalize(&client).unwrap_or_else(|_| client.clone())];
            for location in steam_values(&folders).remove("path").unwrap_or_default() {
                if let Some(library) = bottle_path(&bottle, &location)
                    && !libraries.contains(&library)
                {
                    libraries.push(library);
                }
            }
            clients.push(BottleSteam { bottle: bottle.clone(), exe: client.join("steam.exe"), libraries });
        }
    }
    clients
}

/// Steam games installed inside bottles (only with CrossOver).
pub fn bottle_steam_games() -> Vec<Candidate> {
    let mut games = Vec::new();
    for BottleSteam { bottle, exe, libraries } in bottle_steam_clients() {
        let steam_exe = exe.to_string_lossy().into_owned();
        for app in libraries.iter().flat_map(|library| installed_apps(library)) {
            let executable = main_executable(&app.folder, &app.name);
            games.push(Candidate {
                kind: Kind::Windows,
                executable: executable.clone(),
                folder: app.folder.clone(),
                root: app.folder,
                name: app.name,
                confirmed: true,
                artwork: executable,
                steam: Some(SteamInstall {
                    app_id: app.app_id,
                    bottle: bottle.clone(),
                    installdir: app.installdir,
                    client: steam_exe.clone(),
                }),
                steam_app_id: None,
            });
        }
    }
    games
}

/// The executable of a Steam install that stands for the game, for its icon and engine: not an
/// editor, launcher or installer; the one named like the game, else the largest.
fn main_executable(folder: &Path, name: &str) -> Option<PathBuf> {
    static TOOLS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)editor|launcher|setup|config|crash|report|unins|redist|dxweb|vc_?redist|helper|updater")
            .unwrap()
    });
    let name = letters(name);
    let mut executables: Vec<(bool, u64, PathBuf)> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter_map(|entry| {
            let file_name = entry.file_name().to_string_lossy().into_owned();
            let stem = super::exe_stem(&file_name).filter(|stem| !TOOLS.is_match(stem))?;
            let size = entry.metadata().map(|info| info.len()).unwrap_or(0);
            Some((name.contains(&letters(stem)), size, entry.path()))
        })
        .collect();
    executables.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    executables.into_iter().next().map(|(_, _, file)| file)
}

/// A Windows path (`C:\…`) in a bottle as a Mac path, through `dosdevices`.
pub fn bottle_path(bottle: &str, windows_path: &str) -> Option<PathBuf> {
    static DRIVE_PATH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^([a-z]):[\\/](.*)$").unwrap());
    let found = DRIVE_PATH.captures(windows_path)?;
    let drive = format!("{}:", found[1].to_lowercase());
    let drive = std::fs::canonicalize(bottles_folder().join(bottle).join("dosdevices").join(drive)).ok()?;
    Some(found[2].split(['\\', '/']).filter(|part| !part.is_empty()).fold(drive, |path, part| path.join(part)))
}

/// Plays a Steam-in-bottle game through that bottle's Steam and follows it, which keeps Steam's
/// DRM and updates working.
pub fn play_with_bottle_steam(core: &Aperto, game: &Game) -> Result<()> {
    let steam = game.steam.as_ref().context("This game was not installed by Steam in a CrossOver bottle.")?;
    if !Path::new(&steam.client).exists() {
        bail!("Steam is no longer installed in the \"{}\" bottle.", steam.bottle);
    }
    prepare_bottle(core, game, &steam.bottle)?;
    // Best effort: without it the game still starts, only without mods.
    if crate::meta::bepinex::loads(game)
        && let Err(error) = prefer_game_winhttp(&steam.bottle, game)
    {
        log::warn!("Could not set up BepInEx for {}: {error:#}", game.name);
    }
    let mut flags = vec!["-applaunch".to_string(), steam.app_id.clone()];
    flags.extend(game.flags.iter().cloned());
    let run: Vec<String> = std::iter::once(steam.client.clone()).chain(flags.iter().cloned()).collect();
    let mut launcher = Command::new(WINE);
    launcher
        .args(wine_args(&steam.bottle, &run, Run::Game))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    // Windows processes show their Windows path, as in `C:\…\steamapps\common\Game\Game.exe`.
    let marker = format!("\\steamapps\\common\\{}\\", steam.installdir).to_lowercase();
    let stop_marker = marker.clone();
    sessions::follow_steam(
        core,
        game,
        launcher,
        FollowOptions {
            runtime: format!("Steam · {}", steam.bottle),
            flags,
            place: Some(Place { app: PlaceApp::Crossover, name: steam.bottle.clone() }),
            client: format!("Steam in the \"{}\" bottle", steam.bottle),
            matches: Box::new(move |line| line.contains(&marker)),
            // Ends the game's Mac processes by their Windows path, as a direct run's Stop does;
            // `taskkill.exe` through Wine does nothing once Wine hangs.
            stop: std::sync::Arc::new(move || match super::ps("pid=,command=") {
                Ok(processes) => pids(&processes, |command| command.contains(&stop_marker)).into_iter().for_each(kill),
                Err(error) => log::warn!("Could not end the game: {error:#}"),
            }),
        },
    )
}

/// Asks the bottle's Steam (or Mac Steam) to uninstall a Steam game. Steam asks to confirm and
/// removes the files; if the user declines, the next scan adds the game back.
pub fn steam_uninstall(_core: &Aperto, game: &Game) -> Result<()> {
    let app_id = crate::model::steam_app(game).context("This game was not installed by Steam.")?;
    let link = format!("steam://uninstall/{app_id}");
    let Some(steam) = &game.steam else {
        let status = Command::new("/usr/bin/open").arg(&link).stdout(Stdio::null()).stderr(Stdio::null()).status()?;
        ensure!(status.success(), "Steam could not be opened.");
        return Ok(());
    };
    if !Path::new(&steam.client).exists() {
        bail!("Steam is no longer installed in the \"{}\" bottle.", steam.bottle);
    }
    // Only the checks: uninstalling has no reason to switch the bottle's high resolution mode or
    // to refuse because another game in the bottle needs the other mode.
    check_bottle(&steam.bottle)?;
    let mut uninstall = Command::new(WINE);
    uninstall.args(wine_args(&steam.bottle, &[steam.client.clone(), link], Run::Game));
    spawn_detached(uninstall)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wine_runs_games_without_menu_entries_and_tools_without_crossover_windows() {
        let args = |run| wine_args("win11", &["a.exe".to_string()], run).join(" ");
        assert_eq!(args(Run::Game), "--bottle win11 --no-update --dll winemenubuilder.exe=d a.exe");
        assert_eq!(args(Run::Tool), "--bottle win11 --no-update --no-gui --cx-app a.exe");
        // One `--dll`, in case CrossOver keeps only the last one.
        assert_eq!(
            args(Run::GameWithBepInEx),
            "--bottle win11 --no-update --dll winemenubuilder.exe=d;winhttp=n,b a.exe"
        );
    }

    #[test]
    fn reads_the_mac_drivers_retina_mode_from_a_bottles_registry() {
        let registry = |lines: &str| {
            format!(
                "[Software\\\\Wine\\\\Fonts] 1\n\"x\"=\"y\"\n\n[Software\\\\Wine\\\\Mac Driver] 1784146269\n#time=1dd\n{lines}\n[Software\\\\Wine\\\\Systray] 1\n\"RetinaMode\"=\"y\"\n"
            )
        };
        assert!(!retina_mode_in(&registry("\"AllowSetGamma\"=dword:00000000\n")));
        assert!(retina_mode_in(&registry("\"RetinaMode\"=\"y\"\n")));
        assert!(retina_mode_in(&registry("\"RetinaMode\"=\"true\"\n")));
        assert!(!retina_mode_in(&registry("\"RetinaMode\"=\"n\"\n")));
        assert!(!retina_mode_in(""));
    }

    #[test]
    fn finds_the_processes_running_from_a_games_folder_under_any_drive_letter() {
        let processes = [
            "  812 /Applications/CrossOver.app/winewrapper.exe --run -- /Users/me/Games/My Game/Game.exe",
            "  901 Y:\\Games\\My Game\\Game.exe ",
            "  902 Y:\\Games\\My Game\\UnityCrashHandler64.exe --attach 316 549064704",
            "  903 Y:\\Games\\My Game 2\\Game.exe",
            "  904 C:\\windows\\system32\\services.exe",
        ]
        .join("\n");
        let folders = ["y:\\Games\\My Game\\".to_string(), "z:\\Users\\dk\\Games\\My Game\\".to_string()];
        assert_eq!(programs_in(&processes, &folders), [901, 902]);
    }

    #[test]
    fn ends_only_the_programs_of_a_dead_wine_server() {
        // 20 works in the dead server's bottle but belongs to server 21, and 22 is not Wine's.
        let files = "p10\nfcwd\nn/b/win11/drive_c/windows\nftxt\nn/private/tmp/.wine-501/server-1-aa/tmpmap-1\n\
                     p20\nfcwd\nn/b/win11/drive_c/windows\nftxt\nn/private/tmp/.wine-501/server-1-aab/tmpmap-1\n\
                     p21\nfcwd\nn/private/tmp/.wine-501/server-1-aab\np22\nfcwd\nn/b/win11/drive_c\n";
        assert_eq!(orphans(files, &[21], "/server-1-aa"), [10]);
        // A server whose folder is unknown may be this bottle's.
        assert!(orphans(files, &[21, 30], "/server-1-aa").is_empty());
        let alive = format!("{files}p30\nfcwd\nn/private/tmp/.wine-501/server-1-aa\n");
        assert!(orphans(&alive, &[21, 30], "/server-1-aa").is_empty());
    }

    #[test]
    fn names_a_mac_folder_by_every_drive_that_holds_it() {
        let temp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let games = root.join("Games");
        let game = games.join("My Game");
        std::fs::create_dir_all(&game).unwrap();
        let drives = root.join("dosdevices");
        std::fs::create_dir(&drives).unwrap();
        for (name, target) in [("c:", &root), ("y:", &games), ("com1", &games), ("z:", &PathBuf::from("/"))] {
            std::os::unix::fs::symlink(target, drives.join(name)).unwrap();
        }
        let mut names = windows_folders_in(&drives, &game);
        names.sort();
        let z = format!("z:{}\\", game.to_string_lossy().replace('/', "\\"));
        assert_eq!(names, ["c:\\Games\\My Game\\".to_string(), "y:\\My Game\\".to_string(), z]);
        // A drive's own root has no name on that drive.
        assert_eq!(windows_folders_in(&drives, &games).len(), 2);
    }
}
