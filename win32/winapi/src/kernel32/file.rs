use std::io::{Read, Seek, SeekFrom, Write};

use runtime::Context;

use crate::{
    Ptr,
    kernel32::{Object, lock},
};

pub type HANDLE = u32;

#[derive(Debug, PartialEq, Eq, win32_derive::ABIEnum)]
pub enum CreationDisposition {
    CREATE_NEW = 1,
    CREATE_ALWAYS = 2,
    OPEN_EXISTING = 3,
    OPEN_ALWAYS = 4,
    TRUNCATE_EXISTING = 5,
}

#[derive(Debug, PartialEq, Eq, win32_derive::ABIEnum)]
pub enum MoveMethod {
    FILE_BEGIN = 0,
    FILE_CURRENT = 1,
    FILE_END = 2,
}

const STDIN_HFILE: HANDLE = 0xF11E_0001;
const STDOUT_HFILE: HANDLE = 0xF11E_0002;
const STDERR_HFILE: HANDLE = 0xF11E_0003;

const INVALID_SET_FILE_POINTER: u32 = 0xFFFF_FFFF;

const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;

const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
const FILE_ATTRIBUTE_READONLY: u32 = 1;

/// The host directory that maps to the root of the C: drive: the process's
/// initial current directory. Captured on first use, before any chdir.
fn initial_cwd() -> &'static std::path::Path {
    static CWD: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    CWD.get_or_init(|| host::fs::current_dir().unwrap_or_else(|_| ".".into()))
}

#[win32_derive::dllexport]
pub fn GetLogicalDrives(_ctx: &mut Context) -> u32 {
    1 << (b'C' - b'A')
}

fn drive_type(path: &str) -> u32 {
    match path.as_bytes() {
        [drive, b':', ..] if !drive.eq_ignore_ascii_case(&b'C') => 1, // DRIVE_NO_ROOT_DIR
        [b'\\', b'\\', ..] | [b'/', b'/', ..] => 1,
        _ => 3, // DRIVE_FIXED
    }
}

#[win32_derive::dllexport]
pub fn GetDriveTypeA(ctx: &mut Context, root: Ptr<u8>) -> u32 {
    if root.addr == 0 {
        return drive_type("");
    }
    drive_type(&ctx.memory.read_str(root.addr))
}

#[win32_derive::dllexport]
pub fn GetDriveTypeW(ctx: &mut Context, root: Ptr<u16>) -> u32 {
    if root.addr == 0 {
        return drive_type("");
    }
    drive_type(&ctx.memory.read_wstr(root.addr).to_string_lossy())
}

/// Resolve a Windows-style path against the host filesystem, ignoring case
/// (game data files and the paths that reference them often disagree on it).
pub fn resolve_path(path: &str) -> std::path::PathBuf {
    let path = path.replace('\\', "/");
    // Strip any drive prefix; the initial cwd acts as the root of C:.
    let path = if path.len() >= 2 && path.as_bytes()[1] == b':' {
        &path[2..]
    } else {
        &path[..]
    };
    let mut result = if path.starts_with('/') {
        initial_cwd().to_path_buf()
    } else {
        // Absolute base so that ".." components resolve properly.
        host::fs::current_dir().unwrap_or_else(|_| ".".into())
    };
    'component: for comp in path.split('/') {
        if comp.is_empty() || comp == "." {
            continue;
        }
        if comp == ".." {
            result.pop();
            continue;
        }
        let direct = result.join(comp);
        if host::fs::exists(&direct) {
            result = direct;
            continue;
        }
        if let Ok(entries) = host::fs::read_dir(&result) {
            for entry in entries {
                if entry.name.eq_ignore_ascii_case(comp) {
                    result = result.join(&entry.name);
                    continue 'component;
                }
            }
        }
        result = direct; // may not exist, e.g. a file about to be created
    }
    result
}

#[win32_derive::dllexport]
pub fn GetStdHandle(_ctx: &mut Context, nStdHandle: u32) -> u32 {
    match nStdHandle as i32 {
        -10 => STDIN_HFILE,
        -11 => STDOUT_HFILE,
        -12 => STDERR_HFILE,
        _ => {
            log::error!("GetStdHandle: invalid handle");
            0
        }
    }
}

#[win32_derive::dllexport]
pub fn SetStdHandle(_ctx: &mut Context, _nStdHandle: u32, _hHandle: u32) -> u32 {
    crate::stub!(1)
}

#[win32_derive::dllexport]
pub fn CreateFileA(
    ctx: &mut Context,
    lpFileName: Ptr<u8>,
    dwDesiredAccess: u32,
    _dwShareMode: u32,
    _lpSecurityAttributes: Ptr<()>,
    dwCreationDisposition: CreationDisposition,
    _dwFlagsAndAttributes: u32,
    _hTemplateFile: u32,
) -> crate::HANDLE {
    let name = ctx.memory.read_str(lpFileName.addr);
    create_file(ctx, &name, dwDesiredAccess, dwCreationDisposition)
}

#[win32_derive::dllexport]
pub fn CreateFileW(
    ctx: &mut Context,
    name: Ptr<u16>,
    access: u32,
    _share: u32,
    _security: Ptr<()>,
    creation: CreationDisposition,
    _flags: u32,
    _template: u32,
) -> crate::HANDLE {
    let name = ctx.memory.read_wstr(name.addr).to_string_lossy();
    create_file(ctx, &name, access, creation)
}

