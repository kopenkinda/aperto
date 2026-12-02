//! Shell hooks when Aperto opens or quits and a game starts or ends (spec: launch.md §9).
//! Owner: launch.

use crate::Aperto;
use crate::model::{Game, HookEvent};
use std::time::Duration;

/// Runs a hook in the user's login shell. `wait`: returns when it exits or after `timeout`
/// (left running). Returns the problem line (`The “A game starts” hook exited with code 3.`).
pub fn run_hook(event: HookEvent, script: &str, vars: &[(String, String)], wait: bool, timeout: Duration) -> Option<String> {
    let _ = (event, script, vars, wait, timeout);
    todo!("launch")
}

/// `APERTO_GAME_ID`, `APERTO_GAME_NAME`, `APERTO_GAME_FOLDER`, `APERTO_GAME_KIND`.
pub fn game_vars(game: &Game) -> Vec<(String, String)> {
    let _ = game;
    todo!("launch")
}

/// Starts the appStart/appQuit hook in the background (never waits).
/// STARTUP PATH: a no-op until the launch builder implements it.
pub fn run_app_hook(core: &Aperto, event: HookEvent) {
    let _ = (core, event);
}

/// Runs a game hook: gameStart waits (≤ 30 s) and returns its problem; gameEnd runs in the
/// background.
pub fn run_game_hook(core: &Aperto, event: HookEvent, game: &Game) -> Option<String> {
    let _ = (core, event, game);
    todo!("launch")
}
