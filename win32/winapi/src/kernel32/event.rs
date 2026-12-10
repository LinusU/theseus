use std::sync::{Arc, Condvar, Mutex};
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
    signaled: Mutex<bool>,
    cond: Condvar,
}

impl Event {
    pub(crate) fn completion() -> Arc<Self> {
        Arc::new(Self {
            _name: String::new(),
            manual_reset: true,
            signaled: Mutex::new(false),
            cond: Condvar::new(),
        })
    }

    pub(super) fn signal(&self) {
        *self.signaled.lock().unwrap() = true;
        if self.manual_reset {
            self.cond.notify_all();
        } else {
            self.cond.notify_one();
        }
    }
}

const WAIT_OBJECT_0: u32 = 0;
const WAIT_TIMEOUT: u32 = 0x102;
const WAIT_FAILED: u32 = u32::MAX;

#[win32_derive::dllexport]
pub fn WaitForSingleObject(ctx: &mut Context, hHandle: HANDLE, dwMilliseconds: u32) -> u32 /* WAIT_EVENT */
{
    let event = {
        let kernel32 = lock();
        match kernel32.objects.get(hHandle) {
            Some(Object::Event(event)) => event.clone(),
            Some(Object::Thread(thread)) => thread.completion.clone(),
            Some(Object::Mutex) => return WAIT_OBJECT_0,
            _ => {
                super::SetLastError(ctx, 6); // ERROR_INVALID_HANDLE
                return WAIT_FAILED;
            }
        }
    };

    let deadline = (dwMilliseconds != u32::MAX)
        .then(|| Instant::now() + Duration::from_millis(u64::from(dwMilliseconds)));
    let mut signaled = event.signaled.lock().unwrap();
    while !*signaled {
        signaled = match deadline {
            Some(deadline) => {
                let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                    return WAIT_TIMEOUT;
                };
                event.cond.wait_timeout(signaled, remaining).unwrap().0
            }
            None => event.cond.wait(signaled).unwrap(),
        };
    }
    if !event.manual_reset {
        *signaled = false;
    }
    WAIT_OBJECT_0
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
        signaled: Mutex::new(bInitialState),
        cond: Condvar::new(),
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
    _ctx: &mut Context,
    _nCount: u32,
    _lpHandles: Ptr<u32>,
    _bWaitAll: bool,
    _dwMilliseconds: u32,
) -> u32 /* WAIT_EVENT */ {
    crate::stub!(0) // WAIT_OBJECT_0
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
    *event.signaled.lock().unwrap() = false;
    true
}