fn create_file(
    ctx: &mut Context,
    name: &str,
    dwDesiredAccess: u32,
    dwCreationDisposition: CreationDisposition,
) -> crate::HANDLE {
    let path = resolve_path(name);
    let write = dwDesiredAccess & GENERIC_WRITE != 0;
    let read = dwDesiredAccess & GENERIC_READ != 0;
    let mut opts = host::fs::OpenOptions::new();
    opts.read(read || !write);
    if write {
        opts.write(true);
    }
    match dwCreationDisposition {
        CreationDisposition::CREATE_NEW => {
            opts.create_new(true);
        }
        CreationDisposition::CREATE_ALWAYS => {
            opts.create(true).truncate(true);
        }
        CreationDisposition::OPEN_EXISTING => {}
        CreationDisposition::OPEN_ALWAYS => {}
        CreationDisposition::TRUNCATE_EXISTING => {
            opts.truncate(true);
        }
    }
    let mut existing = true;
    let mut file = opts.open(&path);
    if dwCreationDisposition == CreationDisposition::OPEN_ALWAYS
        && file
            .as_ref()
            .is_err_and(|err| err.kind() == std::io::ErrorKind::NotFound)
    {
        // Host creation requires write access even if the caller only wants a
        // read handle. Create separately, then reopen with the requested access.
        let creation = host::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path);
        file = match creation {
            Ok(_) => {
                existing = false;
                opts.open(&path)
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => opts.open(&path),
            Err(err) => Err(err),
        };
    }
    match file {
        Ok(file) => {
            if dwCreationDisposition == CreationDisposition::OPEN_ALWAYS {
                super::SetLastError(ctx, if existing { 183 } else { 0 });
            }
            lock().objects.add(Object::File(file))
        }
        Err(err) => {
            let error = match err.kind() {
                std::io::ErrorKind::NotFound => 2,
                std::io::ErrorKind::PermissionDenied => 5,
                std::io::ErrorKind::AlreadyExists => 80,
                _ => 87,
            };
            super::SetLastError(ctx, error);
            log::debug!("CreateFile({name:?} => {path:?}): {err}");
            crate::HANDLE::invalid()
        }
    }
}

#[repr(C)]
#[derive(zerocopy::FromBytes, zerocopy::IntoBytes, zerocopy::Immutable)]
pub struct OFSTRUCT {
    size: u8,
    fixed_disk: u8,
    error: u16,
    reserved: [u16; 2],
    path: [u8; 128],
}

#[win32_derive::dllexport]
pub fn OpenFile(ctx: &mut Context, name: Ptr<u8>, reopen: Ptr<OFSTRUCT>, style: u32) -> i32 {
    const OF_PARSE: u32 = 0x0100;
    const OF_CREATE: u32 = 0x1000;
    const OF_EXIST: u32 = 0x4000;
    const OF_REOPEN: u32 = 0x8000;
    const HFILE_ERROR: i32 = -1;

    let start = reopen.addr as usize;
    let size = std::mem::size_of::<OFSTRUCT>();
    if start < 0x1000 || start.saturating_add(size) > ctx.memory.bytes.len() {
        super::SetLastError(ctx, 87);
        return HFILE_ERROR;
    }
    let path = if style & OF_REOPEN != 0 {
        let saved = reopen.read(&ctx.memory).unwrap();
        let length = saved
            .path
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(saved.path.len());
        String::from_utf8_lossy(&saved.path[..length]).into_owned()
    } else if name.addr >= 0x1000 && (name.addr as usize) < ctx.memory.bytes.len() {
        ctx.memory.read_str(name.addr)
    } else {
        String::new()
    };

    let resolved = resolve_path(&path);
    let absolute = resolved.strip_prefix(initial_cwd()).map_or_else(
        |_| path.replace('/', "\\"),
        |relative| format!("C:\\{}", relative.to_string_lossy().replace('/', "\\")),
    );
    let mut info = OFSTRUCT {
        size: size as u8,
        fixed_disk: 1,
        error: 0,
        reserved: [0; 2],
        path: [0; 128],
    };
    let mut result = HFILE_ERROR;
    if path.is_empty() {
        info.error = 2; // ERROR_FILE_NOT_FOUND
    } else if absolute.len() >= info.path.len() {
        info.error = 206; // ERROR_FILENAME_EXCED_RANGE
    } else {
        info.path[..absolute.len()].copy_from_slice(absolute.as_bytes());
        if style & OF_PARSE != 0 {
            result = 0;
        } else if style & (0x0200 | 0x0400 | 0x2000) != 0 || style & 3 == 3 {
            info.error = 50; // ERROR_NOT_SUPPORTED
        } else {
            let (access, disposition) = if style & OF_CREATE != 0 {
                (
                    GENERIC_READ | GENERIC_WRITE,
                    CreationDisposition::CREATE_ALWAYS,
                )
            } else {
                let access = match style & 3 {
                    1 => GENERIC_WRITE,
                    2 => GENERIC_READ | GENERIC_WRITE,
                    _ => GENERIC_READ,
                };
                (access, CreationDisposition::OPEN_EXISTING)
            };
            let handle = create_file(ctx, &path, access, disposition);
            if handle.is_invalid() {
                info.error = super::GetLastError(ctx) as u16;
            } else {
                result = handle.to_raw() as i32;
                if style & OF_EXIST != 0 {
                    CloseHandle(ctx, handle);
                }
            }
        }
    }
    if info.error != 0 {
        super::SetLastError(ctx, u32::from(info.error));
    }
    reopen.write(&mut ctx.memory, info);
    result
}

