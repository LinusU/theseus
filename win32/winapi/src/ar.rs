//! Reader for the "DAVE"/"L07" packed archives Angel Studios games (Midtown
//! Madness 2) ship their data in.
//!
//! Layout, little-endian:
//! - a 0x800-byte header: `"DAVEL"` tag, a version byte (7 seen), then the
//!   record table and name table byte sizes at +8/+12;
//! - the record table at 0x800: 16-byte entries `{name_off, data_off, len,
//!   stored}` where `name_off` is relative to the name table;
//! - the NUL-separated name table immediately after the records;
//! - member payloads at the record's `data_off`.
//!
//! `stored < len` marks a packed member; this reader only serves raw members.
//! MM2's `aud/dmusic/*.dls` collections exist only inside `mm2aud.ar`, so the
//! DirectMusic loader resolves band `DMRF` file references through it.

use std::{
    collections::BTreeMap,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

const HEADER: u64 = 0x800;
const RECORD: u64 = 16;

/// One member's location inside its archive file.
struct Member {
    archive: PathBuf,
    /// Byte offset of the member's payload.
    offset: u64,
    /// On-disk byte count; equals `len` for raw members.
    stored: u64,
    /// Logical (unpacked) byte count.
    len: u64,
}

/// Read one archive's directory into name -> member entries. Bad or
/// unsupported files yield an empty map rather than an error — a stray `.ar`
/// file must not break content lookup for the rest.
fn scan_archive(path: &Path, out: &mut BTreeMap<String, Member>) {
    let Ok(mut file) = host::fs::OpenOptions::new().read(true).open(path) else {
        return;
    };
    let mut head = [0u8; HEADER as usize];
    if file.read_exact(&mut head).is_err() || &head[0..5] != b"DAVEL" {
        return;
    }
    let records_len = u32::from_le_bytes(head[8..12].try_into().unwrap()) as u64;
    let names_len = u32::from_le_bytes(head[12..16].try_into().unwrap()) as u64;
    let names_base = HEADER + records_len;
    if records_len > 64 * 1024 * 1024 || names_len > 64 * 1024 * 1024 {
        return;
    }
    let mut records = vec![0u8; records_len as usize];
    let mut names = vec![0u8; names_len as usize];
    if file.read_exact(&mut records).is_err()
        || file.seek(SeekFrom::Start(names_base)).is_err()
        || file.read_exact(&mut names).is_err()
    {
        return;
    }
    let count = records_len as usize / RECORD as usize;
    for i in 0..count {
        let rec = &records[i * RECORD as usize..(i + 1) * RECORD as usize];
        let name_off = u32::from_le_bytes(rec[0..4].try_into().unwrap()) as usize;
        let data_off = u32::from_le_bytes(rec[4..8].try_into().unwrap()) as u64;
        let len = u32::from_le_bytes(rec[8..12].try_into().unwrap()) as u64;
        let stored = u32::from_le_bytes(rec[12..16].try_into().unwrap()) as u64;
        let Some(name_end) = names
            .get(name_off..)
            .and_then(|n| n.iter().position(|&b| b == 0))
        else {
            continue;
        };
        let Ok(name) = std::str::from_utf8(&names[name_off..name_off + name_end]) else {
            continue;
        };
        out.entry(name.to_ascii_lowercase()).or_insert(Member {
            archive: path.to_path_buf(),
            offset: data_off,
            stored,
            len,
        });
    }
}

/// Index every `*.ar` member under `dir`, keyed by its lowercased
/// slash-separated name.
fn scan_dir(dir: &Path) -> BTreeMap<String, Member> {
    let mut out = BTreeMap::new();
    if let Ok(entries) = host::fs::read_dir(dir) {
        for entry in entries {
            if entry.name.to_ascii_lowercase().ends_with(".ar") {
                scan_archive(&dir.join(&entry.name), &mut out);
            }
        }
    }
    out
}

/// Match a member by full `dir/name` path or by path suffix, so both
/// `aud/dmusic/x.dls` and a bare `x.dls` resolve.
fn find<'a>(map: &'a BTreeMap<String, Member>, name: &str) -> Option<&'a Member> {
    let key = name.replace('\\', "/").to_ascii_lowercase();
    let key = key.trim_start_matches("./");
    map.get(key).or_else(|| {
        map.iter()
            .find(|(k, _)| {
                k.len() > key.len()
                    && k.ends_with(key)
                    && k.as_bytes()[k.len() - key.len() - 1] == b'/'
            })
            .map(|(_, m)| m)
    })
}

