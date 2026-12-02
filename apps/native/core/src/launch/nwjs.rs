//! NW.js runtimes: releases, verified install, update and removal (spec: launch.md §11).
//! Owner: launch.

use crate::Aperto;
use crate::error::{Context as _, Result, anyhow, bail};
use crate::launch::run_tool;
use crate::model::{self, Kind, Runtime, compare_versions};
use crate::stores::remote_zip::extract_zip;
use crate::task::Cancel;
use std::cmp::Ordering;
use std::io::{Read as _, Write as _};
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

/// An official macOS ARM64 release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    /// Without the leading `v`.
    pub version: String,
    pub chromium: String,
    pub node: String,
}

/// A runtime install in progress, as the Runtimes page shows it (`NW.js <v> · <detail>`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeDownload {
    pub version: String,
    pub detail: String,
}

/// Runtime installs in progress, in [`Aperto::runtime_downloads`].
#[derive(Debug, Default)]
pub struct RuntimeDownloads {
    pub list: Mutex<Vec<(RuntimeDownload, Cancel)>>,
}

impl RuntimeDownloads {
    pub fn list(&self) -> Vec<RuntimeDownload> {
        self.list.lock().unwrap().iter().map(|(download, _)| download.clone()).collect()
    }

    pub fn is_downloading(&self, version: &str) -> bool {
        self.list.lock().unwrap().iter().any(|(download, _)| download.version == version)
    }

    /// Cancels one install ("Cancel").
    pub fn cancel(&self, version: &str) {
        for (download, cancel) in self.list.lock().unwrap().iter() {
            if download.version == version {
                cancel.cancel();
            }
        }
    }

    pub fn cancel_all(&self) {
        for (_, cancel) in self.list.lock().unwrap().iter() {
            cancel.cancel();
        }
    }

    fn set_detail(&self, version: &str, detail: String) {
        for (download, _) in self.list.lock().unwrap().iter_mut() {
            if download.version == version {
                download.detail = detail.clone();
            }
        }
    }
}

const HOSTS: [&str; 3] = ["nwjs.io", "dl.nwjs.io", "dl.node-webkit.org"];
const MAX_METADATA: u64 = 16 * 1024 * 1024;
const MAX_DOWNLOAD: u64 = 1024 * 1024 * 1024;

/// GET from the NW.js servers only, following redirects by hand so each hop is checked.
fn response_for(url: &str, timeout: Duration) -> Result<ureq::http::Response<ureq::Body>> {
    let agent = crate::net::agent(timeout);
    let mut url = url::Url::parse(url)?;
    for _ in 0..6 {
        if url.scheme() != "https" || !url.host_str().is_some_and(|host| HOSTS.contains(&host)) {
            bail!("The runtime server redirected to an unsupported source.");
        }
        let response = agent.get(url.as_str()).config().max_redirects(0).build().call()?;
        let status = response.status().as_u16();
        if [301, 302, 303, 307, 308].contains(&status) {
            let location = response.headers().get("location").and_then(|value| value.to_str().ok());
            let Some(location) = location else {
                bail!("The runtime server returned an invalid redirect.");
            };
            url = url.join(location).map_err(|_| anyhow!("The runtime server returned an invalid redirect."))?;
            continue;
        }
        if !(200..300).contains(&status) {
            bail!("NW.js download server returned HTTP {status}. Try again later; installed runtimes are unchanged.");
        }
        return Ok(response);
    }
    bail!("Too many runtime download redirects.")
}

fn fetch_text(url: &str, timeout: Duration) -> Result<String> {
    let mut response = response_for(url, timeout)?;
    let mut data = Vec::new();
    response.body_mut().as_reader().take(MAX_METADATA + 1).read_to_end(&mut data)?;
    if data.len() as u64 > MAX_METADATA {
        bail!("Runtime metadata is too large.");
    }
    Ok(String::from_utf8_lossy(&data).into_owned())
}