#[win32_derive::dllexport]
pub fn ReadFile(
    ctx: &mut Context,
    hFile: crate::HANDLE,
    lpBuffer: Ptr<u8>,
    nNumberOfBytesToRead: u32,
    lpNumberOfBytesRead: Ptr<u32>,
    lpOverlapped: Ptr<()>,
) -> bool {
    assert_eq!(lpOverlapped.addr, 0);
    let mut kernel32 = lock();
    let Some(Object::File(file)) = kernel32.objects.get_mut(hFile) else {
        log::warn!("ReadFile({hFile:?}): unknown handle");
        return false;
    };
    let buf = &mut ctx.memory[lpBuffer.addr..][..nNumberOfBytesToRead as usize];
    let mut total = 0;
    while total < buf.len() {
        match file.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(err) => {
                log::warn!("ReadFile({hFile:?}): {err}");
                return false;
            }
        }
    }
    drop(kernel32);
    if lpNumberOfBytesRead.addr != 0 {
        lpNumberOfBytesRead
            .write(&mut ctx.memory, total as u32)
            .unwrap();
    }
    true
}

#[win32_derive::dllexport]
pub fn WriteFile(
    ctx: &mut Context,
    hFile: u32,
    lpBuffer: Ptr<u8>,
    nNumberOfBytesToWrite: u32,
    lpNumberOfBytesWritten: Ptr<u32>,
    lpOverlapped: Ptr<()>,
) -> u32 {
    assert_eq!(lpOverlapped.addr, 0);
    if hFile == STDOUT_HFILE || hFile == STDERR_HFILE {
        let buf = &ctx.memory[lpBuffer.addr..][..nNumberOfBytesToWrite as usize];
        host::host().console_write(buf);
        if lpNumberOfBytesWritten.addr != 0 {
            lpNumberOfBytesWritten
                .write(&mut ctx.memory, nNumberOfBytesToWrite)
                .unwrap();
        }
        return 1;
    }

    let mut kernel32 = lock();
    let Some(Object::File(file)) = kernel32.objects.get_mut(crate::HANDLE::from_raw(hFile)) else {
        log::warn!("WriteFile({hFile:x}): unknown handle");
        return 0;
    };
    let buf = &ctx.memory[lpBuffer.addr..][..nNumberOfBytesToWrite as usize];
    match file.write_all(buf) {
        Ok(()) => {
            drop(kernel32);
            if lpNumberOfBytesWritten.addr != 0 {
                lpNumberOfBytesWritten
                    .write(&mut ctx.memory, nNumberOfBytesToWrite)
                    .unwrap();
            }
            1
        }
        Err(err) => {
            log::warn!("WriteFile({hFile:x}): {err}");
            0
        }
    }
}

#[win32_derive::dllexport]
pub fn SetFilePointer(
    ctx: &mut Context,
    hFile: crate::HANDLE,
    lDistanceToMove: i32,
    lpDistanceToMoveHigh: Ptr<i32>,
    dwMoveMethod: MoveMethod,
) -> u32 {
    let distance = if lpDistanceToMoveHigh.addr != 0 {
        let high = lpDistanceToMoveHigh.read(&ctx.memory).unwrap();
        ((high as i64) << 32) | (lDistanceToMove as u32 as i64)
    } else {
        lDistanceToMove as i64
    };
    let from = match dwMoveMethod {
        MoveMethod::FILE_BEGIN => SeekFrom::Start(distance as u64),
        MoveMethod::FILE_CURRENT => SeekFrom::Current(distance),
        MoveMethod::FILE_END => SeekFrom::End(distance),
    };
    let mut kernel32 = lock();
    let Some(Object::File(file)) = kernel32.objects.get_mut(hFile) else {
        log::warn!("SetFilePointer({hFile:?}): unknown handle");
        return INVALID_SET_FILE_POINTER;
    };
    match file.seek(from) {
        Ok(pos) => {
            drop(kernel32);
            if lpDistanceToMoveHigh.addr != 0 {
                lpDistanceToMoveHigh
                    .write(&mut ctx.memory, (pos >> 32) as i32)
                    .unwrap();
            }
            pos as u32
        }
        Err(err) => {
            log::warn!("SetFilePointer({hFile:?}): {err}");
            INVALID_SET_FILE_POINTER
        }
    }
}

fn file_info(ctx: &mut Context, file: crate::HANDLE) -> Option<host::fs::FileInfo> {
    let files = lock();
    let Some(Object::File(file)) = files.objects.get(file) else {
        super::SetLastError(ctx, 6); // ERROR_INVALID_HANDLE
        return None;
    };
    match file.info() {
        Ok(info) => Some(info),
        Err(_) => {
            super::SetLastError(ctx, 30); // ERROR_READ_FAULT
            None
        }
    }
}

#[win32_derive::dllexport]
pub fn GetFileSize(ctx: &mut Context, file: crate::HANDLE, high: Ptr<u32>) -> u32 {
    let Some(info) = file_info(ctx, file) else {
        return u32::MAX;
    };
    if high.addr != 0 {
        let _ = high.write(&mut ctx.memory, (info.length >> 32) as u32);
    } else if info.length > u64::from(u32::MAX) {
        super::SetLastError(ctx, 87); // ERROR_INVALID_PARAMETER
        return u32::MAX;
    }
    let low = info.length as u32;
    if low == u32::MAX {
        super::SetLastError(ctx, 0);
    }
    low
}

#[win32_derive::dllexport]
pub fn GetFileTime(
    ctx: &mut Context,
    file: crate::HANDLE,
    created: Ptr<u64>,
    accessed: Ptr<u64>,
    modified: Ptr<u64>,
) -> bool {
    let Some(info) = file_info(ctx, file) else {
        return false;
    };
    for (out, time) in [
        (created, info.created),
        (accessed, info.accessed),
        (modified, info.modified),
    ] {
        if out.addr != 0 {
            let value = time.map_or(0, super::time::filetime_from_host);
            let _ = out.write(&mut ctx.memory, value);
        }
    }
    true
}

