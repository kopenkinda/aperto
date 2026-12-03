//! Icons and banners: downloading, converting, display images, custom copies (spec:
//! metadata.md §7, model-storage.md §4). Owner: meta.
//!
//! To set an image, write the user's original to the artwork copy and put
//! `store::inline_image(display_png, "png")` in `artwork`/`banner` inside `store.update`; the
//! store writes `<name>-display.png` and stores its address.

use super::linking::listed_mut;
use crate::Aperto;
use crate::error::{Context, Result, anyhow, bail};
use crate::model::{Game, Kind, Slot};
use crate::store::{artwork_copy, atomic_write, inline_image};
use crate::{net, scan, windows};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// Where a new image comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArtworkSource {
    File(PathBuf),
    Url(String),
}

const MAX_BYTES: u64 = 24 * 1024 * 1024;
const UNREADABLE_FILE: &str = "This file could not be read as an image.";

/// The extension for PNG, JPEG or WebP data, judged by its first bytes.
fn image_extension(data: &[u8]) -> Option<&'static str> {
    match data {
        [0x89, b'P', b'N', b'G', ..] => Some("png"),
        [0xff, 0xd8, 0xff, ..] => Some("jpg"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("webp"),
        _ => None,
    }
}

/// A file's extension, lowercase, `jpeg` as `jpg`.
fn extension(file: &Path) -> String {
    let extension = file.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    if extension == "jpeg" { "jpg".into() } else { extension }
}

fn temporary(prefix: &str, extension: &str) -> PathBuf {
    std::env::temp_dir().join(format!("{prefix}-{}.{extension}", uuid::Uuid::new_v4()))
}

/// Downloads an image (http/https, ≤ 24 MB) to a temp file named by its type.
pub fn download_image(url: &str) -> Result<PathBuf> {
    let url = url::Url::parse(url.trim())
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
        .ok_or_else(|| anyhow!("Enter a full image address, starting with https://."))?;
    const FAILED: &str = "The image could not be downloaded. Check the address and your connection.";
    let mut response = match net::agent(Duration::from_secs(30)).get(url.as_str()).call() {
        Ok(response) => response,
        Err(ureq::Error::StatusCode(status)) => bail!("The image server returned HTTP {status}."),
        Err(error) => return Err(anyhow!(error).context(FAILED)),
    };
    if !response.status().is_success() {
        bail!("The image server returned HTTP {}.", response.status().as_u16());
    }
    let data = match response.body_mut().with_config().limit(MAX_BYTES).read_to_vec() {
        Ok(data) => data,
        Err(ureq::Error::BodyExceedsLimit(_)) => bail!("The image is larger than 24 MB."),
        Err(error) => return Err(anyhow!(error).context(FAILED)),
    };
    if data.is_empty() {
        bail!("The image server sent an empty response.");
    }
    let file = temporary("aperto-artwork", image_extension(&data).unwrap_or("download"));
    fs::write(&file, data).context(FAILED)?;
    Ok(file)
}

/// The file as png/jpg/webp, converting others (AVIF, HEIC, ICO, …) with `sips`; `None` when unreadable.
/// A converted file is a new temp file the caller removes.
pub fn readable_image(file: &Path) -> Option<PathBuf> {
    let mut head = Vec::with_capacity(16);
    fs::File::open(file).ok()?.take(16).read_to_end(&mut head).ok()?;
    if image_extension(&head).is_some_and(|sniffed| sniffed == extension(file)) {
        return Some(file.to_path_buf());
    }
    // Such as the AVIF some servers send even for `.jpeg` addresses.
    let output = temporary("aperto-artwork", "png");
    if sips(&["-s", "format", "png"], file, &output) {
        return Some(output);
    }
    let _ = fs::remove_file(&output);
    None
}

fn sips(options: &[&str], file: &Path, output: &Path) -> bool {
    Command::new("/usr/bin/sips")
        .args(options)
        .arg(file)
        .arg("--out")
        .arg(output)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
        && output.is_file()
}

