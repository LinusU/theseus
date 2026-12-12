use std::{cell::RefCell, rc::Rc, sync::Mutex};

use runtime::Context;

use crate::{
    FromABIParam, POINT, Ptr, RECT,
    gdi32::{self, Brush, COLORREF, DC, HBRUSH, HDC},
    kernel32, stub,
    user32::{self, HCURSOR, HICON, HINSTANCE, HMENU, HWND, State, WM, state},
};

pub struct Window {
    /// There is a single unique HWND for each window, it's not a refcounted handle.
    pub hwnd: HWND,
    pub dirty: bool, // triggers WM_PAINT
    pub width: u32,
    pub height: u32,
    style: u32,
    ex_style: u32,
    menu: HMENU,
    pub pixels: Option<u32>,
    pub host: host::Window,
    pub surface: Option<host::Surface>,
}

// Coordinate queries can come from guest workers. The host window and its
// rendering state stay on the main thread.
#[derive(Clone, Copy)]
struct WindowGeometry {
    hwnd: HWND,
    thread_id: u32,
    focused: bool,
    origin: POINT,
    width: u32,
    height: u32,
}

static WINDOW_GEOMETRY: Mutex<Option<WindowGeometry>> = Mutex::new(None);

fn window_geometry(hwnd: HWND) -> Option<WindowGeometry> {
    WINDOW_GEOMETRY
        .lock()
        .unwrap()
        .filter(|geometry| geometry.hwnd == hwnd)
}

pub(crate) fn window_origin(hwnd: HWND) -> Option<POINT> {
    window_geometry(hwnd).map(|geometry| geometry.origin)
}

pub(super) fn screen_origin() -> POINT {
    WINDOW_GEOMETRY
        .lock()
        .unwrap()
        .map_or_else(POINT::default, |geometry| geometry.origin)
}

impl Window {
    pub fn resize(&mut self, ctx: &mut Context, width: u32, height: u32) {
        self.width = width;
        self.height = height;
        if let Some(geometry) = WINDOW_GEOMETRY
            .lock()
            .unwrap()
            .as_mut()
            .filter(|geometry| geometry.hwnd == self.hwnd)
        {
            geometry.width = width;
            geometry.height = height;
        }
        self.host.resize(width, height);
        if let Some(pixels) = self.pixels {
            kernel32::lock().process_heap.free(&mut ctx.memory, pixels);
            self.pixels = None;
            self.surface = None;
        }
    }

    pub fn rect(&self) -> RECT {
        RECT {
            left: 0,
            top: 0,
            right: self.width as i32,
            bottom: self.height as i32,
        }
    }

    pub fn ensure_pixels(&mut self, ctx: &mut Context) -> u32 {
        *self.pixels.get_or_insert_with(|| {
            let addr = kernel32::lock()
                .process_heap
                .alloc(&mut ctx.memory, self.width * self.height * 4);
            addr
        })
    }

    pub fn flush(&mut self, ctx: &mut Context) {
        if self.width == 0 || self.height == 0 {
            return;
        }
        let stride = self.width * 4;
        let pixels = self.pixels.unwrap();
        let pixels = &mut ctx.memory[pixels..][..(self.height * stride) as usize];
        let surface = self
            .surface
            .get_or_insert_with(|| self.host.create_surface(self.width, self.height));
        surface.set_pixels(pixels, stride);
        self.host.render(surface);
    }
}

#[derive(Default)]
struct CreateWindowArgs {
    name: String,
    x: i32,
    y: i32,
    width: Option<u32>,
    height: Option<u32>,
    style: u32,
    ex_style: u32,
    menu: HMENU,
}

const CW_USEDEFAULT: u32 = 0x8000_0000;

pub struct CW(u32);
impl CW {
    fn value(&self) -> Option<u32> {
        if self.0 == CW_USEDEFAULT {
            None
        } else {
            Some(self.0)
        }
    }
}
impl FromABIParam for CW {
    fn from_abi(val: u32) -> Self {
        Self(val)
    }
}
impl std::fmt::Debug for CW {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.0 == CW_USEDEFAULT {
            write!(f, "CW_USEDEFAULT")
        } else {
            write!(f, "{:#x}", self.0)
        }
    }
}

