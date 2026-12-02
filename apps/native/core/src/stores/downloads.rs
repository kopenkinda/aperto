//! Downloading an owned game into the games folder (spec: stores.md §5). Owner: stores-a.
//! Staging is `<data>/downloads/<uuid>/`, always removed; clean leftovers on startup.

use crate::Aperto;
use crate::error::Result;
use crate::model::StoreSite;
use crate::task::Cancel;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// A download in the toolbar ring and Add games list.
#[derive(Clone, Debug, PartialEq)]
pub struct StoreDownload {
    pub site: StoreSite,
    pub game_id: String,
    pub title: String,
    pub detail: String,
    /// 0..=1, or `None` while the size is unknown or it is unpacking.
    pub progress: Option<f64>,
}

/// Store downloads in progress, in [`Aperto::downloads`].
#[derive(Debug, Default)]
pub struct Downloads {
    pub list: Mutex<Vec<(StoreDownload, Cancel)>>,
}

impl Downloads {
    pub fn list(&self) -> Vec<StoreDownload> {
        self.list.lock().unwrap().iter().map(|(download, _)| download.clone()).collect()
    }

    /// "Stop downloading" (Steam: stop following).
    pub fn stop(&self, site: StoreSite, game_id: &str) {
        for (download, cancel) in self.list.lock().unwrap().iter() {
            if download.site == site && download.game_id == game_id {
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

/// Downloads (or for Steam, installs through Steam) an owned game, adds it to the library, links
/// and tags it, and notifies. Cancelled: returns `Err(Cancelled)` and shows nothing.
pub fn download_owned(core: &Aperto, store: StoreSite, id: &str) -> Result<()> {
    let _ = (core, store, id);
    todo!("stores-a")
}

/// A safe folder name for a title (`/ : \` and control chars to spaces, ≤ 100 chars, no leading dot).
pub fn folder_name(title: &str) -> String {
    let _ = title;
    todo!("stores-a")
}

/// `dir/name`, or `name 2`, `name 3`, … when taken.
pub fn free_name(dir: &Path, name: &str) -> PathBuf {
    let _ = (dir, name);
    todo!("stores-a")
}

/// Unpacks a download into `dest` (`ditto` for zip, `hdiutil` for dmg, `tar` for the rest; other
/// files are moved as is).
pub fn unpack(file: &Path, dest: &Path) -> Result<()> {
    let _ = (file, dest);
    todo!("stores-a")
}
