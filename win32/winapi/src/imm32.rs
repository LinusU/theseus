//! Win32 input method queries for windows without an active IME.

use runtime::Context;

#[win32_derive::dllexport]
pub fn ImmGetContext(_ctx: &mut Context, _hWnd: u32) -> u32 {
    0
}

#[win32_derive::dllexport]
pub fn ImmNotifyIME(
    _ctx: &mut Context,
    _hIMC: u32,
    _dwAction: u32,
    _dwIndex: u32,
    _dwValue: u32,
) -> bool {
    false
}

#[win32_derive::dllexport]
pub fn ImmGetDefaultIMEWnd(_ctx: &mut Context, _hWnd: u32) -> u32 {
    0
}

#[win32_derive::dllexport]
pub fn ImmSetCompositionWindow(_ctx: &mut Context, _hIMC: u32, _lpCompForm: u32) -> bool {
    false
}

#[win32_derive::dllexport]
pub fn ImmAssociateContext(_ctx: &mut Context, _hWnd: u32, _hIMC: u32) -> u32 {
    0
}

#[win32_derive::dllexport]
pub fn ImmDestroyContext(_ctx: &mut Context, _hIMC: u32) -> bool {
    false
}

/// A context that stands for no input method: every query on it finds nothing.
#[win32_derive::dllexport]
pub fn ImmCreateContext(_ctx: &mut Context) -> u32 {
    1
}

#[win32_derive::dllexport]
pub fn ImmReleaseContext(_ctx: &mut Context, _hWnd: u32, _hIMC: u32) -> bool {
    true
}

#[win32_derive::dllexport]
pub fn ImmGetOpenStatus(_ctx: &mut Context, _hIMC: u32) -> bool {
    false
}

#[win32_derive::dllexport]
pub fn ImmSetOpenStatus(_ctx: &mut Context, _hIMC: u32, _fOpen: bool) -> bool {
    false
}

#[win32_derive::dllexport]
pub fn ImmGetProperty(_ctx: &mut Context, _hKL: u32, _fdwIndex: u32) -> u32 {
    0
}

#[win32_derive::dllexport]
pub fn ImmGetDescriptionA(
    _ctx: &mut Context,
    _hKL: u32,
    _lpszDescription: u32,
    _uBufLen: u32,
) -> u32 {
    0
}

#[win32_derive::dllexport]
pub fn ImmGetCandidateListA(
    _ctx: &mut Context,
    _hIMC: u32,
    _deIndex: u32,
    _lpCandList: u32,
    _dwBufLen: u32,
) -> u32 {
    0
}

#[win32_derive::dllexport]
pub fn ImmGetCompositionStringA(
    _ctx: &mut Context,
    _hIMC: u32,
    _dwIndex: u32,
    _lpBuf: u32,
    _dwBufLen: u32,
) -> i32 {
    0
}

#[win32_derive::dllexport]
pub fn ImmSetCompositionStringA(
    _ctx: &mut Context,
    _hIMC: u32,
    _dwIndex: u32,
    _lpComp: u32,
    _dwCompLen: u32,
    _lpRead: u32,
    _dwReadLen: u32,
) -> bool {
    false
}
