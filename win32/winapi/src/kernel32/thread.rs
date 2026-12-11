use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::{Arc, Condvar, Mutex};

use runtime::Context;

use crate::{
    HANDLE, Ptr,
    kernel32::{self, Object},
    stub,
};

// Matches the default SizeOfStackReserve written by the Win32 linker.
const DEFAULT_STACK_SIZE: u32 = 1 << 20;
const TLS_OUT_OF_INDEXES: u32 = u32::MAX;
const ERROR_INVALID_PARAMETER: u32 = 87;

struct ExitThreadSignal;

pub struct ThreadObject {
    pub(super) completion: Arc<super::Event>,
    suspended: Mutex<bool>,
    resumed: Condvar,
}

impl ThreadObject {
    pub(crate) fn new(suspended: bool) -> Arc<Self> {
        Arc::new(Self {
            completion: super::Event::completion(),
            suspended: Mutex::new(suspended),
            resumed: Condvar::new(),
        })
    }

    fn wait_to_start(&self) {
        let suspended = self.suspended.lock().unwrap();
        drop(
            self.resumed
                .wait_while(suspended, |suspended| *suspended)
                .unwrap(),
        );
    }

    fn resume(&self) -> u32 {
        let was_suspended = std::mem::take(&mut *self.suspended.lock().unwrap());
        if was_suspended {
            self.resumed.notify_one();
        }
        u32::from(was_suspended)
    }
}

#[repr(C)]
#[derive(zerocopy::FromBytes, zerocopy::Immutable, zerocopy::IntoBytes)]
pub struct NT_TIB {
    ExceptionList: u32,
    StackBase: u32,
    StackLimit: u32,
    SubSystemTib: u32,
    FiberData: u32,
    ArbitraryUserPointer: u32,
    _Self: u32,
}

#[repr(C)]
#[derive(zerocopy::FromBytes, zerocopy::Immutable, zerocopy::IntoBytes, zerocopy::KnownLayout)]
pub struct TEB {
    pub Tib: NT_TIB,
    pub EnvironmentPointer: u32,
    pub ClientId_UniqueProcess: u32,
    pub ClientId_UniqueThread: u32,
    pub ActiveRpcHandle: u32,
    pub ThreadLocalStoragePointer: u32,
    pub Peb: u32,
    pub LastErrorValue: u32,
    pub CountOfOwnedCriticalSections: u32,
    pub CsrClientThread: u32,
    pub Win32ThreadInfo: u32,
    pub User32Reserved: [u32; 26],
    pub UserReserved: [u32; 5],
    pub WOW32Reserved: u32,
    pub CurrentLocale: u32,
    // TODO: ... there are many more fields here
    pub padding: [u32; 20],

    // This is at the wrong offset, but it shouldn't matter.
    pub TlsSlots: [u32; 64],
    pub WinsockAddress: [u8; 16],
}

#[allow(unused)]
pub fn teb<'a>(ctx: &'a mut Context) -> &'a TEB {
    let teb_ptr = Ptr::<TEB>::new(ctx.cpu.regs.fs_base);
    teb_ptr.aligned_ref(&ctx.memory)
}

#[allow(unused)]
pub fn teb_mut<'a>(ctx: &'a mut Context) -> &'a mut TEB {
    let teb_ptr = Ptr::<TEB>::new(ctx.cpu.regs.fs_base);
    teb_ptr.aligned_mut(&mut ctx.memory)
}

impl kernel32::State {
    pub fn create_thread(
        &mut self,
        ctx: &mut Context,
        name: String,
        suspended: bool,
        proc: impl FnOnce(&mut Context) + Send + 'static,
    ) -> HANDLE {
        let thread = ThreadObject::new(suspended);
        let handle = self.objects.add(Object::Thread(thread.clone()));
        let mut new_ctx = Context {
            cpu: runtime::CPU::default(),
            thread_handle: handle.to_raw(),
            thread_id: self.next_thread_id,
            // See docstring on Memory about the unsafety of sharing memory in this way.
            memory: ctx.memory.unsafe_clone(),
            blocks: ctx.blocks,
            cache: Default::default(),
            recent: [Context::return_from_x86; 4],
        };
        self.next_thread_id += 1;
        self.init_thread(&mut new_ctx, teb(ctx).Peb);
        let spawned = std::thread::Builder::new().name(name).spawn(move || {
            thread.wait_to_start();
            let result = catch_unwind(AssertUnwindSafe(|| proc(&mut new_ctx)));
            super::event::abandon_mutexes(new_ctx.thread_id);
            thread.completion.signal();
            if let Err(error) = result
                && !error.is::<ExitThreadSignal>()
            {
                resume_unwind(error);
            }
        });
        if let Err(error) = spawned {
            log::warn!("CreateThread: {error}");
            self.objects.remove(handle);
            return HANDLE::null();
        }
        handle
    }

