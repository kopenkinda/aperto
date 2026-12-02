//! The `sandbox-exec` profile games run in (spec: launch.md §6, exact profile text). Owner: launch.

use std::path::PathBuf;

/// Folders a sandboxed game may run from, read, and write (temp and fonts are added).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SandboxPaths {
    pub run: Vec<PathBuf>,
    pub read: Vec<PathBuf>,
    pub write: Vec<PathBuf>,
}

/// The profile text for these (already resolved) write folders.
pub fn profile(paths: &SandboxPaths) -> String {
    let _ = paths;
    todo!("launch")
}

/// `/usr/bin/sandbox-exec -p <profile> -D …` wrapping `program args`: `(program, args)`.
pub fn command(paths: &SandboxPaths, program: &std::path::Path, args: &[String]) -> (PathBuf, Vec<String>) {
    let _ = (paths, program, args);
    todo!("launch")
}
