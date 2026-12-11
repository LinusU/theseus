use std::sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use runtime::Context;

use crate::{HANDLE, Ptr, kernel32::lock};

pub enum Object {
    Thread(Arc<super::ThreadObject>),
    Event(Arc<Event>),
    Mutex(Arc<GuestMutex>),
    File(host::fs::File),
    FindHandle(crate::kernel32::FindHandle),
}

pub struct Event {
    _name: String,
    manual_reset: bool,
    signaled: AtomicBool,
}

impl Event {
    pub(crate) fn completion() -> Arc<Self> {
        Arc::new(Self {
            _name: String::new(),
            manual_reset: true,
            signaled: AtomicBool::new(false),
        })
    }

    pub(super) fn signal(&self) {
        let _guard = WAIT_LOCK.lock().unwrap();
        self.signaled.store(true, Ordering::Relaxed);
        WAIT_CHANGED.notify_all();
    }

    fn reset(&self) {
        let _guard = WAIT_LOCK.lock().unwrap();
        self.signaled.store(false, Ordering::Relaxed);
    }

    fn is_signaled(&self) -> bool {
        self.signaled.load(Ordering::Relaxed)
    }

    fn consume(&self) {
        if !self.manual_reset {
            self.signaled.store(false, Ordering::Relaxed);
        }
    }
}

pub struct GuestMutex {
    state: Mutex<MutexOwnership>,
}

#[derive(Default)]
struct MutexOwnership {
    owner: u32,
    depth: u32,
    abandoned: bool,
}

enum Waitable {
    Event(Arc<Event>),
    Mutex(Arc<GuestMutex>),
}

impl Waitable {
    fn from_object(object: &Object) -> Option<Self> {
        match object {
            Object::Event(event) => Some(Self::Event(event.clone())),
            Object::Thread(thread) => Some(Self::Event(thread.completion.clone())),
            Object::Mutex(mutex) => Some(Self::Mutex(mutex.clone())),
            _ => None,
        }
    }

    fn ready(&self, thread: u32) -> bool {
        match self {
            Self::Event(event) => event.is_signaled(),
            Self::Mutex(mutex) => {
                let state = mutex.state.lock().unwrap();
                state.depth == 0 || state.owner == thread
            }
        }
    }

    fn acquire(&self, thread: u32) -> bool {
        match self {
            Self::Event(event) => {
                event.consume();
                false
            }
            Self::Mutex(mutex) => {
                let mut state = mutex.state.lock().unwrap();
                state.owner = thread;
                state.depth += 1;
                std::mem::take(&mut state.abandoned)
            }
        }
    }
}

pub(super) fn abandon_mutexes(thread: u32) {
    let objects = lock();
    let _guard = WAIT_LOCK.lock().unwrap();
    let mut changed = false;
    for (_, object) in objects.objects.iter() {
        let Object::Mutex(mutex) = object else {
            continue;
        };
        let mut state = mutex.state.lock().unwrap();
        if state.depth != 0 && state.owner == thread {
            state.owner = 0;
            state.depth = 0;
            state.abandoned = true;
            changed = true;
        }
    }
    if changed {
        WAIT_CHANGED.notify_all();
    }
}

// One monitor lets a wait-all operation test and acquire its events together.
static WAIT_LOCK: Mutex<()> = Mutex::new(());
static WAIT_CHANGED: Condvar = Condvar::new();

const WAIT_OBJECT_0: u32 = 0;
const WAIT_ABANDONED_0: u32 = 0x80;
const WAIT_TIMEOUT: u32 = 0x102;
const WAIT_FAILED: u32 = u32::MAX;

fn wait_for_objects(objects: &[Waitable], thread: u32, wait_all: bool, milliseconds: u32) -> u32 {
    let deadline = (milliseconds != u32::MAX)
        .then(|| Instant::now() + Duration::from_millis(u64::from(milliseconds)));
    let ready = |object: &Waitable| object.ready(thread);
    let mut guard = WAIT_LOCK.lock().unwrap();
    loop {
        if wait_all {
            if objects.iter().all(ready) {
                let mut abandoned = false;
                for object in objects {
                    abandoned |= object.acquire(thread);
                }
                return if abandoned {
                    WAIT_ABANDONED_0
                } else {
                    WAIT_OBJECT_0
                };
            }
        } else if let Some(index) = objects.iter().position(ready) {
            let code = if objects[index].acquire(thread) {
                WAIT_ABANDONED_0
            } else {
                WAIT_OBJECT_0
            };
            return code + index as u32;
        }

        guard = match deadline {
            Some(deadline) => {
                let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                    return WAIT_TIMEOUT;
                };
                WAIT_CHANGED.wait_timeout(guard, remaining).unwrap().0
            }
            None => WAIT_CHANGED.wait(guard).unwrap(),
        };
    }
}

