use std::{collections::HashMap, sync::Mutex};

use runtime::Mappings;

use crate::{
    Handles,
    heap::Heap,
    kernel32::{self, CommandLine, Object},
    locked_state::LockedState,
};

pub struct State {
    pub mappings: Mappings,
    pub(super) heaps: HashMap<u32, super::heap::PrivateHeap>,
    pub process_heap: Heap,
    pub(super) global_mem: super::global_memory::GlobalMem,
    pub image_base: u32,
    pub image_path: String,
    pub resources: std::ops::Range<u32>,
    pub dll_resources: HashMap<u32, std::ops::Range<u32>>,
    pub resource_sizes: HashMap<(u32, u32), u32>,
    pub command_line: CommandLine,
    pub env: Vec<(String, String)>,
    pub next_thread_id: u32,
    pub tls_allocated: u64,
    pub thread_tebs: Vec<u32>,
    pub exception_filter: u32,
    pub error_mode: u32,
    pub winsock_startups: u32,
    pub dlls: Box<dyn kernel32::DLLs>,
    pub dll_initializers: Vec<(u32, u32)>,
    pub objects: Handles<Object>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

pub fn init_state(image_base: u32, resources: std::ops::Range<u32>) {
    let mut state = STATE.lock().unwrap();
    *state = Some(State {
        image_base,
        image_path: String::new(),
        resources,
        dll_resources: HashMap::new(),
        resource_sizes: HashMap::new(),
        heaps: HashMap::new(),
        mappings: Default::default(),
        process_heap: Default::default(),
        global_mem: Default::default(),
        command_line: Default::default(),
        env: Vec::new(),
        next_thread_id: 2,
        tls_allocated: 0,
        thread_tebs: Vec::new(),
        exception_filter: 0,
        error_mode: 0,
        winsock_startups: 0,
        dlls: Box::new(kernel32::Exports::default()),
        dll_initializers: Vec::new(),
        objects: Handles::new(0x1000),
    });
}

pub type Lock = LockedState<State>;
pub fn lock() -> Lock {
    LockedState::from(&STATE)
}