impl State {
    fn create_window(&self, ctx: &Context, args: CreateWindowArgs) -> HWND {
        let width = args.width.unwrap_or(640);
        let height = args.height.unwrap_or(480);

        let hwnd = HWND::from_raw(1);
        let origin = POINT {
            x: CW(args.x as u32).value().unwrap_or_default() as i32,
            y: CW(args.y as u32).value().unwrap_or_default() as i32,
        };
        let window = Rc::new(RefCell::new(Window {
            hwnd,
            dirty: true,
            width,
            height,
            style: args.style,
            ex_style: args.ex_style,
            menu: args.menu,
            host: host::host().create_window(&args.name, width, height),
            pixels: None,
            surface: None,
        }));
        *self.window.borrow_mut() = Some(window.clone());
        self.message_queue.borrow_mut().window = Some(window);
        *WINDOW_GEOMETRY.lock().unwrap() = Some(WindowGeometry {
            hwnd,
            thread_id: ctx.thread_id,
            focused: false,
            origin,
            width,
            height,
        });
        stub!(hwnd)
    }
}

#[win32_derive::dllexport]
pub fn CreateWindowExA(
    ctx: &mut Context,
    dwExStyle: u32, /* WINDOW_EX_STYLE */
    _lpClassName: Ptr<u8>,
    lpWindowName: Ptr<u8>,
    dwStyle: u32, /* WINDOW_STYLE */
    X: i32,
    Y: i32,
    nWidth: CW,
    nHeight: CW,
    _hWndParent: HWND,
    hMenu: HMENU,
    _hInstance: HINSTANCE,
    _lpParam: Ptr<()>,
) -> HWND {
    let name = ctx.memory.read_str(lpWindowName.addr);
    state().create_window(
        ctx,
        CreateWindowArgs {
            name: name.into(),
            x: X,
            y: Y,
            width: nWidth.value(),
            height: nHeight.value(),
            style: dwStyle,
            ex_style: dwExStyle,
            menu: hMenu,
        },
    )
}

#[win32_derive::dllexport]
pub fn CreateWindowExW(
    ctx: &mut Context,
    dwExStyle: u32,         /* WINDOW_EX_STYLE */
    _lpClassName: Ptr<u16>, /* WSTR */
    lpWindowName: Ptr<u16>, /* WSTR */
    dwStyle: u32,           /* WINDOW_STYLE */
    X: i32,
    Y: i32,
    nWidth: CW,
    nHeight: CW,
    _hWndParent: HWND,
    hMenu: HMENU,
    _hInstance: HINSTANCE,
    _lpParam: Ptr<()>,
) -> HWND {
    let name = ctx.memory.read_wstr(lpWindowName.addr);
    state().create_window(
        ctx,
        CreateWindowArgs {
            name: name.to_string_lossy(),
            x: X,
            y: Y,
            width: nWidth.value(),
            height: nHeight.value(),
            style: dwStyle,
            ex_style: dwExStyle,
            menu: hMenu,
        },
    )
}

#[win32_derive::dllexport]
pub fn DestroyWindow(_ctx: &mut Context, hWnd: HWND) -> bool {
    if let Some(window) = WINDOW_GEOMETRY
        .lock()
        .unwrap()
        .as_mut()
        .filter(|window| window.hwnd == hWnd)
    {
        window.focused = false;
    }
    stub!(true)
}

#[win32_derive::dllexport]
pub fn ShowWindow(
    _ctx: &mut Context,
    hWnd: HWND,
    nCmdShow: u32, /* SHOW_WINDOW_CMD */
) -> bool {
    // The guest has one top-level window and one input queue.
    let mut geometry = WINDOW_GEOMETRY.lock().unwrap();
    let Some(window) = geometry.as_mut().filter(|window| window.hwnd == hWnd) else {
        return false;
    };
    let shown = nCmdShow != 0;
    let activate = shown && !matches!(nCmdShow, 4 | 7 | 8);
    let was_focused = window.focused;
    if activate || !shown {
        window.focused = shown;
    }
    drop(geometry);
    use super::message::{WM, post_message};
    post_message(hWnd, WM::SHOWWINDOW as u32, shown as u32, 0);
    if !activate {
        if !shown && was_focused {
            post_message(hWnd, WM::KILLFOCUS as u32, 0, 0);
        }
        return true;
    }
    post_message(hWnd, WM::ACTIVATEAPP as u32, 1, 0);
    post_message(hWnd, WM::ACTIVATE as u32, 1, 0); // WA_ACTIVE
    post_message(hWnd, WM::SETFOCUS as u32, 0, 0);
    true
}

