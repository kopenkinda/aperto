//! Zip files read over HTTP range requests, and safe zip extraction for every runtime archive
//! (spec: launch.md §4.0b, §4.3; stores.md §4.8). Owner: stores-a.

use crate::error::{Context, Result, bail};
use crate::task::Cancel;
use std::collections::{HashSet, VecDeque};
use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;
use unicode_normalization::UnicodeNormalization;

const CHUNK: u64 = 4 * 1024 * 1024;

/// A remote file read in 4 MiB range chunks (LRU of 8); usable as `Read + Seek` by `zip`.
/// Only the parts of the archive that are read get downloaded.
pub struct RemoteZip {
    pub url: String,
    pub size: u64,
    position: u64,
    /// Most recently used last. A zip's entries are read in order, and neighbouring small files
    /// share a chunk.
    chunks: VecDeque<(u64, Vec<u8>)>,
    agent: ureq::Agent,
    cancel: Cancel,
}

impl RemoteZip {
    /// HEAD the URL: needs a size and `accept-ranges: bytes`.
    pub fn open(url: &str, cancel: &Cancel) -> Result<RemoteZip> {
        cancel.check()?;
        let agent = crate::net::agent(Duration::from_secs(300));
        let head = agent.head(url).call().context("The download server could not be reached. Try again.")?;
        let size = head.headers().get("content-length").and_then(|value| value.to_str().ok()?.parse::<u64>().ok());
        let Some(size) = size.filter(|size| head.status().is_success() && *size > 0) else {
            bail!("The download server returned HTTP {}.", head.status().as_u16());
        };
        if head.headers().get("accept-ranges").and_then(|value| value.to_str().ok()) != Some("bytes") {
            bail!("The download server does not support partial downloads.");
        }
        Ok(RemoteZip { url: url.into(), size, position: 0, chunks: VecDeque::new(), agent, cancel: cancel.clone() })
    }

    fn chunk(&mut self, index: u64) -> Result<&[u8]> {
        if let Some(at) = self.chunks.iter().position(|(cached, _)| *cached == index) {
            let chunk = self.chunks.remove(at).unwrap();
            self.chunks.push_back(chunk);
        } else {
            self.cancel.check()?;
            let start = index * CHUNK;
            let end = (start + CHUNK).min(self.size) - 1;
            let mut response = self.agent.get(&self.url).header("Range", format!("bytes={start}-{end}")).call()?;
            if response.status().as_u16() != 206 {
                bail!("The download server returned HTTP {}.", response.status().as_u16());
            }
            let data = response.body_mut().with_config().limit(CHUNK).read_to_vec()?;
            if data.len() as u64 != end - start + 1 {
                bail!("The download was cut short.");
            }
            // A failed chunk is never cached, so the next read asks again.
            self.chunks.push_back((index, data));
            if self.chunks.len() > 8 {
                self.chunks.pop_front();
            }
        }
        Ok(&self.chunks.back().unwrap().1)
    }
}

impl Read for RemoteZip {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.position >= self.size || buffer.is_empty() {
            return Ok(0);
        }
        let position = self.position;
        let chunk = self.chunk(position / CHUNK).map_err(io::Error::other)?;
        let offset = (position % CHUNK) as usize;
        let length = buffer.len().min(chunk.len() - offset);
        buffer[..length].copy_from_slice(&chunk[offset..offset + length]);
        self.position += length as u64;
        Ok(length)
    }
}

impl Seek for RemoteZip {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let position = match to {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::End(offset) => self.size.checked_add_signed(offset),
            SeekFrom::Current(offset) => self.position.checked_add_signed(offset),
        };
        self.position = position.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek before the start"))?;
        Ok(self.position)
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
    let extracted = extract(archive, dest, select, cancel);
    if extracted.is_err() && cancel.is_cancelled() {
        return Err(crate::Cancelled.into());
    }
    extracted
}

