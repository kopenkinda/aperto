//! Running sessions and the launch history they write (spec: launch.md §3, §5.5, §7).
//! Owner: launch. Keep `running`, `is_running`, `place_of`, `stop_all` (snapshot, idle check,
//! bottle sharing checks, quit).

use crate::Aperto;
use crate::error::Result;
use crate::launch::sandbox::SandboxPaths;
use crate::model::{Game, Place};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

/// One running game.
pub struct Session {
    /// Where a Windows game runs, kept from its start (a later default change does not move it).
    pub place: Option<Place>,
    /// Set by Stop: the outcome becomes `stopped`.
    pub stopped: bool,
    /// Ends the game; called once.
    pub stop: Option<Box<dyn FnOnce() + Send>>,
}

/// Runtime map of running games by id, in [`Aperto::sessions`].
#[derive(Default)]
pub struct Sessions {
    pub map: Mutex<HashMap<String, Session>>,
}

impl Sessions {
    /// Ids of running games.
    pub fn running(&self) -> Vec<String> {
        self.map.lock().unwrap().keys().cloned().collect()
    }

    pub fn is_running(&self, id: &str) -> bool {
        self.map.lock().unwrap().contains_key(id)
    }

    /// The place a running Windows game started in.
    pub fn place_of(&self, id: &str) -> Option<Place> {
        self.map.lock().unwrap().get(id).and_then(|session| session.place.clone())
    }

    /// Running games in `place`, other than `except`.
    pub fn others_in(&self, place: &Place, except: &str) -> Vec<String> {
        let map = self.map.lock().unwrap();
        map.iter().filter(|(id, session)| *id != except && session.place.as_ref() == Some(place)).map(|(id, _)| id.clone()).collect()
    }

    /// Marks every session stopped and signals it, without waiting (quit has ~200 ms).
    pub fn stop_all(&self) {
        let stops: Vec<_> = self
            .map
            .lock()
            .unwrap()
            .values_mut()
            .filter_map(|session| {
                session.stopped = true;
                session.stop.take()
            })
            .collect();
        for stop in stops {
            stop();
        }
    }
}

/// How to run a game's process as a tracked session.
pub struct StartOptions {
    /// Launch record label (`0.100.0`, `macOS`, `mkxp-z`, bottle name, …).
    pub runtime: String,
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    /// Applied when the kind is sandboxable and the game's Protection is on.
    pub sandbox: Option<SandboxPaths>,
    /// Recorded flags when they differ from `args` (Sikarugir records the game's flags).
    pub flags: Option<Vec<String>>,
    pub place: Option<Place>,
    /// Replaces a 0 exit code (Sikarugir reads its status file); `None` = unknown (failed).
    pub exit_code: Option<Box<dyn FnOnce() -> Option<i32> + Send>>,
    /// Custom stop; default SIGTERM to the child.
    pub stop: Option<Box<dyn FnOnce(u32) + Send>>,
}

/// Writes the launch record, spawns, registers the session, counts the play, and finishes it in
/// the background on `close` or `exit` + 1 s (64 KiB log tail, outcome, playtime, gameEnd hook).
pub fn start(core: &Aperto, game: &Game, options: StartOptions) -> Result<()> {
    let _ = (core, game, options);
    todo!("launch")
}

/// How to follow a game that Steam starts (spec launch.md §5.5).
pub struct FollowOptions {
    pub runtime: String,
    pub flags: Vec<String>,
    pub place: Option<Place>,
    /// "Steam" or `Steam in the "<bottle>" bottle`, for the give-up copy.
    pub client: String,
    /// Whether a lowercased `ps -axo command=` line belongs to the game.
    pub matches: Box<dyn Fn(&str) -> bool + Send>,
    pub stop: Box<dyn FnOnce() + Send>,
}

/// Spawns the Steam launcher, then polls `ps` every 2 s: seen then gone twice = ended; never seen
/// in 180 s = failed.
pub fn follow_steam(core: &Aperto, game: &Game, launcher: std::process::Command, options: FollowOptions) -> Result<()> {
    let _ = (core, game, launcher, options);
    todo!("launch")
}