#[win32_derive::dllexport]
pub fn MoveWindow(
    ctx: &mut Context,
    _hWnd: HWND,
    X: i32,
    Y: i32,
    nWidth: i32,
    nHeight: i32,
    bRepaint: bool,
) -> bool {
    let state = state();
    let window = state.window.borrow();
    let mut window = window.as_ref().unwrap().borrow_mut();
    if let Some(geometry) = WINDOW_GEOMETRY
        .lock()
        .unwrap()
        .as_mut()
        .filter(|geometry| geometry.hwnd == window.hwnd)
    {
        geometry.origin = POINT { x: X, y: Y };
    }
    window.resize(ctx, nWidth as u32, nHeight as u32);
    if bRepaint {
        // ...
    };
    true // sucess
}

#[win32_derive::dllexport]
pub fn UpdateWindow(_ctx: &mut Context, _hWnd: HWND) -> bool {
    stub!(true)
}

#[win32_derive::dllexport]
pub fn DefWindowProcA(
    ctx: &mut Context,
    hWnd: HWND,
    msg: Result<WM, u32>,
    wParam: u32,
    lParam: u32,
) -> u32 {
    DefWindowProcW(ctx, hWnd, msg, wParam, lParam)
}

#[win32_derive::dllexport]
pub fn DefWindowProcW(
    _ctx: &mut Context,
    _hWnd: HWND,
    msg: Result<WM, u32>,
    _wParam: u32,
    _lParam: u32,
) -> u32 {
    let msg = match msg {
        Ok(msg) => msg,
        // Window classes and applications define messages at WM_USER and above.
        Err(0x0400..=0xffff) => return 0,
        Err(n) => {
            log::warn!("DefWindowProc: unhandled message type {:x}", n);
            return 0;
        }
    };

    let window = state().window.borrow();
    let mut window = window.as_ref().unwrap().borrow_mut();

    match msg {
        WM::PAINT => {
            window.dirty = false;
        }
        _ => {}
    }
    0
}

#[win32_derive::dllexport]
pub fn SetFocus(ctx: &mut Context, hWnd: HWND) -> HWND {
    let mut geometry = WINDOW_GEOMETRY.lock().unwrap();
    let Some(window) = geometry
        .as_mut()
        .filter(|window| window.thread_id == ctx.thread_id)
    else {
        return HWND::null();
    };
    let focused = hWnd == window.hwnd;
    if !focused && !hWnd.is_null() {
        kernel32::SetLastError(ctx, 1400); // ERROR_INVALID_WINDOW_HANDLE
        return HWND::null();
    }
    let previous = if window.focused {
        window.hwnd
    } else {
        HWND::null()
    };
    let hwnd = window.hwnd;
    window.focused = focused;
    drop(geometry);
    if previous != hWnd {
        let message = if focused { WM::SETFOCUS } else { WM::KILLFOCUS };
        super::SendMessageA(ctx, hwnd, message as u32, 0, 0);
    }
    previous
}

#[win32_derive::dllexport]
pub fn GetFocus(ctx: &mut Context) -> HWND {
    WINDOW_GEOMETRY
        .lock()
        .unwrap()
        .filter(|window| window.focused && window.thread_id == ctx.thread_id)
        .map_or_else(HWND::null, |window| window.hwnd)
}

#[repr(C)]
#[derive(Debug, zerocopy::FromBytes)]
pub struct WNDCLASS {
    style: u32,       /* WNDCLASS_STYLES */
    lpfnWndProc: u32, /* WNDPROC */
    cbClsExtra: i32,
    cbWndExtra: i32,
    hInstance: HINSTANCE,
    hIcon: HICON,
    hCursor: HCURSOR,
    hbrBackground: HBRUSH,
    lpszMenuName: u32,
    lpszClassName: u32,
}

pub struct WndClass {
    pub wndproc: runtime::Cont,
    pub background: Option<gdi32::Brush>,
}

impl State {
    pub fn register_class(&self, wnd_class: WndClass) -> u16 {
        *self.wndclass.borrow_mut() = Some(wnd_class);
        0
    }
}

