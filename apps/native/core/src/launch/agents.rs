//! Coding agents opened in a game's folder (spec: launch.md §13). Owner: launch.

use crate::Aperto;
use crate::error::Result;
use crate::model::Agent;
use std::sync::Mutex;
use std::time::Instant;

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

/// Asks the login shell which agents it can run (15 s timeout).
pub fn detect() -> Result<Vec<Agent>> {
    todo!("launch")
}

/// Re-detects when the cache is older than 10 min and tells the app if the list changed.
/// STARTUP PATH: a no-op until the launch builder implements it.
pub fn refresh(core: &Aperto) -> Result<()> {
    let _ = core;
    Ok(())
}

/// Opens an agent in the game's folder, told about the game (and, with `launch_id`, asked to fix
/// that failed launch).
pub fn open_agent(core: &Aperto, id: &str, agent: &str, launch_id: Option<&str>) -> Result<()> {
    let _ = (core, id, agent, launch_id);
    todo!("launch")
}
