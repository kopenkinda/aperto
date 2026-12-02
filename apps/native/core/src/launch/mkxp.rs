//! mkxp-z for RPG Maker XP–VX Ace games: downloads and per-launch settings (spec: launch.md
//! §4.2). Owner: launch. Keep test runs isolated: the data path must stay inside the data folder.

use crate::Aperto;
use crate::error::{Context as _, Result, anyhow, bail};
use crate::launch::remote::remote_archive;
use crate::stores::remote_zip::extract_zip;
use crate::task::Cancel;
use std::path::{Component, Path, PathBuf};
use std::sync::{Condvar, LazyLock, Mutex};
use std::time::Duration;

/// A prepared mkxp-z launch. Call [`MkxpLaunch::started`] once the process started (or failed),
/// which hands the shared `mkxp.json` to the next launch.
pub struct MkxpLaunch {
    pub app: PathBuf,
    pub executable: PathBuf,
    /// Extra folders the sandbox lets it read (app, Kawariki, RTP).
    pub read: Vec<PathBuf>,
    /// The game's mkxp-z data folder (sandbox write).
    pub data: PathBuf,
    turn: Turn,
}

impl MkxpLaunch {
    /// Gives the game three seconds to read its settings before the next launch writes its own.
    pub fn started(self) {
        let turn = self.turn;
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(3));
            drop(turn);
        });
    }
}

/// mkxp-z reads its settings only from inside its app bundle, so launches take turns writing them,
/// first come first served. A turn ends when dropped.
struct Turn;

static TURNS: Mutex<(u64, u64)> = Mutex::new((0, 0));
static TURN_ENDED: Condvar = Condvar::new();

impl Turn {
    fn take() -> Turn {
        let mut turns = TURNS.lock().unwrap();
        let mine = turns.0;
        turns.0 += 1;
        while turns.1 != mine {
            turns = TURN_ENDED.wait(turns).unwrap();
        }
        Turn
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        TURNS.lock().unwrap().1 += 1;
        TURN_ENDED.notify_all();
    }
}

// m5kro's universal mkxp-z build, which Xenolauncher uses too; upstream only publishes CI
// artifacts. GitHub records each release file's SHA-256, and downloads are checked against it.
const RELEASE: &str = "https://api.github.com/repos/m5kro/mkxp-z/releases/tags/launcher";

// Kawariki's preload scripts stand in for Windows-only calls many games make, as on Linux. They
// are GPL-3.0, so Aperto downloads them at a pinned commit rather than shipping them.
const KAWARIKI_COMMIT: &str = "bb5ea9a79d5ca358c6f6bb8b3c31524beb29c7b4";
const KAWARIKI_FILES: [(&str, &str); 14] = [
    ("preload.rb", "c6384a7080c435ac9ca0852327c7fe21253d41a6530867070211caf32a624efd"),
    ("patches.rb", "0f49bb6eff423cfa5368604fc4cf58536e3f9627429360904a30aa0d0c7ee210"),
    ("versions.json", "a5b555b4d2a5cd0c338470482f9873f6b72f11f1a92de8afb2a29e248b56de55"),
    ("libs/PreloadIni.rb", "e21dc682bf8cd97ba9c55b11fcfb4d0924415585c70f475afee2504002203889"),
    ("libs/Win32API.rb", "8f5bd219197f920ca53cbb63aca6ff2be6e0f08c982d5b386a5343d5b03e48b1"),
    ("libs/XP_TilemapOverrideLib.rb", "e8dfba8c78c782f3b01a5bcbd5ecb51b925f38741eb6dfcfd11268520db561fd"),
    ("libs/ruby18.rb", "66908b532f694a9f89a2e0b3882e7f905c729a68713d4d79e55b96145f4964af"),
    ("ports/CRDJ_Input.rb", "c38f81d5df264f5d02592dd800af010e44b22fc0459cb960861147c9d7fce5b8"),
    ("ports/Glitchfinder_Keyboard_Stub.rb", "9dc406057933bc3366aa34c2cc206676d9d2ee10524fbb58c9f47c80a5b09952"),
    ("ports/Mouse.rb", "68e3e2c17cb33333d714b64f27d8fea42487790ad2a4958a118e402f6d178320"),
    ("ports/TH_EventTriggerLabels.rb", "67491c42361a4ea83758598050d747454d674be59c014c516dae715d7d5438c9"),
    ("ports/TH_SimpleAudioEncryption.rb", "316f43e791000c64095cbf5c825ca0097dab6c45323dd0ed92bbf8dbd2e2234d"),
    ("ports/XP_CustomResolution.rb", "d922495a77add784161ee9f65fe6745c7bc1080bfdc3eb46d04215d44b955b1b"),
    ("ports/Zeus_Fullscreen++.rb", "f3c336b3d0cf4417ccc61f0bfbde486030c95b57b672752f7a49ca66ab1269c2"),
];

