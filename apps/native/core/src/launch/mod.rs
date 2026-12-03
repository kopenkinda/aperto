//! Starting and stopping games, runtimes downloaded on first launch, the sandbox, sessions and
//! launch history, hooks, shortcuts, terminals and coding agents. Spec: spec/launch.md
//! (Windows branches: spec/windows.md, implemented in `crate::windows`). Owner: launch.

pub mod agents;
pub mod components;
pub mod hooks;
pub mod mkxp;
pub mod nwjs;
pub mod renpy;
pub mod sandbox;
pub mod sessions;
pub mod shortcuts;
pub mod terminals;

use crate::Aperto;
use crate::error::{Result, bail, is_cancelled};
use crate::launch::sandbox::SandboxPaths;
use crate::launch::sessions::{FollowOptions, StartOptions};
use crate::model::{self, Game, HookEvent, Kind, PlaceApp};
use crate::task::Cancel;
use crate::windows::{crossover, sikarugir};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, mpsc};
use std::time::Duration;

/// How to start a game Steam installed: through Steam (default) or directly.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Via {
    #[default]
    Steam,
    Aperto,
}

/// Starts a game: lock + idle check, the gameStart hook (waits up to 30 s), then the branch for
/// its kind. Returns once the process has spawned; the session finishes in the background.
pub fn launch(core: &Aperto, id: &str, via: Via) -> Result<()> {
    let _lock = core.lock(id)?;
    let game = core.game(id)?;
    core.idle(id)?;
    let cancel = Cancel::new();
    core.sessions.preparing.lock().unwrap().insert(game.id.clone(), cancel.clone());
    // The page shows Stop while the launch prepares.
    core.changed();
    // The start hook finishes first, so it can set up the Mac before the game runs.
    if let Some(problem) = hooks::run_game_hook(core, HookEvent::GameStart, &game) {
        core.sessions.start_problems.lock().unwrap().insert(game.id.clone(), problem);
    }
    let result = cancel.check().and_then(|()| launch_game(core, &game, via, &cancel));
    core.sessions.start_problems.lock().unwrap().remove(&game.id);
    core.sessions.preparing.lock().unwrap().remove(&game.id);
    core.changed();
    if result.is_err() {
        hooks::run_game_hook(core, HookEvent::GameEnd, &game);
    }
    result
}

/// Stops a running game (no lock, so it also works while a launch is still preparing). No-op
/// when the game is not running.
pub fn stop(core: &Aperto, id: &str) -> Result<()> {
    core.sessions.stop(id);
    Ok(())
}

/// "Game launching and runtime installation require an Apple Silicon Mac."
pub fn require_apple_silicon() -> Result<()> {
    if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        bail!("Game launching and runtime installation require an Apple Silicon Mac.");
    }
    Ok(())
}