/// COLOR_xxx for GetSysColor etc.
#[derive(Debug, Eq, PartialEq, win32_derive::ABIEnum)]
pub enum COLOR {
    SCROLLBAR = 0,
    BACKGROUND = 1,
    ACTIVECAPTION = 2,
    INACTIVECAPTION = 3,
    MENU = 4,
    WINDOW = 5,
    WINDOWFRAME = 6,
    MENUTEXT = 7,
    WINDOWTEXT = 8,
    CAPTIONTEXT = 9,
    ACTIVEBORDER = 10,
    INACTIVEBORDER = 11,
    APPWORKSPACE = 12,
    HIGHLIGHT = 13,
    HIGHLIGHTTEXT = 14,
    BTNFACE = 15,
    BTNSHADOW = 16,
    GRAYTEXT = 17,
    BTNTEXT = 18,
    INACTIVECAPTIONTEXT = 19,
    BTNHIGHLIGHT = 20,
    DARKSHADOW3D = 21,
    LIGHT3D = 22,
    INFOTEXT = 23,
    INFOBK = 24,
    HOTLIGHT = 26,
    GRADIENTACTIVECAPTION = 27,
    GRADIENTINACTIVECAPTION = 28,
    MENUHILIGHT = 29,
    MENUBAR = 30,
}

impl COLOR {
    fn to_colorref(&self) -> COLORREF {
        use COLOR::*;
        match self {
            SCROLLBAR | MENU | BTNFACE | ACTIVEBORDER | INACTIVEBORDER | INACTIVECAPTIONTEXT
            | MENUBAR => COLORREF::from_rgb(0xc0, 0xc0, 0xc0),
            BACKGROUND => COLORREF::from_rgb(0x00, 0x80, 0x80),
            ACTIVECAPTION | HIGHLIGHT | GRADIENTACTIVECAPTION | MENUHILIGHT => {
                COLORREF::from_rgb(0x00, 0x00, 0x80)
            }
            INACTIVECAPTION | APPWORKSPACE | BTNSHADOW | GRAYTEXT | GRADIENTINACTIVECAPTION => {
                COLORREF::from_rgb(0x80, 0x80, 0x80)
            }
            WINDOW | CAPTIONTEXT | HIGHLIGHTTEXT | BTNHIGHLIGHT => {
                COLORREF::from_rgb(0xff, 0xff, 0xff)
            }
            WINDOWFRAME | MENUTEXT | WINDOWTEXT | BTNTEXT | INFOTEXT => COLORREF::default(),
            DARKSHADOW3D => COLORREF::from_rgb(0x40, 0x40, 0x40),
            LIGHT3D => COLORREF::from_rgb(0xdf, 0xdf, 0xdf),
            INFOBK => COLORREF::from_rgb(0xff, 0xff, 0xe1),
            HOTLIGHT => COLORREF::from_rgb(0x00, 0x00, 0xff),
        }
    }
}

#[win32_derive::dllexport]
pub fn GetSysColor(_ctx: &mut Context, index: u32) -> u32 {
    COLOR::try_from(index).map_or(0, |color| color.to_colorref().as_win32())
}

#[win32_derive::dllexport]
pub fn GetSysColorBrush(_ctx: &mut Context, index: u32) -> HBRUSH {
    let Ok(color) = COLOR::try_from(index) else {
        return HBRUSH::null();
    };
    let mut gdi = gdi32::lock();
    if let Some(brush) = gdi.system_color_brushes[index as usize] {
        return brush;
    }
    let brush = gdi
        .objects
        .add(gdi32::Object::Brush(Brush(color.to_colorref())));
    gdi.system_color_brushes[index as usize] = Some(brush);
    brush
}

#[win32_derive::dllexport]
pub fn RegisterClassA(ctx: &mut Context, lpWndClass: Ptr<WNDCLASS>) -> u16 {
    RegisterClassW(ctx, lpWndClass)
}