/// A release file's download address and published sha256.
fn release_asset(name: &str) -> Result<(String, String)> {
    static DIGEST: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new("^sha256:([a-f0-9]{64})$").unwrap());
    let unreachable = || anyhow!("Could not reach GitHub to download mkxp-z. Try again.");
    let mut response = crate::net::agent(Duration::from_secs(30))
        .get(RELEASE)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|_| unreachable())?;
    if !response.status().is_success() {
        return Err(unreachable());
    }
    let release: serde_json::Value = response.body_mut().read_json().map_err(|_| unreachable())?;
    let asset = release["assets"].as_array().into_iter().flatten().find(|asset| asset["name"] == name);
    let found = asset.and_then(|asset| {
        let digest = DIGEST.captures(asset["digest"].as_str()?)?[1].to_string();
        Some((asset["browser_download_url"].as_str()?.to_string(), digest))
    });
    found.ok_or_else(|| anyhow!("The mkxp-z release has no verifiable {name}."))
}

/// Downloads a release file into `file`, checking it against GitHub's recorded digest.
fn download_asset(name: &str, file: &Path, cancel: &Cancel) -> Result<()> {
    let (url, digest) = release_asset(name)?;
    let request = crate::net::agent(Duration::from_secs(20 * 60)).get(&url);
    crate::net::download_to(request, file, cancel, &|_, _| {}).with_context(|| format!("Could not download {name}."))?;
    if crate::store::sha256_hex(&std::fs::read(file)?) != digest {
        bail!("The downloaded {name} did not match its published checksum.");
    }
    Ok(())
}

/// mkxp-z itself, with the MIDI sound font it plays music with.
fn mkxp_app(data_dir: &Path, cancel: &Cancel) -> Result<PathBuf> {
    let folder = data_dir.join("mkxp-z/app");
    crate::net::install_once(&folder, |partial| {
        std::fs::create_dir_all(partial)?;
        let archive = PathBuf::from(format!("{}.zip", partial.display()));
        let downloaded = (|| {
            download_asset("Z-universal.zip", &archive, cancel)?;
            extract_zip(std::fs::File::open(&archive)?, partial, &|name| Some(name.to_string()), cancel)?;
            download_asset("GMGSx.SF2", &partial.join("GMGSx.sf2"), cancel)
        })();
        let _ = std::fs::remove_file(&archive);
        downloaded?;
        if !partial.join("Z-universal.app/Contents/MacOS/Z-universal").exists() {
            bail!("The mkxp-z download is missing its app.");
        }
        Ok(String::new())
    })?;
    Ok(folder)
}

fn kawariki(data_dir: &Path, cancel: &Cancel) -> Result<PathBuf> {
    let folder = data_dir.join("mkxp-z/kawariki").join(KAWARIKI_COMMIT);
    crate::net::install_once(&folder, |partial| {
        for (name, sha256) in KAWARIKI_FILES {
            cancel.check()?;
            let url = format!("https://raw.githubusercontent.com/Orochimarufan/Kawariki/{KAWARIKI_COMMIT}/mkxp/{name}");
            let data = crate::net::fetch_pinned(&url, sha256, "Kawariki script", Duration::from_secs(30))?;
            let file = partial.join(name);
            std::fs::create_dir_all(file.parent().expect("has a folder"))?;
            crate::store::atomic_write(&file, &data, 0o644, None)?;
        }
        Ok(String::new())
    })?;
    Ok(folder)
}

/// One RPG Maker RTP, the shared graphics and audio games are made with. Only that RTP's files
/// are read out of m5kro's RTP archive, without the Windows DLLs beside them.
fn rtp(data_dir: &Path, name: &str, cancel: &Cancel) -> Result<PathBuf> {
    static ENTRY: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^RTP/([^/]+)/((?:Audio|Fonts|Graphics)/.+)$").unwrap());
    let folder = data_dir.join("mkxp-z/rtp").join(name);
    crate::net::install_once(&folder, |partial| {
        let archive = remote_archive("https://github.com/m5kro/mkxp-z/releases/download/launcher/RTP.zip", cancel)?;
        let select = |entry: &str| {
            let captures = ENTRY.captures(entry)?;
            (&captures[1] == name).then(|| captures[2].to_string())
        };
        extract_zip(archive, partial, &select, cancel)?;
        Ok(String::new())
    })?;
    Ok(folder)
}