/// Releases from nwjs.io, newest first (0.77.0 and later, osx-arm64, normal flavor).
pub fn releases() -> Result<Vec<Release>> {
    #[derive(serde::Deserialize)]
    struct Index {
        versions: Vec<Entry>,
    }
    #[derive(serde::Deserialize)]
    struct Entry {
        version: String,
        files: Vec<String>,
        flavors: Vec<String>,
        components: Components,
    }
    #[derive(serde::Deserialize)]
    struct Components {
        chromium: String,
        node: String,
    }
    static VERSION: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"^v0\.[0-9]+\.[0-9]+$").unwrap());
    let index: Index = serde_json::from_str(&fetch_text("https://nwjs.io/versions.json", Duration::from_secs(30))?)?;
    let mut releases: Vec<Release> = index
        .versions
        .into_iter()
        .filter(|entry| {
            VERSION.is_match(&entry.version)
                && compare_versions(&entry.version, "0.77.0") != Ordering::Less
                && entry.files.iter().any(|file| file == "osx-arm64")
                && entry.flavors.iter().any(|flavor| flavor == "normal")
        })
        .map(|entry| Release {
            version: entry.version[1..].to_string(),
            chromium: entry.components.chromium,
            node: entry.components.node,
        })
        .collect();
    releases.sort_by(|a, b| compare_versions(&b.version, &a.version));
    Ok(releases)
}

/// `^0\.\d+\.\d+$` and at least 0.77.0, else "Choose an official macOS ARM64 release, version 0.77 or newer."
pub fn valid_version(version: &str) -> Result<()> {
    static VERSION: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"^0\.[0-9]+\.[0-9]+$").unwrap());
    if !VERSION.is_match(version) || compare_versions(version, "0.77.0") == Ordering::Less {
        bail!("Choose an official macOS ARM64 release, version 0.77 or newer.");
    }
    Ok(())
}

/// Downloads, verifies (signed SHASUMS, sha256, arm64, minimum macOS) and registers a runtime,
/// assigning it to NW.js games without one. Progress shows in the snapshot; cancellable.
pub fn install_runtime(core: &Aperto, version: &str) -> Result<()> {
    super::require_apple_silicon()?;
    valid_version(version)?;
    let registered = core.store.read(|library| library.runtimes.iter().any(|runtime| runtime.version == version));
    let cancel = Cancel::new();
    {
        let mut list = core.runtime_downloads.list.lock().unwrap();
        if list.iter().any(|(download, _)| download.version == version) {
            bail!("This runtime is already downloading.");
        }
        if registered && runtime_executable(&core.data_dir, version).exists() {
            return Ok(());
        }
        let detail = "Checking signed release metadata…".to_string();
        list.push((RuntimeDownload { version: version.to_string(), detail }, cancel.clone()));
    }
    core.changed();
    let staging = core.data_dir.join("downloads").join(uuid::Uuid::new_v4().to_string());
    let result = install(core, version, &staging, &cancel);
    let _ = std::fs::remove_dir_all(&staging);
    core.runtime_downloads.list.lock().unwrap().retain(|(download, _)| download.version != version);
    core.changed();
    result
}