#[win32_derive::dllexport]
pub fn GetFileInformationByHandle(
    ctx: &mut Context,
    file: crate::HANDLE,
    output: Ptr<[u32; 13]>,
) -> bool {
    if output.addr == 0 {
        super::SetLastError(ctx, 87); // ERROR_INVALID_PARAMETER
        return false;
    }
    let Some(info) = file_info(ctx, file) else {
        return false;
    };
    let mut attributes = 0;
    if info.is_directory {
        attributes |= FILE_ATTRIBUTE_DIRECTORY;
    }
    if info.read_only {
        attributes |= FILE_ATTRIBUTE_READONLY;
    }
    let [created, accessed, modified] = [info.created, info.accessed, info.modified]
        .map(|time| time.map_or(0, super::time::filetime_from_host));
    let fields = [
        if attributes == 0 {
            FILE_ATTRIBUTE_NORMAL
        } else {
            attributes
        },
        created as u32,
        (created >> 32) as u32,
        accessed as u32,
        (accessed >> 32) as u32,
        modified as u32,
        (modified >> 32) as u32,
        info.volume,
        (info.length >> 32) as u32,
        info.length as u32,
        info.links,
        (info.file_index >> 32) as u32,
        info.file_index as u32,
    ];
    output.write(&mut ctx.memory, fields).is_some()
}

#[win32_derive::dllexport]
pub fn SetEndOfFile(_ctx: &mut Context, hFile: crate::HANDLE) -> bool {
    let mut kernel32 = lock();
    let Some(Object::File(file)) = kernel32.objects.get_mut(hFile) else {
        log::warn!("SetEndOfFile({hFile:?}): unknown handle");
        return false;
    };
    let Ok(pos) = file.stream_position() else {
        return false;
    };
    file.set_len(pos).is_ok()
}

#[win32_derive::dllexport]
pub fn FlushFileBuffers(_ctx: &mut Context, hFile: crate::HANDLE) -> bool {
    let mut kernel32 = lock();
    let Some(Object::File(file)) = kernel32.objects.get_mut(hFile) else {
        return false;
    };
    file.flush().is_ok()
}

#[win32_derive::dllexport]
pub fn CloseHandle(_ctx: &mut Context, hObject: crate::HANDLE) -> bool {
    // Also called for handles we don't track (stdio etc.); succeed regardless.
    lock().objects.remove(hObject);
    true
}

#[win32_derive::dllexport]
pub fn DeleteFileA(ctx: &mut Context, lpFileName: Ptr<u8>) -> bool {
    let name = ctx.memory.read_str(lpFileName.addr);
    host::fs::remove_file(&resolve_path(&name)).is_ok()
}

#[win32_derive::dllexport]
pub fn CopyFileA(ctx: &mut Context, source: Ptr<u8>, dest: Ptr<u8>, fail_if_exists: bool) -> bool {
    if source.addr == 0 || dest.addr == 0 {
        super::SetLastError(ctx, 87); // ERROR_INVALID_PARAMETER
        return false;
    }
    let source = ctx.memory.read_str(source.addr);
    let dest = ctx.memory.read_str(dest.addr);
    copy_file(ctx, &source, &dest, fail_if_exists)
}

#[win32_derive::dllexport]
pub fn CopyFileW(
    ctx: &mut Context,
    source: Ptr<u16>,
    dest: Ptr<u16>,
    fail_if_exists: bool,
) -> bool {
    if source.addr == 0 || dest.addr == 0 {
        super::SetLastError(ctx, 87);
        return false;
    }
    let source = ctx.memory.read_wstr(source.addr).to_string_lossy();
    let dest = ctx.memory.read_wstr(dest.addr).to_string_lossy();
    copy_file(ctx, &source, &dest, fail_if_exists)
}

fn copy_file(ctx: &mut Context, source: &str, dest: &str, fail_if_exists: bool) -> bool {
    use std::io::ErrorKind;
    let source_path = resolve_path(source);
    let dest_path = resolve_path(dest);
    let result = (|| {
        let mut source = host::fs::OpenOptions::new().read(true).open(&source_path)?;
        let info = source.info()?;
        if info.is_directory {
            return Err(ErrorKind::IsADirectory.into());
        }
        let mut dest = host::fs::OpenOptions::new()
            .write(true)
            .create(!fail_if_exists)
            .create_new(fail_if_exists)
            .open(&dest_path)?;
        let dest_info = dest.info()?;
        if source_path == dest_path
            || (info.file_index != 0
                && info.file_index == dest_info.file_index
                && info.volume == dest_info.volume)
        {
            return Err(ErrorKind::InvalidInput.into());
        }
        dest.set_len(0)?;
        std::io::copy(&mut source, &mut dest)?;
        dest.flush()
    })();
    match result {
        Ok(()) => true,
        Err(err) => {
            let code = match err.kind() {
                ErrorKind::AlreadyExists => 80, // ERROR_FILE_EXISTS
                ErrorKind::NotFound if !host::fs::exists(&source_path) => 2, // ERROR_FILE_NOT_FOUND
                ErrorKind::NotFound | ErrorKind::NotADirectory => 3, // ERROR_PATH_NOT_FOUND
                ErrorKind::InvalidInput => 32,  // ERROR_SHARING_VIOLATION
                _ => 5,                         // ERROR_ACCESS_DENIED
            };
            super::SetLastError(ctx, code);
            false
        }
    }
}