#[win32_derive::dllexport]
pub fn RegisterClassW(ctx: &mut Context, lpWndClass: Ptr<WNDCLASS>) -> u16 {
    let wndclass = lpWndClass.read(&ctx.memory).unwrap();
    let background = if wndclass.hbrBackground.is_null() {
        None
    } else if wndclass.hbrBackground.to_raw() < 32 {
        let color = COLOR::from_abi(wndclass.hbrBackground.to_raw());
        Some(Brush(color.to_colorref()))
    } else {
        Some(
            gdi32::lock()
                .objects
                .get(wndclass.hbrBackground)
                .unwrap()
                .unwrap_brush(),
        )
    };
    state().register_class(WndClass {
        wndproc: ctx.indirect32(wndclass.lpfnWndProc),
        background,
    });
    stub!(1)
}

#[repr(C)]
#[derive(Debug, zerocopy::IntoBytes, zerocopy::Immutable, zerocopy::FromBytes)]
pub struct PAINTSTRUCT {
    hdc: HDC,
    fErase: u32,
    rcPaint: RECT,
    reserved: [u32; 10],
}

#[win32_derive::dllexport]
pub fn BeginPaint(ctx: &mut Context, hWnd: HWND, lpPaint: Ptr<PAINTSTRUCT>) -> HDC {
    let window = state().window.borrow();
    let mut window = window.as_ref().unwrap().borrow_mut();

    let wndclass = state().wndclass.borrow();
    let wndclass = wndclass.as_ref().unwrap();
    if let Some(background) = &wndclass.background {
        // TODO: send WM_ERASEBKGND, let DefWindowProc handle it
        let pixels = window.ensure_pixels(ctx);
        let pixel_count = (window.width * (window.height)) as usize;
        use zerocopy::FromBytes;
        let pixels = <[[u8; 4]]>::mut_from_bytes_with_elems(
            &mut ctx.memory[pixels..][..pixel_count * 4],
            pixel_count,
        )
        .unwrap();
        pixels.fill(background.0.to_pixel());
    };
    let rcPaint = window.rect();
    drop(window);

    let hdc = GetDC(ctx, hWnd);
    lpPaint
        .write(
            &mut ctx.memory,
            PAINTSTRUCT {
                hdc,
                fErase: wndclass.background.is_none() as u32,
                rcPaint,
                reserved: [0; 10],
            },
        )
        .unwrap();
    hdc
}

#[win32_derive::dllexport]
pub fn EndPaint(ctx: &mut Context, _hWnd: HWND, lpPaint: Ptr<PAINTSTRUCT>) -> bool {
    let window = state().window.borrow();
    let mut window = window.as_ref().unwrap().borrow_mut();
    let paint = lpPaint.read(&ctx.memory).unwrap();
    gdi32::lock().release_dc(paint.hdc);
    window.dirty = false;
    window.flush(ctx);
    true
}

#[win32_derive::dllexport]
pub fn GetDC(ctx: &mut Context, hWnd: HWND) -> HDC {
    if hWnd.is_null() {
        let mut gdi = gdi32::lock();
        if let Some(dc) = gdi.desktop_dc {
            return dc;
        }
        let width = user32::GetSystemMetrics(ctx, 0) as u32;
        let height = user32::GetSystemMetrics(ctx, 1) as u32;
        let pixels = kernel32::lock()
            .process_heap
            .alloc(&mut ctx.memory, width * height * 4);
        let dc = gdi.new_memory_dc(gdi32::Bitmap::new_simple(width, height, pixels));
        gdi.desktop_dc = Some(dc);
        return dc;
    }

    let state = state();
    let window = state.window.borrow();
    let mut window = window.as_ref().unwrap().borrow_mut();

    let pixels = window.ensure_pixels(ctx);
    let bitmap = gdi32::Bitmap::new_simple(window.width, window.height, pixels);

    let mut lock = gdi32::lock();
    let (hbitmap, bitmap) = lock.new_bitmap_handle(bitmap);
    let dc = DC::new(hbitmap, bitmap);
    // dc.hwnd = Some(hWnd);
    lock.dcs.add(dc)
}

// Theseus windows have no guest-managed non-client bitmap.
#[win32_derive::dllexport]
pub fn GetWindowDC(ctx: &mut Context, hwnd: HWND) -> HDC {
    GetDC(ctx, hwnd)
}

#[win32_derive::dllexport]
pub fn ReleaseDC(ctx: &mut Context, hWnd: HWND, hDC: HDC) -> i32 {
    if hWnd.is_null() {
        return i32::from(gdi32::lock().desktop_dc == Some(hDC));
    }
    {
        let window = user32::state().window.borrow();
        let mut window = window.as_ref().unwrap().borrow_mut();
        window.flush(ctx);
    }
    gdi32::lock().release_dc(hDC);
    1 // success
}

