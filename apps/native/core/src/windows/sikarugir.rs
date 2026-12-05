//! Sikarugir wrappers (spec: windows.md §8). Owner: windows. Never kill a wrapper's launcher;
//! stop with `WSS-wineserverkill`.

use crate::Aperto;
use crate::error::{Result, bail};
use crate::launch::sessions::{self, StartOptions};
use crate::model::{Game, Place, PlaceApp};
use std::path::{Path, PathBuf};
use std::process::Command;

/// `~/Applications/Sikarugir`.
pub fn wrappers_folder() -> PathBuf {
    crate::store::home().join("Applications/Sikarugir")
}

/// Wrapper names (`<Name>.app` with `wineskinlauncher` and `SharedSupport/wine/bin`), locale-sorted.
pub fn list_wrappers() -> Vec<String> {
    let mut wrappers: Vec<String> = std::fs::read_dir(wrappers_folder())
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|entry| {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let stem = name
                        .len()
                        .checked_sub(4)
                        .filter(|&at| name.get(at..).is_some_and(|end| end.eq_ignore_ascii_case(".app")))?;
                    let app = entry.path();
                    (app.join("Contents/MacOS/wineskinlauncher").exists()
                        && app.join("Contents/SharedSupport/wine/bin").exists())
                    .then(|| name[..stem].to_string())
                })
                .collect()
        })
        .unwrap_or_default();
    wrappers.sort_by(|a, b| crate::model::compare_text(a, b));
    wrappers
}

/// The CRLF batch file every wrapper launch runs. With `APERTO_BEPINEX` (the exe's name) it has
/// Wine prefer the game's `winhttp.dll` through the registry: Wine reads WINEDLLOVERRIDES from the
/// Mac-side environment, so setting it in the batch file would not reach the game.
pub const BATCH: &str = "@echo off\r\ncd /d \"%APERTO_FOLDER%\"\r\nif defined APERTO_BEPINEX reg add \"HKCU\\Software\\Wine\\AppDefaults\\%APERTO_BEPINEX%\\DllOverrides\" /v winhttp /t REG_SZ /d native,builtin /f >nul\r\n\"%APERTO_PROGRAM%\" %APERTO_ARGUMENTS%\r\n>\"%APERTO_STATUS%\" echo %ERRORLEVEL%\r\n";

/// `APERTO_FOLDER`, `APERTO_PROGRAM`, `APERTO_STATUS` (as `Z:\…`) and `APERTO_ARGUMENTS`
/// (each quoted); an argument with `"` is refused.
pub fn wrapper_env(root: &Path, program: &Path, args: &[String], status: &Path) -> Result<Vec<(String, String)>> {
    if args.iter().any(|arg| arg.contains('"')) {
        bail!("Sikarugir cannot pass an argument with a double quote in it.");
    }
    // Wine's name for a Mac path: everything under `/` is drive Z.
    let windows = |path: &Path| format!("Z:{}", path.to_string_lossy().replace('/', "\\"));
    let arguments = args.iter().map(|arg| format!("\"{arg}\"")).collect::<Vec<_>>().join(" ");
    Ok(vec![
        ("APERTO_FOLDER".into(), windows(root)),
        ("APERTO_PROGRAM".into(), windows(program)),
        ("APERTO_ARGUMENTS".into(), arguments),
        ("APERTO_STATUS".into(), windows(status)),
    ])
}

