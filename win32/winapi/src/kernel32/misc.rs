use runtime::Context;

use crate::{
    Ptr,
    kernel32::{lock, teb, teb_mut},
    stub,
};

const ERROR_FILE_NOT_FOUND: u32 = 2;

#[win32_derive::dllexport]
pub fn GetLastError(ctx: &mut Context) -> u32 {
    teb(ctx).LastErrorValue
}

#[win32_derive::dllexport]
pub fn SetLastError(ctx: &mut Context, error: u32) {
    teb_mut(ctx).LastErrorValue = error;
}

#[win32_derive::dllexport]
pub fn GetComputerNameA(ctx: &mut Context, lpBuffer: Ptr<u8>, nSize: Ptr<u32>) -> bool {
    let name = b"THESEUS";
    let size = nSize.read(&ctx.memory).unwrap_or(0);
    if (size as usize) < name.len() + 1 {
        return false;
    }
    ctx.memory[lpBuffer.addr..][..name.len()].copy_from_slice(name);
    ctx.memory.write::<u8>(lpBuffer.addr + name.len() as u32, 0);
    nSize.write(&mut ctx.memory, name.len() as u32);
    true
}

#[repr(C)]
#[derive(Debug, Default, zerocopy::IntoBytes, zerocopy::Immutable)]
pub struct STARTUPINFOA {
    cb: u32,
    lpReserved: u32,
    lpDesktop: u32,
    lpTitle: u32,
    dwX: u32,
    dwY: u32,
    dwXSize: u32,
    dwYSize: u32,
    dwXCountChars: u32,
    dwYCountChars: u32,
    dwFillAttribute: u32,
    dwFlags: u32,
    wShowWindow: u16,
    cbReserved2: u16,
    lpReserved2: u32,
    hStdInput: u32,
    hStdOutput: u32,
    hStdError: u32,
}

#[win32_derive::dllexport]
pub fn GetStartupInfoA(ctx: &mut Context, lpStartupInfo: Ptr<STARTUPINFOA>) {
    let info = STARTUPINFOA {
        cb: std::mem::size_of::<STARTUPINFOA>() as u32,
        ..Default::default()
    };
    if lpStartupInfo.write(&mut ctx.memory, info).is_none() {
        log::error!("GetStartupInfoA: invalid output pointer {lpStartupInfo:?}");
    }
}

const WINDOWS_MAJOR_VERSION: u32 = 6;
const WINDOWS_MINOR_VERSION: u32 = 0;

#[win32_derive::dllexport]
pub fn IsProcessorFeaturePresent(_ctx: &mut Context, feature: u32) -> bool {
    feature == 8 // PF_RDTSC_INSTRUCTION_AVAILABLE, matching guest CPUID.
}

#[win32_derive::dllexport]
pub fn GetVersion(_ctx: &mut Context) -> u32 {
    // Match GetVersionExA's Win32 NT version and leave the Win9x bit clear.
    WINDOWS_MAJOR_VERSION | (WINDOWS_MINOR_VERSION << 8)
}

#[repr(C)]
#[derive(Debug, Default, zerocopy::IntoBytes, zerocopy::Immutable)]
pub struct OSVERSIONINFO {
    dwOSVersionInfoSize: u32,
    dwMajorVersion: u32,
    dwMinorVersion: u32,
    dwBuildNumber: u32,
    dwPlatformId: u32,
    //szCSDVersion: [u8; 128],
}

#[win32_derive::dllexport]
pub fn GetVersionExA(ctx: &mut Context, lpVersionInformation: Ptr<OSVERSIONINFO>) -> bool {
    let size = ctx.memory.read::<u32>(lpVersionInformation.addr);
    if size < std::mem::size_of::<OSVERSIONINFO>() as u32 {
        log::error!("GetVersionExA undersized buffer");
        return false;
    }

    let info = OSVERSIONINFO {
        dwOSVersionInfoSize: size,
        dwMajorVersion: WINDOWS_MAJOR_VERSION,
        dwMinorVersion: WINDOWS_MINOR_VERSION,
        dwPlatformId: 2, // VER_PLATFORM_WIN32_NT
        ..Default::default()
    };
    lpVersionInformation.write(&mut ctx.memory, info).unwrap();

    true
}

#[win32_derive::dllexport]
pub fn SetErrorMode(_ctx: &mut Context, mode: u32) -> u32 {
    std::mem::replace(&mut lock().error_mode, mode)
}

#[win32_derive::dllexport]
pub fn SetUnhandledExceptionFilter(_ctx: &mut Context, filter: Ptr<()>) -> u32 {
    std::mem::replace(&mut lock().exception_filter, filter.addr)
}

