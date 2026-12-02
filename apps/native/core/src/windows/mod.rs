//! Windows games: detection, CrossOver bottles, Sikarugir wrappers, Steam inside bottles, exe
//! icons, CodeWeavers ratings, and the Unity launch controls. Spec: spec/windows.md.
//! Owner: windows.

pub mod crossover;
pub mod detect;
pub mod exe_icon;
pub mod rating;
pub mod sikarugir;

use crate::model::{Engine, Game};

/// The engine of a Windows or Mac game, by the files its player ships (`UnityPlayer.dll` or
/// `<exe>_Data`; Mac `Contents/Frameworks/UnityPlayer.dylib`).
pub fn engine(game: &Game) -> Option<Engine> {
    let _ = game;
    todo!("windows")
}
