//! The `sandbox-exec` profile games run in (spec: launch.md §6, exact profile text). Owner: launch.
//!
//! A sandboxed game gets no internet besides this Mac, cannot start other programs or script other
//! apps, cannot read personal files in the home folder, and writes only to its own folders and
//! temporary files.

use std::path::{Path, PathBuf};

/// Folders a sandboxed game may run from, read, and write (temp and fonts are added).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SandboxPaths {
    pub run: Vec<PathBuf>,
    pub read: Vec<PathBuf>,
    pub write: Vec<PathBuf>,
}

/// Files Finder would run or install when opened. A game asking macOS to open one would run it
/// outside the sandbox, so it may not create them at all.
const LAUNCHABLE: [&str; 24] = [
    "app",
    "command",
    "tool",
    "terminal",
    "workflow",
    "action",
    "scpt",
    "scptd",
    "applescript",
    "osax",
    "pkg",
    "mpkg",
    "dmg",
    "fileloc",
    "inetloc",
    "webloc",
    "prefPane",
    "kext",
    "plugin",
    "bundle",
    "framework",
    "dylib",
    "so",
    "jar",
];

/// The profile text for these (already resolved) folders.
///
/// macOS checks each rule against the operation it names, so an allow only lifts a deny of the
/// same operation: reads are denied and allowed as `file-read-data`, writes as `file-write*`.
pub fn profile(paths: &SandboxPaths) -> String {
    let params = |prefix: &str, list: &[PathBuf]| {
        (0..list.len()).map(|index| format!("(subpath (param \"{prefix}{index}\"))")).collect::<Vec<_>>().join(" ")
    };
    let run = params("RUN", &paths.run);
    format!(
        "(version 1)
(allow default)
(deny network-outbound (remote ip))
(allow network-outbound (remote ip \"localhost:*\"))
(deny process-exec)
(allow process-exec {run})
(deny appleevent-send)
(deny file-read-data (subpath (param \"HOME\")))
(allow file-read-data {run} {} {})
(deny file-write*)
{}
",
        params("READ", &paths.read),
        params("WRITE", &paths.write),
        writes(&paths.write),
    )
}

/// Lets the game write each folder, but not create launchable files in it. The launchable rule
/// looks only below the folder, so a game kept inside an app bundle, such as an NW.js game in
/// `Game.app`, can still write its saves. The last matching rule wins, so folders go from the
/// outermost in and the innermost folder holding a path decides.
fn writes(folders: &[PathBuf]) -> String {
    let mut folders: Vec<String> = folders.iter().map(|folder| folder.to_string_lossy().into_owned()).collect();
    folders.sort_by_key(|folder| folder.encode_utf16().count());
    // macOS matches extensions without regard to case, so the rule does too (`Run.Command`).
    let launchable = LAUNCHABLE
        .iter()
        .map(|extension| {
            extension
                .chars()
                .map(|c| format!("[{}{}]", c.to_ascii_lowercase(), c.to_ascii_uppercase()))
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("|");
    folders
        .iter()
        .map(|folder| {
            format!(
                "(allow file-write* (subpath \"{}\"))\n(deny file-write* (regex #\"^{}/.*\\.({launchable})(/|$)\"))",
                quote(folder),
                escape(folder)
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A path as a sandbox string.
fn quote(folder: &str) -> String {
    folder.replace('\\', "\\\\").replace('"', "\\\"")
}

/// A path as a literal in a sandbox regex.
fn escape(folder: &str) -> String {
    let mut escaped = String::with_capacity(folder.len());
    for c in folder.chars() {
        if "\\^$.|?*+()[]{}\"".contains(c) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

/// The real path (the sandbox compares real paths), else the absolute one.
fn resolve(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()))
}

/// `/usr/bin/sandbox-exec -p <profile> -D …` wrapping `program args`: `(program, args)`.
pub fn command(paths: &SandboxPaths, program: &Path, args: &[String]) -> (PathBuf, Vec<String>) {
    let home = crate::store::home();
    let resolved = |list: &[PathBuf]| list.iter().map(|path| resolve(path)).collect::<Vec<_>>();
    let temp = std::env::temp_dir();
    let resolved = SandboxPaths {
        run: resolved(&paths.run),
        read: resolved(&[paths.read.clone(), vec![home.join("Library/Fonts")]].concat()),
        // The per-user temporary and cache folders sit side by side under one parent.
        write: resolved(
            &[
                paths.write.clone(),
                vec![temp.parent().unwrap_or(&temp).to_path_buf(), "/private/tmp".into(), "/dev".into()],
            ]
            .concat(),
        ),
    };
    let mut command =
        vec!["-p".to_string(), profile(&resolved), "-D".into(), format!("HOME={}", resolve(&home).display())];
    for (prefix, list) in [("RUN", &resolved.run), ("READ", &resolved.read), ("WRITE", &resolved.write)] {
        for (index, path) in list.iter().enumerate() {
            command.push("-D".into());
            command.push(format!("{prefix}{index}={}", path.display()));
        }
    }
    command.push(program.to_string_lossy().into_owned());
    command.extend(args.iter().cloned());
    (PathBuf::from("/usr/bin/sandbox-exec"), command)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn profile_lists_each_folder_as_a_parameter_and_orders_writes_outermost_first() {
        let text = profile(&SandboxPaths {
            run: vec!["/r".into()],
            read: vec![],
            write: vec!["/a/b \"c\"".into(), "/a".into()],
        });
        assert!(text.starts_with("(version 1)\n(allow default)\n"));
        assert!(text.contains("(allow process-exec (subpath (param \"RUN0\")))\n"));
        assert!(text.contains(
            "(allow file-read-data (subpath (param \"RUN0\"))  (subpath (param \"WRITE0\")) (subpath (param \"WRITE1\")))\n"
        ));
        let outer = text.find("(allow file-write* (subpath \"/a\"))").unwrap();
        let inner = text.find("(allow file-write* (subpath \"/a/b \\\"c\\\"\"))").unwrap();
        assert!(outer < inner);
        assert!(text.contains("(regex #\"^/a/b \\\"c\\\"/.*\\.([aA][pP][pP]|"));
        assert!(text.ends_with("(/|$)\"))\n"));
    }

    fn run_sandboxed(write: &Path, script: &str) -> String {
        let (program, args) = command(
            &SandboxPaths { run: vec!["/bin".into()], read: vec![], write: vec![write.to_path_buf()] },
            Path::new("/bin/sh"),
            &["-c".to_string(), script.to_string()],
        );
        let output = Command::new(program).args(args).output().unwrap();
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_game_writes_its_folder_but_cannot_start_programs_or_touch_personal_files() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("game");
        std::fs::create_dir(&game).unwrap();
        let home = crate::store::home();
        let outside = home.join(format!(".aperto-sandbox-test-{}", std::process::id()));
        let g = game.display();
        let script = [
            format!("echo saved > \"{g}/save.txt\""),
            format!("echo escaped > \"{}\" 2>/dev/null && echo wrote-home", outside.display()),
            format!("echo x > \"{g}/run.command\" 2>/dev/null && echo wrote-launchable"),
            format!("echo x > \"{g}/Run.Command\" 2>/dev/null && echo wrote-launchable-upper"),
            "/usr/bin/true 2>/dev/null && echo ran-program".into(),
            format!("ls \"{}\" >/dev/null 2>&1 && echo listed-home", home.display()),
            "echo done".into(),
        ]
        .join("; ");
        let output = run_sandboxed(&game, &script);
        let _ = std::fs::remove_file(&outside);
        assert_eq!(output, "done");
        assert_eq!(std::fs::read_to_string(game.join("save.txt")).unwrap(), "saved\n");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_game_inside_an_app_bundle_saves_but_cannot_create_apps() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("Game [MacOS]/Game.app/Contents/Resources/app.nw");
        std::fs::create_dir_all(game.join("save")).unwrap();
        let g = game.display();
        let script = format!(
            "echo saved > \"{g}/save/config.rpgsave\"; mkdir \"{g}/Other.app\" 2>/dev/null && echo wrote-launchable; echo done"
        );
        assert_eq!(run_sandboxed(&game, &script), "done");
        assert_eq!(std::fs::read_to_string(game.join("save/config.rpgsave")).unwrap(), "saved\n");
    }
}