#[win32_derive::dllexport]
pub fn InvalidateRect(_ctx: &mut Context, hWnd: HWND, _lpRect: Ptr<RECT>, _bErase: bool) -> bool {
    assert!(!hWnd.is_null()); // todo
    let window = user32::state().window.borrow();
    let mut window = window.as_ref().unwrap().borrow_mut();
    window.dirty = true;
    true
}

#[win32_derive::dllexport]
pub fn GetDesktopWindow(_ctx: &mut Context) -> HWND {
    stub!(HWND::null())
}

#[win32_derive::dllexport]
pub fn IsWindow(_ctx: &mut Context, hwnd: HWND) -> bool {
    window_geometry(hwnd).is_some()
}

#[win32_derive::dllexport]
pub fn GetMenu(_ctx: &mut Context, hwnd: HWND) -> HMENU {
    state().window.borrow().as_ref().map_or(0, |window| {
        let window = window.borrow();
        if window.hwnd == hwnd { window.menu } else { 0 }
    })
}

#[win32_derive::dllexport]
pub fn GetWindowRect(ctx: &mut Context, hwnd: HWND, out: Ptr<RECT>) -> bool {
    let Some(geometry) = window_geometry(hwnd) else {
        kernel32::SetLastError(ctx, 1400); // ERROR_INVALID_WINDOW_HANDLE
        return false;
    };
    let rect = RECT::from_size(geometry.width, geometry.height).add(geometry.origin);
    out.write(&mut ctx.memory, rect).is_some()
}

#[win32_derive::dllexport]
pub fn GetClientRect(ctx: &mut Context, hwnd: HWND, out: Ptr<RECT>) -> bool {
    let Some(geometry) = window_geometry(hwnd) else {
        kernel32::SetLastError(ctx, 1400);
        return false;
    };
    out.write(
        &mut ctx.memory,
        RECT::from_size(geometry.width, geometry.height),
    )
    .is_some()
}

const GWL_STYLE: i32 = -16;
const GWL_EXSTYLE: i32 = -20;

fn window_style(ctx: &mut Context, hwnd: HWND, index: i32, new: Option<u32>) -> u32 {
    let window = state().window.borrow();
    let Some(window) = window.as_ref() else {
        kernel32::SetLastError(ctx, 1400); // ERROR_INVALID_WINDOW_HANDLE
        return 0;
    };
    let mut window = window.borrow_mut();
    if window.hwnd != hwnd {
        kernel32::SetLastError(ctx, 1400);
        return 0;
    }
    let field = match index {
        GWL_STYLE => &mut window.style,
        GWL_EXSTYLE => &mut window.ex_style,
        _ => {
            kernel32::SetLastError(ctx, 1413); // ERROR_INVALID_INDEX
            return 0;
        }
    };
    match new {
        Some(value) => std::mem::replace(field, value),
        None => *field,
    }
}

#[win32_derive::dllexport]
pub fn GetWindowLongA(ctx: &mut Context, hwnd: HWND, index: i32) -> u32 {
    GetWindowLongW(ctx, hwnd, index)
}

#[win32_derive::dllexport]
pub fn GetWindowLongW(ctx: &mut Context, hwnd: HWND, index: i32) -> u32 {
    window_style(ctx, hwnd, index, None)
}

#[win32_derive::dllexport]
pub fn SetWindowLongA(ctx: &mut Context, hwnd: HWND, index: i32, value: u32) -> u32 {
    SetWindowLongW(ctx, hwnd, index, value)
}

#[win32_derive::dllexport]
pub fn SetWindowLongW(ctx: &mut Context, hwnd: HWND, index: i32, value: u32) -> u32 {
    window_style(ctx, hwnd, index, Some(value))
}

