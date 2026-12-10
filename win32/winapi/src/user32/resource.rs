use runtime::*;

use super::*;
use crate::{Ptr, gdi32, handle::HANDLE, kernel32, stub};

#[win32_derive::dllexport]
pub fn LoadIconA(_ctx: &mut Context, _hInstance: HINSTANCE, _lpIconName: Ptr<u8>) -> HICON {
    stub!(0)
}

#[derive(Debug, PartialEq, Eq, win32_derive::ABIEnum)]
pub enum IMAGE {
    BITMAP = 0,
    ICON = 1,
    CURSOR = 2,
}

fn is_intresource(x: u32) -> bool {
    x >> 16 == 0
}

#[win32_derive::dllexport]
pub fn LoadImageA(
    ctx: &mut Context,
    hInst: HINSTANCE,
    name: Ptr<u8>,
    typ: IMAGE,
    cx: u32,
    cy: u32,
    flags: u32,
) -> HANDLE {
    const LR_LOADFROMFILE: u32 = 0x0010;
    const LR_CREATEDIBSECTION: u32 = 0x2000;
    let dib_section = flags & LR_CREATEDIBSECTION != 0;
    if flags & LR_LOADFROMFILE != 0 {
        if typ != IMAGE::BITMAP || is_intresource(name.addr) {
            return HANDLE::null();
        }
        return load_bitmap_file(ctx, name, cx, cy, dib_section);
    }
    if typ == IMAGE::CURSOR {
        return HANDLE::from_raw(LoadCursorA(ctx, hInst, name));
    }
    if typ != IMAGE::BITMAP || !is_intresource(name.addr) {
        return HANDLE::null();
    }
    let name = exe::ResourceName::Id(name.addr);
    let typ = exe::ResourceName::Id(exe::RT::BITMAP as u32);
    let Some(buf) = kernel32::lock().find_module_resource(ctx, hInst, typ, name) else {
        log::warn!("LoadImage: resource not found");
        return HANDLE::null();
    };
    let (mut bitmap, pixels) = gdi32::Bitmap::parse(buf);
    if (cx != 0 && bitmap.width != cx) || (cy != 0 && bitmap.height != cy) {
        return HANDLE::null();
    }

    if dib_section {
        let pixels = pixels.to_vec();
        return load_bitmap_pixels(ctx, bitmap, &pixels, true);
    }
    let pixels = unsafe { pixels.as_ptr().offset_from_unsigned(ctx.memory.as_ptr()) };
    bitmap.pixels = pixels as u32;

    gdi32::lock().new_bitmap_handle(bitmap).0
}

fn load_bitmap_file(
    ctx: &mut Context,
    name: Ptr<u8>,
    cx: u32,
    cy: u32,
    dib_section: bool,
) -> HANDLE {
    use std::io::Read;

    let name = ctx.memory.read_str(name.addr);
    let path = kernel32::resolve_path(&name);
    let Ok(file) = host::fs::OpenOptions::new().read(true).open(path) else {
        kernel32::SetLastError(ctx, 2); // ERROR_FILE_NOT_FOUND
        return HANDLE::null();
    };
    let mut bytes = Vec::new();
    if file.take(64 << 20).read_to_end(&mut bytes).is_err() {
        return HANDLE::null();
    }
    let Some((bitmap, pixels)) = gdi32::Bitmap::from_file(&bytes) else {
        kernel32::SetLastError(ctx, 13); // ERROR_INVALID_DATA
        return HANDLE::null();
    };
    if (cx != 0 && bitmap.width != cx) || (cy != 0 && bitmap.height != cy) {
        return HANDLE::null();
    }
    load_bitmap_pixels(ctx, bitmap, pixels, dib_section)
}

fn load_bitmap_pixels(
    ctx: &mut Context,
    mut bitmap: gdi32::Bitmap,
    pixels: &[u8],
    dib_section: bool,
) -> HANDLE {
    let pixels_addr = kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, pixels.len() as u32);
    let Some(pixels_addr) = pixels_addr else {
        kernel32::SetLastError(ctx, 8); // ERROR_NOT_ENOUGH_MEMORY
        return HANDLE::null();
    };
    bitmap.pixels = pixels_addr;
    bitmap.dib_section = dib_section;
    bitmap.pixels_mut(&mut ctx.memory).copy_from_slice(pixels);
    gdi32::lock().new_owned_bitmap_handle(bitmap)
}

