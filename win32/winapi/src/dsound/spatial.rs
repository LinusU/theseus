use crate::{Ptr, ddraw::GUID};

use super::{Context, DS_OK, DSERR_INVALIDPARAM, IDirectSoundBuffer, kernel32, lock};

pub(super) const IID_BUFFER: GUID = GUID::new(
    0x279afa85,
    0x4981,
    0x11ce,
    [0xa5, 0x21, 0, 0x20, 0xaf, 0x0b, 0xe5, 0x60],
);

pub(super) const IID_LISTENER: GUID = GUID::new(
    0x279afa84,
    0x4981,
    0x11ce,
    [0xa5, 0x21, 0, 0x20, 0xaf, 0x0b, 0xe5, 0x60],
);

#[repr(C)]
#[derive(Clone, Copy, zerocopy::FromBytes, zerocopy::IntoBytes, zerocopy::Immutable)]
pub struct ListenerParameters {
    size: u32,
    position: [f32; 3],
    velocity: [f32; 3],
    front: [f32; 3],
    top: [f32; 3],
    distance_factor: f32,
    rolloff_factor: f32,
    doppler_factor: f32,
}

impl Default for ListenerParameters {
    fn default() -> Self {
        Self {
            size: std::mem::size_of::<Self>() as u32,
            position: [0.0; 3],
            velocity: [0.0; 3],
            front: [0.0, 0.0, 1.0],
            top: [0.0, 1.0, 0.0],
            distance_factor: 1.0,
            rolloff_factor: 1.0,
            doppler_factor: 1.0,
        }
    }
}

pub(super) struct Listener {
    pub address: u32,
    current: ListenerParameters,
    deferred: Option<ListenerParameters>,
}

impl Listener {
    pub fn new(ctx: &mut Context, owner: u32) -> Option<Self> {
        let address = kernel32::lock().process_heap.alloc(&mut ctx.memory, 8);
        if address == 0 {
            return None;
        }
        ctx.memory
            .write(address, unsafe { IDirectSound3DListener::VTABLE });
        ctx.memory.write(address + 4, owner);
        Some(Self {
            address,
            current: ListenerParameters::default(),
            deferred: None,
        })
    }
}

fn owner(ctx: &Context, this: u32) -> u32 {
    ctx.memory.read::<u32>(this + 4)
}

fn parameters(ctx: &Context, this: u32) -> ListenerParameters {
    lock().buffers[&owner(ctx, this)]
        .listener
        .as_ref()
        .unwrap()
        .current
}

fn update(ctx: &Context, this: u32, apply: u32, change: impl Fn(&mut ListenerParameters)) -> u32 {
    let mut state = lock();
    let listener = state
        .buffers
        .get_mut(&owner(ctx, this))
        .unwrap()
        .listener
        .as_mut()
        .unwrap();
    match apply {
        0 => {
            change(&mut listener.current);
            if let Some(deferred) = listener.deferred.as_mut() {
                change(deferred);
            }
        }
        1 => change(listener.deferred.get_or_insert(listener.current)),
        _ => return DSERR_INVALIDPARAM,
    }
    DS_OK
}

fn write<T: zerocopy::IntoBytes + zerocopy::Immutable>(
    ctx: &mut Context,
    out: Ptr<T>,
    value: T,
) -> u32 {
    if out.write(&mut ctx.memory, value).is_none() {
        return DSERR_INVALIDPARAM;
    }
    DS_OK
}

pub mod IDirectSound3DListener {
    use super::*;