#[win32_derive::dllexport]
pub fn SetWindowPos(
    ctx: &mut Context,
    hWnd: HWND,
    _hWndInsertAfter: u32,
    X: i32,
    Y: i32,
    cx: i32,
    cy: i32,
    uFlags: u32,
) -> bool {
    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOMOVE: u32 = 0x0002;
    let resized;
    let moved;
    let (width, height) = (cx.max(0) as u32, cy.max(0) as u32);
    {
        let windows = state().window.borrow();
        let Some(window) = windows
            .as_ref()
            .filter(|window| window.borrow().hwnd == hWnd)
        else {
            kernel32::SetLastError(ctx, 1400); // ERROR_INVALID_WINDOW_HANDLE
            return false;
        };
        let mut window = window.borrow_mut();
        let origin = POINT { x: X, y: Y };
        moved = {
            let mut geometry = WINDOW_GEOMETRY.lock().unwrap();
            let geometry = geometry.as_mut().unwrap();
            let moved =
                uFlags & SWP_NOMOVE == 0 && (geometry.origin.x != X || geometry.origin.y != Y);
            if moved {
                geometry.origin = origin;
            }
            moved
        };
        resized = uFlags & SWP_NOSIZE == 0 && (window.width != width || window.height != height);
        if resized {
            window.resize(ctx, width, height);
            window.dirty = true;
        }
    }
    use super::post_message;
    if moved {
        post_message(
            hWnd,
            WM::MOVE as u32,
            0,
            (Y as u32 & 0xffff) << 16 | X as u32 & 0xffff,
        );
    }
    if resized {
        post_message(
            hWnd,
            WM::SIZE as u32,
            0,
            (height & 0xffff) << 16 | width & 0xffff,
        );
    }
    true
}

#[win32_derive::dllexport]
pub fn SetWindowTextA(_ctx: &mut Context, _hWnd: HWND, _lpString: Ptr<u8>) -> bool {
    stub!(true)
}

#[win32_derive::dllexport]
pub fn EnableWindow(_ctx: &mut Context, _hWnd: HWND, _bEnable: bool) -> bool {
    stub!(false)
}

#[win32_derive::dllexport]
pub fn SetCursorPos(_ctx: &mut Context, X: i32, Y: i32) -> bool {
    // We can't warp the host's cursor, but tracking where the app put it keeps
    // GetCursorPos and DirectInput's relative motion consistent with each other.
    let point = POINT { x: X, y: Y }.sub(screen_origin());
    user32::lock_input().mouse.warp(point.x, point.y);
    CURSOR_SETS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    true
}

/// How many times the guest has put the cursor somewhere with `SetCursorPos`.
static CURSOR_SETS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Where the cursor is on the screen, and how many times the guest has put it
/// somewhere itself.
pub(crate) fn cursor() -> (i32, i32, u64) {
    let origin = screen_origin();
    let input = user32::lock_input();
    (
        input.mouse.x + origin.x,
        input.mouse.y + origin.y,
        CURSOR_SETS.load(std::sync::atomic::Ordering::Relaxed),
    )
}

#[win32_derive::dllexport]
pub fn GetCursorPos(ctx: &mut Context, lpPoint: Ptr<POINT>) -> bool {
    crate::user32::pump_host_input(ctx);
    let point = {
        let input = user32::lock_input();
        POINT {
            x: input.mouse.x,
            y: input.mouse.y,
        }
    };
    lpPoint
        .write(&mut ctx.memory, point.add(screen_origin()))
        .is_some()
}

#[win32_derive::dllexport]
pub fn MapWindowPoints(
    ctx: &mut Context,
    hWndFrom: HWND,
    hWndTo: HWND,
    lpPoints: Ptr<POINT>,
    cPoints: u32,
) -> i32 {
    let origin = |hwnd: HWND| -> Option<POINT> {
        if hwnd.is_null() {
            return Some(POINT::default());
        }
        window_origin(hwnd)
    };

    let (Some(from), Some(to)) = (origin(hWndFrom), origin(hWndTo)) else {
        kernel32::SetLastError(ctx, 1400);
        return 0;
    };
    let delta = from.sub(to);

    let mut points = lpPoints;
    for _ in 0..cPoints {
        let point = points.read(&ctx.memory).unwrap();
        points.write(&mut ctx.memory, point.add(delta)).unwrap();
        points.advance();
    }

    ((delta.y as u16 as u32) << 16 | delta.x as u16 as u32) as i32
}

#[win32_derive::dllexport]
pub fn ValidateRect(_ctx: &mut Context, _hWnd: HWND, _lpRect: Ptr<RECT>) -> bool {
    stub!(true)
}