#[win32_derive::dllexport]
pub fn UnhandledExceptionFilter(_ctx: &mut Context, _ExceptionInfo: Ptr<()>) -> i32 {
    // "The process is being debugged, so the exception should be passed (as second chance) to the application's debugger."
    0 // EXCEPTION_CONTINUE_SEARCH
}

#[win32_derive::dllexport]
pub fn IsBadReadPtr(ctx: &mut Context, ptr: Ptr<()>, size: u32) -> bool {
    size != 0
        && (ptr.addr < 0x1000
            || ptr
                .addr
                .checked_add(size)
                .is_none_or(|end| end as usize > ctx.memory.bytes.len()))
}

#[win32_derive::dllexport]
pub fn IsBadWritePtr(ctx: &mut Context, ptr: Ptr<()>, size: u32) -> bool {
    IsBadReadPtr(ctx, ptr, size)
}

#[win32_derive::dllexport]
pub fn IsBadCodePtr(ctx: &mut Context, ptr: Ptr<()>) -> bool {
    ctx.blocks
        .binary_search_by_key(&ptr.addr, |&(address, _)| address)
        .is_err()
}

fn bad_string_ptr(ctx: &Context, ptr: u32, limit: u32, char_size: usize) -> bool {
    if limit == 0 {
        return false;
    }
    let Some(bytes) = ctx
        .memory
        .bytes
        .get(ptr as usize..)
        .filter(|_| ptr >= 0x1000)
    else {
        return true;
    };
    let characters = bytes.chunks_exact(char_size);
    characters.len() < limit as usize
        && !characters.into_iter().any(|ch| ch.iter().all(|&b| b == 0))
}

#[win32_derive::dllexport]
pub fn IsBadStringPtrA(ctx: &mut Context, ptr: Ptr<u8>, limit: u32) -> bool {
    bad_string_ptr(ctx, ptr.addr, limit, 1)
}

#[win32_derive::dllexport]
pub fn IsBadStringPtrW(ctx: &mut Context, ptr: Ptr<u16>, limit: u32) -> bool {
    bad_string_ptr(ctx, ptr.addr, limit, 2)
}

#[win32_derive::dllexport]
pub fn VirtualAlloc(
    _ctx: &mut Context,
    lpAddress: Ptr<()>,
    dwSize: u32,
    _flAllocationType: u32, /* VIRTUAL_ALLOCATION_TYPE */
    _flProtect: u32,        /* PAGE_PROTECTION_FLAGS */
) -> u32 {
    if lpAddress.addr != 0 {
        // Committing (or re-protecting) part of an earlier reservation; all our
        // memory is always committed, so just say yes.
        return lpAddress.addr;
    }
    lock().mappings.alloc("VirtualAlloc".into(), dwSize)
    /*
    let memory = sys.memory_mut();
    if lpAddress != 0 {
        // Changing flags on an existing address, hopefully.
        match memory
            .mappings
            .vec()
            .iter()
            .find(|&mapping| mapping.contains(lpAddress))
        {
            None => {
                log::error!("failing VirtualAlloc({lpAddress:x}, ...) refers to unknown mapping");
                return 0;
            }
            Some(_) => {
                // adjusting flags on existing mapping, ignore.
                return lpAddress;
            }
        }
    }
    // TODO round dwSize to page boundary

    let mapping = memory
        .mappings
        .alloc(memory.imp.mem(), dwSize, "VirtualAlloc".into());
    mapping.addr
    */
}

fn image_page_protection(ctx: &Context, image_base: u32, address: u32) -> u32 {
    use exe::pe::IMAGE_SCN;
    let header = &ctx.memory.bytes[image_base as usize..];
    if let Ok(exe::Parse::PE(image)) = exe::parse(header) {
        let rva = address - image_base;
        for section in image.sections {
            let start = section.VirtualAddress;
            if (start..start.saturating_add(section.SizeOfRawData.max(section.VirtualSize)))
                .contains(&rva)
                && let Ok(flags) = section.characteristics()
            {
                return match (
                    flags.contains(IMAGE_SCN::MEM_EXECUTE),
                    flags.contains(IMAGE_SCN::MEM_READ),
                    flags.contains(IMAGE_SCN::MEM_WRITE),
                ) {
                    (true, _, true) => 0x40,       // PAGE_EXECUTE_READWRITE
                    (true, true, false) => 0x20,   // PAGE_EXECUTE_READ
                    (true, false, false) => 0x10,  // PAGE_EXECUTE
                    (false, _, true) => 0x04,      // PAGE_READWRITE
                    (false, true, false) => 0x02,  // PAGE_READONLY
                    (false, false, false) => 0x01, // PAGE_NOACCESS
                };
            }
        }
    }
    0x02 // The PE header is read-only.
}

