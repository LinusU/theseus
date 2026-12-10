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
    Mutex,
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

// One monitor lets a wait-all operation test and acquire its events together.
static WAIT_LOCK: Mutex<()> = Mutex::new(());
static WAIT_CHANGED: Condvar = Condvar::new();

const WAIT_OBJECT_0: u32 = 0;
const WAIT_TIMEOUT: u32 = 0x102;
const WAIT_FAILED: u32 = u32::MAX;

fn wait_for_objects(
    ctx: &mut Context,
    handles: &[HANDLE],
    wait_all: bool,
    milliseconds: u32,
) -> u32 {
    let events = {
        let kernel32 = lock();
        handles
            .iter()
            .map(|&handle| match kernel32.objects.get(handle) {
                Some(Object::Event(event)) => Some(Some(event.clone())),
                Some(Object::Thread(thread)) => Some(Some(thread.completion.clone())),
                Some(Object::Mutex) => Some(None),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
    };
    let Some(events) = events else {
        super::SetLastError(ctx, 6); // ERROR_INVALID_HANDLE
        return WAIT_FAILED;
    };

    let deadline = (milliseconds != u32::MAX)
        .then(|| Instant::now() + Duration::from_millis(u64::from(milliseconds)));
    let ready = |event: &Option<Arc<Event>>| event.as_ref().is_none_or(|event| event.is_signaled());
    let mut guard = WAIT_LOCK.lock().unwrap();
    loop {
        if wait_all {
            if events.iter().all(ready) {
                for event in events.iter().flatten() {
                    event.consume();
                }
                return WAIT_OBJECT_0;
            }
        } else if let Some(index) = events.iter().position(ready) {
            if let Some(event) = &events[index] {
                event.consume();
            }
            return WAIT_OBJECT_0 + index as u32;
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
    wait_for_objects(ctx, &[hHandle], false, dwMilliseconds)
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
    _ctx: &mut Context,
    _lpMutexAttributes: Ptr<()>,
    _bInitialOwner: bool,
    _lpName: Ptr<u8>,
) -> HANDLE {
    // Single x86 thread; no contention possible.
    lock().objects.add(Object::Mutex)
}

#[win32_derive::dllexport]
pub fn ReleaseMutex(_ctx: &mut Context, _hMutex: HANDLE) -> bool {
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
    wait_for_objects(ctx, &objects[..count], wait_all, milliseconds)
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
