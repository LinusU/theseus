use runtime::Context;

#[win32_derive::dllexport]
pub fn CoInitialize(_ctx: &mut Context, _pvReserved: u32) -> u32 /* HRESULT */ {
    0 // S_OK
}

#[win32_derive::dllexport]
pub fn CoUninitialize(_ctx: &mut Context) {}

#[win32_derive::dllexport]
pub fn CoCreateInstance(
    ctx: &mut Context,
    class: u32,
    _outer: u32,
    _context: u32,
    interface: u32,
    out: u32,
) -> u32 /* HRESULT */ {
    const E_POINTER: u32 = 0x8000_4003;
    const REGDB_E_CLASSNOTREG: u32 = 0x8004_0154;
    if out < 0x1000 {
        return E_POINTER;
    }
    let Some(slot) = ctx
        .memory
        .bytes
        .get_mut(out as usize..)
        .and_then(|bytes| bytes.get_mut(..4))
    else {
        return E_POINTER;
    };
    slot.fill(0);
    if class < 0x1000 || interface < 0x1000 {
        return E_POINTER;
    }
    // There are no COM class factories registered in the current guest runtime.
    REGDB_E_CLASSNOTREG
}
