//! Icons and banners: downloading, converting, display images, custom copies (spec:
//! metadata.md §7, model-storage.md §4). Owner: meta.
//!
//! To set an image, write the user's original to the artwork copy and put
//! `store::inline_image(display_png, "png")` in `artwork`/`banner` inside `store.update`; the
//! store writes `<name>-display.png` and stores its address.

use crate::Aperto;
use crate::error::Result;
use crate::model::Slot;
use std::path::{Path, PathBuf};

/// Where a new image comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArtworkSource {
    File(PathBuf),
    Url(String),
}

/// Downloads an image (http/https, ≤ 24 MB) to a temp file named by its type.
pub fn download_image(url: &str) -> Result<PathBuf> {
    let _ = url;
    todo!("meta")
}

/// The file as png/jpg/webp, converting others (AVIF, HEIC, ICO, …) with `sips`; `None` when unreadable.
pub fn readable_image(file: &Path) -> Option<PathBuf> {
    let _ = file;
    todo!("meta")
}

/// PNG bytes scaled to fit the slot's display size (never upscaled).
pub fn display_image(file: &Path, slot: Slot) -> Result<Vec<u8>> {
    let _ = (file, slot);
    todo!("meta")
}

/// "Change icon"/"Change banner": keeps the original in the artwork copy and sets the image
/// (icons also set `customIcon`).
pub fn set_artwork(core: &Aperto, id: &str, slot: Slot, source: ArtworkSource) -> Result<()> {
    let _ = (core, id, slot, source);
    todo!("meta")
}

pub fn clear_banner(core: &Aperto, id: &str) -> Result<()> {
    let _ = (core, id);
    todo!("meta")
}

/// "Use the original icon": the game's own icon again (exe icon for Windows games).
pub fn reset_icon(core: &Aperto, id: &str) -> Result<()> {
    let _ = (core, id);
    todo!("meta")
}

/// An icon source found by a scan (`.exe`, `.icns`, image) as a display data URL; `None` on failure.
pub fn import_icon(source: &Path) -> Option<String> {
    let _ = source;
    todo!("meta")
}
