#![allow(non_snake_case)]
#![allow(non_camel_case_types)]
#![allow(non_upper_case_globals)]

pub mod advapi32;
pub mod bitmap_format;
pub mod comctl32 {
    pub use crate::user32::TrackMouseEvent_stdcall as _TrackMouseEvent_stdcall;
}
pub mod ddraw;
pub mod dinput;
mod dllexport;
pub mod dsound;
pub mod gdi32;
mod handle;
mod heap;
pub mod imm32;
pub mod kernel32;
mod locked_state;
pub mod msacm32;
pub mod msvcrt;
pub mod ole32;
mod point;
mod ptr;
mod rect;
#[cfg(not(target_family = "wasm"))]
pub mod serve;
pub mod shell32;
pub mod trace;
pub mod user32;
pub mod version;
pub mod winmm;
pub mod ws2_32;

/// The Winsock 1.1 DLL exposes the same socket API and legacy ordinals.
pub mod wsock32 {
    pub use crate::ws2_32::*;
}

/// Functions a program may resolve at runtime with LoadLibrary/GetProcAddress
/// instead of importing statically. The translator reserves a callable address
/// for each of these, so a call through the returned pointer lands somewhere.
///
/// Statically imported functions need no entry here; only add a name when a
/// program is seen looking it up by hand.
pub const DYNAMIC_EXPORTS: &[(&str, &[&str])] = &[
    ("dsound", &["DirectSoundCreate"]),
    ("dinput", &["DirectInputCreateA"]),
    ("ws2_32", ws2_32::DYNAMIC_EXPORTS),
    (
        "kernel32",
        &[
            "InitializeCriticalSectionAndSpinCount",
            "IsProcessorFeaturePresent",
        ],
    ),
    // The Microsoft C runtime loads user32 on demand to report fatal errors.
    (
        "user32",
        &["MessageBoxA", "GetActiveWindow", "GetLastActivePopup"],
    ),
];

pub use dllexport::{ABIReturn, FromABIParam};
pub use handle::{HANDLE, Handles};
pub use point::POINT;
pub use ptr::Ptr;
pub use rect::RECT;

macro_rules! stub {
    ($arg:expr) => {{
        log::warn!("stub: using {:?}", $arg);
        $arg
    }};
}
pub use host::read_timestamp_counter;
use runtime::{CPU, Context, EXEData, Mappings, Memory, Regs};
pub(crate) use stub;

/// Default size of the flat Win32 guest address space.
pub const GUEST_MEMORY_SIZE: u32 = 256 << 20;

fn guest_memory_size() -> usize {
    #[cfg(not(target_family = "wasm"))]
    if let Some(value) = std::env::var_os("THESEUS_GUEST_MEMORY_MB") {
        let size = value.to_str().and_then(|value| value.parse::<u32>().ok());
        // Keep sizes and exclusive ends representable by the 32-bit guest.
        if let Some(size) = size.filter(|size| (256..=2048).contains(size)) {
            return (size << 20) as usize;
        }
        log::warn!("THESEUS_GUEST_MEMORY_MB must be a number from 256 to 2048");
    }
    GUEST_MEMORY_SIZE as usize
}

pub fn load(exe: &EXEData) -> Context {
    host::init();
    crate::trace::init(&host::trace_spec());

    // Room for the program's image, its heaps and the flat pool games of this
    // era carve out for themselves.
    let mut memory = Memory::leak_new(guest_memory_size());

    kernel32::init_state(exe.image_base, exe.resources.clone());

    let mut regs = Regs::default();
    let mut mappings = Mappings::default();
    (exe.init)(&mut regs, &mut memory, &mut mappings);

    let mut lock = kernel32::lock();
    // The mappings the program declared have to reach the state, or every
    // later allocation hands out addresses the program is already using.
    lock.mappings = mappings;
    let mut ctx = Context {
        cpu: CPU::default(),
        thread_handle: lock
            .objects
            .add(kernel32::Object::Thread(kernel32::ThreadObject::new(false)))
            .to_raw(),
        thread_id: 1,
        memory,
        blocks: exe.blocks,
        cache: Default::default(),
        recent: [Context::return_from_x86; 4],
    };
    ctx.cpu.regs = regs;
    lock.init_process(&mut ctx);
    ctx
}

pub fn start(ctx: &mut Context, exe: &EXEData) {
    assert!(!ctx.cpu.real_mode);
    let initializers = std::mem::take(&mut kernel32::lock().dll_initializers);
    for (base, init) in initializers {
        const DLL_PROCESS_ATTACH: u32 = 1;
        ctx.call32_x86(ctx.indirect32(init), vec![base, DLL_PROCESS_ATTACH, 1]);
        assert_ne!(
            ctx.cpu.regs.eax, 0,
            "DLL at {base:#x} failed process attach"
        );
    }
    ctx.call32_x86(exe.entry_point, vec![]);
    advapi32::save_state();
    // TODO: per Windows, we need to join any spawned threads here.
}

pub fn run(exe: &EXEData) {
    let mut ctx = load(exe);
    start(&mut ctx, exe);
}
