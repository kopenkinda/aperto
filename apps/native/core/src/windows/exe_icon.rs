//! The icon Explorer shows for an .exe: first icon group, largest then deepest image (spec:
//! windows.md §12), and the machine an .exe is built for. Owner: windows.

use std::fs::File;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};

const RT_ICON: u32 = 3;
const RT_GROUP_ICON: u32 = 14;
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

/// Writes the icon to a temp `.png` or `.ico` the caller deletes; `None` for anything unreadable.
pub fn extract_icon(exe: &Path) -> Option<PathBuf> {
    let file = File::open(exe).ok()?;
    let icon = read_icon(&file)?;
    let png = icon.starts_with(PNG);
    let bytes = if png { icon } else { wrap_ico(&icon)? };
    let output =
        std::env::temp_dir().join(format!("aperto-icon-{}.{}", uuid::Uuid::new_v4(), if png { "png" } else { "ico" }));
    std::fs::write(&output, bytes).ok()?;
    Some(output)
}

/// The machine in an .exe's or .dll's PE header: `0x14C` x86, `0x8664` x64, `0xAA64` ARM64.
pub(crate) fn pe_machine(path: &Path) -> Option<u16> {
    let file = File::open(path).ok()?;
    let dos = read(&file, 0, 64)?;
    if &dos[..2] != b"MZ" {
        return None;
    }
    let header = read(&file, u64::from(u32_at(&dos, 0x3C)?), 6)?;
    if &header[..4] != b"PE\0\0" {
        return None;
    }
    u16_at(&header, 4)
}

/// Exactly `length` bytes at `position`. Resource data in game executables is small; anything
/// larger than 16 MiB is not an icon worth reading.
fn read(file: &File, position: u64, length: usize) -> Option<Vec<u8>> {
    if length == 0 || length > 16 * 1024 * 1024 {
        return None;
    }
    let mut buffer = vec![0; length];
    file.read_exact_at(&mut buffer, position).ok()?;
    Some(buffer)
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

#[derive(Clone, Copy)]
struct Entry {
    /// `None` for named entries (high bit set); icons are looked up by numeric id.
    id: Option<u32>,
    directory: bool,
    offset: u64,
}

struct Resources<'a> {
    file: &'a File,
    /// (VirtualAddress, max(VirtualSize, SizeOfRawData), PointerToRawData)
    sections: Vec<(u64, u64, u64)>,
    base: u64,
}

impl Resources<'_> {
    /// File offset of a relative virtual address.
    fn at(&self, address: u64) -> Option<u64> {
        let (start, _, offset) =
            self.sections.iter().find(|(start, size, _)| address >= *start && address < start + size)?;
        Some(offset + address - start)
    }

    /// Entries of the resource directory at `offset`, relative to the resource section.
    fn entries(&self, offset: u64) -> Option<Vec<Entry>> {
        let header = read(self.file, self.base + offset, 16)?;
        let count = u16_at(&header, 12)? as usize + u16_at(&header, 14)? as usize;
        if count > 4096 {
            return None;
        }
        if count == 0 {
            return Some(Vec::new());
        }
        let list = read(self.file, self.base + offset + 16, count * 8)?;
        (0..count)
            .map(|index| {
                let name = u32_at(&list, index * 8)?;
                let target = u32_at(&list, index * 8 + 4)?;
                Some(Entry {
                    id: (name & 0x8000_0000 == 0).then_some(name),
                    directory: target & 0x8000_0000 != 0,
                    offset: u64::from(target & 0x7FFF_FFFF),
                })
            })
            .collect()
    }

    /// The data of the first language under a type or name entry.
    fn data(&self, entry: Entry) -> Option<Vec<u8>> {
        let mut current = entry;
        let mut depth = 0;
        while current.directory {
            if depth > 2 {
                return None;
            }
            depth += 1;
            current = *self.entries(current.offset)?.first()?;
        }
        let leaf = read(self.file, self.base + current.offset, 8)?;
        read(self.file, self.at(u64::from(u32_at(&leaf, 0)?))?, u32_at(&leaf, 4)? as usize)
    }
}

