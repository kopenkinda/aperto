//! Aperto's macOS app: GPUI views over aperto-core. A library target so `tests/` can drive the
//! views headlessly (gpui-cookbook.md §16). Module ownership: `.scratch/rewrite/CONTRACT.md`.

pub mod platform;
pub mod prefs;
pub mod state;
pub mod theme;
pub mod ui;
pub mod window;