#[win32_derive::dllexport]
pub fn VirtualQuery(ctx: &mut Context, address: u32, info: Ptr<[u32; 7]>, length: u32) -> u32 {
    const INFORMATION_BYTES: u32 = 28;
    const MEM_COMMIT: u32 = 0x1000;
    const MEM_RESERVE: u32 = 0x2000;
    const MEM_FREE: u32 = 0x10000;
    const MEM_PRIVATE: u32 = 0x20000;
    const MEM_IMAGE: u32 = 0x1000000;
    if length < INFORMATION_BYTES
        || info.addr < 0x1000
        || (info.addr as usize).saturating_add(INFORMATION_BYTES as usize) > ctx.memory.bytes.len()
        || address as usize >= ctx.memory.bytes.len()
    {
        super::SetLastError(ctx, 87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    let page = address & !0xfff;
    let state = lock();
    let mappings = state.mappings.vec();
    let values = if let Some(mapping) = mappings.iter().find(|m| m.contains(page)) {
        let length = mapping.range().end - page;
        if mapping.addr == 0 {
            [page, 0, 0x01, length, MEM_RESERVE, 0, MEM_PRIVATE]
        } else if mapping.section && mapping.addr >= state.image_base {
            let protection = image_page_protection(ctx, state.image_base, address);
            [
                page,
                state.image_base,
                protection,
                length,
                MEM_COMMIT,
                protection,
                MEM_IMAGE,
            ]
        } else {
            // Allocated guest memory is committed and writable in the current mapping model.
            [
                page,
                mapping.addr,
                0x04,
                length,
                MEM_COMMIT,
                0x04,
                MEM_PRIVATE,
            ]
        }
    } else {
        let end = mappings
            .iter()
            .find(|m| m.addr > page)
            .map_or(ctx.memory.bytes.len() as u32, |m| m.addr);
        [page, 0, 0, end - page, MEM_FREE, 0, 0]
    };
    ctx.memory.write(info.addr, values);
    INFORMATION_BYTES
}

#[win32_derive::dllexport]
pub fn GetSystemInfo(ctx: &mut Context, info: Ptr<[u32; 9]>) {
    let last_address = (ctx.memory.bytes.len() as u32).saturating_sub(1);
    let _ = info.write(
        &mut ctx.memory,
        [
            0,      // PROCESSOR_ARCHITECTURE_INTEL
            0x1000, // Guest page size.
            0x1000, // First address after the reserved null page.
            last_address,
            1,      // Active processor mask.
            1,      // Logical processor count.
            586,    // PROCESSOR_INTEL_PENTIUM
            0x1000, // Guest mappings are page-aligned.
            5,      // Processor family and revision.
        ],
    );
}

#[win32_derive::dllexport]
pub fn GlobalMemoryStatus(ctx: &mut Context, info: Ptr<[u32; 8]>) {
    // Guest RAM and the address space share one backing allocation. There is
    // no guest paging file, so the same capacity also limits commitment.
    let capacity = ctx.memory.bytes.len() as u32;
    let occupied = lock()
        .mappings
        .vec()
        .iter()
        .map(|mapping| capacity.saturating_sub(mapping.addr).min(mapping.size))
        .sum::<u32>();
    let available = capacity.saturating_sub(occupied);
    let load = (u64::from(occupied) * 100)
        .checked_div(u64::from(capacity))
        .unwrap_or(0) as u32;
    let _ = info.write(
        &mut ctx.memory,
        [
            32, load, capacity, available, capacity, available, capacity, available,
        ],
    );
}

#[win32_derive::dllexport]
pub fn VirtualFree(
    _ctx: &mut Context,
    _lpAddress: Ptr<()>,
    _dwSize: u32,
    _dwFreeType: u32, /* VIRTUAL_FREE_TYPE */
) -> bool {
    true // success
}

#[win32_derive::dllexport]
pub fn OutputDebugStringA(ctx: &mut Context, text: Ptr<u8>) {
    if text.addr != 0 && log::log_enabled!(target: "guest_debug", log::Level::Trace) {
        log::trace!(target: "guest_debug", "{}", ctx.memory.read_str(text.addr));
    }
}

#[win32_derive::dllexport]
pub fn RtlUnwind(
    _ctx: &mut Context,
    _TargetFrame: Ptr<()>,
    _TargetIp: Ptr<()>,
    _ExceptionRecord: Ptr<()>,
    _ReturnValue: Ptr<()>,
) {
    todo!()
}

#[win32_derive::dllexport]
pub fn lstrcpyW(ctx: &mut Context, lpString1: Ptr<u16>, lpString2: Ptr<u16>) -> u32 /* WSTR */ {
    let buf = &ctx.memory[lpString2.addr..];
    let len = buf.chunks_exact(2).position(|c| c == &[0, 0]).unwrap();
    let src = lpString2.addr as usize;
    let dst = lpString1.addr as usize;
    ctx.memory
        .bytes
        .copy_within(src..src + len + 2, dst as usize);
    lpString1.addr
}

#[win32_derive::dllexport]
pub fn lstrlenW(ctx: &mut Context, lpString: Ptr<u16>) -> i32 {
    let buf = &ctx.memory[lpString.addr..];
    buf.chunks_exact(2).position(|c| c == &[0, 0]).unwrap() as i32
}

#[win32_derive::dllexport]
pub fn GetPrivateProfileIntW(
    _ctx: &mut Context,
    _lpAppName: Ptr<u16>,
    _lpKeyName: Ptr<u16>,
    nDefault: i32,
    _lpFileName: Ptr<u16>,
) -> i32 {
    stub!(nDefault)
}

#[win32_derive::dllexport]
pub fn GetPrivateProfileStringW(
    _ctx: &mut Context,
    _lpAppName: Ptr<u16>,
    _lpKeyName: Ptr<u16>,
    _lpDefault: Ptr<u16>,
    _lpReturnedString: Ptr<u16>,
    _nSize: u32,
    _lpFileName: Ptr<u16>,
) -> u32 {
    stub!(ERROR_FILE_NOT_FOUND)
}

/// Messages for system error codes are a numbered placeholder: there is no
/// message table to read them from. Inserts (`%1`) are left as they are.
#[win32_derive::dllexport]
pub fn FormatMessageA(
    ctx: &mut Context,
    dwFlags: u32,
    lpSource: Ptr<u8>,
    dwMessageId: u32,
    _dwLanguageId: u32,
    lpBuffer: u32,
    nSize: u32,
    _Arguments: u32,
) -> u32 {
    const ALLOCATE_BUFFER: u32 = 0x100;
    const FROM_STRING: u32 = 0x400;
    const FROM_SYSTEM: u32 = 0x1000;
    let text = if dwFlags & FROM_STRING != 0 {
        ctx.memory.read_str(lpSource.addr)
    } else if dwFlags & FROM_SYSTEM != 0 {
        format!("Error {dwMessageId}.\r\n")
    } else {
        SetLastError(ctx, 317); // ERROR_MR_MID_NOT_FOUND
        return 0;
    };
    log::warn!("FormatMessageA({dwMessageId}): {text:?}");
    let bytes = text.as_bytes();
    let len = bytes.len() as u32;
    let out = if dwFlags & ALLOCATE_BUFFER != 0 {
        let out = super::LocalAlloc(ctx, super::GMEM::empty(), (len + 1).max(nSize));
        if out == 0 {
            return 0;
        }
        ctx.memory.write::<u32>(lpBuffer, out);
        out
    } else {
        if len + 1 > nSize {
            SetLastError(ctx, 122); // ERROR_INSUFFICIENT_BUFFER
            return 0;
        }
        lpBuffer
    };
    ctx.memory[out..][..bytes.len()].copy_from_slice(bytes);
    ctx.memory.write::<u8>(out + len, 0);
    len
}

#[win32_derive::dllexport]
pub fn MulDiv(_ctx: &mut Context, nNumber: i32, nNumerator: i32, nDenominator: i32) -> i32 {
    if nDenominator == 0 {
        return -1;
    }
    // Rounded half away from zero, as Windows does.
    let product = nNumber as i64 * nNumerator as i64;
    let (d, half) = (nDenominator as i64, (nDenominator as i64).abs() / 2);
    let rounded = if (product < 0) != (d < 0) {
        (product - half * d.signum()) / d
    } else {
        (product + half * d.signum()) / d
    };
    i32::try_from(rounded).unwrap_or(-1)
}

#[win32_derive::dllexport]
pub fn IsValidCodePage(_ctx: &mut Context, CodePage: u32) -> bool {
    matches!(CodePage, 437 | 850 | 1252 | 65001)
}

#[win32_derive::dllexport]
pub fn IsValidLocale(_ctx: &mut Context, Locale: u32, _dwFlags: u32) -> bool {
    Locale & 0x3ff == 0x09 // English, the only language the guest speaks
}

#[win32_derive::dllexport]
pub fn SetConsoleCtrlHandler(_ctx: &mut Context, _HandlerRoutine: u32, _Add: bool) -> bool {
    true
}

#[win32_derive::dllexport]
pub fn Beep(_ctx: &mut Context, _dwFreq: u32, _dwDuration: u32) -> bool {
    true
}