fn read_icon(file: &File) -> Option<Vec<u8>> {
    let dos = read(file, 0, 64)?;
    if &dos[..2] != b"MZ" {
        return None;
    }
    let pe = u64::from(u32_at(&dos, 0x3C)?);
    let header = read(file, pe, 24)?;
    if &header[..4] != b"PE\0\0" {
        return None;
    }
    let section_count = u16_at(&header, 6)? as usize;
    let optional_size = u16_at(&header, 20)? as usize;
    let optional = read(file, pe + 24, optional_size)?;
    let directories = match u16_at(&optional, 0)? {
        0x20B => 112,
        0x10B => 96,
        _ => return None,
    };
    if optional_size < directories + 24 {
        return None;
    }
    let resource_address = u64::from(u32_at(&optional, directories + 16)?);
    if resource_address == 0 {
        return None;
    }
    let table = read(file, pe + 24 + optional_size as u64, section_count * 40)?;
    let sections = (0..section_count)
        .map(|index| {
            let at = |field| u32_at(&table, index * 40 + field).map(u64::from);
            Some((at(12)?, at(8)?.max(at(16)?), at(20)?))
        })
        .collect::<Option<Vec<_>>>()?;
    let mut resources = Resources { file, sections, base: 0 };
    resources.base = resources.at(resource_address)?;

    let types = resources.entries(0)?;
    let find = |id| types.iter().find(|entry| entry.id == Some(id) && entry.directory).copied();
    let (groups, icons) = (find(RT_GROUP_ICON)?, find(RT_ICON)?);
    let group = *resources.entries(groups.offset)?.first()?;
    let directory = resources.data(group)?;
    if directory.len() < 6 {
        return None;
    }
    let count = (u16_at(&directory, 4)? as usize).min((directory.len() - 6) / 14);
    let mut images: Vec<(u32, u16, u16)> = (0..count)
        .map(|index| {
            let entry = 6 + index * 14;
            // A width of 0 means 256 pixels.
            let size = match directory[entry] {
                0 => 256,
                width => u32::from(width),
            };
            Some((size, u16_at(&directory, entry + 6)?, u16_at(&directory, entry + 12)?))
        })
        .collect::<Option<_>>()?;
    images.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    let available = resources.entries(icons.offset)?;
    for (_, _, id) in images {
        if let Some(entry) = available.iter().find(|entry| entry.id == Some(u32::from(id))) {
            return resources.data(*entry);
        }
    }
    None
}

