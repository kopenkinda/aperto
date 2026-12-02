//! NW.js runtimes: releases, verified install, update and removal (spec: launch.md §11).
//! Owner: launch.

use crate::Aperto;
use crate::error::Result;
use crate::task::Cancel;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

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
}

/// Releases from nwjs.io, newest first (0.77.0 and later, osx-arm64, normal flavor).
pub fn releases() -> Result<Vec<Release>> {
    todo!("launch")
}

/// `^0\.\d+\.\d+$` and at least 0.77.0, else "Choose an official macOS ARM64 release, version 0.77 or newer."
pub fn valid_version(version: &str) -> Result<()> {
    let _ = version;
    todo!("launch")
}

/// Downloads, verifies (signed SHASUMS, sha256, arm64, minimum macOS) and registers a runtime,
/// assigning it to NW.js games without one. Progress shows in the snapshot; cancellable.
pub fn install_runtime(core: &Aperto, version: &str) -> Result<()> {
    let _ = (core, version);
    todo!("launch")
}

/// Moves every listed game on `from` to the newer installed `to`.
pub fn update_runtime(core: &Aperto, from: &str, to: &str) -> Result<()> {
    let _ = (core, from, to);
    todo!("launch")
}

/// Removes an unused runtime (folder renamed aside first, restored if the write fails).
pub fn remove_runtime(core: &Aperto, version: &str) -> Result<()> {
    let _ = (core, version);
    todo!("launch")
}

/// `<data>/runtimes/<v>/nwjs-v<v>-osx-arm64/nwjs.app/Contents/MacOS/nwjs`.
pub fn runtime_executable(data_dir: &Path, version: &str) -> PathBuf {
    data_dir.join(format!("runtimes/{version}/nwjs-v{version}-osx-arm64/nwjs.app/Contents/MacOS/nwjs"))
}

/// The one sha256 for `nwjs-v<v>-osx-arm64.zip` in a SHASUMS256 manifest.
pub fn archive_digest(manifest: &str, version: &str) -> Result<String> {
    let _ = (manifest, version);
    todo!("launch")
}

/// Verifies the armored detached signature over the manifest with the bundled NW.js key
/// (fingerprint 1E8BEE8D5B0C4CBCD6D19E2678680FA9E21BB40A).
pub fn verify_manifest(manifest: &[u8], signature: &str) -> Result<()> {
    let _ = (manifest, signature);
    todo!("launch")
}