/// PNG bytes scaled to fit the slot's display size (never upscaled).
pub fn display_image(file: &Path, slot: Slot) -> Result<Vec<u8>> {
    let readable = matches!(extension(file).as_str(), "png" | "jpg" | "webp")
        && fs::metadata(file).is_ok_and(|info| info.len() <= MAX_BYTES);
    if !readable {
        bail!(UNREADABLE_FILE);
    }
    let decoded = image::ImageReader::open(file)
        .and_then(|reader| reader.with_guessed_format())
        .map_err(image::ImageError::from)
        .and_then(|reader| reader.decode())
        .context(UNREADABLE_FILE)?;
    let max = slot.display_size() as f64;
    let (width, height) = (decoded.width() as f64, decoded.height() as f64);
    let ratio = (max / width).min(max / height).min(1.0);
    let image = if ratio < 1.0 {
        let size = |side: f64| ((side * ratio).round() as u32).max(1);
        decoded.resize_exact(size(width), size(height), image::imageops::FilterType::Lanczos3)
    } else {
        decoded
    };
    let mut png = Vec::new();
    image.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).context(UNREADABLE_FILE)?;
    Ok(png)
}

/// "Change icon"/"Change banner": keeps the original in the artwork copy and sets the image
/// (icons also set `customIcon`).
pub fn set_artwork(core: &Aperto, id: &str, slot: Slot, source: ArtworkSource) -> Result<()> {
    let _lock = core.lock(id)?;
    let game = core.game(id)?;
    save_image(core, &game, slot, source)
}

/// [`set_artwork`] without the per-game lock, for linking and Find tags.
pub(super) fn save_image(core: &Aperto, game: &Game, slot: Slot, source: ArtworkSource) -> Result<()> {
    let (file, download) = match source {
        ArtworkSource::File(file) => (file, false),
        ArtworkSource::Url(url) => (download_image(&url)?, true),
    };
    let readable = readable_image(&file);
    let result = (|| {
        let Some(readable) = &readable else {
            bail!(if download { "The address does not point to an image." } else { UNREADABLE_FILE });
        };
        let display = display_image(readable, slot)?;
        save_copy(core, game, slot, Some(readable))?;
        core.store.update(|library| {
            let current = listed_mut(library, &game.id)?;
            current.set_image(slot, Some(inline_image(&display, "png")));
            if slot == Slot::Icon {
                current.custom_icon = Some(true);
            }
            Ok(())
        })
    })();
    if download {
        let _ = fs::remove_file(&file);
    }
    if let Some(readable) = readable.filter(|readable| *readable != file) {
        let _ = fs::remove_file(readable);
    }
    result
}

/// Keeps a copy of custom artwork beside the game; `None` only removes the copy.
fn save_copy(core: &Aperto, game: &Game, slot: Slot, source: Option<&Path>) -> Result<()> {
    let (folder, name) = artwork_copy(game, slot, &core.data_dir)?;
    let kept = source.map(extension);
    for stale in ["png", "jpg", "webp"] {
        if kept.as_deref() != Some(stale) {
            let _ = fs::remove_file(folder.join(format!("{name}.{stale}")));
        }
    }
    if let (Some(source), Some(kept)) = (source, kept) {
        atomic_write(&folder.join(format!("{name}.{kept}")), &fs::read(source)?, 0o644, None)?;
    }
    Ok(())
}

pub fn clear_banner(core: &Aperto, id: &str) -> Result<()> {
    let _lock = core.lock(id)?;
    let game = core.game(id)?;
    save_copy(core, &game, Slot::Banner, None)?;
    core.store.update(|library| {
        listed_mut(library, id)?.banner = None;
        Ok(())
    })
}

