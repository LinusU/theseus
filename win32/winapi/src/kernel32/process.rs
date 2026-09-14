use runtime::Context;
use zerocopy::FromBytes;

use crate::{
    Ptr,
    heap::Heap,
    kernel32::{self, HANDLE, lock, teb},
};

#[win32_derive::dllexport]
pub fn ExitProcess(_ctx: &mut Context, uExitCode: u32) -> u32 {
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

fn align_to_4(x: usize) -> usize {
    (x + 4 - 1) & !(4 - 1)
}

impl kernel32::State {
    pub fn init_process(&mut self, ctx: &mut Context) {
        let memory_size = ctx.memory.bytes.len() as u32;
        let process_data_addr = self
            .mappings
            .try_alloc("process data".into(), 0x1000, memory_size)
            .expect("process data mapping could not be allocated");

        let origin = ctx.memory.as_ptr() as usize;
        let Some(end) = process_data_addr.checked_add(0x1000) else {
            panic!("process data address overflow");
        };
        let Some(buf) = ctx
            .memory
            .bytes
            .get_mut(process_data_addr as usize..end as usize)
        else {
            panic!("process data allocation {process_data_addr:#x}..{end:#x} out of bounds");
        };

        // Extra guest arguments can be passed through the host command line
        // (after the game directory): `mm2 game -nomusic` reaches the guest as
        // `Midtown2.exe nolockcheck -nomusic`.
        let extra = std::env::args().skip(2).collect::<Vec<_>>().join(" ");
        let command_line = format!(
            "Midtown2.exe nolockcheck{extra}\0",
            extra = if extra.is_empty() {
                extra
            } else {
                format!(" {extra}")
            }
        );

        let len = align_to_4(command_line.len());
        let (command_line_16, buf) = buf.split_at_mut(len * 2);
        let (command_line_8, buf) = buf.split_at_mut(len);
        let Ok(command_line_16) = <[u16]>::mut_from_bytes(command_line_16) else {
            panic!("command line buffer is not a valid u16 slice");
        };
        for (i, c) in command_line.bytes().enumerate() {
            command_line_8[i] = c;
            command_line_16[i] = c as u16;
        }
        self.command_line = CommandLine {
            command_line_8: (command_line_8.as_ptr() as usize - origin) as u32,
            command_line_16: (command_line_16.as_ptr() as usize - origin) as u32,
        };

        let env = "\0\0";
        let len = align_to_4(env.len() * 2);
        let (env, buf) = buf.split_at_mut(len);
        env.fill(0);
        self.environ.set((env.as_ptr() as usize - origin) as u32);

        let Ok((params, buf)) = RTL_USER_PROCESS_PARAMETERS::mut_from_prefix(buf) else {
            panic!("process data buffer too small for RTL_USER_PROCESS_PARAMETERS");
        };
        params.hStdOutput = crate::kernel32::file::STDOUT_HFILE;
        params.hStdError = crate::kernel32::file::STDERR_HFILE;

        let Ok((peb, _buf)) = PEB::mut_from_prefix(buf) else {
            panic!("process data buffer too small for PEB");
        };
        peb.ProcessParameters = (params as *const _ as usize - origin) as u32;

        // Games of this era load whole asset archives into the process heap,
        // so give it room; the address space is ours to spend.
        let heap_size = 64 << 20;
        let heap_addr = self
            .mappings
            .try_alloc("process heap".into(), heap_size, memory_size)
            .expect("process heap mapping could not be allocated");
        let process_heap = Heap::new(heap_addr, heap_size);
        peb.ProcessHeap = process_heap.addr;
        self.process_heap = process_heap;

        let peb_addr = (peb as *const _ as usize - origin) as u32;
        // The initial thread is fatal on failure: the guest cannot run
        // without a TEB and a stack.
        assert!(
            self.init_thread(ctx, peb_addr),
            "initial thread setup failed"
        );
    }
}

// MSDN: "A pseudo handle is a special constant, currently (HANDLE)-1, that is interpreted as the current process handle."
pub const CURRENT_PROCESS_HANDLE: HANDLE = -1i32 as u32;

#[win32_derive::dllexport]
pub fn GetCurrentProcess(_ctx: &mut Context) -> HANDLE {
    CURRENT_PROCESS_HANDLE
}

#[win32_derive::dllexport]
pub fn GetExitCodeProcess(ctx: &mut Context, hProcess: HANDLE, lpExitCode: Ptr<u32>) -> bool {
    if hProcess != CURRENT_PROCESS_HANDLE {
        return false;
    }
    lpExitCode.write(&mut ctx.memory, 259).is_some()
}

#[allow(unused)]
fn peb_mut(ctx: &mut Context) -> Option<&mut PEB> {
    let teb = teb(ctx)?;
    let peb_addr = teb.Peb;
    let Some(end) = peb_addr.checked_add(std::mem::size_of::<PEB>() as u32) else {
        log::warn!("peb_mut: PEB address overflow");
        return None;
    };
    let Some(peb_bytes) = ctx.memory.bytes.get_mut(peb_addr as usize..end as usize) else {
        log::warn!("peb_mut: PEB {peb_addr:#x}..{end:#x} out of bounds");
        return None;
    };
    let Ok((peb, _)) = PEB::mut_from_prefix(peb_bytes) else {
        log::warn!("peb_mut: PEB at {peb_addr:#x} is too small");
        return None;
    };
    Some(peb)
}

#[win32_derive::dllexport]
pub fn GetProcessHeap(_ctx: &mut Context) -> HANDLE {
    lock().process_heap.addr
}

#[win32_derive::dllexport]
pub fn TerminateProcess(_ctx: &mut Context, hProcess: HANDLE, uExitCode: u32) -> bool {
    if hProcess != CURRENT_PROCESS_HANDLE {
        // No other process objects exist; CreateProcessA explicitly fails.
        return false;
    }
    std::process::exit(uExitCode as i32);
}

#[win32_derive::dllexport]
pub fn GetPriorityClass(_ctx: &mut Context, hProcess: HANDLE) -> u32 {
    if hProcess != CURRENT_PROCESS_HANDLE {
        return 0;
    }
    lock().process_priority_class
}

#[win32_derive::dllexport]
pub fn SetPriorityClass(
    _ctx: &mut Context,
    hProcess: HANDLE,
    dwPriorityClass: u32, /* PROCESS_CREATION_FLAGS */
) -> bool {
    if hProcess != CURRENT_PROCESS_HANDLE
        || !matches!(
            dwPriorityClass,
            0x20 | 0x40 | 0x80 | 0x100 | 0x4000 | 0x8000
        )
    {
        return false;
    }
    lock().process_priority_class = dwPriorityClass;
    true
}
