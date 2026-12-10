//! Version queries over PE file resources.

use std::ops::Range;

use runtime::Context;

use crate::{Ptr, kernel32};

fn file_range(pe: &exe::PE, rva: Range<u32>) -> Option<Range<usize>> {
    pe.sections.iter().find_map(|section| {
        let first = rva.start.checked_sub(section.VirtualAddress)?;
        let last = rva.end.checked_sub(section.VirtualAddress)?;
        if last > section.SizeOfRawData {
            return None;
        }
        let start = section.PointerToRawData.checked_add(first)?;
        let end = section.PointerToRawData.checked_add(last)?;
        Some(start as usize..end as usize)
    })
}

fn version_info(ctx: &Context, filename: Ptr<u8>) -> Option<Vec<u8>> {
    let filename = ctx.memory.read_str(filename.addr);
    let data = host::fs::read(kernel32::resolve_path(&filename)).ok()?;
    let exe::Parse::PE(pe) = exe::parse(&data).ok()? else {
        return None;
    };
    let dir = pe.get_data_directory(exe::pe::IMAGE_DIRECTORY_ENTRY::RESOURCE)?;
    let resources = data.get(file_range(&pe, dir.as_range())?)?;
    if resources.len() < 16 {
        return None;
    }
    let range = exe::find_resource(
        resources,
        exe::ResourceName::Id(16),
        exe::ResourceName::Id(1),
    )?;
    let resource = data.get(file_range(&pe, range)?)?;
    let length = word(resource, 0)? as usize;
    Some(resource.get(..length)?.to_vec())
}

#[win32_derive::dllexport]
pub fn GetFileVersionInfoSizeA(ctx: &mut Context, filename: Ptr<u8>, handle: Ptr<u32>) -> u32 {
    if handle.addr != 0 {
        handle.write(&mut ctx.memory, 0);
    }
    if let Some(version) = version_info(ctx, filename) {
        // Reserve room for ANSI strings derived from the UTF-16 resource.
        return version.len() as u32 * 2;
    }
    kernel32::SetLastError(ctx, 1813); // ERROR_RESOURCE_TYPE_NOT_FOUND
    0
}

#[win32_derive::dllexport]
pub fn GetFileVersionInfoA(
    ctx: &mut Context,
    filename: Ptr<u8>,
    _handle: u32,
    length: u32,
    buffer: Ptr<u8>,
) -> bool {
    let Some(version) = version_info(ctx, filename) else {
        kernel32::SetLastError(ctx, 1813);
        return false;
    };
    let Some(end) = buffer.addr.checked_add(length) else {
        return false;
    };
    let Some(dest) = ctx.memory.bytes.get_mut(buffer.addr as usize..end as usize) else {
        return false;
    };
    if dest.len() < version.len() * 2 {
        kernel32::SetLastError(ctx, 122); // ERROR_INSUFFICIENT_BUFFER
        return false;
    }
    dest[..version.len()].copy_from_slice(&version);
    dest[version.len()..version.len() * 2].fill(0);
    true
}

struct VersionBlock<'a> {
    key: String,
    value: Range<usize>,
    is_text: bool,
    bytes: &'a [u8],
    extent: Range<usize>,
}

fn word(bytes: &[u8], start: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        bytes.get(start..start.checked_add(2)?)?.try_into().ok()?,
    ))
}

impl<'a> VersionBlock<'a> {
    fn parse(bytes: &'a [u8], start: usize) -> Option<Self> {
        let end = start.checked_add(word(bytes, start)? as usize)?;
        let block = bytes.get(start..end)?;
        let value_len = word(block, 2)? as usize;
        let is_text = word(block, 4)? == 1;
        let mut cursor = 6;
        let mut key = Vec::new();
        loop {
            let code = word(block, cursor)?;
            cursor += 2;
            if code == 0 {
                break;
            }
            key.push(code);
        }
        let value_start = (start + cursor).next_multiple_of(4);
        let value_end = value_start + value_len * if is_text { 2 } else { 1 };
        if value_end > end {
            return None;
        }
        Some(Self {
            key: String::from_utf16_lossy(&key),
            value: value_start..value_end,
            is_text,
            bytes,
            extent: start..end,
        })
    }

    fn child(&self, name: &str) -> Option<Self> {
        let mut address = self.value.end.next_multiple_of(4);
        while address < self.extent.end {
            let child = Self::parse(self.bytes.get(..self.extent.end)?, address)?;
            if child.key.eq_ignore_ascii_case(name) {
                return Some(child);
            }
            address = child.extent.end.next_multiple_of(4);
        }
        None
    }
}

#[win32_derive::dllexport]
pub fn VerQueryValueA(
    ctx: &mut Context,
    block: Ptr<u8>,
    path: Ptr<u8>,
    value: Ptr<u32>,
    length: Ptr<u32>,
) -> bool {
    let path = ctx.memory.read_str(path.addr);
    let start = block.addr as usize;
    let Some(bytes) = ctx.memory.bytes.get(start..) else {
        return false;
    };
    let Some(mut node) = VersionBlock::parse(bytes, 0) else {
        return false;
    };
    let total = node.extent.end;
    for key in path.split('\\').filter(|key| !key.is_empty()) {
        let Some(child) = node.child(key) else {
            return false;
        };
        node = child;
    }
    let mut address = block.addr + node.value.start as u32;
    let mut size = node.value.len() as u32;
    if node.is_text {
        let words = bytes[node.value]
            .chunks_exact(2)
            .map(|p| u16::from_le_bytes([p[0], p[1]]));
        let ansi: Vec<u8> = char::decode_utf16(words.take_while(|&word| word != 0))
            .map(|code| {
                code.ok()
                    .and_then(|code| u8::try_from(u32::from(code)).ok())
                    .unwrap_or(b'?')
            })
            .chain([0])
            .collect();
        address += total as u32;
        size = ansi.len() as u32;
        let Some(dest) = ctx
            .memory
            .bytes
            .get_mut(address as usize..address as usize + ansi.len())
        else {
            return false;
        };
        dest.copy_from_slice(&ansi);
    }
    if length.addr != 0 {
        length.write(&mut ctx.memory, size);
    }
    value.write(&mut ctx.memory, address).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(key: &str, value: &[u8], text: bool, child: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0; 6];
        bytes.extend(key.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
        bytes.resize(bytes.len().next_multiple_of(4), 0);
        bytes.extend_from_slice(value);
        bytes.resize(bytes.len().next_multiple_of(4), 0);
        bytes.extend_from_slice(child);
        let length = bytes.len() as u16;
        bytes[0..2].copy_from_slice(&length.to_le_bytes());
        let words = value.len() as u16 / if text { 2 } else { 1 };
        bytes[2..4].copy_from_slice(&words.to_le_bytes());
        bytes[4..6].copy_from_slice(&u16::from(text).to_le_bytes());
        bytes
    }

    #[test]
    fn version_blocks_find_named_values_and_bound_sizes() {
        let value = [b'1', 0, b'.', 0, b'2', 0, 0, 0];
        let child = block("FileVersion", &value, true, &[]);
        let mut root = block("VS_VERSION_INFO", &[0xbd, 0x04, 0xef, 0xfe], false, &child);
        let version = VersionBlock::parse(&root, 0).unwrap();
        let version = version.child("fileversion").unwrap();
        assert!(version.is_text);
        assert_eq!(&root[version.value], &value);
        root[0] = 0xff;
        assert!(VersionBlock::parse(&root, 0).is_none());
    }
}