/// "Use the original icon": the game's own icon again (exe icon for Windows games).
pub fn reset_icon(core: &Aperto, id: &str) -> Result<()> {
    let _lock = core.lock(id)?;
    let game = core.game(id)?;
    let folder = Path::new(&game.folder);
    let source = if game.kind() == Kind::Windows {
        game.executable.as_ref().map(PathBuf::from)
    } else {
        scan::detect_game(folder)
            .or_else(|| scan::detect::inspect_root(folder, Path::new(&game.root)).ok())
            .and_then(|candidate| candidate.artwork)
    };
    let artwork = source.and_then(|source| import_icon(&source));
    save_copy(core, &game, Slot::Icon, None)?;
    core.store.update(|library| {
        let current = listed_mut(library, id)?;
        current.artwork = artwork;
        current.custom_icon = Some(false);
        Ok(())
    })
}

/// An icon source found by a scan (`.exe`, `.icns`, image) as a display data URL; `None` on failure.
pub fn import_icon(source: &Path) -> Option<String> {
    let png = match extension(source).as_str() {
        "exe" => {
            let icon = windows::exe_icon::extract_icon(source)?;
            let readable = readable_image(&icon);
            let png = readable.as_deref().and_then(|readable| display_image(readable, Slot::Icon).ok());
            let _ = fs::remove_file(&icon);
            if let Some(readable) = readable.filter(|readable| *readable != icon) {
                let _ = fs::remove_file(readable);
            }
            png
        }
        "icns" => {
            let output = temporary("aperto-icon", "png");
            let png = sips(&["-s", "format", "png", "-Z", "512"], source, &output)
                .then(|| display_image(&output, Slot::Icon).ok())
                .flatten();
            let _ = fs::remove_file(&output);
            png
        }
        _ => display_image(source, Slot::Icon).ok(),
    };
    png.map(|png| inline_image(&png, "png"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model;

    const ID: &str = "0c7b4a4e-7d2b-4e43-9c41-3f1f2a6b9d10";

    #[test]
    fn keeps_a_chosen_image_in_the_game_folder_and_clears_the_banner() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("The Quiet Valley");
        fs::create_dir_all(&folder).unwrap();
        let core = Aperto::open(&dir.path().join("data")).unwrap();
        core.store
            .update(|library| {
                library.games.push(Game {
                    id: ID.into(),
                    folder: folder.to_string_lossy().into(),
                    root: folder.to_string_lossy().into(),
                    name: "The Quiet Valley".into(),
                    added_at: model::now_iso(),
                    ..Game::default()
                });
                Ok(())
            })
            .unwrap();
        let picked = dir.path().join("picked.png");
        image::RgbImage::new(3000, 1000).save(&picked).unwrap();
        let saved = |name: &str| folder.join(".aperto").join(name);

        set_artwork(&core, ID, Slot::Icon, ArtworkSource::File(picked.clone())).unwrap();
        assert_eq!(fs::read(saved("icon.png")).unwrap(), fs::read(&picked).unwrap());
        let game = core.game(ID).unwrap();
        assert!(game.artwork.as_deref().unwrap().starts_with(&format!("aperto-image://{ID}/icon.png?v=")));
        assert_eq!(game.custom_icon, Some(true));
        let display = image::open(saved("icon-display.png")).unwrap();
        assert_eq!((display.width(), display.height()), (900, 300));

        set_artwork(&core, ID, Slot::Banner, ArtworkSource::File(picked.clone())).unwrap();
        assert!(saved("banner.png").exists());
        let text = dir.path().join("notes.png");
        fs::write(&text, "not an image").unwrap();
        let error = set_artwork(&core, ID, Slot::Banner, ArtworkSource::File(text)).unwrap_err();
        assert_eq!(error.to_string(), "This file could not be read as an image.");

        clear_banner(&core, ID).unwrap();
        assert!(!saved("banner.png").exists());
        assert!(!saved("banner-display.png").exists());
        assert_eq!(core.game(ID).unwrap().banner, None);
        assert!(saved("icon.png").exists());
    }
}
