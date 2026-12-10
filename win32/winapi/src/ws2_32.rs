//! Winsock 2 startup and queries for a guest without a network adapter.
use std::net::Ipv4Addr;

use runtime::Context;

use crate::{Ptr, kernel32};

const WSANOTINITIALISED: u32 = 10093;
const WSAEFAULT: u32 = 10014;
const WSAENETDOWN: u32 = 10050;
const WSAENOTSOCK: u32 = 10038;
const WSAHOST_NOT_FOUND: u32 = 11001;
const SOCKET_ERROR: u32 = u32::MAX;

pub(crate) const DYNAMIC_EXPORTS: &[&str] = &[
    "accept",
    "bind",
    "closesocket",
    "connect",
    "getpeername",
    "getsockname",
    "getsockopt",
    "htonl",
    "htons",
    "ioctlsocket",
    "inet_addr",
    "inet_ntoa",
    "listen",
    "ntohl",
    "ntohs",
    "recv",
    "recvfrom",
    "select",
    "send",
    "sendto",
    "setsockopt",
    "shutdown",
    "socket",
    "gethostbyaddr",
    "gethostbyname",
    "gethostname",
    "WSAGetLastError",
    "WSASetLastError",
    "WSAIsBlocking",
    "WSAStartup",
    "WSACleanup",
    "__WSAFDIsSet",
    "WSAEventSelect",
    "ordinal1",
    "ordinal2",
    "ordinal3",
    "ordinal4",
    "ordinal5",
    "ordinal6",
    "ordinal7",
    "ordinal8",
    "ordinal9",
    "ordinal10",
    "ordinal11",
    "ordinal12",
    "ordinal13",
    "ordinal14",
    "ordinal15",
    "ordinal16",
    "ordinal17",
    "ordinal18",
    "ordinal19",
    "ordinal20",
    "ordinal21",
    "ordinal22",
    "ordinal23",
    "ordinal51",
    "ordinal52",
    "ordinal57",
    "ordinal111",
    "ordinal112",
    "ordinal113",
    "ordinal115",
    "ordinal116",
    "ordinal151",
];

fn buffer(ctx: &mut Context, address: u32, length: usize) -> Option<&mut [u8]> {
    if address < 0x1000 {
        return None;
    }
    let address = address as usize;
    ctx.memory
        .bytes
        .get_mut(address..address.checked_add(length)?)
}

fn require_startup() -> bool {
    kernel32::lock().winsock_startups > 0
}

fn fail(ctx: &mut Context, error: u32, result: u32) -> u32 {
    kernel32::SetLastError(
        ctx,
        if require_startup() {
            error
        } else {
            WSANOTINITIALISED
        },
    );
    result
}

#[win32_derive::dllexport]
pub fn WSAStartup(ctx: &mut Context, version: u16, data: u32) -> u32 {
    let [major, minor] = version.to_le_bytes();
    if major == 0 {
        return 10092;
    } // WSAVERNOTSUPPORTED
    let Some(data) = buffer(ctx, data, 400) else {
        return WSAEFAULT;
    };
    let negotiated = if (major, minor) <= (2, 2) {
        version
    } else {
        0x0202
    };
    data.fill(0);
    data[..2].copy_from_slice(&negotiated.to_le_bytes());
    data[2..4].copy_from_slice(&0x0202u16.to_le_bytes());
    let description = b"Theseus Winsock 2.2";
    let status = b"Running without a network adapter";
    data[4..4 + description.len()].copy_from_slice(description);
    data[261..261 + status.len()].copy_from_slice(status);
    let mut state = kernel32::lock();
    state.winsock_startups = state.winsock_startups.saturating_add(1);
    0
}

#[win32_derive::dllexport]
pub fn WSACleanup(ctx: &mut Context) -> u32 {
    let mut state = kernel32::lock();
    if state.winsock_startups == 0 {
        kernel32::SetLastError(ctx, WSANOTINITIALISED);
        return SOCKET_ERROR;
    }
    state.winsock_startups -= 1;
    0
}

#[win32_derive::dllexport]
pub fn WSAGetLastError(ctx: &mut Context) -> u32 {
    kernel32::GetLastError(ctx)
}

#[win32_derive::dllexport]
pub fn WSASetLastError(ctx: &mut Context, error: u32) {
    kernel32::SetLastError(ctx, error);
}

#[win32_derive::dllexport]
pub fn WSAIsBlocking(_ctx: &mut Context) -> bool {
    false
}

#[win32_derive::dllexport]
pub fn htons(_ctx: &mut Context, value: u16) -> u16 {
    value.swap_bytes()
}

#[win32_derive::dllexport]
pub fn htonl(_ctx: &mut Context, value: u32) -> u32 {
    value.swap_bytes()
}

#[win32_derive::dllexport]
pub fn inet_addr(ctx: &mut Context, value: Ptr<u8>) -> u32 {
    if value.addr < 0x1000 || value.addr as usize >= ctx.memory.bytes.len() {
        return u32::MAX;
    }
    ctx.memory
        .read_str(value.addr)
        .parse::<Ipv4Addr>()
        .map_or(u32::MAX, |address| u32::from_le_bytes(address.octets()))
}

#[win32_derive::dllexport]
pub fn inet_ntoa(ctx: &mut Context, address: u32) -> u32 {
    if !require_startup() {
        return fail(ctx, WSANOTINITIALISED, 0);
    }
    let rendered = Ipv4Addr::from(address.to_le_bytes()).to_string();
    let bytes = &mut kernel32::teb_mut(ctx).WinsockAddress;
    bytes.fill(0);
    bytes[..rendered.len()].copy_from_slice(rendered.as_bytes());
    ctx.cpu.regs.fs_base + std::mem::offset_of!(kernel32::TEB, WinsockAddress) as u32
}