/// Read a member's raw bytes out of an archive under `dir`. Packed members
/// (`stored < len`) are not decoded and return `None`.
fn member_in(dir: &Path, name: &str) -> Option<Vec<u8>> {
    let map = scan_dir(dir);
    read_member(find(&map, name)?)
}

/// The same lookup against the archives in the process's current directory
/// (the `game/` install). Archives are rescanned per call — content loads
/// are rare enough that caching is not worth it.
pub(crate) fn member(name: &str) -> Option<Vec<u8>> {
    let dir = host::fs::current_dir().unwrap_or_else(|_| ".".into());
    member_in(&dir, name)
}

fn read_member(m: &Member) -> Option<Vec<u8>> {
    if m.stored != m.len {
        log::debug!(
            "ar member {:?} is packed ({}/{}): cannot serve",
            m.archive,
            m.stored,
            m.len
        );
        return None;
    }
    let mut file = host::fs::OpenOptions::new()
        .read(true)
        .open(&m.archive)
        .ok()?;
    if file.seek(SeekFrom::Start(m.offset)).is_err() {
        return None;
    }
    let mut out = vec![0u8; m.stored as usize];
    file.read_exact(&mut out).ok()?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Write a minimal archive holding `entries` (name -> payload) into `dir`.
    fn write_archive(dir: &Path, entries: &[(&str, &[u8])]) -> PathBuf {
        let path = dir.join("test.ar");
        let mut records = Vec::new();
        let mut names = Vec::new();
        let mut blobs = Vec::new();
        let mut data_off = HEADER + (entries.len() as u64 + 1) * RECORD; // rough; fixed below
        for (name, payload) in entries {
            records.extend_from_slice(&(names.len() as u32).to_le_bytes());
            names.extend_from_slice(name.as_bytes());
            names.push(0);
            records.extend_from_slice(&(data_off as u32).to_le_bytes());
            records.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            records.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            blobs.push((data_off, payload));
            data_off = (data_off + payload.len() as u64 + 0x7ff) & !0x7ff;
        }
        // Recompute: record table is padded to its own size; data follows the
        // name table. Shift the offsets by where the table actually lands.
        let rec_len = records.len() as u64;
        let names_base = HEADER + rec_len;
        let data_base = (names_base + names.len() as u64 + 0x7ff) & !0x7ff;
        let mut out = vec![0u8; HEADER as usize];
        out[0..4].copy_from_slice(b"DAVE");
        out[4..7].copy_from_slice(b"L07");
        out[8..12].copy_from_slice(&(rec_len as u32).to_le_bytes());
        out[12..16].copy_from_slice(&(names.len() as u32).to_le_bytes());
        out.extend_from_slice(&records);
        out.resize(names_base as usize, 0);
        out.extend_from_slice(&names);
        out.resize(data_base as usize, 0);
        // Patch the offsets to data_base-relative positions.
        let mut off = data_base;
        for (i, (_, payload)) in entries.iter().enumerate() {
            out.resize(off as usize, 0);
            out.extend_from_slice(payload);
            let rec = i * RECORD as usize + HEADER as usize;
            out[rec + 4..rec + 8].copy_from_slice(&(off as u32).to_le_bytes());
            off = (off + payload.len() as u64 + 0x7ff) & !0x7ff;
        }
        std::fs::write(&path, out).unwrap();
        let _ = names_base;
        let _ = blobs;
        path
    }

    #[test]
    fn archive_member_lookup_reads_raw_members() {
        let dir = std::env::temp_dir().join(format!("theseus-ar-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        write_archive(
            &dir,
            &[
                ("aud/dmusic/DLS Collection1.dls", b"RIFF-DLS-DATA"),
                ("aud/ambient/horns.csv", b"horn,data"),
            ],
        );
        assert_eq!(
            member_in(&dir, "aud/dmusic/DLS Collection1.dls").as_deref(),
            Some(b"RIFF-DLS-DATA".as_ref())
        );
        // Bare names resolve by suffix and separators/case are ignored.
        assert_eq!(
            member_in(&dir, "DLS Collection1.dls").as_deref(),
            Some(b"RIFF-DLS-DATA".as_ref())
        );
        assert_eq!(
            member_in(&dir, "AUD\\DMUSIC\\DLS COLLECTION1.DLS").as_deref(),
            Some(b"RIFF-DLS-DATA".as_ref())
        );
        assert_eq!(member_in(&dir, "missing.dls"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
