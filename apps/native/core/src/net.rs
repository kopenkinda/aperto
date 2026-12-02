//! Shared HTTP and download helpers (spec: stores.md §4.7, launch.md §4.0). Owner: stores-a.
//! All HTTP goes through `ureq` (rustls). Every request sends [`USER_AGENT`] unless a store
//! needs its own.

use crate::error::Result;
use crate::task::Cancel;
use std::path::Path;
use std::time::Duration;

/// Browser-like UA the Electron app sends (F95 and DLsite show bot pages without it).
pub const USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Apple Silicon Mac OS X) Aperto";

/// An agent with this overall timeout, the UA set, and non-2xx answers returned (not errors).
pub fn agent(timeout: Duration) -> ureq::Agent {
    let _ = timeout;
    todo!("stores-a")
}

/// GET a pinned file: "The <label> could not be downloaded. Try again." / "The downloaded <label>
/// did not match the expected file."
pub fn fetch_pinned(url: &str, sha256: &str, label: &str, timeout: Duration) -> Result<Vec<u8>> {
    let _ = (url, sha256, label, timeout);
    todo!("stores-a")
}

/// Returns `<folder>/.installed` if present; else builds into `<folder>.<uuid>.partial`, writes
/// the marker (`build`'s record), and renames it into place. Concurrent calls for one folder
/// share one build. An interrupted download never looks installed.
pub fn install_once(folder: &Path, build: impl FnOnce(&Path) -> Result<String>) -> Result<String> {
    let _ = (folder, build);
    todo!("stores-a")
}

/// Streams a GET to `file` (exclusive create, 0600), reporting bytes received and the total
/// when known; checks `cancel` between chunks. Returns the byte count.
pub fn download_to(
    request: ureq::RequestBuilder<ureq::typestate::WithoutBody>,
    file: &Path,
    cancel: &Cancel,
    on_bytes: &dyn Fn(u64, Option<u64>),
) -> Result<u64> {
    let _ = (request, file, cancel, on_bytes);
    todo!("stores-a")
}