/// The branch for the game's kind, in the Electron order.
fn launch_game(core: &Aperto, game: &Game, via: Via, cancel: &Cancel) -> Result<()> {
    require_apple_silicon()?;
    core.idle(&game.id)?;
    let exists = |path: &Option<String>| path.as_deref().is_some_and(|path| Path::new(path).exists());
    if game.steam.is_none()
        && let Some(app_id) = model::steam_app(game)
        && via == Via::Steam
    {
        if !Path::new(&game.root).exists() {
            bail!("The app is missing. Locate it again.");
        }
        return start_mac_steam(core, game, &app_id);
    }
    match game.kind() {
        Kind::Mac => {
            if !exists(&game.executable) {
                bail!("The app is missing. Locate it again.");
            }
            // `open` lets macOS show its usual first-launch checks; -W waits so the session is
            // tracked, and -n starts a new instance even if a copy of the app is already open.
            let mut args = vec!["-W".to_string(), "-n".into(), game.executable.clone().unwrap_or_default()];
            if !game.flags.is_empty() {
                args.push("--args".into());
                args.extend(game.flags.iter().cloned());
            }
            let contents = app_processes(&game.root);
            sessions::start(
                core,
                game,
                StartOptions {
                    stop: Some(Box::new(move |pid| {
                        // `open -W` waits on the app, which LaunchServices started; end the app's
                        // own processes, then `open`.
                        end_app(&contents);
                        sessions::signal(pid, libc::SIGTERM);
                    })),
                    ..options("macOS", "/usr/bin/open".into(), args)
                },
            )
        }
        Kind::Rgss => {
            let mkxp = with_deadline(cancel, Duration::from_secs(20 * 60), || {
                mkxp::mkxp_launch(core, &game.id, Path::new(&game.root), cancel)
            })?;
            let sandbox = SandboxPaths {
                run: vec![mkxp.app.clone()],
                read: mkxp.read.clone(),
                write: vec![game.folder.clone().into(), mkxp.data.clone()],
            };
            let started = sessions::start(
                core,
                game,
                StartOptions {
                    sandbox: Some(sandbox),
                    ..options("mkxp-z", mkxp.executable.clone(), game.flags.clone())
                },
            );
            mkxp.started();
            started
        }
        Kind::Renpy => {
            if !exists(&game.executable) {
                bail!("The game's launcher script is missing. Locate the game folder again.");
            }
            // Ren'Py keeps saves here as well as in the game folder, as native Mac builds do.
            let saves = crate::store::home().join("Library/RenPy");
            std::fs::create_dir_all(&saves)?;
            let script = PathBuf::from(game.executable.clone().unwrap_or_default());
            let renpy = with_deadline(cancel, Duration::from_secs(10 * 60), || {
                renpy::renpy_launch(core, Path::new(&game.root), &script, cancel)
            })?;
            let sandbox = SandboxPaths {
                run: vec![renpy.folder],
                read: vec![saves.clone()],
                write: vec![game.folder.clone().into(), saves],
            };
            let args = [renpy.args, game.flags.clone()].concat();
            sessions::start(
                core,
                game,
                StartOptions { sandbox: Some(sandbox), ..options(&renpy.runtime, renpy.executable, args) },
            )
        }
        _ if game.steam.is_some() && via == Via::Steam => {
            let steam = game.steam.as_ref().expect("checked above");
            if !Path::new(&steam.client).exists() {
                bail!("Steam is no longer installed in the \"{}\" bottle.", steam.bottle);
            }
            crossover::play_with_bottle_steam(core, game)
        }
        Kind::Windows => {
            let Some(place) = model::runs_in(Some(game), &core.library()) else {
                bail!("Choose a CrossOver bottle or Sikarugir wrapper in Settings to run Windows games.");
            };
            if !exists(&game.executable) {
                bail!("The game's executable is missing. Locate the game folder again.");
            }
            match place.app {
                PlaceApp::Sikarugir => sikarugir::launch_in_wrapper(core, game, &place.name),
                PlaceApp::Crossover => crossover::launch_in_bottle(core, game, &place.name),
            }
        }
        Kind::Nwjs => launch_nwjs(core, game),
    }
}

static CONFLICTING_FLAG: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"--(?:user-data-dir|nwapp|url)(?:=|\s|$)").unwrap());

