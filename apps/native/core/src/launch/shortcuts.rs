//! `aperto://play/<id>` links and Spotlight shortcuts (spec: launch.md §10), and the
//! `f95zone-library://thread/<id>` links of F95zone's "Open in F95zone Library" buttons, which
//! Aperto answers because the official app has no macOS build. Owner: launch.

use crate::Aperto;
use crate::error::Result;
use crate::launch::run_tool;
use std::fs;
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// `aperto://play/<id>`.
pub fn play_link(id: &str) -> String {
    format!("aperto://play/{id}")
}

/// The game id of a play link (trailing slash allowed, case-insensitive, UUID only).
pub fn parse_link(url: &str) -> Option<String> {
    static LINK: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(?i)^aperto://play/([a-f0-9-]{36})/?$").unwrap());
    LINK.captures(url.trim()).map(|captures| captures[1].to_lowercase())
}

/// The thread id of an F95zone Library link (`f95zone-library://thread/<id>`, trailing slash
/// or query allowed). Other links under that scheme are logged and ignored.
pub fn parse_f95_link(url: &str) -> Option<String> {
    static LINK: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(?i)^f95zone-library://thread/([0-9]+)/?(?:[?#].*)?$").unwrap());
    let url = url.trim();
    let id = LINK.captures(url).map(|captures| captures[1].to_string());
    if id.is_none() && url.to_lowercase().starts_with("f95zone-library:") {
        log::warn!("Ignoring an F95zone Library link Aperto doesn't know: {url}");
    }
    id
}

/// Makes `~/Applications/Aperto Games/<name>.app` that opens the play link; returns its path
/// (the app reveals it in Finder). Spotlight, Launchpad, and Raycast list that folder.
pub fn create_shortcut(core: &Aperto, id: &str) -> Result<PathBuf> {
    let _lock = core.lock(id)?;
    let game = core.game(id)?;
    let icon = game
        .artwork
        .as_deref()
        .and_then(|address| crate::store::image_file(address, &game, &core.data_dir))
        .filter(|file| file.exists());
    write_shortcut(&crate::store::home().join("Applications/Aperto Games"), &game.id, &game.name, icon.as_deref())
}

/// Makes a small app named after the game that starts it through Aperto, with the game's icon
/// when there is one. Its executable is a script, which macOS runs without a signature; opening
/// the link in the background leaves Aperto's window where it is. Replaces an earlier shortcut
/// of the same name.
fn write_shortcut(folder: &Path, id: &str, name: &str, icon: Option<&Path>) -> Result<PathBuf> {
    let file_name = name.replace(['/', ':'], "-");
    let file_name = file_name.trim_start_matches('.').trim();
    let file_name = if file_name.is_empty() { "Game" } else { file_name };
    let app = folder.join(format!("{file_name}.app"));
    let _ = fs::remove_dir_all(&app);
    fs::create_dir_all(app.join("Contents/MacOS"))?;
    fs::create_dir_all(app.join("Contents/Resources"))?;
    let has_icon = icon.is_some_and(|icon| to_icns(icon, &app.join("Contents/Resources/icon.icns")).is_ok());
    let escape =
        |text: &str| text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    let icon_key = if has_icon { "<key>CFBundleIconFile</key><string>icon</string>" } else { "" };
    fs::write(
        app.join("Contents/Info.plist"),
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>{}</string>
  <key>CFBundleDisplayName</key><string>{}</string>
  <key>CFBundleIdentifier</key><string>com.aperto.shortcut.{id}</string>
  <key>CFBundleExecutable</key><string>play</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>1.0</string>
  {icon_key}
  <key>LSUIElement</key><true/>
</dict>
</plist>
"#,
            escape(file_name),
            escape(name)
        ),
    )?;
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o755)
        .open(app.join("Contents/MacOS/play"))?
        .write_all(format!("#!/bin/sh\nexec /usr/bin/open -g \"{}\"\n", play_link(id)).as_bytes())?;
    Ok(app)
}

/// Converts an image to a macOS icon at every size the icon format holds.
fn to_icns(image: &Path, icns: &Path) -> Result<()> {
    let temp = tempfile::Builder::new().prefix("aperto-shortcut-").tempdir()?;
    let iconset = temp.path().join("icon.iconset");
    fs::create_dir(&iconset)?;
    for points in [16, 32, 128, 256, 512] {
        for scale in [1, 2] {
            let pixels = (points * scale).to_string();
            let suffix = if scale == 2 { "@2x" } else { "" };
            let out = iconset.join(format!("icon_{points}x{points}{suffix}.png"));
            run_tool(
                "/usr/bin/sips",
                &[
                    "-s",
                    "format",
                    "png",
                    "-z",
                    &pixels,
                    &pixels,
                    &image.to_string_lossy(),
                    "--out",
                    &out.to_string_lossy(),
                ],
            )?;
        }
    }
    run_tool("/usr/bin/iconutil", &["-c", "icns", &iconset.to_string_lossy(), "-o", &icns.to_string_lossy()])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "00000000-0000-4000-8000-000000000001";

    #[test]
    fn reads_play_links_only() {
        assert_eq!(parse_link(&play_link(ID)).as_deref(), Some(ID));
        assert_eq!(parse_link(&format!(" APERTO://play/{}/ ", ID.to_uppercase())).as_deref(), Some(ID));
        assert_eq!(parse_link("aperto://play/not-a-game"), None);
        assert_eq!(parse_link(&format!("https://example.com/play/{ID}")), None);
    }

    #[test]
    fn reads_f95zone_thread_links_only() {
        assert_eq!(parse_f95_link("f95zone-library://thread/234261").as_deref(), Some("234261"));
        assert_eq!(parse_f95_link("f95zone-library://thread/234261/").as_deref(), Some("234261"));
        assert_eq!(parse_f95_link("f95zone-library://thread/234261?from=site").as_deref(), Some("234261"));
        for garbage in ["f95zone-library://thread/abc", "f95zone-library://game/234261", "aperto://thread/234261"] {
            assert_eq!(parse_f95_link(garbage), None, "{garbage}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn makes_an_app_that_opens_the_play_link_with_the_game_icon() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        // A 1×1 PNG, which sips scales up to every icon size.
        let png = base64::Engine::decode(
            &base64::engine::general_purpose::STANDARD,
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==",
        )
        .unwrap();
        let icon = dir.path().join("icon.png");
        fs::write(&icon, png).unwrap();
        let app = write_shortcut(dir.path(), ID, "Fallout: New Vegas", Some(&icon)).unwrap();
        assert_eq!(app.file_name().unwrap(), "Fallout- New Vegas.app");
        let script = app.join("Contents/MacOS/play");
        assert!(fs::read_to_string(&script).unwrap().contains(&format!("open -g \"aperto://play/{ID}\"")));
        assert_eq!(fs::metadata(&script).unwrap().permissions().mode() & 0o111, 0o111);
        let plist = fs::read_to_string(app.join("Contents/Info.plist")).unwrap();
        assert!(plist.contains("<key>CFBundleDisplayName</key><string>Fallout: New Vegas</string>"));
        assert!(plist.contains("<key>CFBundleIconFile</key><string>icon</string>"));
        assert!(fs::metadata(app.join("Contents/Resources/icon.icns")).unwrap().len() > 0);
    }
}
