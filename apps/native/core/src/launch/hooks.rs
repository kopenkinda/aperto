//! Shell hooks when Aperto opens or quits and a game starts or ends (spec: launch.md §9).
//! Owner: launch.

use crate::Aperto;
use crate::launch::sessions::signal_name;
use crate::model::{Game, HookEvent};
use crate::store::Store;
use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

/// The user's login shell: `$SHELL`, else the account's shell, else zsh.
pub(crate) fn login_shell() -> String {
    if let Some(shell) = std::env::var("SHELL").ok().filter(|shell| !shell.is_empty()) {
        return shell;
    }
    // SAFETY: getpwuid returns a pointer into static storage (or null); the shell is copied out
    // at once.
    let account = unsafe {
        let entry = libc::getpwuid(libc::getuid());
        (!entry.is_null() && !(*entry).pw_shell.is_null())
            .then(|| std::ffi::CStr::from_ptr((*entry).pw_shell).to_string_lossy().into_owned())
    };
    account.filter(|shell| !shell.is_empty()).unwrap_or_else(|| "/bin/zsh".into())
}

/// Runs a hook in the user's login shell, so their PATH and profile apply. `wait`: returns when it
/// exits or after `timeout` (left running); otherwise it runs on in the background, even after
/// Aperto quits. Returns the problem line (`The “A game starts” hook exited with code 3.`).
pub fn run_hook(
    event: HookEvent,
    script: &str,
    vars: &[(String, String)],
    wait: bool,
    timeout: Duration,
) -> Option<String> {
    if script.trim().is_empty() {
        return None;
    }
    let name = format!("The “{}” hook", event.label());
    let folder = vars.iter().find(|(key, _)| key == "APERTO_GAME_FOLDER").map(|(_, value)| value.into());
    let mut command = Command::new(login_shell());
    command
        .args(["-l", "-c", script])
        .env("APERTO_HOOK", event.as_str())
        .envs(vars.iter().map(|(key, value)| (key, value)))
        .env_remove("NODE_OPTIONS")
        .env_remove("NODE_PATH")
        .env_remove("ELECTRON_RUN_AS_NODE")
        .current_dir(folder.unwrap_or_else(crate::store::home))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if !wait {
        // Its own process group, so it outlives Aperto.
        command.process_group(0);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => return Some(format!("{name} could not start: {error}")),
    };
    let (sender, receiver) = mpsc::channel();
    // Waiting also reaps a background hook, so it never lingers as a zombie.
    std::thread::spawn(move || {
        let _ = sender.send(child.wait());
    });
    if !wait {
        return None;
    }
    match receiver.recv_timeout(timeout) {
        Err(mpsc::RecvTimeoutError::Timeout) => Some(format!(
            "{name} is still running after {}s; Aperto went on without it.",
            timeout.as_millis() as f64 / 1000.0
        )),
        Err(mpsc::RecvTimeoutError::Disconnected) => None,
        Ok(Err(error)) => Some(format!("{name} could not start: {error}")),
        Ok(Ok(status)) => match (status.code(), status.signal()) {
            (Some(0), _) => None,
            (_, Some(signal)) => Some(format!("{name} ended with {}.", signal_name(signal))),
            (code, None) => {
                Some(format!("{name} exited with code {}.", code.map_or("null".into(), |code| code.to_string())))
            }
        },
    }
}

/// `APERTO_GAME_ID`, `APERTO_GAME_NAME`, `APERTO_GAME_FOLDER`, `APERTO_GAME_KIND`.
pub fn game_vars(game: &Game) -> Vec<(String, String)> {
    [
        ("APERTO_GAME_ID", game.id.as_str()),
        ("APERTO_GAME_NAME", game.name.as_str()),
        ("APERTO_GAME_FOLDER", game.root.as_str()),
        ("APERTO_GAME_KIND", game.kind().as_str()),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_string(), value.to_string()))
    .collect()
}

/// Starts the appStart/appQuit hook in the background (never waits).
pub fn run_app_hook(core: &Aperto, event: HookEvent) {
    let script = core.store.read(|library| library.hook(event).map(String::from));
    if let Some(problem) = run_hook(event, script.as_deref().unwrap_or_default(), &[], false, Duration::ZERO) {
        log::warn!("{problem}");
    }
}

/// Runs a game hook: gameStart waits (≤ 30 s) and returns its problem; gameEnd runs in the
/// background.
pub fn run_game_hook(core: &Aperto, event: HookEvent, game: &Game) -> Option<String> {
    game_hook(&core.store, event, game)
}

/// [`run_game_hook`] for sessions finishing on their own thread, which only hold the store.
pub(crate) fn game_hook(store: &Store, event: HookEvent, game: &Game) -> Option<String> {
    let script = store.read(|library| library.hook(event).map(String::from));
    let wait = event == HookEvent::GameStart;
    let problem =
        run_hook(event, script.as_deref().unwrap_or_default(), &game_vars(game), wait, Duration::from_secs(30));
    if let Some(problem) = &problem {
        log::warn!("{problem}");
    }
    problem
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_in_the_game_folder_with_what_it_is_for() {
        let dir = tempfile::tempdir().unwrap();
        let vars = vec![
            ("APERTO_GAME_NAME".to_string(), "Ember".to_string()),
            ("APERTO_GAME_FOLDER".to_string(), dir.path().display().to_string()),
        ];
        let script = r#"printf "%s|%s|%s" "$APERTO_HOOK" "$APERTO_GAME_NAME" "$PWD" > out.txt"#;
        assert_eq!(run_hook(HookEvent::GameStart, script, &vars, true, Duration::from_secs(30)), None);
        let out = std::fs::read_to_string(dir.path().join("out.txt")).unwrap();
        let parts: Vec<&str> = out.split('|').collect();
        assert_eq!(parts[..2], ["gameStart", "Ember"]);
        assert_eq!(std::fs::canonicalize(parts[2]).unwrap(), std::fs::canonicalize(dir.path()).unwrap());
    }

    #[test]
    fn reports_hooks_that_fail_or_hang_and_skips_blank_ones() {
        let wait = |script, timeout| run_hook(HookEvent::GameStart, script, &[], true, timeout);
        assert_eq!(
            wait("exit 3", Duration::from_secs(30)).as_deref(),
            Some("The “A game starts” hook exited with code 3.")
        );
        assert_eq!(
            wait("sleep 5", Duration::from_millis(200)).as_deref(),
            Some("The “A game starts” hook is still running after 0.2s; Aperto went on without it.")
        );
        assert_eq!(run_hook(HookEvent::GameEnd, "  \n", &[], false, Duration::ZERO), None);
    }
}
