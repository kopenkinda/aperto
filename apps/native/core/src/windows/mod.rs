//! Windows games: detection, CrossOver bottles, Sikarugir wrappers, Steam inside bottles, exe
//! icons, CodeWeavers ratings, and the Unity launch controls. Spec: spec/windows.md.
//! Owner: windows.

pub mod crossover;
pub mod detect;
pub mod exe_icon;
pub mod rating;
pub mod sikarugir;

use crate::error::{Result, bail, ensure};
use crate::model::{Engine, Game, Kind, Place};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The engine of a Windows or Mac game, by the files its player ships (`UnityPlayer.dll` or
/// `<exe>_Data`; Mac `Contents/Frameworks/UnityPlayer.dylib`).
pub fn engine(game: &Game) -> Option<Engine> {
    let root = Path::new(&game.root);
    let unity = match (game.kind(), &game.executable) {
        (Kind::Windows, Some(executable)) => {
            let stem = Path::new(executable).file_stem().unwrap_or_default().to_string_lossy();
            root.join("UnityPlayer.dll").exists() || root.join(format!("{stem}_Data")).exists()
        }
        (Kind::Mac, _) => root.join("Contents/Frameworks/UnityPlayer.dylib").exists(),
        _ => false,
    };
    unity.then_some(Engine::Unity)
}

/// `Game` for `Game.exe` (any case), else `None`.
fn exe_stem(name: &str) -> Option<&str> {
    let at = name.len().checked_sub(4).filter(|&at| name.is_char_boundary(at))?;
    name[at..].eq_ignore_ascii_case(".exe").then(|| &name[..at])
}

/// Lowercase ASCII letters and digits only, to compare an executable's name with a game's.
fn letters(text: &str) -> String {
    text.to_lowercase().chars().filter(|c| c.is_ascii_alphanumeric()).collect()
}

/// The game's .exe, which must still be there to run it.
fn executable(game: &Game) -> Result<PathBuf> {
    match &game.executable {
        Some(executable) if Path::new(executable).exists() => Ok(PathBuf::from(executable)),
        _ => bail!("The game's executable is missing. Locate the game folder again."),
    }
}

/// The running games, other than `game`, that started in `place`, in library order.
fn sharing(core: &crate::Aperto, game: &Game, place: &Place) -> Vec<Game> {
    let others = core.sessions.others_in(place, &game.id);
    core.store.read(|library| library.games.iter().filter(|other| others.contains(&other.id)).cloned().collect())
}

/// `ps -axo <columns>` output. Stdout is a pipe, not a TTY, so BSD ps does not truncate commands.
pub(crate) fn ps(columns: &str) -> Result<String> {
    let output = Command::new("/bin/ps").args(["-axo", columns]).stderr(Stdio::null()).output()?;
    ensure!(output.status.success(), "ps exited with {}", output.status);
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Starts a program on its own with its output ignored; a thread reaps it when it ends.
fn spawn_detached(mut command: Command) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    let mut child =
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0).spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}