    pub const VTABLE_ENTRIES: [&str; 18] = [
        "QueryInterface",
        "AddRef",
        "Release",
        "GetAllParameters",
        "GetDistanceFactor",
        "GetDopplerFactor",
        "GetOrientation",
        "GetPosition",
        "GetRolloffFactor",
        "GetVelocity",
        "SetAllParameters",
        "SetDistanceFactor",
        "SetDopplerFactor",
        "SetOrientation",
        "SetPosition",
        "SetRolloffFactor",
        "SetVelocity",
        "CommitDeferredSettings",
    ];
    pub static mut VTABLE: u32 = 0;

    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, iid: u32, out: Ptr<u32>) -> u32 {
        IDirectSoundBuffer::QueryInterface(ctx, owner(ctx, this), iid, out)
    }

    #[win32_derive::dllexport]
    pub fn AddRef(ctx: &mut Context, this: u32) -> u32 {
        IDirectSoundBuffer::AddRef(ctx, owner(ctx, this))
    }

    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        IDirectSoundBuffer::Release(ctx, owner(ctx, this))
    }

    #[win32_derive::dllexport]
    pub fn GetAllParameters(ctx: &mut Context, this: u32, out: Ptr<ListenerParameters>) -> u32 {
        write(ctx, out, parameters(ctx, this))
    }

    #[win32_derive::dllexport]
    pub fn GetOrientation(
        ctx: &mut Context,
        this: u32,
        front: Ptr<[f32; 3]>,
        top: Ptr<[f32; 3]>,
    ) -> u32 {
        let params = parameters(ctx, this);
        if front.write(&mut ctx.memory, params.front).is_none()
            || top.write(&mut ctx.memory, params.top).is_none()
        {
            return DSERR_INVALIDPARAM;
        }
        DS_OK
    }

    #[win32_derive::dllexport]
    pub fn SetAllParameters(
        ctx: &mut Context,
        this: u32,
        data: Ptr<ListenerParameters>,
        apply: u32,
    ) -> u32 {
        let Some(params) = data.read(&ctx.memory) else {
            return DSERR_INVALIDPARAM;
        };
        if params.size as usize != std::mem::size_of::<ListenerParameters>()
            || !valid_distance(params.distance_factor)
            || !valid_factor(params.rolloff_factor)
            || !valid_factor(params.doppler_factor)
        {
            return DSERR_INVALIDPARAM;
        }
        update(ctx, this, apply, |values| *values = params)
    }

    #[win32_derive::dllexport]
    pub fn SetOrientation(
        ctx: &mut Context,
        this: u32,
        fx: u32,
        fy: u32,
        fz: u32,
        tx: u32,
        ty: u32,
        tz: u32,
        apply: u32,
    ) -> u32 {
        update(ctx, this, apply, |params| {
            params.front = [fx, fy, fz].map(f32::from_bits);
            params.top = [tx, ty, tz].map(f32::from_bits);
        })
    }

    #[win32_derive::dllexport]
    pub fn CommitDeferredSettings(ctx: &mut Context, this: u32) -> u32 {
        let mut state = lock();
        let listener = state
            .buffers
            .get_mut(&owner(ctx, this))
            .unwrap()
            .listener
            .as_mut()
            .unwrap();
        if let Some(deferred) = listener.deferred.take() {
            listener.current = deferred;
        }
        DS_OK
    }

    fn valid_distance(value: f32) -> bool {
        value.is_finite() && value > 0.0
    }

    fn valid_factor(value: f32) -> bool {
        (0.0..=10.0).contains(&value)
    }

    #[win32_derive::dllexport]
    pub fn GetDistanceFactor(ctx: &mut Context, this: u32, out: Ptr<f32>) -> u32 {
        write(ctx, out, parameters(ctx, this).distance_factor)
    }

    #[win32_derive::dllexport]
    pub fn SetDistanceFactor(ctx: &mut Context, this: u32, value: u32, apply: u32) -> u32 {
        let value = f32::from_bits(value);
        if !valid_distance(value) {
            return DSERR_INVALIDPARAM;
        }
        update(ctx, this, apply, |params| params.distance_factor = value)
    }

    #[win32_derive::dllexport]
    pub fn GetDopplerFactor(ctx: &mut Context, this: u32, out: Ptr<f32>) -> u32 {
        write(ctx, out, parameters(ctx, this).doppler_factor)
    }

    #[win32_derive::dllexport]
    pub fn SetDopplerFactor(ctx: &mut Context, this: u32, value: u32, apply: u32) -> u32 {
        let value = f32::from_bits(value);
        if !valid_factor(value) {
            return DSERR_INVALIDPARAM;
        }
        update(ctx, this, apply, |params| params.doppler_factor = value)
    }

    #[win32_derive::dllexport]
    pub fn GetRolloffFactor(ctx: &mut Context, this: u32, out: Ptr<f32>) -> u32 {
        write(ctx, out, parameters(ctx, this).rolloff_factor)
    }

    #[win32_derive::dllexport]
    pub fn SetRolloffFactor(ctx: &mut Context, this: u32, value: u32, apply: u32) -> u32 {
        let value = f32::from_bits(value);
        if !valid_factor(value) {
            return DSERR_INVALIDPARAM;
        }
        update(ctx, this, apply, |params| params.rolloff_factor = value)
    }

    #[win32_derive::dllexport]
    pub fn GetPosition(ctx: &mut Context, this: u32, out: Ptr<[f32; 3]>) -> u32 {
        write(ctx, out, parameters(ctx, this).position)
    }

    #[win32_derive::dllexport]
    pub fn SetPosition(ctx: &mut Context, this: u32, x: u32, y: u32, z: u32, apply: u32) -> u32 {
        let value = [x, y, z].map(f32::from_bits);
        update(ctx, this, apply, |params| params.position = value)
    }

    #[win32_derive::dllexport]
    pub fn GetVelocity(ctx: &mut Context, this: u32, out: Ptr<[f32; 3]>) -> u32 {
        write(ctx, out, parameters(ctx, this).velocity)
    }

    #[win32_derive::dllexport]
    pub fn SetVelocity(ctx: &mut Context, this: u32, x: u32, y: u32, z: u32, apply: u32) -> u32 {
        let value = [x, y, z].map(f32::from_bits);
        update(ctx, this, apply, |params| params.velocity = value)
    }
}
