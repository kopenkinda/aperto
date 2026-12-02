//! Reads a remote zip over HTTP range requests, so only the entries Aperto keeps are downloaded
//! (Ren'Py SDK, RTP). `stores::remote_zip::RemoteZip` checks the server (size, ranges); this
//! reads it. Stand-in until `RemoteZip` itself implements `Read + Seek`: then
//! [`remote_archive`] returns it directly and this reader goes.

use crate::error::Result;
use crate::stores::remote_zip::RemoteZip;
use crate::task::Cancel;
use std::io::{self, Read, Seek, SeekFrom};
use std::time::Duration;

const CHUNK: u64 = 4 * 1024 * 1024;

/// A remote file read in 4 MiB chunks, the last 8 kept.
pub(crate) struct RangeReader {
    url: String,
    size: u64,
    position: u64,
    chunks: Vec<(u64, Vec<u8>)>,
    cancel: Cancel,
}

/// Opens a remote zip for `stores::remote_zip::extract_zip`.
pub(crate) fn remote_archive(url: &str, cancel: &Cancel) -> Result<RangeReader> {
    let zip = RemoteZip::open(url, cancel)?;
    Ok(RangeReader { url: zip.url, size: zip.size, position: 0, chunks: Vec::new(), cancel: cancel.clone() })
}

impl RangeReader {
    fn chunk(&mut self, index: u64) -> io::Result<&[u8]> {
        if let Some(found) = self.chunks.iter().position(|(cached, _)| *cached == index) {
            let chunk = self.chunks.remove(found);
            self.chunks.push(chunk);
        } else {
            self.cancel.check().map_err(io::Error::other)?;
            let start = index * CHUNK;
            let end = (start + CHUNK).min(self.size) - 1;
            let mut response = crate::net::agent(Duration::from_secs(120))
                .get(&self.url)
                .header("Range", format!("bytes={start}-{end}"))
                .call()
                .map_err(io::Error::other)?;
            if response.status().as_u16() != 206 {
                return Err(io::Error::other(format!("The download server returned HTTP {}.", response.status().as_u16())));
            }
            let data = response.body_mut().with_config().limit(CHUNK + 1).read_to_vec().map_err(io::Error::other)?;
            if data.len() as u64 != end - start + 1 {
                return Err(io::Error::other("The download was cut short."));
            }
            if self.chunks.len() >= 8 {
                self.chunks.remove(0);
            }
            self.chunks.push((index, data));
        }
        Ok(&self.chunks.last().expect("just added").1)
    }
}

impl Read for RangeReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.position >= self.size || buffer.is_empty() {
            return Ok(0);
        }
        let (index, offset) = (self.position / CHUNK, (self.position % CHUNK) as usize);
        let chunk = self.chunk(index)?;
        let count = buffer.len().min(chunk.len() - offset);
        buffer[..count].copy_from_slice(&chunk[offset..offset + count]);
        self.position += count as u64;
        Ok(count)
    }
}

impl Seek for RangeReader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let position = match to {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::End(offset) => self.size.checked_add_signed(offset),
            SeekFrom::Current(offset) => self.position.checked_add_signed(offset),
        };
        self.position = position.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Seek before the start."))?;
        Ok(self.position)
    }
}