fn install(core: &Aperto, version: &str, staging: &Path, cancel: &Cancel) -> Result<()> {
    let timeout = Duration::from_secs(15 * 60);
    std::fs::create_dir_all(staging)?;
    let base = format!("https://dl.nwjs.io/v{version}");
    let filename = format!("nwjs-v{version}-osx-arm64.zip");
    let (manifest, signature) = std::thread::scope(|scope| {
        let signature = scope.spawn(|| fetch_text(&format!("{base}/SHASUMS256.txt.asc"), timeout));
        let manifest = fetch_text(&format!("{base}/SHASUMS256.txt"), timeout);
        (manifest, signature.join().unwrap_or_else(|_| Err(anyhow!("The runtime download stopped unexpectedly."))))
    });
    let (manifest, signature) = (manifest?, signature?);
    cancel.check()?;
    verify_manifest(manifest.as_bytes(), &signature)?;
    let expected = archive_digest(&manifest, version)?;

    let mut response = response_for(&format!("{base}/{filename}"), timeout)?;
    let archive = staging.join(&filename);
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&archive)?;
    let mut hasher = <sha2::Sha256 as sha2::Digest>::new();
    let (mut received, mut reported) = (0u64, 0u64);
    let mut reader = response.body_mut().as_reader();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        cancel.check()?;
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        received += read as u64;
        if received > MAX_DOWNLOAD {
            bail!("Runtime download exceeds 1 GB.");
        }
        sha2::Digest::update(&mut hasher, &buffer[..read]);
        file.write_all(&buffer[..read])?;
        if received - reported > 1024 * 1024 {
            reported = received;
            let megabytes = (received as f64 / (1024.0 * 1024.0)).round();
            core.runtime_downloads.set_detail(version, format!("Downloading · {megabytes} MB"));
            core.changed();
        }
    }
    drop(file);
    if received == 0 {
        bail!("The runtime download was empty.");
    }
    if hex::encode(sha2::Digest::finalize(hasher)) != expected {
        bail!("Runtime checksum mismatch. The download was discarded.");
    }
    core.runtime_downloads.set_detail(version, "Extracting and checking runtime…".into());
    core.changed();

    let extracted = staging.join("extracted");
    extract_zip(std::fs::File::open(&archive)?, &extracted, &|name| Some(name.to_string()), cancel)?;
    cancel.check()?;
    let executable = extracted.join(format!("nwjs-v{version}-osx-arm64/nwjs.app/Contents/MacOS/nwjs"));
    if !run_tool("/usr/bin/file", &[&executable.to_string_lossy()])?.contains("arm64") {
        bail!("The downloaded runtime is not an ARM64 application.");
    }
    let plist =
        executable.parent().and_then(Path::parent).map(|contents| contents.join("Info.plist")).unwrap_or_default();
    let minimum =
        run_tool("/usr/libexec/PlistBuddy", &["-c", "Print :LSMinimumSystemVersion", &plist.to_string_lossy()])?;
    let current = run_tool("/usr/bin/sw_vers", &["-productVersion"])?;
    let minimum = minimum.trim();
    if compare_versions(current.trim(), minimum) == Ordering::Less {
        bail!("This runtime requires macOS {minimum}. Choose an older version.");
    }
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755))?;

    let destination = core.data_dir.join("runtimes").join(version);
    std::fs::create_dir_all(destination.parent().expect("has a folder"))?;
    if destination.exists() {
        // A registered runtime whose files broke is replaced; anything else is left alone.
        let registered = core.store.read(|library| library.runtimes.iter().any(|runtime| runtime.version == version));
        if !registered {
            bail!("An unregistered runtime folder already exists. Remove it before reinstalling this version.");
        }
        std::fs::remove_dir_all(&destination)?;
    }
    std::fs::rename(&extracted, &destination)?;
    let registered = core.store.update(|library| {
        library.runtimes.retain(|runtime| runtime.version != version);
        library.runtimes.push(Runtime {
            version: version.to_string(),
            installed_at: model::now_iso(),
            sha256: expected.clone(),
            extra: Default::default(),
        });
        for game in
            library.games.iter_mut().filter(|game| game.runtime.is_none() && !game.removed && game.kind() == Kind::Nwjs)
        {
            game.runtime = Some(version.to_string());
        }
        Ok(())
    });
    if registered.is_err() {
        let _ = std::fs::remove_dir_all(&destination);
    }
    registered
}

/// Moves every listed game on `from` to the newer installed `to`.
pub fn update_runtime(core: &Aperto, from: &str, to: &str) -> Result<()> {
    let _lock = core.lock("runtimes")?;
    valid_version(from)?;
    valid_version(to)?;
    if compare_versions(to, from) != Ordering::Greater {
        bail!("Choose a newer runtime to update to.");
    }
    let installed = |library: &model::Library| library.runtimes.iter().any(|runtime| runtime.version == to);
    if !core.store.read(installed) {
        bail!("Install this runtime before updating games to it.");
    }
    let running = core.sessions.running();
    let busy = core.store.read(|library| {
        library
            .listed()
            .find(|game| game.runtime.as_deref() == Some(from) && running.contains(&game.id))
            .map(|game| game.name.clone())
    });
    if let Some(name) = busy {
        bail!("Close {name} before updating its runtime.");
    }
    // Newer runtimes read older browser data, so unlike a downgrade nothing is backed up.
    core.store.update(|library| {
        if !installed(library) {
            bail!("The selected runtime was removed. Choose another version.");
        }
        for game in library.games.iter_mut() {
            if !game.removed && game.runtime.as_deref() == Some(from) && !core.sessions.is_running(&game.id) {
                game.runtime = Some(to.to_string());
            }
        }
        Ok(())
    })
}

