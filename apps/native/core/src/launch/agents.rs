//! Coding agents opened in a game's folder (spec: launch.md §13). Owner: launch.
//!
//! Each agent takes Aperto's notes about the game as added system instructions where it has a
//! flag for them, else as its first message. A task, such as fixing a failed launch, is the first
//! message; without one, the agent is asked to wait for the user.

use crate::Aperto;
use crate::error::{Result, anyhow, bail};
use crate::launch::{hooks, terminals};
use crate::model::{self, Agent, Game, Kind, PlaceApp};
use std::io::{Read as _, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// Known agents in detection order: (command, name).
pub const KNOWN: [(&str, &str); 10] = [
    ("claude", "Claude Code"),
    ("codex", "Codex"),
    ("pi", "Pi"),
    ("opencode", "OpenCode"),
    ("gemini", "Gemini CLI"),
    ("qwen", "Qwen Code"),
    ("copilot", "GitHub Copilot"),
    ("cursor-agent", "Cursor Agent"),
    ("amp", "Amp"),
    ("aider", "Aider"),
];

/// Last detected agents (cached 10 min), in [`Aperto::agents`].
#[derive(Debug, Default)]
pub struct AgentCache {
    pub list: Mutex<Vec<Agent>>,
    pub checked: Mutex<Option<Instant>>,
}

impl AgentCache {
    pub fn list(&self) -> Vec<Agent> {
        self.list.lock().unwrap().clone()
    }
}

/// The login shell, which knows the PATH and shell functions the user's terminal has. fish takes
/// different syntax, so zsh stands in for it.
fn agent_shell() -> String {
    let shell = hooks::login_shell();
    if shell.ends_with("/fish") { "/bin/zsh".into() } else { shell }
}

/// Asks the login shell which agents it can run (15 s timeout). Apps opened from Finder have a
/// bare PATH, so the shell is asked rather than Aperto's own PATH.
pub fn detect() -> Result<Vec<Agent>> {
    let names = KNOWN.map(|(id, _)| id).join(" ");
    let script = format!(
        "for c in {names}; do command -v \"$c\" >/dev/null 2>&1 && printf '__APERTO_AGENT__%s\\n' \"$c\"; done; exit 0"
    );
    let mut child = Command::new(agent_shell())
        .args(["-lic", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut stdout = child.stdout.take().expect("piped");
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stdout.read_to_string(&mut text);
        text
    });
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if child.try_wait()?.is_some() {
            break;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("The login shell did not answer within 15 seconds.");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // Interactive shells may print other things; only the markers count.
    static MARKER: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"__APERTO_AGENT__(\S+)").unwrap());
    let text = reader.join().unwrap_or_default();
    let found: Vec<&str> = MARKER.captures_iter(&text).map(|captures| captures.get(1).unwrap().as_str()).collect();
    Ok(KNOWN
        .iter()
        .filter(|(id, _)| found.contains(id))
        .map(|(id, name)| Agent { id: id.to_string(), name: name.to_string() })
        .collect())
}

/// Re-detects when the cache is older than 10 min and tells the app if the list changed.
pub fn refresh(core: &Aperto) -> Result<()> {
    {
        let mut checked = core.agents.checked.lock().unwrap();
        if checked.is_some_and(|at| at.elapsed() < Duration::from_secs(10 * 60)) {
            return Ok(());
        }
        *checked = Some(Instant::now());
    }
    let agents = detect().unwrap_or_else(|error| {
        log::warn!("Could not look for coding agents: {error:#}");
        Vec::new()
    });
    let changed = {
        let mut list = core.agents.list.lock().unwrap();
        let changed = *list != agents;
        *list = agents;
        changed
    };
    if changed {
        core.changed();
    }
    Ok(())
}