    // shared between the process initial thread and create_thread
    pub fn init_thread(&mut self, ctx: &mut Context, peb_addr: u32) {
        let teb_addr = self.mappings.alloc(
            format!("thread {} TEB", ctx.thread_id),
            std::mem::size_of::<TEB>() as u32,
        );
        let teb = Ptr::<TEB>::new(teb_addr).aligned_mut(&mut ctx.memory);
        teb.Peb = peb_addr;
        teb.ClientId_UniqueProcess = super::PROCESS_ID;
        teb.ClientId_UniqueThread = ctx.thread_id;
        teb.Tib._Self = teb_addr;
        ctx.cpu.regs.fs_base = teb_addr;
        self.thread_tebs.push(teb_addr);

        let stack_addr = self.mappings.alloc(
            format!("thread {} stack", ctx.thread_id),
            DEFAULT_STACK_SIZE,
        );
        let stack_pointer = stack_addr + DEFAULT_STACK_SIZE;
        teb.Tib.StackBase = stack_pointer;
        teb.Tib.StackLimit = stack_addr;
        ctx.cpu.regs.esp = stack_pointer;
        ctx.cpu.regs.ebp = stack_pointer;
    }
}

#[win32_derive::dllexport]
pub fn CreateThread(
    ctx: &mut Context,
    _lpThreadAttributes: Ptr<()>,
    _dwStackSize: u32,
    lpStartAddress: Ptr<()>,
    lpParameter: Ptr<()>,
    dwCreationFlags: u32, /* THREAD_CREATION_FLAGS */
    lpThreadId: Ptr<u32>,
) -> HANDLE {
    if lpStartAddress.addr < 0x1000 {
        super::SetLastError(ctx, ERROR_INVALID_PARAMETER);
        return HANDLE::null();
    }
    let mut lock = kernel32::lock();
    let id = lock.next_thread_id;
    let name = format!("thread {}@{:x}", id, lpStartAddress.addr);
    const CREATE_SUSPENDED: u32 = 0x4;
    let handle = lock.create_thread(
        ctx,
        name,
        dwCreationFlags & CREATE_SUSPENDED != 0,
        move |ctx| {
            let f = ctx.indirect32(lpStartAddress.addr);
            ctx.call32_x86(f, vec![lpParameter.addr]);
        },
    );
    if !handle.is_null() && lpThreadId.addr != 0 {
        lpThreadId.write(&mut ctx.memory, id);
    }
    handle
}

#[win32_derive::dllexport]
pub fn ResumeThread(ctx: &mut Context, thread: HANDLE) -> u32 {
    let lock = kernel32::lock();
    let Some(Object::Thread(thread)) = lock.objects.get(thread) else {
        super::SetLastError(ctx, 6); // ERROR_INVALID_HANDLE
        return u32::MAX;
    };
    thread.resume()
}

#[win32_derive::dllexport]
pub fn GetCurrentThread(ctx: &mut Context) -> HANDLE {
    HANDLE::from_raw(ctx.thread_handle)
}

#[win32_derive::dllexport]
pub fn GetCurrentThreadId(ctx: &mut Context) -> u32 {
    ctx.thread_id
}

#[win32_derive::dllexport]
pub fn ExitThread(ctx: &mut Context, dwExitCode: u32) {
    if ctx.thread_id == 1 {
        std::process::exit(dwExitCode as i32);
    }
    // Leave the worker's translated call stack, including calls through
    // native wrappers that have an inlined guest continuation.
    resume_unwind(Box::new(ExitThreadSignal));
}

#[win32_derive::dllexport]
pub fn TlsAlloc(ctx: &mut Context) -> u32 {
    let mut state = kernel32::lock();
    let index = state.tls_allocated.trailing_ones();
    if index == 64 {
        super::SetLastError(ctx, 8); // ERROR_NOT_ENOUGH_MEMORY
        return TLS_OUT_OF_INDEXES;
    }
    state.tls_allocated |= 1 << index;
    index
}

#[win32_derive::dllexport]
pub fn TlsGetValue(ctx: &mut Context, dwTlsIndex: u32) -> u32 {
    let state = kernel32::lock();
    if dwTlsIndex >= 64 || state.tls_allocated & (1 << dwTlsIndex) == 0 {
        super::SetLastError(ctx, ERROR_INVALID_PARAMETER);
        return 0;
    }
    super::SetLastError(ctx, 0);
    teb(ctx).TlsSlots[dwTlsIndex as usize]
}

#[win32_derive::dllexport]
pub fn TlsSetValue(ctx: &mut Context, dwTlsIndex: u32, lpTlsValue: u32) -> bool {
    let state = kernel32::lock();
    if dwTlsIndex >= 64 || state.tls_allocated & (1 << dwTlsIndex) == 0 {
        super::SetLastError(ctx, ERROR_INVALID_PARAMETER);
        return false;
    }
    teb_mut(ctx).TlsSlots[dwTlsIndex as usize] = lpTlsValue;
    true
}

#[win32_derive::dllexport]
pub fn TlsFree(ctx: &mut Context, index: u32) -> bool {
    let mut state = kernel32::lock();
    if index >= 64 || state.tls_allocated & (1 << index) == 0 {
        super::SetLastError(ctx, ERROR_INVALID_PARAMETER);
        return false;
    }
    state.tls_allocated &= !(1 << index);
    for &address in &state.thread_tebs {
        Ptr::<TEB>::new(address)
            .aligned_mut(&mut ctx.memory)
            .TlsSlots[index as usize] = 0;
    }
    true
}

#[win32_derive::dllexport]
pub fn SetThreadPriority(
    _ctx: &mut Context,
    _hThread: HANDLE,
    _nPriority: u32, /* THREAD_PRIORITY */
) -> bool {
    stub!(true)
}
