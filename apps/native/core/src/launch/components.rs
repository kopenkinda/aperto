//! Downloads Aperto keeps besides NW.js runtimes, and the library's disk use (spec: launch.md
//! §12). Owner: launch.

use crate::Aperto;
use crate::error::Result;
use crate::model::Kind;

/// What a component is needed by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComponentKind {
    Game(Kind),
    Epic,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Component {
    /// Path relative to the data folder, such as `renpy/8.5.2`.
    pub id: String,
    pub name: String,
    pub kind: ComponentKind,
    pub size: u64,
}

pub fn components(core: &Aperto) -> Result<Vec<Component>> {
    let _ = core;
    todo!("launch")
}

/// Removes a listed component; returns the new list.
pub fn remove_component(core: &Aperto, id: &str) -> Result<Vec<Component>> {
    let _ = (core, id);
    todo!("launch")
}

/// Bytes the games' folders take (`du -sk`).
pub fn library_size(core: &Aperto) -> Result<u64> {
    let _ = core;
    todo!("launch")
}