/// Opens an agent in the game's folder, told about the game (and, with `launch_id`, asked to fix
/// that failed launch).
pub fn open_agent(core: &Aperto, id: &str, agent: &str, launch_id: Option<&str>) -> Result<()> {
    let _lock = core.lock(id)?;
    let game = core.game(id)?;
    let terminal = terminals::terminal_for(core)?;
    let folder = terminals::game_folder(&game);
    let context = context(core, &game, &folder)?;
    let task = launch_id.map(|launch_id| fix_task(core, launch_id)).transpose()?;
    let script = agent_script(&core.data_dir, agent, &folder, &context, task.as_deref())?;
    terminals::run_script(&terminal.id, &script)
}

/// The agent's arguments for Aperto's notes and an optional first task.
fn agent_args(agent: &str, context: &str, task: Option<&str>) -> Option<Vec<String>> {
    let first = || {
        format!(
            "{context}\n\n{}",
            task.unwrap_or("Reply only with a one-line summary of the game, then wait for my request.")
        )
    };
    let with_task = |mut args: Vec<String>| {
        args.extend(task.map(String::from));
        args
    };
    Some(match agent {
        "claude" | "pi" => with_task(vec!["--append-system-prompt".into(), context.into()]),
        "codex" => with_task(vec![
            "-c".into(),
            format!("developer_instructions={}", serde_json::to_string(context).unwrap_or_default()),
        ]),
        "opencode" => vec!["--prompt".into(), first()],
        "gemini" | "qwen" | "copilot" => vec!["-i".into(), first()],
        "cursor-agent" => vec![first()],
        "amp" | "aider" => vec![],
        _ => return None,
    })
}