fn extract<R: Read + Seek>(
    archive: R,
    dest: &Path,
    select: &dyn Fn(&str) -> Option<String>,
    cancel: &Cancel,
) -> Result<()> {
    const ESCAPING: &str = "Runtime archive contains conflicting or escaping paths.";
    const ESCAPING_LINK: &str = "Runtime symlink escapes its installation.";
    fs::create_dir_all(dest)?;
    let dest = fs::canonicalize(dest)?;
    let mut zip = zip::ZipArchive::new(archive)?;
    let mut names = HashSet::new();
    let mut links = Vec::new();
    let mut total = 0u64;
    for index in 0..zip.len() {
        cancel.check()?;
        let mut entry = zip.by_index(index)?;
        let raw = entry.name()?.into_owned();
        // Strict file names: no absolute paths, backslashes or parent folders.
        if raw.starts_with('/') || raw.contains('\\') || raw.split('/').any(|part| part == "..") {
            bail!(ESCAPING);
        }
        let Some(name) = select(&raw) else { continue };
        total += entry.size();
        if total > 3 * 1024 * 1024 * 1024 || names.len() > 100_000 {
            bail!("Runtime archive exceeds extraction limits.");
        }
        let file = resolve(&dest, &name);
        let normalized = name.trim_end_matches('/').nfc().collect::<String>().to_lowercase();
        if !inside(&file, &dest) || !names.insert(normalized) {
            bail!(ESCAPING);
        }
        if name.ends_with('/') {
            fs::create_dir_all(&file)?;
            continue;
        }
        let mode = entry.unix_mode().unwrap_or(0);
        let kind = mode & 0o170000;
        if kind != 0 && kind != 0o100000 && kind != 0o120000 {
            bail!("Unsupported runtime archive entry.");
        }
        let parent = file.parent().context(ESCAPING)?;
        fs::create_dir_all(parent)?;
        if kind == 0o120000 {
            if entry.size() > 4096 {
                bail!("Invalid runtime symlink.");
            }
            let mut target = String::new();
            entry.read_to_string(&mut target)?;
            if target.starts_with('/') || !inside(&resolve(parent, &target), &dest) {
                bail!(ESCAPING_LINK);
            }
            links.push((file, target));
            continue;
        }
        let mut output = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(if mode & 0o111 != 0 { 0o755 } else { 0o644 })
            .open(&file)?;
        let mut buffer = vec![0; 256 * 1024];
        loop {
            cancel.check()?;
            let read = entry.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            io::Write::write_all(&mut output, &buffer[..read])?;
        }
    }
    // Links are made once every file exists, then checked where they really lead.
    for (file, target) in &links {
        std::os::unix::fs::symlink(target, file)?;
    }
    for (file, _) in &links {
        if !fs::canonicalize(file).is_ok_and(|real| inside(&real, &dest)) {
            bail!(ESCAPING_LINK);
        }
    }
    Ok(())
}

/// `base/relative` with `.` and `..` worked out without touching the disk (`path.resolve`).
fn resolve(base: &Path, relative: &str) -> PathBuf {
    let mut path = base.to_path_buf();
    for component in Path::new(relative).components() {
        match component {
            Component::ParentDir => {
                path.pop();
            }
            Component::Normal(part) => path.push(part),
            Component::RootDir => path = PathBuf::from("/"),
            Component::CurDir | Component::Prefix(_) => {}
        }
    }
    path
}

/// Strictly inside `dest`.
fn inside(path: &Path, dest: &Path) -> bool {
    path.starts_with(dest) && path != dest
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::write::{SimpleFileOptions, ZipWriter};

    fn archive(build: impl FnOnce(&mut ZipWriter<io::Cursor<Vec<u8>>>)) -> io::Cursor<Vec<u8>> {
        let mut writer = ZipWriter::new(io::Cursor::new(Vec::new()));
        build(&mut writer);
        io::Cursor::new(writer.finish().unwrap().into_inner())
    }

    fn all(name: &str) -> Option<String> {
        Some(name.to_string())
    }

    #[test]
    fn keeps_framework_symlinks_inside_the_installation() {
        let dir = tempfile::tempdir().unwrap();
        let zip = archive(|writer| {
            let options = SimpleFileOptions::default().unix_permissions(0o755);
            writer.add_directory("Framework/Versions/A/", options).unwrap();
            writer.start_file("Framework/Versions/A/Binary", options).unwrap();
            io::Write::write_all(writer, b"binary").unwrap();
            writer.add_symlink("Framework/Versions/Current", "A", options).unwrap();
        });
        extract_zip(zip, dir.path(), &all, &Cancel::new()).unwrap();
        let binary = dir.path().join("Framework/Versions/Current/Binary");
        assert_eq!(fs::read_to_string(&binary).unwrap(), "binary");
        assert!(fs::symlink_metadata(dir.path().join("Framework/Versions/Current")).unwrap().is_symlink());
    }

    #[test]
    fn refuses_traversal_and_symlinks_that_escape() {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside.txt");
        fs::write(&outside, "safe").unwrap();
        let dest = dir.path().join("dest");
        let traversal = archive(|writer| {
            writer.start_file("../outside.txt", SimpleFileOptions::default()).unwrap();
            io::Write::write_all(writer, b"overwritten").unwrap();
        });
        let error = extract_zip(traversal, &dest, &all, &Cancel::new()).unwrap_err();
        assert_eq!(error.to_string(), "Runtime archive contains conflicting or escaping paths.");

        let link = archive(|writer| {
            writer.add_symlink("link", "../outside.txt", SimpleFileOptions::default()).unwrap();
        });
        let error = extract_zip(link, &dest, &all, &Cancel::new()).unwrap_err();
        assert_eq!(error.to_string(), "Runtime symlink escapes its installation.");
        assert_eq!(fs::read_to_string(&outside).unwrap(), "safe");
    }
}
