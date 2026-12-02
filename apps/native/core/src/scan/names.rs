//! Game names from folder, file and manifest names. Spec: scan.md §2. Owner: scan.
//! (`versions_in` lives in `model`, since update checks use it too.)

use std::path::Path;

/// A usable name, or `None` for empty, > 160 chars, placeholders (`game`, `www`, `nwjs`, …), and
/// reverse-DNS ids. Strips a trailing `.exe`/`.app`/`.nw`.
pub fn meaningful_name(value: &str) -> Option<String> {
    let _ = value;
    todo!("scan")
}

/// A folder name as a plain title: `Rinas_Train-1.18c` gives `Rinas Train`.
pub fn readable_name(folder_name: &str) -> String {
    let _ = folder_name;
    todo!("scan")
}

/// Adds the folder's version to a name that lacks it (`Moon Road v1.0.2`). Both paths resolved.
pub fn versioned_name(name: &str, folder: &Path, scan_root: &Path) -> String {
    let _ = (name, folder, scan_root);
    todo!("scan")
}