/// Removes an unused runtime (folder renamed aside first, restored if the write fails).
pub fn remove_runtime(core: &Aperto, version: &str) -> Result<()> {
    let _lock = core.lock("runtimes")?;
    valid_version(version)?;
    if core.runtime_downloads.is_downloading(version) {
        bail!("Wait for this download to finish.");
    }
    let used = |library: &model::Library| library.listed().any(|game| game.runtime.as_deref() == Some(version));
    if core.store.read(used) {
        bail!("Assign another runtime to the games using this version before removing it.");
    }
    let folder = core.data_dir.join("runtimes").join(version);
    let trash = PathBuf::from(format!("{}.{}.removed", folder.display(), uuid::Uuid::new_v4()));
    let present = folder.exists();
    if present {
        std::fs::rename(&folder, &trash)?;
    }
    let removed = core.store.update(|library| {
        if used(library) {
            bail!("A game now uses this runtime. Its installation has been retained.");
        }
        library.runtimes.retain(|runtime| runtime.version != version);
        Ok(())
    });
    if let Err(error) = removed {
        if present {
            std::fs::rename(&trash, &folder)?;
        }
        return Err(error);
    }
    if present {
        let _ = std::fs::remove_dir_all(&trash);
    }
    Ok(())
}

/// `<data>/runtimes/<v>/nwjs-v<v>-osx-arm64/nwjs.app/Contents/MacOS/nwjs`.
pub fn runtime_executable(data_dir: &Path, version: &str) -> PathBuf {
    data_dir.join(format!("runtimes/{version}/nwjs-v{version}-osx-arm64/nwjs.app/Contents/MacOS/nwjs"))
}

/// The one sha256 for `nwjs-v<v>-osx-arm64.zip` in a SHASUMS256 manifest.
pub fn archive_digest(manifest: &str, version: &str) -> Result<String> {
    static LINE: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^([a-fA-F0-9]{64})\s+\*?(.+)$").unwrap());
    let filename = format!("nwjs-v{version}-osx-arm64.zip");
    let matches: Vec<String> = manifest
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .filter_map(|line| LINE.captures(line))
        .filter(|captures| captures[2] == filename)
        .map(|captures| captures[1].to_lowercase())
        .collect();
    match matches.as_slice() {
        [digest] => Ok(digest.clone()),
        _ => bail!("The signed manifest does not contain exactly one checksum for this runtime."),
    }
}

/// The NW.js release key, as published (fingerprint in the nwjs/nw.js README).
const RELEASE_KEY: &str = include_str!("nwjs-key.asc");

/// Verifies the armored detached signature over the manifest with the bundled NW.js key
/// (fingerprint 1E8BEE8D5B0C4CBCD6D19E2678680FA9E21BB40A).
pub fn verify_manifest(manifest: &[u8], signature: &str) -> Result<()> {
    use pgp::composed::{Deserializable as _, DetachedSignature, SignedPublicKey};
    use pgp::types::KeyDetails as _;
    let (key, _) = SignedPublicKey::from_string(RELEASE_KEY).context("Unexpected NW.js signing key.")?;
    if format!("{:X}", key.fingerprint()) != "1E8BEE8D5B0C4CBCD6D19E2678680FA9E21BB40A" {
        bail!("Unexpected NW.js signing key.");
    }
    let (signature, _) =
        DetachedSignature::from_string(signature).context("The runtime checksum manifest is not signed.")?;
    let verified = signature.verify(&key, manifest).is_ok()
        || key.public_subkeys.iter().any(|subkey| signature.verify(subkey, manifest).is_ok());
    if !verified {
        bail!("The runtime checksum manifest has an invalid signature.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_exact_runtime_checksum_and_refuses_missing_or_ambiguous_ones() {
        let line = format!("{}  nwjs-v0.100.0-osx-arm64.zip", "A".repeat(64));
        assert_eq!(archive_digest(&line, "0.100.0").unwrap(), "a".repeat(64));
        let refused = "The signed manifest does not contain exactly one checksum for this runtime.";
        assert_eq!(archive_digest(&format!("{line}\r\n{line}"), "0.100.0").unwrap_err().to_string(), refused);
        let sdk = format!("{}  nwjs-sdk-v0.100.0-osx-arm64.zip", "a".repeat(64));
        assert_eq!(archive_digest(&sdk, "0.100.0").unwrap_err().to_string(), refused);
        assert!(valid_version("../../other").is_err());
        assert!(valid_version("0.76.0").is_err());
        assert!(valid_version("0.100.0").is_ok());
    }

    #[test]
    fn refuses_a_manifest_without_a_valid_signature() {
        // Also proves the bundled key parses and has the expected fingerprint: otherwise the
        // error would be the key's.
        let error = verify_manifest(b"checksum", "not a signature").unwrap_err().to_string();
        assert_eq!(error, "The runtime checksum manifest is not signed.");
    }
}