/// Runs a Windows game in a wrapper as a tracked session. The launcher only passes arguments to a
/// batch file, and Wine reads batch files in the DOS code page, so the folder, program and
/// arguments travel in the environment. The launcher always exits 0, so the script leaves the
/// game's exit code in a status file.
pub fn launch_in_wrapper(core: &Aperto, game: &Game, wrapper: &str) -> Result<()> {
    let executable = super::executable(game)?;
    if !list_wrappers().iter().any(|name| name == wrapper) {
        bail!("The Sikarugir wrapper \"{wrapper}\" no longer exists. Choose another one.");
    }
    // The launcher only waits for the first program it starts, so a second game would seem to
    // close at once. A game Aperto just started may not show in `ps` yet, hence sessions first.
    let place = Place { app: PlaceApp::Sikarugir, name: wrapper.to_string() };
    let other = super::sharing(core, game, &place).into_iter().next();
    if other.is_some() || busy(wrapper)? {
        let other = other.map_or("what is running in it".to_string(), |other| other.name);
        bail!("Close {other} first. Sikarugir runs one program at a time in the \"{wrapper}\" wrapper.");
    }
    let status = core.data_dir.join(format!("sikarugir-{}.status", game.id));
    let _ = std::fs::remove_file(&status);
    let mut env = wrapper_env(Path::new(&game.root), &executable, &game.flags, &status)?;
    if crate::meta::bepinex::loads(game) {
        env.push(("APERTO_BEPINEX".into(), executable.file_name().unwrap_or_default().to_string_lossy().into_owned()));
    }
    let script = core.data_dir.join("sikarugir.bat");
    crate::store::atomic_write(&script, BATCH.as_bytes(), 0o600, None)?;
    let launcher = launcher(wrapper);
    let stop_launcher = launcher.clone();
    sessions::start(
        core,
        game,
        StartOptions {
            runtime: format!("Sikarugir · {wrapper}"),
            program: launcher,
            args: vec![script.to_string_lossy().into_owned()],
            env,
            sandbox: None,
            flags: Some(game.flags.clone()),
            place: Some(place),
            // No status means the script never finished, as when the wrapper ignored the launch.
            exit_code: Some(Box::new(move || {
                let code = std::fs::read_to_string(&status).ok();
                let _ = std::fs::remove_file(&status);
                code?.trim().parse::<i64>().ok().map(|code| code as i32)
            })),
            // Ends everything in the wrapper, which only this game runs in. Killing the launcher
            // would leave its lock behind, and the wrapper would ignore the next launch.
            stop: Some(Box::new(move |_| {
                let mut kill = Command::new(&stop_launcher);
                kill.arg("WSS-wineserverkill");
                if let Err(error) = super::spawn_detached(kill) {
                    log::warn!("Could not stop the Sikarugir wrapper: {error}");
                }
            })),
        },
    )
}

/// The wrapper's launcher, which sets up its Wine engine and renderers from its Info.plist.
fn launcher(wrapper: &str) -> PathBuf {
    wrappers_folder().join(format!("{wrapper}.app/Contents/MacOS/wineskinlauncher"))
}

/// Whether any program runs on the wrapper's Wine.
fn busy(wrapper: &str) -> Result<bool> {
    let wine = format!("{}/", wrappers_folder().join(format!("{wrapper}.app/Contents/SharedSupport/wine")).display());
    Ok(super::ps("command=")?.lines().any(|line| line.starts_with(&wine)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hands_the_game_to_the_batch_file_as_windows_paths_with_each_argument_quoted() {
        let env = wrapper_env(
            Path::new("/Games/ゲーム 100%"),
            Path::new("/Games/ゲーム 100%/Game.exe"),
            &["-x".into(), "a & b".into()],
            Path::new("/Aperto/status"),
        )
        .unwrap();
        let pairs: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        assert_eq!(
            pairs,
            [
                ("APERTO_FOLDER", "Z:\\Games\\ゲーム 100%"),
                ("APERTO_PROGRAM", "Z:\\Games\\ゲーム 100%\\Game.exe"),
                ("APERTO_ARGUMENTS", "\"-x\" \"a & b\""),
                ("APERTO_STATUS", "Z:\\Aperto\\status"),
            ]
        );
        let error = wrapper_env(Path::new("/G"), Path::new("/G/Game.exe"), &["say \"hi\"".into()], Path::new("/s"))
            .unwrap_err();
        assert_eq!(error.to_string(), "Sikarugir cannot pass an argument with a double quote in it.");
    }
}