#[win32_derive::dllexport]
pub fn gethostname(ctx: &mut Context, address: u32, length: i32) -> u32 {
    if !require_startup() {
        return fail(ctx, WSANOTINITIALISED, SOCKET_ERROR);
    }
    let name = b"THESEUS\0";
    if length < name.len() as i32 {
        return fail(ctx, WSAEFAULT, SOCKET_ERROR);
    }
    let Some(out) = buffer(ctx, address, name.len()) else {
        return fail(ctx, WSAEFAULT, SOCKET_ERROR);
    };
    out.copy_from_slice(name);
    0
}

#[win32_derive::dllexport]
pub fn gethostbyname(ctx: &mut Context, _name: u32) -> u32 {
    fail(ctx, WSAHOST_NOT_FOUND, 0)
}

#[win32_derive::dllexport]
pub fn gethostbyaddr(ctx: &mut Context, _address: u32, _length: i32, _family: i32) -> u32 {
    fail(ctx, WSAHOST_NOT_FOUND, 0)
}

#[win32_derive::dllexport]
pub fn WSAEventSelect(ctx: &mut Context, _socket: u32, _event: u32, _events: i32) -> u32 {
    fail(ctx, WSAENOTSOCK, SOCKET_ERROR)
}

#[win32_derive::dllexport]
pub fn socket(ctx: &mut Context, _family: u32, _type: u32, _protocol: u32) -> u32 {
    fail(ctx, WSAENETDOWN, SOCKET_ERROR)
}

#[win32_derive::dllexport]
pub fn __WSAFDIsSet(ctx: &mut Context, socket: u32, fd_set: u32) -> bool {
    let Some(data) = buffer(ctx, fd_set, 4) else {
        return false;
    };
    let count = u32::from_le_bytes(data.try_into().unwrap()).min(64);
    let Some(data) = buffer(ctx, fd_set + 4, count as usize * 4) else {
        return false;
    };
    data.chunks_exact(4)
        .any(|entry| u32::from_le_bytes(entry.try_into().unwrap()) == socket)
}

macro_rules! offline_socket_calls {
    ($($wrapper:ident: $arity:literal),+ $(,)?) => {$ (
        pub fn $wrapper(ctx: &mut Context) -> runtime::Cont {
            let ret = ctx.memory.read::<u32>(ctx.cpu.regs.esp);
            ctx.cpu.regs.eax = fail(ctx, WSAENOTSOCK, SOCKET_ERROR);
            ctx.cpu.regs.esp += ($arity + 1) * 4;
            ctx.indirect32(ret)
        }
    )+};
}

offline_socket_calls!(
    accept_stdcall: 3, bind_stdcall: 3, closesocket_stdcall: 1, connect_stdcall: 3,
    getpeername_stdcall: 3, getsockname_stdcall: 3, getsockopt_stdcall: 5,
    ioctlsocket_stdcall: 3, listen_stdcall: 2, recv_stdcall: 4, recvfrom_stdcall: 6,
    select_stdcall: 5, send_stdcall: 4, sendto_stdcall: 6, setsockopt_stdcall: 5,
    shutdown_stdcall: 2,
);

pub use __WSAFDIsSet_stdcall as ordinal151_stdcall;
pub use WSACleanup_stdcall as ordinal116_stdcall;
pub use WSAGetLastError_stdcall as ordinal111_stdcall;
pub use WSAIsBlocking_stdcall as ordinal113_stdcall;
pub use WSASetLastError_stdcall as ordinal112_stdcall;
pub use WSAStartup_stdcall as ordinal115_stdcall;
pub use accept_stdcall as ordinal1_stdcall;
pub use bind_stdcall as ordinal2_stdcall;
pub use closesocket_stdcall as ordinal3_stdcall;
pub use connect_stdcall as ordinal4_stdcall;
pub use gethostbyaddr_stdcall as ordinal51_stdcall;
pub use gethostbyname_stdcall as ordinal52_stdcall;
pub use gethostname_stdcall as ordinal57_stdcall;
pub use getpeername_stdcall as ordinal5_stdcall;
pub use getsockname_stdcall as ordinal6_stdcall;
pub use getsockopt_stdcall as ordinal7_stdcall;
pub use htonl_stdcall as ordinal8_stdcall;
pub use htonl_stdcall as ordinal14_stdcall;
pub use htonl_stdcall as ntohl_stdcall;
pub use htons_stdcall as ordinal9_stdcall;
pub use htons_stdcall as ordinal15_stdcall;
pub use htons_stdcall as ntohs_stdcall;
pub use inet_addr_stdcall as ordinal11_stdcall;
pub use inet_ntoa_stdcall as ordinal12_stdcall;
pub use ioctlsocket_stdcall as ordinal10_stdcall;
pub use listen_stdcall as ordinal13_stdcall;
pub use recv_stdcall as ordinal16_stdcall;
pub use recvfrom_stdcall as ordinal17_stdcall;
pub use select_stdcall as ordinal18_stdcall;
pub use send_stdcall as ordinal19_stdcall;
pub use sendto_stdcall as ordinal20_stdcall;
pub use setsockopt_stdcall as ordinal21_stdcall;
pub use shutdown_stdcall as ordinal22_stdcall;
pub use socket_stdcall as ordinal23_stdcall;
