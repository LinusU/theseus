use runtime::Context;
use zerocopy::FromBytes;

use crate::{
    heap::Heap,
    kernel32::{self, HANDLE, lock, teb},
    stub,
};

#[win32_derive::dllexport]
pub fn ExitProcess(_ctx: &mut Context, uExitCode: u32) -> u32 {
    crate::advapi32::save_state();
    #[cfg(not(target_family = "wasm"))]
    host::control::exit(uExitCode);
    #[cfg(target_family = "wasm")]
    std::process::exit(uExitCode as i32);
}

#[repr(C)]
#[derive(zerocopy::FromBytes, zerocopy::IntoBytes, zerocopy::KnownLayout)]
pub struct PEB {
    pub InheritedAddressSpace: u8,
    pub ReadImageFileExecOptions: u8,
    pub BeingDebugged: u8,
    pub SpareBool: u8,
    pub Mutant: u32,
    pub ImageBaseAddress: u32,
    pub LdrData: u32,
    /* 0x10 */
    pub ProcessParameters: u32,
    pub SubSystemData: u32,
    pub ProcessHeap: u32,
    // TODO: more fields
}

#[repr(C)]
#[derive(Debug, zerocopy::FromBytes, zerocopy::IntoBytes, zerocopy::KnownLayout)]
pub struct UNICODE_STRING {
    pub Length: u16,
    pub MaximumLength: u16,
    pub Buffer: u32,
}

#[repr(C)]
#[derive(Debug, zerocopy::FromBytes, zerocopy::IntoBytes, zerocopy::KnownLayout)]
struct CURDIR {
    DosPath: UNICODE_STRING,
    Handle: u32,
}

#[repr(C)]
#[derive(Debug, zerocopy::FromBytes, zerocopy::IntoBytes, zerocopy::KnownLayout)]
struct RTL_USER_PROCESS_PARAMETERS {
    AllocationSize: u32,
    Size: u32,
    Flags: u32,
    DebugFlags: u32,
    ConsoleHandle: u32,
    ConsoleFlags: u32,
    hStdInput: u32,
    hStdOutput: u32,
    hStdError: u32,
    CurrentDirectory: CURDIR,
    DllPath: UNICODE_STRING,
    ImagePathName: UNICODE_STRING,
    CommandLine: UNICODE_STRING,
}

#[derive(Default)]
pub struct CommandLine {
    pub command_line_8: u32,
    pub command_line_16: u32,
}

#[win32_derive::dllexport]
pub fn GetCommandLineA(_ctx: &mut Context) -> u32 {
    lock().command_line.command_line_8
}

#[win32_derive::dllexport]
pub fn GetCommandLineW(_ctx: &mut Context) -> u32 {
    lock().command_line.command_line_16
}

fn command_line_argument(line: &mut String, argument: &str) {
    if !argument.is_empty() && !argument.contains([' ', '\t', '"']) {
        line.push_str(argument);
        return;
    }
    line.push('"');
    let mut backslashes = 0;
    for ch in argument.chars() {
        if ch == '\\' {
            backslashes += 1;
            continue;
        }
        if ch == '"' {
            backslashes = backslashes * 2 + 1;
        }
        line.extend(std::iter::repeat_n('\\', backslashes));
        line.push(ch);
        backslashes = 0;
    }
    line.extend(std::iter::repeat_n('\\', backslashes * 2));
    line.push('"');
}

fn launch_parameters() -> (String, String) {
    #[cfg(not(target_family = "wasm"))]
    let (path, args) = {
        let path = std::env::var("THESEUS_GUEST_EXE").unwrap_or_else(|_| {
            let name = std::env::current_exe()
                .ok()
                .and_then(|path| {
                    path.file_stem()
                        .map(|name| name.to_string_lossy().into_owned())
                })
                .unwrap_or_else(|| "guest".into());
            format!("C:\\{name}.exe")
        });
        (path, std::env::args_os().skip(1))
    };
    #[cfg(target_family = "wasm")]
    let (path, args) = (
        String::from("C:\\guest.exe"),
        std::iter::empty::<std::ffi::OsString>(),
    );

    let mut command_line = String::new();
    command_line_argument(&mut command_line, &path);
    for argument in args {
        command_line.push(' ');
        command_line_argument(&mut command_line, &argument.to_string_lossy());
    }
    (path, command_line)
}

fn write_unicode_string(
    ctx: &mut Context,
    mappings: &mut runtime::Mappings,
    value: &str,
) -> UNICODE_STRING {
    // UNICODE_STRING lengths are byte counts stored in 16 bits.
    let value: Vec<_> = value.encode_utf16().take(32_766).chain([0]).collect();
    let size = (value.len() * 2) as u16;
    let buffer = mappings.alloc("process Unicode string".into(), u32::from(size));
    for (i, code_unit) in value.into_iter().enumerate() {
        ctx.memory.write(buffer + i as u32 * 2, code_unit);
    }
    UNICODE_STRING {
        Length: size - 2,
        MaximumLength: size,
        Buffer: buffer,
    }
}