/// `to` relative to `from`, both absolute (`..` where `to` is outside `from`).
fn relative(from: &Path, to: &Path) -> PathBuf {
    let (from, to): (Vec<Component>, Vec<Component>) = (from.components().collect(), to.components().collect());
    let common = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let mut path: PathBuf = from[common..].iter().map(|_| Component::ParentDir).collect();
    path.extend(&to[common..]);
    path
}

/// mkxp-z keeps its own settings per game in `~/Library/Application Support/<org>/<app>`. Pointing
/// that at `<data>/mkxp-z/data/<id>`, even when the data folder is elsewhere (`..` steps), keeps
/// every write inside the data folder: `(org, app)`.
fn data_path(support: &Path, data: &Path) -> (String, String) {
    let relative = relative(support, data);
    let mut parts = relative.iter().map(|part| part.to_string_lossy().into_owned());
    let org = parts.next().unwrap_or_default();
    (org, parts.collect::<Vec<_>>().join("/"))
}

/// Downloads mkxp-z, Kawariki and the RTP once, then writes mkxp.json for this game.
pub fn mkxp_launch(core: &Aperto, game_id: &str, root: &Path, cancel: &Cancel) -> Result<MkxpLaunch> {
    let Some(game) = crate::scan::detect::rgss_game(root) else {
        bail!("This folder no longer holds an RPG Maker XP, VX or VX Ace game.");
    };
    let data_dir = std::path::absolute(&core.data_dir)?;
    let (installed, scripts, assets) = std::thread::scope(|scope| {
        let app = scope.spawn(|| mkxp_app(&data_dir, cancel));
        let scripts = scope.spawn(|| kawariki(&data_dir, cancel));
        let assets = game.rtp.as_deref().map(|name| rtp(&data_dir, name, cancel)).transpose();
        let joined = |handle: std::thread::ScopedJoinHandle<'_, Result<PathBuf>>| {
            handle.join().unwrap_or_else(|_| Err(anyhow!("The mkxp-z download stopped unexpectedly.")))
        };
        (joined(app), joined(scripts), assets)
    });
    let (installed, scripts, assets) = (installed?, scripts?, assets?);
    let app = installed.join("Z-universal.app");
    // Saves go to the game folder; mkxp-z's own per-game settings go to the data folder.
    let data = crate::store::owned_path(&data_dir, "mkxp-z/data", game_id)?;
    std::fs::create_dir_all(&data)?;
    let (org, app_path) = data_path(&crate::store::home().join("Library/Application Support"), &data);
    let settings = serde_json::json!({
        "gameFolder": root,
        "rgssVersion": game.version,
        "execName": game.exec_name,
        "RTP": assets.iter().collect::<Vec<_>>(),
        "preloadScript": [scripts.join("preload.rb")],
        "midiSoundFont": installed.join("GMGSx.sf2"),
        "dataPathOrg": org,
        "dataPathApp": app_path,
    });
    let turn = Turn::take();
    // A failed write ends the turn at once (the turn drops with the error).
    std::fs::write(app.join("Contents/Game/mkxp.json"), serde_json::to_string_pretty(&settings)?)?;
    let mut read = vec![installed, scripts];
    read.extend(assets);
    Ok(MkxpLaunch { executable: app.join("Contents/MacOS/Z-universal"), app, read, data, turn })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settings_folder_stays_inside_the_data_folder() {
        let support = Path::new("/Users/me/Library/Application Support");
        let inside = Path::new("/Users/me/Library/Application Support/Aperto/mkxp-z/data/id");
        assert_eq!(data_path(support, inside), ("Aperto".into(), "mkxp-z/data/id".into()));
        let outside = Path::new("/Users/me/code/aperto/.scratch/data/mkxp-z/data/id");
        let (org, app) = data_path(support, outside);
        assert_eq!(support.join(&org).join(&app), support.join("../../code/aperto/.scratch/data/mkxp-z/data/id"));
        assert_eq!(org, "..");
    }
}