/// Wraps one bitmap icon image (a BITMAPINFOHEADER whose height covers the image and its mask)
/// in a one-image .ico that `sips` can convert.
fn wrap_ico(image: &[u8]) -> Option<Vec<u8>> {
    let i32_at = |at| u32_at(image, at).map(|value| value as i32);
    let width = i32_at(4)?;
    let height = i32_at(8)? / 2;
    let depth = u16_at(image, 14)?;
    let side = |value: i32| if value >= 256 { 0 } else { value as u8 };
    let mut ico = Vec::with_capacity(22 + image.len());
    ico.extend_from_slice(&[0, 0, 1, 0, 1, 0]);
    ico.extend_from_slice(&[side(width), side(height), 0, 0]);
    ico.extend_from_slice(&1u16.to_le_bytes());
    ico.extend_from_slice(&depth.to_le_bytes());
    ico.extend_from_slice(&(image.len() as u32).to_le_bytes());
    ico.extend_from_slice(&22u32.to_le_bytes());
    ico.extend_from_slice(image);
    Some(ico)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal 64-bit PE file whose resources hold one icon group with the given images
    /// (the Electron test's fixture, byte for byte).
    fn executable(images: &[(u32, Vec<u8>)]) -> Vec<u8> {
        let mut rsrc = vec![0u8; 4096];
        fn put16(buffer: &mut [u8], at: usize, value: u16) {
            buffer[at..at + 2].copy_from_slice(&value.to_le_bytes());
        }
        fn put32(buffer: &mut [u8], at: usize, value: u32) {
            buffer[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        fn directory(rsrc: &mut [u8], offset: usize, entries: &[(u32, u32)]) {
            put16(rsrc, offset + 14, entries.len() as u16);
            for (index, (id, target)) in entries.iter().enumerate() {
                put32(rsrc, offset + 16 + index * 8, *id);
                put32(rsrc, offset + 20 + index * 8, *target);
            }
        }
        let sub = |offset: usize| offset as u32 | 0x8000_0000;
        let rva = 0x1000u32;
        let n = images.len();
        directory(&mut rsrc, 0, &[(3, sub(32)), (14, sub(32 + 16 + n * 8))]);
        let names: Vec<_> = (0..n).map(|index| (index as u32 + 1, sub(256 + index * 24))).collect();
        directory(&mut rsrc, 32, &names);
        directory(&mut rsrc, 32 + 16 + n * 8, &[(1, sub(232))]);
        let mut data = 1024;
        let mut leaf = |rsrc: &mut Vec<u8>, directory_offset: usize, entry_offset: usize, bytes: &[u8]| {
            directory(rsrc, directory_offset, &[(0x409, entry_offset as u32)]);
            put32(rsrc, entry_offset, rva + data as u32);
            put32(rsrc, entry_offset + 4, bytes.len() as u32);
            rsrc[data..data + bytes.len()].copy_from_slice(bytes);
            data += bytes.len();
        };
        let mut group = vec![0u8; 6 + n * 14];
        put16(&mut group, 2, 1);
        put16(&mut group, 4, n as u16);
        for (index, (size, _)) in images.iter().enumerate() {
            group[6 + index * 14] = if *size == 256 { 0 } else { *size as u8 };
            put16(&mut group, 6 + index * 14 + 6, 32);
            put16(&mut group, 6 + index * 14 + 12, index as u16 + 1);
        }
        leaf(&mut rsrc, 232, 600, &group);
        for (index, (_, bytes)) in images.iter().enumerate() {
            leaf(&mut rsrc, 256 + index * 24, 608 + index * 8, bytes);
        }

        let mut headers = vec![0u8; 0x200];
        headers[..2].copy_from_slice(b"MZ");
        put32(&mut headers, 0x3C, 64);
        headers[64..68].copy_from_slice(b"PE\0\0");
        put16(&mut headers, 64 + 6, 1);
        put16(&mut headers, 64 + 20, 240);
        put16(&mut headers, 88, 0x20B);
        put32(&mut headers, 88 + 128, rva);
        put32(&mut headers, 88 + 132, rsrc.len() as u32);
        headers[328..333].copy_from_slice(b".rsrc");
        put32(&mut headers, 328 + 8, rsrc.len() as u32);
        put32(&mut headers, 328 + 12, rva);
        put32(&mut headers, 328 + 16, rsrc.len() as u32);
        put32(&mut headers, 328 + 20, 0x200);
        headers.extend(rsrc);
        headers
    }

    fn extract(images: &[(u32, Vec<u8>)]) -> (PathBuf, Vec<u8>) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Game.exe");
        std::fs::write(&file, executable(images)).unwrap();
        let icon = extract_icon(&file).expect("an icon");
        let bytes = std::fs::read(&icon).unwrap();
        std::fs::remove_file(&icon).unwrap();
        (icon, bytes)
    }

    #[test]
    fn extracts_the_largest_image_of_the_first_icon_group() {
        let png = |marker: &str| [PNG, marker.as_bytes()].concat();
        let (icon, bytes) = extract(&[(32, png("small")), (256, png("large"))]);
        assert_eq!(icon.extension().unwrap(), "png");
        assert_eq!(&bytes[8..], b"large");
    }

    #[test]
    fn wraps_a_bitmap_image_in_an_ico_that_sips_can_read() {
        // BITMAPINFOHEADER: size 40, width 48, height 96 (image + mask), 1 plane, 32 bits.
        let mut bitmap = vec![0u8; 40 + 16];
        bitmap[..4].copy_from_slice(&40u32.to_le_bytes());
        bitmap[4..8].copy_from_slice(&48i32.to_le_bytes());
        bitmap[8..12].copy_from_slice(&96i32.to_le_bytes());
        bitmap[12..14].copy_from_slice(&1u16.to_le_bytes());
        bitmap[14..16].copy_from_slice(&32u16.to_le_bytes());
        let (icon, bytes) = extract(&[(48, bitmap.clone())]);
        assert_eq!(icon.extension().unwrap(), "ico");
        let mut header = vec![0, 0, 1, 0, 1, 0, 48, 48, 0, 0, 1, 0, 32, 0];
        header.extend((bitmap.len() as u32).to_le_bytes());
        header.extend(22u32.to_le_bytes());
        assert_eq!(&bytes[..22], &header[..]);
        assert_eq!(&bytes[22..], &bitmap[..]);
    }

    #[test]
    fn returns_none_for_files_that_are_not_executables() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Game.exe");
        std::fs::write(&file, "not a program").unwrap();
        assert_eq!(extract_icon(&file), None);
    }
}
