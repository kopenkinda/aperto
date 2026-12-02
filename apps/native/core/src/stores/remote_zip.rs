//! Zip files read over HTTP range requests, and safe zip extraction for every runtime archive
//! (spec: launch.md §4.0b, §4.3; stores.md §4.8). Owner: stores-a.

use crate::error::Result;
use crate::task::Cancel;
use std::io::{Read, Seek};
use std::path::Path;

/// A remote file read in 4 MiB range chunks (LRU of 8); usable as `Read + Seek` by `zip`.
pub struct RemoteZip {
    pub url: String,
    pub size: u64,
}

impl RemoteZip {
    /// HEAD the URL: needs a size and `accept-ranges: bytes`.
    pub fn open(url: &str, cancel: &Cancel) -> Result<RemoteZip> {
        let _ = (url, cancel);
        todo!("stores-a")
    }
}

/// Extracts entries `select` maps to a relative output path (others skipped) into `dest`:
/// size/count limits, no escaping or conflicting paths, safe symlinks (framework links kept).
pub fn extract_zip<R: Read + Seek>(
    archive: R,
    dest: &Path,
    select: &dyn Fn(&str) -> Option<String>,
    cancel: &Cancel,
) -> Result<()> {
    let _ = (archive, dest, select, cancel);
    todo!("stores-a")
}