#[win32_derive::dllexport]
pub fn MoveFileA(ctx: &mut Context, source: Ptr<u8>, dest: Ptr<u8>) -> bool {
    if source.addr == 0 || dest.addr == 0 {
        super::SetLastError(ctx, 87);
        return false;
    }
    let source = ctx.memory.read_str(source.addr);
    let dest = ctx.memory.read_str(dest.addr);
    move_file(ctx, &source, &dest)
}

#[win32_derive::dllexport]
pub fn MoveFileW(ctx: &mut Context, source: Ptr<u16>, dest: Ptr<u16>) -> bool {
    if source.addr == 0 || dest.addr == 0 {
        super::SetLastError(ctx, 87);
        return false;
    }
    let source = ctx.memory.read_wstr(source.addr).to_string_lossy();
    let dest = ctx.memory.read_wstr(dest.addr).to_string_lossy();
    move_file(ctx, &source, &dest)
}

fn move_file(ctx: &mut Context, source: &str, dest: &str) -> bool {
    use std::io::ErrorKind;
    let source = resolve_path(source);
    let dest = resolve_path(dest);
    match host::fs::rename(&source, &dest) {
        Ok(()) => true,
        Err(err) => {
            let code = match err.kind() {
                ErrorKind::AlreadyExists => 183, // ERROR_ALREADY_EXISTS
                ErrorKind::NotFound if !host::fs::exists(&source) => 2, // ERROR_FILE_NOT_FOUND
                ErrorKind::NotFound | ErrorKind::NotADirectory => 3, // ERROR_PATH_NOT_FOUND
                ErrorKind::CrossesDevices => 17, // ERROR_NOT_SAME_DEVICE
                _ => 5,                          // ERROR_ACCESS_DENIED
            };
            super::SetLastError(ctx, code);
            false
        }
    }
}

fn create_directory(ctx: &mut Context, name: &str) -> bool {
    if name.is_empty() {
        super::SetLastError(ctx, 3); // ERROR_PATH_NOT_FOUND
        return false;
    }
    let path = resolve_path(name);
    match host::fs::create_dir(&path) {
        Ok(()) => true,
        Err(err) => {
            use std::io::ErrorKind;
            let code = match err.kind() {
                ErrorKind::AlreadyExists => 183, // ERROR_ALREADY_EXISTS
                ErrorKind::NotFound | ErrorKind::NotADirectory => 3, // ERROR_PATH_NOT_FOUND
                _ => 5,                          // ERROR_ACCESS_DENIED
            };
            super::SetLastError(ctx, code);
            false
        }
    }
}

#[win32_derive::dllexport]
pub fn CreateDirectoryA(ctx: &mut Context, name: Ptr<u8>, _security: Ptr<()>) -> bool {
    let name = ctx.memory.read_str(name.addr);
    create_directory(ctx, &name)
}

#[win32_derive::dllexport]
pub fn CreateDirectoryW(ctx: &mut Context, name: Ptr<u16>, _security: Ptr<()>) -> bool {
    let name = ctx.memory.read_wstr(name.addr).to_string_lossy();
    create_directory(ctx, &name)
}

#[win32_derive::dllexport]
pub fn GetFileType(_ctx: &mut Context, hFile: u32) -> u32 /* FILE_TYPE */ {
    let FILE_TYPE_DISK = 0x1;
    let FILE_TYPE_CHAR = 0x2;
    let FILE_TYPE_UNKNOWN = 0x8;
    match hFile {
        STDIN_HFILE | STDOUT_HFILE | STDERR_HFILE => return FILE_TYPE_CHAR,
        _ => {}
    }
    if let Some(Object::File(_)) = lock().objects.get(crate::HANDLE::from_raw(hFile)) {
        return FILE_TYPE_DISK;
    }

    log::error!("GetFileType({hFile:?}) unknown handle");
    FILE_TYPE_UNKNOWN
}

#[win32_derive::dllexport]
pub fn SetHandleCount(_ctx: &mut Context, uNumber: u32) -> u32 {
    // "For Windows Win32 systems, this API has no effect."
    uNumber
}

fn current_directory() -> String {
    let cur = host::fs::current_dir().unwrap_or_default();
    let rel = cur
        .strip_prefix(initial_cwd())
        .unwrap_or(std::path::Path::new(""))
        .to_string_lossy()
        .replace('/', "\\");
    if rel.is_empty() {
        "C:\\".to_string()
    } else {
        format!("C:\\{rel}")
    }
}

#[win32_derive::dllexport]
pub fn GetCurrentDirectoryA(ctx: &mut Context, nBufferLength: u32, lpBuffer: Ptr<u8>) -> u32 {
    let path = current_directory();
    write_directory(ctx, lpBuffer, nBufferLength, path.as_bytes())
}

