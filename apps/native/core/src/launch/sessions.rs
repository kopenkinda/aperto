//! Running sessions and the launch history they write (spec: launch.md §3, §5.5, §7).
//! Owner: launch. Keep `running`, `is_running`, `place_of`, `stop_all` (snapshot, idle check,
//! bottle sharing checks, quit).

use crate::Aperto;
use crate::error::{Result, anyhow};
use crate::launch::hooks;
use crate::launch::sandbox::{self, SandboxPaths};
use crate::model::{self, Game, HookEvent, Launch, Outcome, Place};
use crate::store::Store;
use crate::task::{Cancel, Notifier};
use std::collections::HashMap;
use std::io::Read;
use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

/// One running game.
pub struct Session {
    /// Where a Windows game runs, kept from its start (a later default change does not move it).
    pub place: Option<Place>,
    /// Set by Stop: the outcome becomes `stopped`.
    pub stopped: bool,
    /// Ends the game; called on every Stop, as the first may not end it.
    pub stop: Stop,
}

/// What Stop runs for a session.
pub type Stop = Arc<dyn Fn() + Send + Sync>;

type SessionMap = Arc<Mutex<HashMap<String, Session>>>;

/// Runtime map of running games by id, in [`Aperto::sessions`].
#[derive(Default)]
pub struct Sessions {
    /// Shared with the threads that follow each game until it ends.
    pub map: SessionMap,
    /// Launches still preparing (start hook, Ren'Py or mkxp-z downloads): Stop cancels them.
    pub(crate) preparing: Arc<Mutex<HashMap<String, Cancel>>>,
    /// A start hook's problem, by game, for the launch record about to be written.
    pub(crate) start_problems: Mutex<HashMap<String, String>>,
    /// Sessions whose launch record and playtime are not written yet. A session leaves `map` as
    /// soon as its process exits; quitting waits for this to reach zero.
    recording: Arc<AtomicUsize>,
}

impl Sessions {
    /// Ids of running games.
    pub fn running(&self) -> Vec<String> {
        self.map.lock().unwrap().keys().cloned().collect()
    }

    /// Ids of games whose launch is still preparing (start hook, runtime downloads).
    pub fn preparing(&self) -> Vec<String> {
        self.preparing.lock().unwrap().keys().cloned().collect()
    }

    pub fn is_running(&self, id: &str) -> bool {
        self.map.lock().unwrap().contains_key(id)
    }

    /// A game runs, prepares to, or has not recorded how it ended yet.
    pub fn busy(&self) -> bool {
        self.recording.load(Ordering::SeqCst) > 0
            || !self.map.lock().unwrap().is_empty()
            || !self.preparing.lock().unwrap().is_empty()
    }

    /// The place a running Windows game started in.
    pub fn place_of(&self, id: &str) -> Option<Place> {
        self.map.lock().unwrap().get(id).and_then(|session| session.place.clone())
    }