#[win32_derive::dllexport]
pub fn WaitForSingleObject(ctx: &mut Context, hHandle: HANDLE, dwMilliseconds: u32) -> u32 {
    let object = lock().objects.get(hHandle).and_then(Waitable::from_object);
    let Some(object) = object else {
        super::SetLastError(ctx, 6); // ERROR_INVALID_HANDLE
        return WAIT_FAILED;
    };
    wait_for_objects(&[object], ctx.thread_id, false, dwMilliseconds)
}

#[win32_derive::dllexport]
pub fn CreateEventA(
    ctx: &mut Context,
    _lpEventAttributes: Ptr<()>,
    bManualReset: bool,
    bInitialState: bool,
    lpName: Ptr<u8>,
) -> HANDLE {
    let name = if lpName.addr == 0 {
        String::new()
    } else {
        ctx.memory.read_str(lpName.addr)
    };
    let event = Event {
        _name: name,
        manual_reset: bManualReset,
        signaled: AtomicBool::new(bInitialState),
    };
    let mut kernel32 = lock();
    kernel32.objects.add(Object::Event(Arc::new(event)))
}

#[win32_derive::dllexport]
pub fn CreateMutexA(
    ctx: &mut Context,
    _lpMutexAttributes: Ptr<()>,
    initial_owner: bool,
    _lpName: Ptr<u8>,
) -> HANDLE {
    let ownership = if initial_owner {
        MutexOwnership {
            owner: ctx.thread_id,
            depth: 1,
            abandoned: false,
        }
    } else {
        MutexOwnership::default()
    };
    lock().objects.add(Object::Mutex(Arc::new(GuestMutex {
        state: Mutex::new(ownership),
    })))
}

#[win32_derive::dllexport]
pub fn ReleaseMutex(ctx: &mut Context, handle: HANDLE) -> bool {
    let objects = lock();
    let Some(Object::Mutex(mutex)) = objects.objects.get(handle) else {
        super::SetLastError(ctx, 6); // ERROR_INVALID_HANDLE
        return false;
    };
    let _guard = WAIT_LOCK.lock().unwrap();
    let mut state = mutex.state.lock().unwrap();
    if state.depth == 0 || state.owner != ctx.thread_id {
        super::SetLastError(ctx, 288); // ERROR_NOT_OWNER
        return false;
    }
    state.depth -= 1;
    if state.depth == 0 {
        state.owner = 0;
        WAIT_CHANGED.notify_all();
    }
    true
}

#[win32_derive::dllexport]
pub fn WaitForMultipleObjects(
    ctx: &mut Context,
    count: u32,
    handles: Ptr<u32>,
    wait_all: bool,
    milliseconds: u32,
) -> u32 {
    if !(1..=64).contains(&count) || handles.addr < 0x1000 {
        super::SetLastError(ctx, 87); // ERROR_INVALID_PARAMETER
        return WAIT_FAILED;
    }
    let count = count as usize;
    let start = handles.addr as usize;
    let Some(bytes) = ctx.memory.bytes.get(start..start.saturating_add(count * 4)) else {
        super::SetLastError(ctx, 87);
        return WAIT_FAILED;
    };
    let mut objects = [HANDLE::null(); 64];
    for (index, word) in bytes.chunks_exact(4).enumerate() {
        let handle = HANDLE::from_raw(u32::from_le_bytes(word.try_into().unwrap()));
        if objects[..index].contains(&handle) {
            super::SetLastError(ctx, 87);
            return WAIT_FAILED;
        }
        objects[index] = handle;
    }
    let waitables = {
        let kernel32 = lock();
        objects[..count]
            .iter()
            .map(|&handle| kernel32.objects.get(handle).and_then(Waitable::from_object))
            .collect::<Option<Vec<_>>>()
    };
    let Some(waitables) = waitables else {
        super::SetLastError(ctx, 6); // ERROR_INVALID_HANDLE
        return WAIT_FAILED;
    };
    wait_for_objects(&waitables, ctx.thread_id, wait_all, milliseconds)
}

#[win32_derive::dllexport]
pub fn SetEvent(ctx: &mut Context, hEvent: HANDLE) -> bool {
    let kernel32 = lock();
    let Some(Object::Event(event)) = kernel32.objects.get(hEvent) else {
        super::SetLastError(ctx, 6); // ERROR_INVALID_HANDLE
        return false;
    };
    event.signal();
    true
}

#[win32_derive::dllexport]
pub fn ResetEvent(ctx: &mut Context, hEvent: HANDLE) -> bool {
    let kernel32 = lock();
    let Some(Object::Event(event)) = kernel32.objects.get(hEvent) else {
        super::SetLastError(ctx, 6); // ERROR_INVALID_HANDLE
        return false;
    };
    event.reset();
    true
}