fn write_directory(ctx: &mut Context, lpBuffer: Ptr<u8>, nBufferLength: u32, bytes: &[u8]) -> u32 {
    if (nBufferLength as usize) < bytes.len() + 1 {
        return bytes.len() as u32 + 1;
    }
    if lpBuffer.addr == 0 {
        super::SetLastError(ctx, 87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    ctx.memory[lpBuffer.addr..][..bytes.len()].copy_from_slice(bytes);
    ctx.memory
        .write::<u8>(lpBuffer.addr + bytes.len() as u32, 0);
    bytes.len() as u32
}

#[win32_derive::dllexport]
pub fn GetTempPathA(ctx: &mut Context, size: u32, out: Ptr<u8>) -> u32 {
    let path = {
        let kernel = lock();
        ["TMP", "TEMP", "USERPROFILE"].iter().find_map(|name| {
            kernel
                .env
                .iter()
                .find(|(key, value)| key.eq_ignore_ascii_case(name) && !value.is_empty())
                .map(|(_, value)| value.clone())
        })
    };
    let mut path = match path {
        Some(path) => path,
        None => {
            let path = r"C:\Temp";
            let host_path = resolve_path(path);
            if !host::fs::is_dir(&host_path)
                && host::fs::create_dir(&host_path).is_err()
                && !host::fs::is_dir(&host_path)
            {
                super::SetLastError(ctx, 5); // ERROR_ACCESS_DENIED
                return 0;
            }
            path.to_owned()
        }
    };
    if !path.ends_with(['\\', '/']) {
        path.push('\\');
    }
    write_directory(ctx, out, size, path.as_bytes())
}

#[win32_derive::dllexport]
pub fn GetTempFileNameA(
    ctx: &mut Context,
    directory: Ptr<u8>,
    prefix: Ptr<u8>,
    unique: u32,
    out: Ptr<u8>,
) -> u32 {
    const MAX_PATH: u32 = 260;
    if directory.addr == 0 || prefix.addr == 0 || out.addr == 0 {
        super::SetLastError(ctx, 87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    let directory = ctx.memory.read_str(directory.addr);
    let prefix = ctx
        .memory
        .read_str(prefix.addr)
        .chars()
        .take(3)
        .collect::<String>();
    if directory.len() > MAX_PATH as usize - 14 {
        super::SetLastError(ctx, 111); // ERROR_BUFFER_OVERFLOW
        return 0;
    }
    if prefix.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) {
        super::SetLastError(ctx, 123); // ERROR_INVALID_NAME
        return 0;
    }
    if directory.is_empty() || !host::fs::is_dir(&resolve_path(&directory)) {
        super::SetLastError(ctx, 3); // ERROR_PATH_NOT_FOUND
        return 0;
    }
    let separator = if directory.ends_with(['\\', '/']) {
        ""
    } else {
        "\\"
    };
    let file_name = |number| format!("{directory}{separator}{prefix}{number:04X}.TMP");
    let number = unique as u16;
    if number != 0 {
        write_directory(ctx, out, MAX_PATH, file_name(number).as_bytes());
        return u32::from(number);
    }
    let start = super::GetTickCount(ctx) as u16;
    let mut options = host::fs::OpenOptions::new();
    options.write(true).create_new(true);
    for offset in 0..=u16::MAX {
        let number = start.wrapping_add(offset);
        if number == 0 {
            continue;
        }
        let name = file_name(number);
        match options.open(&resolve_path(&name)) {
            Ok(_) => {
                write_directory(ctx, out, MAX_PATH, name.as_bytes());
                return u32::from(number);
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(err) => {
                let code = match err.kind() {
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory => 3,
                    _ => 5, // ERROR_ACCESS_DENIED
                };
                super::SetLastError(ctx, code);
                return 0;
            }
        }
    }
    super::SetLastError(ctx, 80); // ERROR_FILE_EXISTS
    0
}

#[win32_derive::dllexport]
pub fn GetSystemDirectoryA(ctx: &mut Context, out: Ptr<u8>, size: u32) -> u32 {
    write_directory(ctx, out, size, b"C:\\Windows\\System32")
}

#[win32_derive::dllexport]
pub fn GetWindowsDirectoryA(ctx: &mut Context, out: Ptr<u8>, size: u32) -> u32 {
    write_directory(ctx, out, size, b"C:\\Windows")
}

#[win32_derive::dllexport]
pub fn GetCurrentDirectoryW(ctx: &mut Context, size: u32, out: Ptr<u16>) -> u32 {
    let chars: Vec<_> = current_directory().encode_utf16().chain([0]).collect();
    if size < chars.len() as u32 {
        return chars.len() as u32;
    }
    for (i, ch) in chars.iter().enumerate() {
        ctx.memory.write(out.addr + i as u32 * 2, *ch);
    }
    chars.len() as u32 - 1
}

#[win32_derive::dllexport]
pub fn GetFileAttributesA(ctx: &mut Context, name: Ptr<u8>) -> u32 {
    let name = ctx.memory.read_str(name.addr);
    file_attributes(ctx, &name)
}

#[win32_derive::dllexport]
pub fn GetFileAttributesW(ctx: &mut Context, name: Ptr<u16>) -> u32 {
    let name = ctx.memory.read_wstr(name.addr).to_string_lossy();
    file_attributes(ctx, &name)
}

fn file_attributes(ctx: &mut Context, name: &str) -> u32 {
    let path = resolve_path(name);
    if host::fs::is_dir(&path) {
        FILE_ATTRIBUTE_DIRECTORY
    } else if host::fs::exists(&path) {
        FILE_ATTRIBUTE_NORMAL
    } else {
        super::SetLastError(ctx, 2);
        u32::MAX
    }
}

#[win32_derive::dllexport]
pub fn SetCurrentDirectoryA(ctx: &mut Context, lpPathName: Ptr<u8>) -> bool {
    let name = ctx.memory.read_str(lpPathName.addr);
    let path = resolve_path(&name);
    match host::fs::set_current_dir(&path) {
        Ok(()) => true,
        Err(err) => {
            log::warn!("SetCurrentDirectoryA({name:?} => {path:?}): {err}");
            false
        }
    }
}

/// State of an in-progress FindFirstFile/FindNextFile iteration.
pub struct FindHandle {
    pub entries: Vec<FindEntry>,
    pub index: usize,
}

pub struct FindEntry {
    pub name: String,
    pub size: u64,
    pub is_dir: bool,
}

#[repr(C)]
#[derive(zerocopy::IntoBytes, zerocopy::Immutable)]
pub struct WIN32_FIND_DATAA {
    dwFileAttributes: u32,
    ftCreationTime: [u32; 2],
    ftLastAccessTime: [u32; 2],
    ftLastWriteTime: [u32; 2],
    nFileSizeHigh: u32,
    nFileSizeLow: u32,
    dwReserved0: u32,
    dwReserved1: u32,
    cFileName: [u8; 260],
    cAlternateFileName: [u8; 14],
    _pad: [u8; 2],
}

fn find_data(entry: &FindEntry) -> WIN32_FIND_DATAA {
    let mut cFileName = [0u8; 260];
    let name = entry.name.as_bytes();
    let len = name.len().min(259);
    cFileName[..len].copy_from_slice(&name[..len]);
    WIN32_FIND_DATAA {
        dwFileAttributes: if entry.is_dir {
            FILE_ATTRIBUTE_DIRECTORY
        } else {
            FILE_ATTRIBUTE_NORMAL
        },
        ftCreationTime: [0; 2],
        ftLastAccessTime: [0; 2],
        ftLastWriteTime: [0; 2],
        nFileSizeHigh: (entry.size >> 32) as u32,
        nFileSizeLow: entry.size as u32,
        dwReserved0: 0,
        dwReserved1: 0,
        cFileName,
        cAlternateFileName: [0; 14],
        _pad: [0; 2],
    }
}

/// Match a DOS wildcard pattern (* and ?) against a name, ignoring case.
/// Iterative rather than recursive: on a mismatch we only ever back up to the
/// most recent `*`, which keeps a pattern like `*a*a*a*b` linear instead of
/// exponential in the length of the name.
fn wildcard_match(pattern: &[u8], name: &[u8]) -> bool {
    // Win32 treats the DOS match-all pattern as `*`, including names with no dot.
    let pattern = if pattern == b"*.*" { b"*" } else { pattern };
    let (mut p, mut n) = (0, 0);
    // Where to resume from if the current guess for how much `*` ate fails.
    let mut star: Option<(usize, usize)> = None;
    loop {
        match (pattern.get(p), name.get(n)) {
            (Some(b'*'), _) => {
                p += 1;
                star = Some((p, n));
            }
            (Some(b'?'), Some(_)) => {
                p += 1;
                n += 1;
            }
            (Some(&pc), Some(&nc)) if pc.eq_ignore_ascii_case(&nc) => {
                p += 1;
                n += 1;
            }
            (None, None) => return true,
            _ => match star {
                // Let the last `*` eat one more character and try again.
                Some((star_p, star_n)) if star_n < name.len() => {
                    p = star_p;
                    n = star_n + 1;
                    star = Some((star_p, n));
                }
                _ => return false,
            },
        }
    }
}

fn find_entries(pattern: &str) -> Vec<FindEntry> {
    let pattern = pattern.replace('\\', "/");
    let (dir, file_pattern) = match pattern.rfind('/') {
        Some(pos) => (&pattern[..pos], &pattern[pos + 1..]),
        None => (".", &pattern[..]),
    };
    let dir = resolve_path(dir);
    let mut entries = Vec::new();
    if let Ok(dir_entries) = host::fs::read_dir(&dir) {
        for entry in dir_entries {
            if !wildcard_match(file_pattern.as_bytes(), entry.name.as_bytes()) {
                continue;
            }
            entries.push(FindEntry {
                name: entry.name,
                size: entry.len,
                is_dir: entry.is_dir,
            });
        }
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    entries
}

#[win32_derive::dllexport]
pub fn FindFirstFileA(
    ctx: &mut Context,
    name: Ptr<u8>,
    out: Ptr<WIN32_FIND_DATAA>,
) -> crate::HANDLE {
    let entries = find_entries(&ctx.memory.read_str(name.addr));
    if entries.is_empty() {
        super::SetLastError(ctx, 2);
        return crate::HANDLE::invalid();
    }
    out.write(&mut ctx.memory, find_data(&entries[0])).unwrap();
    lock()
        .objects
        .add(Object::FindHandle(FindHandle { entries, index: 1 }))
}

#[win32_derive::dllexport]
pub fn FindNextFileA(
    ctx: &mut Context,
    hFindFile: crate::HANDLE,
    lpFindFileData: Ptr<WIN32_FIND_DATAA>,
) -> bool {
    let mut kernel32 = lock();
    let Some(Object::FindHandle(find)) = kernel32.objects.get_mut(hFindFile) else {
        log::warn!("FindNextFileA({hFindFile:?}): unknown handle");
        return false;
    };
    let Some(entry) = find.entries.get(find.index) else {
        return false;
    };
    let data = find_data(entry);
    find.index += 1;
    drop(kernel32);
    lpFindFileData.write(&mut ctx.memory, data).unwrap();
    true
}

#[repr(C)]
#[derive(zerocopy::IntoBytes, zerocopy::Immutable)]
pub struct WIN32_FIND_DATAW {
    header: [u32; 11],
    name: [u16; 260],
    alternate_name: [u16; 14],
}

fn find_data_w(entry: &FindEntry) -> WIN32_FIND_DATAW {
    let mut name = [0; 260];
    for (slot, unit) in name[..259].iter_mut().zip(entry.name.encode_utf16()) {
        *slot = unit;
    }
    let mut header = [0; 11];
    header[0] = if entry.is_dir {
        FILE_ATTRIBUTE_DIRECTORY
    } else {
        FILE_ATTRIBUTE_NORMAL
    };
    header[7] = (entry.size >> 32) as u32;
    header[8] = entry.size as u32;
    WIN32_FIND_DATAW {
        header,
        name,
        alternate_name: [0; 14],
    }
}

#[win32_derive::dllexport]
pub fn FindFirstFileW(
    ctx: &mut Context,
    name: Ptr<u16>,
    out: Ptr<WIN32_FIND_DATAW>,
) -> crate::HANDLE {
    let entries = find_entries(&ctx.memory.read_wstr(name.addr).to_string_lossy());
    if entries.is_empty() {
        super::SetLastError(ctx, 2);
        return crate::HANDLE::invalid();
    }
    let _ = out.write(&mut ctx.memory, find_data_w(&entries[0]));
    lock()
        .objects
        .add(Object::FindHandle(FindHandle { entries, index: 1 }))
}

#[win32_derive::dllexport]
pub fn FindNextFileW(ctx: &mut Context, find: crate::HANDLE, out: Ptr<WIN32_FIND_DATAW>) -> bool {
    let mut state = lock();
    let Some(Object::FindHandle(find)) = state.objects.get_mut(find) else {
        super::SetLastError(ctx, 6);
        return false;
    };
    let Some(entry) = find.entries.get(find.index) else {
        super::SetLastError(ctx, 18);
        return false;
    };
    let data = find_data_w(entry);
    find.index += 1;
    out.write(&mut ctx.memory, data).is_some()
}

#[win32_derive::dllexport]
pub fn FindClose(_ctx: &mut Context, hFindFile: crate::HANDLE) -> bool {
    lock().objects.remove(hFindFile).is_some()
}

#[cfg(test)]
mod tests {
    use super::wildcard_match;

    #[test]
    fn wildcards() {
        let cases: &[(&str, &str, bool)] = &[
            ("*", "anything", true),
            ("*.txt", "notes.txt", true),
            ("*.txt", "notes.txtx", false),
            ("*.*", "a.b", true),
            ("*.*", "noext", true),
            ("*.*", "Directory", true),
            ("a?c", "abc", true),
            ("a?c", "ac", false),
            ("ABC", "abc", true), // case insensitive
            ("a*b*c", "axxbyyc", true),
            ("a*b*c", "axxbyy", false),
            ("**", "x", true),
            ("", "", true),
            ("", "x", false),
            ("x", "", false),
            ("*x", "x", true),
            // Pathological for a backtracking matcher.
            (
                "*a*a*a*a*a*a*a*b",
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                false,
            ),
        ];
        for &(pattern, name, want) in cases {
            let got = wildcard_match(pattern.as_bytes(), name.as_bytes());
            assert_eq!(got, want, "{pattern:?} vs {name:?}");
        }
    }
}

/// Plenty of room, in 4 KiB clusters, whatever the host has.
#[win32_derive::dllexport]
pub fn GetDiskFreeSpaceA(
    ctx: &mut Context,
    _lpRootPathName: Ptr<u8>,
    lpSectorsPerCluster: Ptr<u32>,
    lpBytesPerSector: Ptr<u32>,
    lpNumberOfFreeClusters: Ptr<u32>,
    lpTotalNumberOfClusters: Ptr<u32>,
) -> bool {
    // 2 GiB free of 4, the most a program of this age expects to be told.
    for (out, value) in [
        (lpSectorsPerCluster, 8),
        (lpBytesPerSector, 512),
        (lpNumberOfFreeClusters, 0x8_0000),
        (lpTotalNumberOfClusters, 0xf_ffff),
    ] {
        if out.addr != 0 {
            out.write(&mut ctx.memory, value);
        }
    }
    true
}

/// Attributes are not kept: a file that exists takes any.
#[win32_derive::dllexport]
pub fn SetFileAttributesA(ctx: &mut Context, lpFileName: Ptr<u8>, _dwFileAttributes: u32) -> bool {
    let name = ctx.memory.read_str(lpFileName.addr);
    if host::fs::exists(&resolve_path(&name)) {
        return true;
    }
    super::SetLastError(ctx, 2); // ERROR_FILE_NOT_FOUND
    false
}

#[win32_derive::dllexport]
pub fn RemoveDirectoryA(ctx: &mut Context, lpPathName: Ptr<u8>) -> bool {
    let name = ctx.memory.read_str(lpPathName.addr);
    log::warn!("RemoveDirectoryA({name}): directories are not removed");
    super::SetLastError(ctx, 5); // ERROR_ACCESS_DENIED
    false
}

#[win32_derive::dllexport]
pub fn GetVolumeInformationA(
    ctx: &mut Context,
    _lpRootPathName: Ptr<u8>,
    lpVolumeNameBuffer: Ptr<u8>,
    nVolumeNameSize: u32,
    lpVolumeSerialNumber: Ptr<u32>,
    lpMaximumComponentLength: Ptr<u32>,
    lpFileSystemFlags: Ptr<u32>,
    lpFileSystemNameBuffer: Ptr<u8>,
    nFileSystemNameSize: u32,
) -> bool {
    let mut put = |out: Ptr<u8>, size: u32, text: &[u8]| {
        if out.addr != 0 && size as usize > text.len() {
            ctx.memory[out.addr..][..text.len()].copy_from_slice(text);
            ctx.memory.write::<u8>(out.addr + text.len() as u32, 0);
        }
    };
    put(lpVolumeNameBuffer, nVolumeNameSize, b"THESEUS");
    put(lpFileSystemNameBuffer, nFileSystemNameSize, b"NTFS");
    for (out, value) in [
        (lpVolumeSerialNumber, 0x7e5e_0001),
        (lpMaximumComponentLength, 255),
        (lpFileSystemFlags, 0x3), // case-sensitive search, case-preserved names
    ] {
        if out.addr != 0 {
            out.write(&mut ctx.memory, value);
        }
    }
    true
}
