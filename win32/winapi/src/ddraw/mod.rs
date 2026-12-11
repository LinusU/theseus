use std::{
    cell::{OnceCell, RefCell, RefMut},
    collections::HashMap,
    rc::Rc,
};

mod clipper;
mod d3d7;
mod d3d_texture2;
mod ddraw;
mod ddraw1;
mod ddraw2;
mod ddraw7;
mod dxt;
mod gpu;
pub mod types;

pub use clipper::{DirectDrawCreateClipper, DirectDrawCreateClipper_stdcall, IDirectDrawClipper};
pub use d3d_texture2::IDirect3DTexture2;
pub use d3d7::{IDirect3D7, IDirect3DDevice7, IDirect3DVertexBuffer7};
pub use ddraw::*;
pub use ddraw1::*;
pub use ddraw2::IDirectDraw2;
pub use ddraw7::*;
pub use types::DD;

pub const VTABLES: [(&'static str, &[&str]); 11] = [
    ("IDirectDraw", IDirectDraw::VTABLE_ENTRIES.as_slice()),
    ("IDirectDraw2", IDirectDraw2::VTABLE_ENTRIES.as_slice()),
    (
        "IDirectDrawClipper",
        IDirectDrawClipper::VTABLE_ENTRIES.as_slice(),
    ),
    (
        "IDirectDrawSurface",
        IDirectDrawSurface::VTABLE_ENTRIES.as_slice(),
    ),
    ("IDirectDraw7", IDirectDraw7::VTABLE_ENTRIES.as_slice()),
    (
        "IDirectDrawSurface7",
        IDirectDrawSurface7::VTABLE_ENTRIES.as_slice(),
    ),
    (
        "IDirectDrawPalette",
        IDirectDrawPalette::VTABLE_ENTRIES.as_slice(),
    ),
    ("IDirect3D7", &IDirect3D7::VTABLE_ENTRIES),
    ("IDirect3DTexture2", &IDirect3DTexture2::VTABLE_ENTRIES),
    ("IDirect3DDevice7", &IDirect3DDevice7::VTABLE_ENTRIES),
    (
        "IDirect3DVertexBuffer7",
        &IDirect3DVertexBuffer7::VTABLE_ENTRIES,
    ),
];

#[repr(C)]
#[derive(
    Copy,
    Clone,
    Default,
    PartialEq,
    zerocopy::FromBytes,
    zerocopy::IntoBytes,
    zerocopy::Immutable,
    zerocopy::KnownLayout,
)]
pub struct GUID {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}

impl GUID {
    pub const fn new(data1: u32, data2: u16, data3: u16, data4: [u8; 8]) -> Self {
        Self {
            data1,
            data2,
            data3,
            data4,
        }
    }
}

impl std::fmt::Debug for GUID {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:08x}-{:04x}-{:04x}-",
            self.data1, self.data2, self.data3
        )?;
        for (index, byte) in self.data4.iter().enumerate() {
            if index == 2 {
                write!(f, "-")?;
            }
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct State {
    pub ddraw: RefCell<Vec<DirectDraw>>,
    pub surf: RefCell<HashMap<u32, Rc<RefCell<Surface>>>>,
    pub palette: RefCell<HashMap<u32, Rc<RefCell<Palette>>>>,
    clippers: RefCell<HashMap<u32, clipper::Clipper>>,
    legacy_textures: RefCell<HashMap<u32, u32>>,
}

impl State {
    pub fn get_ddraw(&self, ptr: u32) -> RefMut<'_, DirectDraw> {
        RefMut::map(self.ddraw.borrow_mut(), |objects| {
            objects
                .iter_mut()
                .find(|ddraw| ddraw.has_interface(ptr))
                .unwrap()
        })
    }
}

// TODO: reuse locking pattern from kernel32
struct StaticState(OnceCell<State>);
unsafe impl Sync for StaticState {}

static STATE: StaticState = StaticState(OnceCell::new());

pub fn state() -> &'static State {
    STATE.0.get_or_init(|| Default::default())
}