/// A shell word in single quotes.
fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// Writes a script that starts the agent in `folder` with Aperto's notes and an optional first
/// task, for a terminal to open. The agent runs in the user's interactive login shell, so shell
/// functions that wrap it still apply, and a shell stays open in the folder after it exits. The
/// script deletes itself.
fn agent_script(data_dir: &Path, agent: &str, folder: &Path, context: &str, task: Option<&str>) -> Result<PathBuf> {
    let args = agent_args(agent, context, task).ok_or_else(|| anyhow!("Aperto does not know this coding agent."))?;
    let script = data_dir.join("agent-launch").join(format!("{}.command", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(script.parent().expect("has a folder"))?;
    let command = std::iter::once(agent.to_string()).chain(args).map(|arg| quote(&arg)).collect::<Vec<_>>().join(" ");
    let text = format!(
        "#!/bin/sh
rm -f \"$0\"
cd {} || exit 1
shell=\"${{SHELL:-/bin/zsh}}\"
case \"$shell\" in */fish) shell=/bin/zsh ;; esac
\"$shell\" -lic '\"$@\"' aperto {command}
exec \"$shell\" -l
",
        quote(&folder.to_string_lossy())
    );
    std::fs::OpenOptions::new().write(true).create_new(true).mode(0o755).open(&script)?.write_all(text.as_bytes())?;
    Ok(script)
}

/// What an agent opened on a game is told first: where the game is, what kind it is, and how
/// Aperto starts it, so it can read logs and change files without asking.
fn context(core: &Aperto, game: &Game, folder: &Path) -> Result<String> {
    let library = core.library();
    let kind = game.kind();
    let exe = game.executable.as_deref().unwrap_or("null");
    let place = model::runs_in(Some(game), &library);
    let sikarugir = place.as_ref().is_some_and(|place| place.app == PlaceApp::Sikarugir);
    let how = if let Some(steam) = &game.steam {
        format!(
            "Windows game installed with Steam in the CrossOver bottle \"{}\". Play starts it through that bottle's Steam; the user can also have Aperto run {exe} in the bottle directly, like Run Command.",
            steam.bottle
        )
    } else {
        match kind {
            Kind::Windows if sikarugir => format!(
                "Windows game run through the Sikarugir wrapper ~/Applications/Sikarugir/{}.app, whose launcher and Info.plist set up its Wine engine and renderers: {exe}. Its Wine prefix is the wrapper's Contents/SharedSupport/prefix.",
                place.as_ref().map_or("", |place| place.name.as_str())
            ),
            Kind::Windows => format!(
                "Windows game run with CrossOver's wine in the bottle \"{}\", like Run Command: {exe}",
                place.as_ref().map_or("(none chosen)", |place| place.name.as_str())
            ),
            Kind::Mac => match model::steam_app(game) {
                Some(app) => format!(
                    "Mac app installed with Steam (app {app}). Play starts it through Steam with `open steam://run/{app}`; the user can also have Aperto open it directly with `open -W -n {exe}`."
                ),
                None => format!("Mac app, opened with `open -W -n {exe}`."),
            },
            Kind::Renpy => format!(
                "Ren'Py game, run with Aperto's own Ren'Py runtime from the launcher script {exe}. Saves are also in ~/Library/RenPy."
            ),
            Kind::Rgss => "RPG Maker XP–VX Ace game, run natively with mkxp-z.".into(),
            Kind::Nwjs => format!(
                "NW.js game (RPG Maker MV/MZ or similar), run with NW.js {} as `nw --user-data-dir={} {}`. Browser data, including localStorage saves, is in that user data folder.",
                game.runtime.as_deref().unwrap_or("(no runtime assigned)"),
                crate::store::owned_path(&core.data_dir, "browser-data", &game.id)?.display(),
                game.root
            ),
        }
    };
    let mut lines = vec![
        "You are helping with a game in the user's Aperto library. Aperto is a macOS app that launches games made for other platforms.".to_string(),
        format!("- Game: {}", game.name),
        format!("- Working directory: {}", folder.display()),
    ];
    if Path::new(&game.root) != folder {
        lines.push(format!("- Game root: {}", game.root));
    }
    lines.push(format!("- How it runs: {how}"));
    if kind.sandboxable() {
        let sandbox = if game.sandbox_on() {
            "on: no internet, no other programs, writes only to the game folder and its data"
        } else {
            "off"
        };
        lines.push(format!("- Aperto's sandbox: {sandbox}"));
    }
    if !game.flags.is_empty() {
        lines.push(format!("- Launch flags: {}", game.flags.join(" ")));
    }
    if let Some(update) = &game.update {
        lines.push(format!(
            "- Version: this copy {}, latest on F95zone {}",
            update.installed.as_deref().unwrap_or("unknown"),
            update.latest
        ));
    }
    if let Some(last) = library.launches.iter().find(|launch| launch.game_id == game.id) {
        let outcome = serde_json::to_value(last.outcome)
            .ok()
            .and_then(|value| value.as_str().map(String::from))
            .unwrap_or_default();
        let detail = if last.detail.is_empty() { String::new() } else { format!(": {}", last.detail) };
        lines.push(format!("- Last launch: {outcome}, {}{detail}", last.started_at));
    }
    let pages: Vec<String> = model::linked_sites(game, None)
        .into_iter()
        .filter_map(|site| {
            game.link(site).map(|link| format!("{}: {}", site.label(), model::source_url(site, &link.id)))
        })
        .collect();
    if !pages.is_empty() {
        lines.push(format!("- Pages: {}", pages.join(", ")));
    }
    let kind_part = match kind {
        Kind::Windows => {
            "\"bottle\" or \"wrapper\" chooses the CrossOver bottle or Sikarugir wrapper, and \"highResolution\" the bottle's Retina mode; "
        }
        Kind::Nwjs => "\"runtime\" is the NW.js version; ",
        _ => "",
    };
    lines.push(format!(
        "- Aperto's settings for this game: the entry with \"id\": \"{}\" in the \"games\" array of {}. \"flags\" holds the launch arguments, one array item each (a switch's value is the next item); {kind_part}\"sandbox\": false turns Aperto's sandbox off. Aperto reloads the file when it changes, and the next launch uses the new settings. Keep the JSON valid; Aperto keeps the version before its last write in library.json.previous.",
        game.id,
        core.store.file().display()
    ));
    if kind == Kind::Rgss {
        lines.push(format!(
            "- mkxp-z's settings for this game: {}",
            crate::store::owned_path(&core.data_dir, "mkxp-z/data", &game.id)?.display()
        ));
    }
    let saves = match kind {
        Kind::Renpy => " and ~/Library/RenPy",
        Kind::Windows if sikarugir => " or in the wrapper's drive_c user folders",
        Kind::Windows => " or in the bottle's drive_c user folders",
        _ => "",
    };
    lines.push(format!("- The game's own settings and saves are usually in its folder{saves}."));
    let running = if core.sessions.is_running(&game.id) {
        "yes; ask the user to close it in Aperto before changing its files"
    } else {
        "no"
    };
    lines.push(format!("- Running now: {running}"));
    Ok(lines.join("\n"))
}

/// Asks an agent to find out why a launch failed and fix it, with what ran, the error, and the
/// end of the output, which is usually where the error is.
fn fix_task(core: &Aperto, launch_id: &str) -> Result<String> {
    let launch = core
        .store
        .read(|library| library.launches.iter().find(|launch| launch.id == launch_id).cloned())
        .ok_or_else(|| anyhow!("This launch is no longer in the history."))?;
    let started = chrono::DateTime::parse_from_rfc3339(&launch.started_at)
        .map(|time| time.with_timezone(&chrono::Local).format("%-m/%-d/%Y, %-I:%M:%S %p").to_string())
        .unwrap_or_else(|_| launch.started_at.clone());
    let sandbox = if launch.sandboxed == Some(true) { " in Aperto's sandbox" } else { "" };
    let log = launch.log.trim();
    let tail: String = {
        let skip = log.chars().count().saturating_sub(6000);
        log.chars().skip(skip).collect()
    };
    let paragraphs = [
        format!("This game failed to launch on {started}, with {}{sandbox}. {}", launch.runtime, launch.detail),
        if launch.flags.is_empty() { String::new() } else { format!("Arguments:\n{}", launch.flags.join("\n")) },
        if log.is_empty() { "It printed no output.".into() } else { format!("End of its output:\n{tail}") },
        "Find out why it failed and fix it if you can, then tell me what you changed and how to try again. Ask me before deleting or replacing game files.".into(),
    ];
    Ok(paragraphs.into_iter().filter(|paragraph| !paragraph.is_empty()).collect::<Vec<_>>().join("\n\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn the_script_starts_the_agent_in_the_game_folder_with_the_notes_then_removes_itself() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let (bin, game) = (dir.path().join("bin"), dir.path().join("It's a [Game]"));
        std::fs::create_dir(&bin).unwrap();
        std::fs::create_dir(&game).unwrap();
        // A stand-in for Qwen Code that records where it ran and what it was given.
        let d = dir.path().display();
        std::fs::write(
            bin.join("qwen"),
            format!("#!/bin/sh\npwd > \"{d}/pwd\"\nprintf '%s\\n' \"$@\" > \"{d}/args\"\n"),
        )
        .unwrap();
        std::fs::set_permissions(bin.join("qwen"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let script = agent_script(dir.path(), "qwen", &game, "Game: It's \"quoted\"\nLine 2", None).unwrap();
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
        // The shell left open after the agent reads input; no input lets the script finish.
        let status =
            Command::new(&script).env("SHELL", "/bin/sh").env("PATH", path).stdin(Stdio::null()).status().unwrap();
        assert!(status.success());
        assert!(std::fs::read_to_string(dir.path().join("pwd")).unwrap().trim().ends_with("It's a [Game]"));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("args")).unwrap(),
            "-i\nGame: It's \"quoted\"\nLine 2\n\nReply only with a one-line summary of the game, then wait for my request.\n"
        );
        assert!(!script.exists());
        assert_eq!(
            agent_script(dir.path(), "unknown", &game, "", None).unwrap_err().to_string(),
            "Aperto does not know this coding agent."
        );
    }
}
