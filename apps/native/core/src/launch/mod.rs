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
use crate::error::{Result, bail};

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
    let _ = (core, id, via);
    todo!("launch")
}

/// Stops a running game (no lock, so it also works while a launch is still preparing). No-op
/// when the game is not running.
pub fn stop(core: &Aperto, id: &str) -> Result<()> {
    let _ = (core, id);
    todo!("launch")
}

/// "Game launching and runtime installation require an Apple Silicon Mac."
pub fn require_apple_silicon() -> Result<()> {
    if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        bail!("Game launching and runtime installation require an Apple Silicon Mac.");
    }
    Ok(())
}