pub type HICON = u32;
pub type HMENU = u32;

const RT_ACCELERATOR: u32 = 9;

fn load_accelerator_table(ctx: &mut Context, module: HINSTANCE, resource: u32) -> HACCEL {
    if resource == 0 {
        return 0;
    }
    let size = kernel32::SizeofResource(ctx, module, resource);
    state().accelerators.borrow_mut().insert(resource, size);
    resource
}

#[win32_derive::dllexport]
pub fn LoadAcceleratorsA(ctx: &mut Context, module: HINSTANCE, name: Ptr<u8>) -> HACCEL {
    let resource = kernel32::FindResourceA(ctx, module, name, Ptr::new(RT_ACCELERATOR));
    load_accelerator_table(ctx, module, resource)
}

#[win32_derive::dllexport]
pub fn LoadAcceleratorsW(ctx: &mut Context, module: HINSTANCE, name: Ptr<u16>) -> HACCEL {
    let resource = kernel32::FindResourceW(ctx, module, name, Ptr::new(RT_ACCELERATOR));
    load_accelerator_table(ctx, module, resource)
}

#[win32_derive::dllexport]
pub fn LoadIconW(
    _ctx: &mut Context,
    _hInstance: HINSTANCE,
    _lpIconName: Ptr<u16>, /* WSTR */
) -> HICON {
    stub!(0)
}

#[win32_derive::dllexport]
pub fn LoadMenuW(
    _ctx: &mut Context,
    _hInstance: HINSTANCE,
    _lpMenuName: Ptr<u16>, /* WSTR */
) -> HMENU {
    stub!(0)
}

fn find_string(ctx: &Context, module: HINSTANCE, uID: u32) -> Option<&[u8]> {
    // Strings are stored as blocks of 16 consecutive strings.
    let (resource_id, index) = ((uID >> 4) + 1, uID & 0xF);

    let mut block = kernel32::lock().find_module_resource(
        ctx,
        module,
        exe::ResourceName::Id(exe::RT::STRING as u32),
        exe::ResourceName::Id(resource_id),
    )?;

    use zerocopy::FromBytes;
    // Each block is a sequence of two byte length-prefixed strings.
    // Iterate through them to find the requested index.
    for i in 0.. {
        let (len, rest) = <u16>::read_from_prefix(block).ok()?;
        let (cur, next) = rest.split_at_checked(len as usize * 2)?;
        if i == index {
            return Some(cur);
        }
        block = next;
    }
    unreachable!()
}

#[win32_derive::dllexport]
pub fn LoadStringW(
    ctx: &mut Context,
    module: HINSTANCE,
    id: u32,
    buffer: Ptr<u16>,
    capacity: i32,
) -> i32 {
    if capacity < 0 || buffer.addr == 0 {
        return 0;
    }
    let Some(bytes) = find_string(ctx, module, id) else {
        return 0;
    };
    if capacity == 0 {
        let length = bytes.len() as i32 / 2;
        let address = (bytes.as_ptr() as usize - ctx.memory.as_ptr() as usize) as u32;
        Ptr::<u32>::new(buffer.addr).write(&mut ctx.memory, address);
        return length;
    }
    let words = bytes
        .chunks_exact(2)
        .take(capacity as usize - 1)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect::<Vec<_>>();
    for (index, word) in words.iter().copied().chain([0]).enumerate() {
        ctx.memory.write(buffer.addr + 2 * index as u32, word);
    }
    words.len() as i32
}

#[win32_derive::dllexport]
pub fn LoadStringA(
    ctx: &mut Context,
    module: HINSTANCE,
    id: u32,
    buffer: Ptr<u8>,
    capacity: i32,
) -> i32 {
    if capacity <= 0 || buffer.addr == 0 {
        return 0;
    }
    let Some(bytes) = find_string(ctx, module, id) else {
        return 0;
    };
    let mut text = char::decode_utf16(
        bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]])),
    )
    .take(capacity as usize - 1)
    .map(|ch| {
        ch.ok()
            .and_then(|ch| u8::try_from(u32::from(ch)).ok())
            .unwrap_or(b'?')
    })
    .collect::<Vec<_>>();
    let length = text.len() as i32;
    text.push(0);
    ctx.memory[buffer.addr..][..text.len()].copy_from_slice(&text);
    length
}
