use runtime::Context;

use super::{HWND, window::window_origin};
use crate::{POINT, Ptr, RECT};

#[win32_derive::dllexport]
pub fn AdjustWindowRect(ctx: &mut Context, rect: Ptr<RECT>, style: u32, menu: bool) -> bool {
    AdjustWindowRectEx(ctx, rect, style, menu, 0)
}

#[win32_derive::dllexport]
pub fn AdjustWindowRectEx(
    ctx: &mut Context,
    rect: Ptr<RECT>,
    _style: u32,
    _menu: bool,
    _extended_style: u32,
) -> bool {
    // The host window owns its decorations. Guest window and client areas
    // therefore have the same size, regardless of the host frame.
    rect.read(&ctx.memory).is_some()
}

#[win32_derive::dllexport]
pub fn OffsetRect(ctx: &mut Context, lprc: Ptr<RECT>, dx: i32, dy: i32) -> bool {
    let Some(mut rect) = lprc.read(&ctx.memory) else {
        return false;
    };
    rect.left += dx;
    rect.right += dx;
    rect.top += dy;
    rect.bottom += dy;
    lprc.write(&mut ctx.memory, rect).is_some()
}

#[win32_derive::dllexport]
pub fn ClientToScreen(ctx: &mut Context, hwnd: HWND, point: Ptr<POINT>) -> bool {
    map_point(ctx, hwnd, point, POINT::add)
}

#[win32_derive::dllexport]
pub fn ScreenToClient(ctx: &mut Context, hwnd: HWND, point: Ptr<POINT>) -> bool {
    map_point(ctx, hwnd, point, POINT::sub)
}

fn map_point(
    ctx: &mut Context,
    hwnd: HWND,
    out: Ptr<POINT>,
    map: fn(&POINT, POINT) -> POINT,
) -> bool {
    let Some(origin) = window_origin(hwnd) else {
        crate::kernel32::SetLastError(ctx, 1400);
        return false;
    };
    let Some(point) = out.read(&ctx.memory) else {
        return false;
    };
    out.write(&mut ctx.memory, map(&point, origin)).is_some()
}

#[win32_derive::dllexport]
pub fn PtInRect(ctx: &mut Context, lprc: Ptr<RECT>, x: i32, y: i32) -> bool {
    let rect = lprc.read(&ctx.memory).unwrap();
    let point = POINT { x, y };
    rect.contains(point)
}

#[win32_derive::dllexport]
pub fn SetRect(
    ctx: &mut Context,
    lprc: Ptr<RECT>,
    xLeft: i32,
    yTop: i32,
    xRight: i32,
    yBottom: i32,
) -> bool {
    lprc.write(
        &mut ctx.memory,
        RECT {
            left: xLeft,
            top: yTop,
            right: xRight,
            bottom: yBottom,
        },
    )
    .unwrap();
    true
}