    /// Running games in `place`, other than `except`.
    pub fn others_in(&self, place: &Place, except: &str) -> Vec<String> {
        let map = self.map.lock().unwrap();
        map.iter()
            .filter(|(id, session)| *id != except && session.place.as_ref() == Some(place))
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Stops one game: marks it stopped and ends it, or cancels its launch while that is still
    /// preparing. Nothing when it is neither.
    pub(crate) fn stop(&self, id: &str) {
        // The map stays locked while the launch is cancelled, so a session registered meanwhile
        // sees the cancel when it checks right after registering (see `start`).
        let mut map = self.map.lock().unwrap();
        let stop = match map.get_mut(id) {
            Some(session) => {
                session.stopped = true;
                Some(Arc::clone(&session.stop))
            }
            None => {
                if let Some(cancel) = self.preparing.lock().unwrap().get(id) {
                    cancel.cancel();
                }
                None
            }
        };
        drop(map);
        if let Some(stop) = stop {
            stop();
        }
    }

    /// Fails as cancelled when Stop (or quitting) came while the game's launch prepared.
    fn check_stop(&self, id: &str) -> Result<()> {
        self.preparing.lock().unwrap().get(id).map_or(Ok(()), Cancel::check)
    }

    /// Registers a session, then ends it at once when Stop came between the launch's last
    /// check and now: `stop` found no session then, so it only cancelled the launch.
    fn register(&self, tracker: &Tracker, id: &str, session: Session) {
        tracker.register(id, session);
        if self.check_stop(id).is_err() {
            self.stop(id);
        }
    }

    /// Marks every session stopped and signals it, without waiting.
    pub fn stop_all(&self) {
        for cancel in self.preparing.lock().unwrap().values() {
            cancel.cancel();
        }
        let stops: Vec<_> = self
            .map
            .lock()
            .unwrap()
            .values_mut()
            .map(|session| {
                session.stopped = true;
                Arc::clone(&session.stop)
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
    /// Custom stop, given the child's pid; default SIGTERM to the child, SIGKILL on later Stops.
    pub stop: Option<Box<dyn Fn(u32) + Send + Sync>>,
}

/// What a session's own thread needs after `start` returned: the core is only borrowed.
#[derive(Clone)]
struct Tracker {
    store: Arc<Store>,
    map: SessionMap,
    preparing: Arc<Mutex<HashMap<String, Cancel>>>,
    recording: Arc<AtomicUsize>,
    notifier: Notifier,
}

impl Tracker {
    fn new(core: &Aperto) -> Self {
        Tracker {
            store: Arc::clone(&core.store),
            map: Arc::clone(&core.sessions.map),
            preparing: Arc::clone(&core.sessions.preparing),
            recording: Arc::clone(&core.sessions.recording),
            notifier: core.notifier.clone(),
        }
    }

    /// Puts the game on the running list until [`Tracker::unregister`], and counts it as
    /// recording until [`Tracker::finish`] with `hook`.
    fn register(&self, game_id: &str, session: Session) {
        self.recording.fetch_add(1, Ordering::SeqCst);
        self.map.lock().unwrap().insert(game_id.to_string(), session);
        self.notifier.changed();
    }

    /// Takes the game off the running list; true when Stop ended it.
    fn unregister(&self, game_id: &str) -> bool {
        let session = self.map.lock().unwrap().remove(game_id);
        self.notifier.changed();
        session.is_some_and(|session| session.stopped)
    }

    /// Records how a launch ended and adds its time to the game's playtime, then (with `hook`)
    /// runs the gameEnd hook, saved or not.
    /// `ended_at` equal to the launch's start credits no time.
    fn finish(&self, launch_id: &str, ended_at: String, outcome: Outcome, detail: String, log: String, hook: bool) {
        let game_id = self.store.read(|library| {
            library.launches.iter().find(|launch| launch.id == launch_id).map(|launch| launch.game_id.clone())
        });
        let save = || {
            self.store.update(|library| {
                let Some(launch) = library.launches.iter_mut().find(|launch| launch.id == launch_id) else {
                    return Ok(());
                };
                launch.ended_at = Some(ended_at.clone());
                launch.outcome = outcome;
                launch.detail = detail.clone();
                launch.log = [launch.log.as_str(), log.as_str()]
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n\n");
                let finished = launch.clone();
                // A first total from the history already includes this launch.
                let total = library.game(&finished.game_id).map(|game| match game.playtime {
                    None => model::playtime(game, &library.launches),
                    Some(playtime) => playtime + model::launch_seconds(&finished),
                });
                if let (Some(total), Some(game)) = (total, library.game_mut(&finished.game_id)) {
                    game.playtime = Some(total);
                }
                Ok(())
            })
        };
        let mut saved = save();
        // The gameEnd hook runs once, after the first try, so a slow save never holds it past quit.
        if hook && let Some(game) = game_id.and_then(|id| self.store.read(|library| library.game(&id).cloned())) {
            hooks::game_hook(&self.store, HookEvent::GameEnd, &game);
        }
        // An outside edit can leave library.json unreadable for a moment, which fails the save.
        // A session's end (`hook`) retries for a minute rather than leaving the launch Running; a
        // launch that failed to start reports at once.
        let mut retries = if hook { 59 } else { 0 };
        while let Err(error) = &saved {
            if retries == 0 {
                log::warn!("Could not save launch result: {error:#}");
                self.notifier.changed();
                break;
            }
            retries -= 1;
            std::thread::sleep(Duration::from_secs(1));
            saved = save();
        }
        if hook {
            self.recording.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

/// Adds a running launch to the history, led by the start hook's problem if it had one.
fn record_launch(
    core: &Aperto,
    game: &Game,
    runtime: &str,
    flags: Vec<String>,
    sandboxed: bool,
) -> Result<(String, String)> {
    let id = uuid::Uuid::new_v4().to_string();
    let started_at = model::now_iso();
    let log = core.sessions.start_problems.lock().unwrap().get(&game.id).cloned().unwrap_or_default();
    let launch = Launch {
        id: id.clone(),
        game_id: game.id.clone(),
        runtime: runtime.to_string(),
        started_at: started_at.clone(),
        flags,
        sandboxed: Some(sandboxed),
        ended_at: None,
        outcome: Outcome::Running,
        detail: String::new(),
        log,
        extra: Default::default(),
    };
    core.store.update(|library| {
        library.launches.insert(0, launch);
        library.launches.truncate(model::LAUNCH_HISTORY);
        Ok(())
    })?;
    Ok((id, started_at))
}

/// Starts the launch's playtime at `started_at`, sets when the game was last played and counts
/// the play. The new launch is already in the history, so a first count from it includes this one.
fn count_play(store: &Store, launch_id: &str, game_id: &str, started_at: &str) {
    let counted = store.update(|library| {
        if let Some(launch) = library.launches.iter_mut().find(|launch| launch.id == launch_id) {
            launch.started_at = started_at.to_string();
        }
        let history = library.launches.iter().filter(|launch| launch.game_id == game_id).count() as i64;
        let game = library.game_mut(game_id).ok_or_else(|| anyhow!("This game is no longer in the library."))?;
        game.last_played = Some(started_at.to_string());
        game.plays = Some(game.plays.map_or(history, |plays| plays + 1));
        Ok(())
    });
    if let Err(error) = counted {
        log::warn!("Could not count the play: {error:#}");
    }
}

/// `SIGTERM`-style name of a signal.
pub(crate) fn signal_name(signal: i32) -> String {
    let name = match signal {
        libc::SIGHUP => "SIGHUP",
        libc::SIGINT => "SIGINT",
        libc::SIGQUIT => "SIGQUIT",
        libc::SIGILL => "SIGILL",
        libc::SIGTRAP => "SIGTRAP",
        libc::SIGABRT => "SIGABRT",
        libc::SIGBUS => "SIGBUS",
        libc::SIGFPE => "SIGFPE",
        libc::SIGKILL => "SIGKILL",
        libc::SIGUSR1 => "SIGUSR1",
        libc::SIGSEGV => "SIGSEGV",
        libc::SIGUSR2 => "SIGUSR2",
        libc::SIGPIPE => "SIGPIPE",
        libc::SIGALRM => "SIGALRM",
        libc::SIGTERM => "SIGTERM",
        libc::SIGXCPU => "SIGXCPU",
        _ => return format!("signal {signal}"),
    };
    name.to_string()
}

/// Sends a signal to a process.
pub(crate) fn signal(pid: u32, signal: i32) {
    // SAFETY: kill has no memory effects; a stale pid only makes it fail.
    unsafe {
        libc::kill(pid as libc::pid_t, signal);
    }
}

/// Keeps the last 65536 characters of the output.
fn append_log(log: &Mutex<String>, chunk: &[u8]) {
    let mut log = log.lock().unwrap();
    log.push_str(&String::from_utf8_lossy(chunk));
    let excess = log.chars().count().saturating_sub(65536);
    if let Some((cut, _)) = log.char_indices().nth(excess).filter(|_| excess > 0) {
        log.drain(..cut);
    }
}

/// Writes the launch record, spawns, registers the session, counts the play, and finishes it in
/// the background on `close` or `exit` + 1 s (64 KiB log tail, outcome, playtime, gameEnd hook).
pub fn start(core: &Aperto, game: &Game, options: StartOptions) -> Result<()> {
    let StartOptions { runtime, program, args, env, sandbox, flags, place, exit_code, stop } = options;
    let sandbox = sandbox.filter(|_| game.kind().sandboxable() && game.sandbox_on());
    // The history keeps the game's own arguments; the sandbox wrapper only adds its rules.
    let (program, command_args) = match &sandbox {
        Some(paths) => sandbox::command(paths, &program, &args),
        None => (program, args.clone()),
    };
    // Preparing (downloads, bottle settings) can outlast a Stop; the game must not start then.
    core.sessions.check_stop(&game.id)?;
    let (launch_id, started_at) = record_launch(core, game, &runtime, flags.unwrap_or(args), sandbox.is_some())?;
    let tracker = Tracker::new(core);
    let spawned = Command::new(&program)
        .args(&command_args)
        .current_dir(&game.root)
        .envs(env)
        .env_remove("NW_PRE_ARGS")
        .env_remove("NODE_OPTIONS")
        .env_remove("NODE_PATH")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => {
            // The launch command runs the gameEnd hook for every failed launch, so not here.
            let detail = error.to_string();
            tracker.finish(&launch_id, model::now_iso(), Outcome::Failed, detail.clone(), String::new(), false);
            return Err(anyhow!(detail));
        }
    };
    let pid = child.id();
    let stop: Stop = match stop {
        Some(stop) => Arc::new(move || stop(pid)),
        None => {
            // A hung game can ignore SIGTERM, so pressing Stop again kills it.
            let asked = AtomicBool::new(false);
            Arc::new(move || {
                signal(pid, if asked.swap(true, Ordering::SeqCst) { libc::SIGKILL } else { libc::SIGTERM })
            })
        }
    };
    core.sessions.register(&tracker, &game.id, Session { place, stopped: false, stop });
    count_play(&core.store, &launch_id, &game.id, &started_at);

    let log = Arc::new(Mutex::new(String::new()));
    let (closed, output_closed) = mpsc::channel::<()>();
    let streams: [Option<Box<dyn Read + Send>>; 2] = [
        child.stdout.take().map(|out| Box::new(out) as Box<dyn Read + Send>),
        child.stderr.take().map(|err| Box::new(err) as Box<dyn Read + Send>),
    ];
    for mut stream in streams.into_iter().flatten() {
        let (log, closed) = (Arc::clone(&log), closed.clone());
        std::thread::spawn(move || {
            let mut buffer = [0u8; 16384];
            while let Ok(read) = stream.read(&mut buffer)
                && read > 0
            {
                append_log(&log, &buffer[..read]);
            }
            let _ = closed.send(());
        });
    }
    drop(closed);
    let game_id = game.id.clone();
    std::thread::spawn(move || {
        let status = child.wait();
        let stopped = tracker.unregister(&game_id);
        // What a game started can hold its output open long after it exits, as a bottle's Wine
        // server does until the bottle shuts down, so the log gets a second and no longer.
        let deadline = Instant::now() + Duration::from_secs(1);
        for _ in 0..2 {
            if output_closed.recv_timeout(deadline.saturating_duration_since(Instant::now())).is_err() {
                break;
            }
        }
        let log = log.lock().unwrap().clone();
        let (outcome, detail) = match status {
            Err(error) => (Outcome::Failed, error.to_string()),
            Ok(status) => {
                let signal = status.signal();
                let mut code = status.code();
                if code == Some(0)
                    && let Some(exit_code) = exit_code
                {
                    code = exit_code();
                }
                let failed = code != Some(0) || signal.is_some();
                let detail = match signal {
                    Some(signal) => format!("Process ended with {}.", signal_name(signal)),
                    None => {
                        format!("Process exited with code {}.", code.map_or("unknown".into(), |code| code.to_string()))
                    }
                };
                (if failed { Outcome::Failed } else { Outcome::Ended }, detail)
            }
        };
        let outcome = if stopped { Outcome::Stopped } else { outcome };
        tracker.finish(&launch_id, model::now_iso(), outcome, detail, log, true);
    });
    Ok(())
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
    pub stop: Stop,
}

/// Command lines of every process, lowercased; none when `ps` fails.
fn processes() -> Vec<String> {
    Command::new("/bin/ps")
        .args(["-axo", "command="])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map(|output| String::from_utf8_lossy(&output.stdout).lines().map(str::to_lowercase).collect())
        .unwrap_or_default()
}

/// Writes the launch record, spawns the Steam launcher, then polls `ps` every 2 s: seen then gone
/// twice = ended; never seen in 180 s = failed.
///
/// Steam may first need to start, sign in, or update the game, so the game has three minutes to
/// appear. A launcher often hands over to the game, so two empty checks in a row mean it closed.
/// The play and its time start once the game appears; a launch it never appeared in credits none.
pub fn follow_steam(
    core: &Aperto,
    game: &Game,
    mut launcher: std::process::Command,
    options: FollowOptions,
) -> Result<()> {
    core.sessions.check_stop(&game.id)?;
    let FollowOptions { runtime, flags, place, client, matches, stop } = options;
    // Recorded before Steam hears of the game, so it never starts one Aperto has no session for.
    let (launch_id, started_at) = record_launch(core, game, &runtime, flags, false)?;
    let tracker = Tracker::new(core);
    let spawned = launcher.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0).spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => {
            let detail = error.to_string();
            tracker.finish(&launch_id, started_at, Outcome::Failed, detail.clone(), String::new(), false);
            return Err(anyhow!(detail));
        }
    };
    std::thread::spawn(move || child.wait());
    core.sessions.register(&tracker, &game.id, Session { place, stopped: false, stop: Arc::clone(&stop) });
    let game_id = game.id.clone();
    std::thread::spawn(move || {
        let stopped = || tracker.map.lock().unwrap().get(&game_id).is_none_or(|session| session.stopped);
        // Every line goes through the matcher, which may remember what it saw.
        let running = || processes().iter().filter(|line| matches(line)).count() > 0;
        let (mut seen, mut misses, mut waited) = (false, 0, Duration::ZERO);
        while !stopped() {
            if running() {
                if !seen {
                    count_play(&tracker.store, &launch_id, &game_id, &model::now_iso());
                }
                seen = true;
                misses = 0;
            } else if seen {
                misses += 1;
                if misses >= 2 {
                    break;
                }
            } else if waited >= Duration::from_secs(180) {
                break;
            }
            std::thread::sleep(Duration::from_secs(2));
            waited += Duration::from_secs(2);
        }
        let stopped = tracker.unregister(&game_id);
        let (outcome, detail) = if stopped {
            (Outcome::Stopped, "Stopped from Aperto.".to_string())
        } else if seen {
            (Outcome::Ended, "The game closed.".to_string())
        } else {
            (
                Outcome::Failed,
                format!(
                    "The game did not start within 3 minutes. {client} may need you to sign in or finish an update."
                ),
            )
        };
        let ended_at = if seen { model::now_iso() } else { started_at };
        tracker.finish(&launch_id, ended_at, outcome, detail, String::new(), true);
        // Stopped before the game appeared: Steam may still start it, so it is ended if it does
        // within the three minutes. A new launch of the game retires this for good from the moment
        // it starts preparing; `preparing` stays locked through the kill, so none can start then.
        while stopped && !seen && waited < Duration::from_secs(180) {
            let found = running();
            let map = tracker.map.lock().unwrap();
            let preparing = tracker.preparing.lock().unwrap();
            if map.contains_key(&game_id) || preparing.contains_key(&game_id) {
                break;
            }
            drop(map);
            if found {
                stop();
            }
            drop(preparing);
            std::thread::sleep(Duration::from_secs(2));
            waited += Duration::from_secs(2);
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    const ID: &str = "0c7b4a4e-7d2b-4e43-9c41-3f1f2a6b9d10";

    fn library_with_game(root: &std::path::Path) -> String {
        format!(
            r#"{{"version":1,"games":[{{"id":"{ID}","folder":"{0}","root":"{0}","name":"Moon Road","tags":[],"artwork":null,"runtime":"0.100.0","flags":[],"addedAt":"2026-01-01T00:00:00.000Z","lastPlayed":null,"removed":false}}],"runtimes":[],"launches":[],"backups":[]}}"#,
            root.display()
        )
    }

    fn latest(core: &Aperto) -> Launch {
        core.store.read(|library| library.launches[0].clone())
    }

    fn wait_until_finished(core: &Aperto) -> Launch {
        for _ in 0..200 {
            let launch = latest(core);
            if launch.outcome != Outcome::Running {
                return launch;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("the session never finished");
    }

    /// A shell script stands in for the NW.js runtime: no real game runs.
    #[test]
    fn records_how_sessions_end_and_counts_plays_and_playtime() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let root = dir.path().join("game");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("library.json"), library_with_game(&root)).unwrap();
        let core = Aperto::open(&data).unwrap();
        let runtime = dir.path().join("runtime/nwjs");
        std::fs::create_dir_all(runtime.parent().unwrap()).unwrap();
        let write_runtime = |script: &str| {
            std::fs::write(&runtime, script).unwrap();
            std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        let options = |sandboxed: bool| StartOptions {
            runtime: "0.100.0".into(),
            program: runtime.clone(),
            args: vec!["--user-data-dir=/x".into(), root.display().to_string()],
            env: vec![],
            sandbox: sandboxed.then(|| SandboxPaths {
                run: vec!["/usr/bin".into()],
                read: vec![],
                write: vec![root.clone()],
            }),
            flags: None,
            place: None,
            exit_code: None,
            stop: None,
        };
        write_runtime("#!/bin/sh\nprintf '%s\\n' \"$@\"\nexit 0\n");

        // The sandbox only lets the runtime's own programs start, so the stand-in cannot run in it.
        start(&core, &core.game(ID).unwrap(), options(true)).unwrap();
        let launch = wait_until_finished(&core);
        assert_eq!((launch.outcome, launch.sandboxed), (Outcome::Failed, Some(true)));

        core.sessions.start_problems.lock().unwrap().insert(ID.into(), "The start hook failed.".into());
        start(&core, &core.game(ID).unwrap(), options(false)).unwrap();
        core.sessions.start_problems.lock().unwrap().clear();
        let launch = wait_until_finished(&core);
        assert_eq!((launch.outcome, launch.sandboxed), (Outcome::Ended, Some(false)));
        assert_eq!(launch.flags, ["--user-data-dir=/x".to_string(), root.display().to_string()]);
        assert!(launch.log.starts_with("The start hook failed.\n\n--user-data-dir=/x\n"));
        assert!(launch.log.contains(&root.display().to_string()));

        write_runtime("#!/bin/sh\nprintf 'failed fixture' >&2\nexit 2\n");
        start(&core, &core.game(ID).unwrap(), options(false)).unwrap();
        let launch = wait_until_finished(&core);
        assert_eq!(launch.outcome, Outcome::Failed);
        assert_eq!(launch.detail, "Process exited with code 2.");
        assert_eq!(launch.log, "failed fixture");

        let game = core.game(ID).unwrap();
        assert_eq!(game.plays, Some(3));
        assert_eq!(game.last_played.as_deref(), Some(launch.started_at.as_str()));
        let history: f64 = core.store.read(|library| library.launches.iter().map(model::launch_seconds).sum());
        assert!((game.playtime.unwrap() - history).abs() < 1e-9);
        assert!(!core.sessions.is_running(ID));
    }

    #[test]
    fn stop_and_quit_end_the_session_as_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("library.json"), library_with_game(dir.path())).unwrap();
        let core = Aperto::open(&data).unwrap();
        let options = || StartOptions {
            runtime: "macOS".into(),
            program: "/bin/sleep".into(),
            args: vec!["30".into()],
            env: vec![],
            sandbox: None,
            flags: None,
            place: None,
            exit_code: None,
            stop: None,
        };
        start(&core, &core.game(ID).unwrap(), options()).unwrap();
        assert!(core.sessions.is_running(ID));
        core.sessions.stop(ID);
        let launch = wait_until_finished(&core);
        assert_eq!((launch.outcome, launch.detail.as_str()), (Outcome::Stopped, "Process ended with SIGTERM."));

        // A game that ignores SIGTERM ends on the second Stop.
        let stubborn = StartOptions {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), "trap '' TERM; exec sleep 30".into()],
            ..options()
        };
        start(&core, &core.game(ID).unwrap(), stubborn).unwrap();
        std::thread::sleep(Duration::from_millis(500));
        core.sessions.stop(ID);
        std::thread::sleep(Duration::from_millis(300));
        assert!(core.sessions.is_running(ID));
        core.sessions.stop(ID);
        let launch = wait_until_finished(&core);
        assert_eq!((launch.outcome, launch.detail.as_str()), (Outcome::Stopped, "Process ended with SIGKILL."));

        // Stopped before Steam started the game: no play and no time, and the game Steam starts
        // afterwards is ended. A stand-in under this test's own folder plays the game.
        let app = dir.path().join("Moon.app");
        let program = app.join("Contents/MacOS/Moon");
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink("/bin/sleep", &program).unwrap();
        let contents = crate::launch::app_processes(&app.display().to_string());
        let marker = contents.to_lowercase();
        let before = core.game(ID).unwrap();
        let steam = FollowOptions {
            runtime: "Steam".into(),
            flags: vec![],
            place: None,
            client: "Steam".into(),
            matches: Box::new(move |line| line.contains(&marker)),
            stop: Arc::new(move || crate::launch::end_app(&contents)),
        };
        follow_steam(&core, &before, Command::new("/usr/bin/true"), steam).unwrap();
        core.sessions.stop(ID);
        let launch = wait_until_finished(&core);
        assert_eq!((launch.outcome, model::launch_seconds(&launch)), (Outcome::Stopped, 0.0));
        let after = core.game(ID).unwrap();
        assert_eq!(
            (after.plays, after.last_played, after.playtime),
            (before.plays, before.last_played, before.playtime)
        );
        let mut late = Command::new(&program).arg("30").spawn().unwrap();
        let ended = (0..100).any(|_| {
            std::thread::sleep(Duration::from_millis(100));
            late.try_wait().unwrap().is_some()
        });
        assert!(ended, "the game Steam started after Stop kept running");
        // Launching the game again retires that watch: the new launch's game keeps running.
        core.sessions.preparing.lock().unwrap().insert(ID.into(), Cancel::new());
        let mut relaunched = Command::new(&program).arg("30").spawn().unwrap();
        std::thread::sleep(Duration::from_millis(2500));
        let survived = relaunched.try_wait().unwrap().is_none();
        relaunched.kill().unwrap();
        relaunched.wait().unwrap();
        core.sessions.preparing.lock().unwrap().clear();
        assert!(survived, "the watch after Stop ended a new launch of the game");

        // Quitting returns only once the stopped game's launch is recorded.
        start(&core, &core.game(ID).unwrap(), options()).unwrap();
        assert!(core.busy());
        core.quit();
        assert!(!core.busy());
        assert_eq!(latest(&core).outcome, Outcome::Stopped);

        // Stop pressed while the launch still prepared: the game does not start afterwards.
        let cancel = Cancel::new();
        cancel.cancel();
        core.sessions.preparing.lock().unwrap().insert(ID.into(), cancel);
        let error = start(&core, &core.game(ID).unwrap(), options()).unwrap_err();
        assert!(crate::error::is_cancelled(&error));
        assert!(!core.sessions.is_running(ID));
    }

    #[test]
    fn a_game_that_ends_during_a_half_written_outside_edit_still_records_how_it_ended() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("library.json"), library_with_game(dir.path())).unwrap();
        let core = Aperto::open(&data).unwrap();
        let options = StartOptions {
            runtime: "macOS".into(),
            program: "/bin/sleep".into(),
            args: vec!["30".into()],
            env: vec![],
            sandbox: None,
            flags: None,
            place: None,
            exit_code: None,
            stop: None,
        };
        start(&core, &core.game(ID).unwrap(), options).unwrap();
        let file = core.store.file().to_path_buf();
        let saved = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, "{\"version\": 1, \"games\": [").unwrap();
        core.sessions.stop(ID);
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!(latest(&core).outcome, Outcome::Running);
        std::fs::write(&file, saved).unwrap();
        assert_eq!(wait_until_finished(&core).outcome, Outcome::Stopped);
    }
}