fn launch_nwjs(core: &Aperto, game: &Game) -> Result<()> {
    let root = Path::new(&game.root);
    crate::scan::detect::inspect_root(Path::new(&game.folder), root)?;
    crate::scan::detect::name_manifest(Path::new(&game.folder), root)?;
    let manifest: serde_json::Value = std::fs::read_to_string(root.join("package.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    let chromium_args = match &manifest["chromium-args"] {
        serde_json::Value::Null => String::new(),
        serde_json::Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    if CONFLICTING_FLAG.is_match(&chromium_args) {
        bail!(
            "The game supplies a launch flag that conflicts with Aperto's isolated browser data or application path. Remove that flag from the game's manifest before launching."
        );
    }
    let Some(version) = &game.runtime else {
        bail!("Install and assign an NW.js runtime first.");
    };
    // A game whose plugin list cannot be edited still starts, just without the fix.
    if let Err(error) = crate::meta::plugins::apply_pixel_fix(core, game) {
        log::warn!("Could not apply the getPixel fix: {error:#}");
    }
    nwjs::valid_version(version)?;
    let executable = nwjs::runtime_executable(&core.data_dir, version);
    if !executable.exists() {
        bail!("The assigned runtime is missing. Reinstall it before launching.");
    }
    let data = crate::store::owned_path(&core.data_dir, "browser-data", &game.id)?;
    std::fs::create_dir_all(&data)?;
    let app = executable.ancestors().nth(3).unwrap_or(&executable).to_path_buf();
    let sandbox = SandboxPaths { run: vec![app], read: vec![], write: vec![game.folder.clone().into(), data.clone()] };
    let args =
        [vec![format!("--user-data-dir={}", data.display())], game.flags.clone(), vec![game.root.clone()]].concat();
    sessions::start(core, game, StartOptions { sandbox: Some(sandbox), ..options(version, executable, args) })
}

/// Starts a Mac game through the Mac Steam client, by its Steam link, and follows it.
fn start_mac_steam(core: &Aperto, game: &Game, app_id: &str) -> Result<()> {
    let contents = app_processes(&game.root);
    // Steam passes what follows `//` in a run link to the game.
    let mut link = format!("steam://run/{app_id}");
    if !game.flags.is_empty() {
        link += &format!("//{}", encode_uri_component(&game.flags.join(" ")));
    }
    let mut launcher = Command::new("/usr/bin/open");
    launcher.args(["-g", &link]);
    let marker = contents.to_lowercase();
    sessions::follow_steam(
        core,
        game,
        launcher,
        FollowOptions {
            runtime: "Steam".into(),
            flags: game.flags.clone(),
            place: None,
            client: "Steam".into(),
            matches: Box::new(move |line| line.contains(&marker)),
            stop: std::sync::Arc::new(move || end_app(&contents)),
        },
    )
}

/// `<root>/Contents/MacOS/`, which every process of a Mac app's command line starts with.
fn app_processes(root: &str) -> String {
    format!("{}/", Path::new(root).join("Contents/MacOS").display())
}

/// SIGTERMs every process whose command line contains `contents` as plain text. `pkill -f` reads
/// it as a pattern, so a folder like `Moon [MacOS] (v1.2)` matched nothing.
fn end_app(contents: &str) {
    let processes = crate::windows::ps("pid=,command=").unwrap_or_default();
    for (pid, command) in processes.lines().filter_map(|line| line.trim_start().split_once(' ')) {
        if command.contains(contents)
            && let Ok(pid) = pid.parse()
        {
            sessions::signal(pid, libc::SIGTERM);
        }
    }
}

/// JavaScript's `encodeURIComponent`.
fn encode_uri_component(text: &str) -> String {
    const KEEP: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'!')
        .remove(b'~')
        .remove(b'*')
        .remove(b'\'')
        .remove(b'(')
        .remove(b')');
    percent_encoding::utf8_percent_encode(text, KEEP).to_string()
}

/// Start options with only the essentials set.
fn options(runtime: &str, program: PathBuf, args: Vec<String>) -> StartOptions {
    StartOptions {
        runtime: runtime.to_string(),
        program,
        args,
        env: vec![],
        sandbox: None,
        flags: None,
        place: None,
        exit_code: None,
        stop: None,
    }
}

/// Runs `work`, cancelling it once `limit` passes (a hung engine download).
fn with_deadline<T>(cancel: &Cancel, limit: Duration, work: impl FnOnce() -> Result<T>) -> Result<T> {
    let (done, finished) = mpsc::channel::<()>();
    let timed_out = Arc::new(AtomicBool::new(false));
    let (watch, flag) = (cancel.clone(), Arc::clone(&timed_out));
    std::thread::spawn(move || {
        if finished.recv_timeout(limit) == Err(mpsc::RecvTimeoutError::Timeout) {
            flag.store(true, Ordering::Relaxed);
            watch.cancel();
        }
    });
    let result = work();
    drop(done);
    match result {
        Err(error) if is_cancelled(&error) && timed_out.load(Ordering::Relaxed) => {
            bail!("The operation was aborted due to timeout")
        }
        result => result,
    }
}

/// Runs a system tool and returns its output; a failure carries its error output.
pub(crate) fn run_tool(program: &str, args: &[&str]) -> Result<String> {
    let output = Command::new(program).args(args).stdin(std::process::Stdio::null()).output()?;
    if !output.status.success() {
        bail!("Command failed: {program} {}\n{}", args.join(" "), String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steam_run_links_encode_flags_like_javascript() {
        assert_eq!(encode_uri_component("-screen-fullscreen 0 a/b's(x)"), "-screen-fullscreen%200%20a%2Fb's(x)");
    }

    /// A stand-in app under a folder name that is not a valid literal pattern; only this test's
    /// own process lives at that path.
    #[test]
    fn stop_ends_mac_apps_whose_path_has_brackets() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Moon [MacOS] (v1.2)/Moon.app");
        let program = root.join("Contents/MacOS/Moon");
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink("/bin/sleep", &program).unwrap();
        let mut child = Command::new(&program).arg("30").spawn().unwrap();
        end_app(&app_processes(&root.display().to_string()));
        let status = std::os::unix::process::ExitStatusExt::signal(&child.wait().unwrap());
        assert_eq!(status, Some(libc::SIGTERM));
    }
}