impl kernel32::State {
    pub fn init_process(&mut self, ctx: &mut Context) {
        let (image_path, command_line) = launch_parameters();
        let image_path_name = write_unicode_string(ctx, &mut self.mappings, &image_path);
        let command_line_w = write_unicode_string(ctx, &mut self.mappings, &command_line);
        let command_line_a = self
            .mappings
            .alloc("process command line".into(), command_line.len() as u32 + 1);
        ctx.memory[command_line_a..][..command_line.len()].copy_from_slice(command_line.as_bytes());
        ctx.memory
            .write(command_line_a + command_line.len() as u32, 0u8);
        self.command_line = CommandLine {
            command_line_8: command_line_a,
            command_line_16: command_line_w.Buffer,
        };
        self.image_path = image_path;

        let process_data_addr = self.mappings.alloc("process data".into(), 0x1000);
        let params_addr = process_data_addr;
        let params_len = std::mem::size_of::<RTL_USER_PROCESS_PARAMETERS>() as u32;
        let (params, _) =
            RTL_USER_PROCESS_PARAMETERS::mut_from_prefix(&mut ctx.memory[params_addr..]).unwrap();
        params.hStdOutput = 0xF11E_0002;
        params.hStdError = 0xF11E_0003;
        params.ImagePathName = image_path_name;
        params.CommandLine = command_line_w;

        let peb_addr = params_addr + params_len;
        let (peb, _) = PEB::mut_from_prefix(&mut ctx.memory[peb_addr..]).unwrap();
        peb.ImageBaseAddress = self.image_base;
        peb.ProcessParameters = params_addr;

        // Games of this era load whole asset archives into the process heap,
        // so give it room; the address space is ours to spend.
        let heap_size = 64 << 20;
        let heap_addr = self.mappings.alloc("process heap".into(), heap_size);
        let process_heap = Heap::new(heap_addr, heap_size);
        peb.ProcessHeap = process_heap.addr;
        self.process_heap = process_heap;

        self.init_thread(ctx, peb_addr);
    }
}

// MSDN: "A pseudo handle is a special constant, currently (HANDLE)-1, that is interpreted as the current process handle."
pub const CURRENT_PROCESS_HANDLE: HANDLE = -1i32 as u32;

// This Win32 environment has a single guest process.
pub(super) const PROCESS_ID: u32 = 1;

#[win32_derive::dllexport]
pub fn GetCurrentProcessId(_ctx: &mut Context) -> u32 {
    PROCESS_ID
}

#[win32_derive::dllexport]
pub fn GetProcessVersion(ctx: &mut Context, id: u32) -> u32 {
    if id != 0 && id != PROCESS_ID {
        super::SetLastError(ctx, 87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    let image_base = lock().image_base;
    let Ok(exe::Parse::PE(image)) = exe::parse(&ctx.memory[image_base..]) else {
        super::SetLastError(ctx, 193); // ERROR_BAD_EXE_FORMAT
        return 0;
    };
    (u32::from(image.opt_header.MajorSubsystemVersion) << 16)
        | u32::from(image.opt_header.MinorSubsystemVersion)
}

#[win32_derive::dllexport]
pub fn GetCurrentProcess(_ctx: &mut Context) -> HANDLE {
    CURRENT_PROCESS_HANDLE
}

#[allow(unused)]
fn peb_mut<'a>(ctx: &'a mut Context) -> &'a mut PEB {
    let peb_addr = teb(ctx).Peb;
    let (peb, _) = PEB::mut_from_prefix(&mut ctx.memory[peb_addr..]).unwrap();
    peb
}

#[win32_derive::dllexport]
pub fn GetProcessHeap(_ctx: &mut Context) -> HANDLE {
    lock().process_heap.addr
}

#[win32_derive::dllexport]
pub fn TerminateProcess(_ctx: &mut Context, _hProcess: HANDLE, _uExitCode: u32) -> bool {
    todo!();
}

#[win32_derive::dllexport]
pub fn SetPriorityClass(
    _ctx: &mut Context,
    _hProcess: HANDLE,
    _dwPriorityClass: u32, /* PROCESS_CREATION_FLAGS */
) -> bool {
    stub!(true)
}

#[cfg(test)]
mod tests {
    use super::command_line_argument;

    #[test]
    fn command_line_preserves_quoted_arguments() {
        let mut line = String::new();
        command_line_argument(&mut line, r"C:\Program Files\guest.exe");
        line.push(' ');
        command_line_argument(&mut line, "");
        line.push(' ');
        command_line_argument(&mut line, r#"say "hello""#);
        line.push(' ');
        command_line_argument(&mut line, r"folder name\");
        assert_eq!(
            line,
            r#""C:\Program Files\guest.exe" "" "say \"hello\"" "folder name\\""#
        );
    }
}
