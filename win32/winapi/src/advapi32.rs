//! advapi32: the registry, plus GetUserName.
//!
//! The registry is an in-memory tree. It starts out empty unless
//! THESEUS_REGISTRY names a file in Windows `.reg` syntax (see [`Registry::load`]),
//! which is how a program's installer-written settings are supplied. On native
//! hosts THESEUS_REGISTRY_STATE can name a separate writable file for guest
//! registry changes. Once created, it takes precedence over the seed file.

#[cfg(not(target_family = "wasm"))]
mod state_file;

use std::{
    collections::{BTreeMap, HashMap, btree_map::Entry},
    sync::{Mutex, MutexGuard},
};

use runtime::Context;

use crate::Ptr;

pub type HKEY = u32;

const ERROR_SUCCESS: u32 = 0;
const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_MORE_DATA: u32 = 234;
const ERROR_NO_MORE_ITEMS: u32 = 259;

const HKEY_CLASSES_ROOT: HKEY = 0x8000_0000;
const HKEY_CURRENT_USER: HKEY = 0x8000_0001;
const HKEY_LOCAL_MACHINE: HKEY = 0x8000_0002;
const HKEY_USERS: HKEY = 0x8000_0003;

const REG_SZ: u32 = 1;
const REG_BINARY: u32 = 3;
const REG_DWORD: u32 = 4;

#[derive(Debug, Clone)]
#[cfg_attr(not(target_family = "wasm"), derive(serde::Serialize, serde::Deserialize))]
pub enum Value {
    Sz(String),
    Dword(u32),
    Binary(Vec<u8>),
}

impl Value {
    fn reg_type(&self) -> u32 {
        match self {
            Value::Sz(_) => REG_SZ,
            Value::Dword(_) => REG_DWORD,
            Value::Binary(_) => REG_BINARY,
        }
    }

    fn to_bytes(&self, wide: bool) -> Vec<u8> {
        match self {
            Value::Sz(s) if wide => s
                .encode_utf16()
                .chain([0])
                .flat_map(u16::to_le_bytes)
                .collect(),
            Value::Sz(s) => {
                let mut bytes = s.as_bytes().to_vec();
                bytes.push(0);
                bytes
            }
            Value::Dword(d) => d.to_le_bytes().to_vec(),
            Value::Binary(b) => b.clone(),
        }
    }
}

#[derive(Default)]
pub struct Registry {
    /// Full key path (root name plus subkeys, case-insensitive) => values by
    /// name (case-insensitive; the default value is the empty name).
    keys: HashMap<String, RegistryKey>,
    /// Open key handles => key path.
    handles: HashMap<HKEY, String>,
    next_handle: HKEY,
    #[cfg(not(target_family = "wasm"))]
    state_path: Option<std::path::PathBuf>,
}

#[cfg_attr(not(target_family = "wasm"), derive(serde::Serialize, serde::Deserialize))]
struct RegistryKey {
    path: String,
    values: BTreeMap<String, NamedValue>,
}

#[cfg_attr(not(target_family = "wasm"), derive(serde::Serialize, serde::Deserialize))]
struct NamedValue {
    name: String,
    value: Value,
}

fn root_name(hkey: HKEY) -> Option<&'static str> {
    Some(match hkey {
        HKEY_CLASSES_ROOT => "HKEY_CLASSES_ROOT",
        HKEY_CURRENT_USER => "HKEY_CURRENT_USER",
        HKEY_LOCAL_MACHINE => "HKEY_LOCAL_MACHINE",
        HKEY_USERS => "HKEY_USERS",
        _ => return None,
    })
}

fn normalize(path: &str) -> String {
    path.trim_matches('\\').to_ascii_lowercase()
}

impl Registry {
    /// The full path for a subkey relative to an open key or root handle.
    fn resolve(&self, hkey: HKEY, sub_key: &str) -> Option<String> {
        let base = match root_name(hkey) {
            Some(root) => root.to_string(),
            None => self.handles.get(&hkey)?.clone(),
        };
        Some(if sub_key.is_empty() {
            base
        } else {
            format!("{base}\\{}", sub_key.trim_matches('\\'))
        })
    }

    fn open(&mut self, path: String) -> HKEY {
        let handle = self.next_handle.max(0x100);
        self.next_handle = handle + 1;
        self.handles.insert(handle, path);
        handle
    }

    pub fn key_exists(&self, path: &str) -> bool {
        let path = normalize(path);
        // A key also exists if it has subkeys.
        self.keys
            .keys()
            .any(|k| *k == path || k.starts_with(&format!("{path}\\")))
    }

    fn ensure_key(&mut self, path: &str) -> &mut RegistryKey {
        self.keys
            .entry(normalize(path))
            .or_insert_with(|| RegistryKey {
                path: path.trim_matches('\\').to_owned(),
                values: BTreeMap::new(),
            })
    }

    fn direct_subkeys(&self, parent: &str) -> BTreeMap<&str, &str> {
        let prefix = format!("{}\\", normalize(parent));
        let mut children = BTreeMap::new();
        for (path, key) in &self.keys {
            let Some(remainder) = path.strip_prefix(&prefix) else {
                continue;
            };
            let name = remainder.split('\\').next().unwrap();
            let end = prefix.len() + name.len();
            let spelling = self
                .keys
                .get(&path[..end])
                .map_or(&key.path[prefix.len()..end], |key| {
                    &key.path[prefix.len()..end]
                });
            children
                .entry(name)
                .and_modify(|previous| *previous = std::cmp::min(*previous, spelling))
                .or_insert(spelling);
        }
        children
    }

    pub fn set(&mut self, path: &str, name: &str, value: Value) {
        let values = &mut self.ensure_key(path).values;
        match values.entry(name.to_ascii_lowercase()) {
            Entry::Occupied(mut entry) => {
                entry.get_mut().value = value;
            }
            Entry::Vacant(entry) => {
                entry.insert(NamedValue {
                    name: name.to_owned(),
                    value,
                });
            }
        }
    }

    pub fn get(&self, path: &str, name: &str) -> Option<&Value> {
        let entry = self
            .keys
            .get(&normalize(path))?
            .values
            .get(&name.to_ascii_lowercase())?;
        Some(&entry.value)
    }

    /// Load a file in regedit's `.reg` export syntax:
    ///
    /// ```text
    /// [HKEY_LOCAL_MACHINE\SOFTWARE\Vendor\Game]
    /// "Name"="string value"
    /// "Flag"=dword:00000001
    /// @="default value"
    /// ```
    pub fn load(&mut self, text: &str) {
        let mut key: Option<String> = None;
        for line in text.lines() {
            let line = line.trim();
            // Either header: regedit's own, or the older REGEDIT4.
            if line.is_empty()
                || line.starts_with(';')
                || line.starts_with("Windows Registry")
                || line == "REGEDIT4"
            {
                continue;
            }
            if let Some(k) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                self.ensure_key(k);
                key = Some(k.to_string());
                continue;
            }
            let Some(key) = &key else {
                log::warn!("registry: value outside a key: {line:?}");
                continue;
            };
            let Some((name, value)) = line.split_once('=') else {
                log::warn!("registry: bad line {line:?}");
                continue;
            };
            let name = if name == "@" {
                ""
            } else {
                name.trim_matches('"')
            };
            let value = if let Some(hex) = value.strip_prefix("dword:") {
                Value::Dword(u32::from_str_radix(hex, 16).unwrap_or(0))
            } else if let Some(hex) = value.strip_prefix("hex:") {
                Value::Binary(
                    hex.split(',')
                        .filter_map(|b| u8::from_str_radix(b.trim(), 16).ok())
                        .collect(),
                )
            } else {
                let s = value
                    .trim_matches('"')
                    .replace("\\\\", "\\")
                    .replace("\\\"", "\"");
                Value::Sz(s)
            };
            self.set(key, name, value);
        }
    }
}

static REGISTRY: Mutex<Option<Registry>> = Mutex::new(None);

pub fn registry() -> MutexGuard<'static, Option<Registry>> {
    let mut lock = REGISTRY.lock().unwrap();
    if lock.is_none() {
        let mut registry = Registry::default();
        registry.set(
            "HKEY_LOCAL_MACHINE\\Software\\Microsoft\\DirectX",
            "Version",
            Value::Sz("4.07.00.0700".into()),
        );
        #[cfg(not(target_family = "wasm"))]
        if let Ok(path) = std::env::var("THESEUS_REGISTRY") {
            match std::fs::read_to_string(&path) {
                Ok(text) => registry.load(&text),
                Err(err) => log::error!("THESEUS_REGISTRY={path}: {err}"),
            }
        }
        #[cfg(not(target_family = "wasm"))]
        if let Some(path) = std::env::var_os("THESEUS_REGISTRY_STATE") {
            registry.load_state(path.into());
        }
        *lock = Some(registry);
    }
    lock
}

pub(crate) fn save_state() {
    #[cfg(not(target_family = "wasm"))]
    if let Some(registry) = REGISTRY.lock().unwrap().as_ref() {
        registry.save_state();
    }
}

fn read_opt_str(ctx: &Context, ptr: Ptr<u8>) -> String {
    if ptr.addr == 0 {
        String::new()
    } else {
        ctx.memory.read_str(ptr.addr).to_string()
    }
}

#[win32_derive::dllexport]
pub fn RegCloseKey(_ctx: &mut Context, hKey: HKEY) -> u32 /* WIN32_ERROR */ {
    if let Some(registry) = registry().as_mut() {
        registry.handles.remove(&hKey);
    }
    ERROR_SUCCESS
}

#[win32_derive::dllexport]
pub fn GetUserNameA(
    ctx: &mut Context,
    lpBuffer: crate::Ptr<u8>,
    pcbBuffer: crate::Ptr<u32>,
) -> bool {
    let name = b"user";
    let size = pcbBuffer.read(&ctx.memory).unwrap_or(0);
    if (size as usize) < name.len() + 1 {
        return false;
    }
    ctx.memory[lpBuffer.addr..][..name.len()].copy_from_slice(name);
    ctx.memory.write::<u8>(lpBuffer.addr + name.len() as u32, 0);
    pcbBuffer.write(&mut ctx.memory, name.len() as u32 + 1);
    true
}

fn open_key(
    ctx: &mut Context,
    hkey: HKEY,
    sub_key: &str,
    create: bool,
    phkResult: Ptr<HKEY>,
) -> u32 {
    if phkResult.addr == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    let mut lock = registry();
    let registry = lock.as_mut().unwrap();
    let Some(path) = registry.resolve(hkey, sub_key) else {
        log::warn!("registry: bad key handle {hkey:#x}");
        return ERROR_FILE_NOT_FOUND;
    };
    if !(sub_key.is_empty() && root_name(hkey).is_some()) && !registry.key_exists(&path) {
        if !create {
            log::warn!("RegOpenKeyEx({path:?}): not found");
            return ERROR_FILE_NOT_FOUND;
        }
        registry.ensure_key(&path);
    }
    let handle = registry.open(path);
    drop(lock);
    phkResult.write(&mut ctx.memory, handle);
    ERROR_SUCCESS
}

#[win32_derive::dllexport]
pub fn RegOpenKeyExA(
    ctx: &mut Context,
    hKey: HKEY,
    lpSubKey: Ptr<u8>,
    _ulOptions: u32,
    _samDesired: u32, /* REG_SAM_FLAGS */
    phkResult: Ptr<HKEY>,
) -> u32 /* WIN32_ERROR */ {
    let sub_key = read_opt_str(ctx, lpSubKey);
    open_key(ctx, hKey, &sub_key, false, phkResult)
}

#[win32_derive::dllexport]
pub fn RegOpenKeyA(ctx: &mut Context, hKey: HKEY, lpSubKey: Ptr<u8>, phkResult: Ptr<HKEY>) -> u32 {
    RegOpenKeyExA(ctx, hKey, lpSubKey, 0, 0, phkResult)
}

#[win32_derive::dllexport]
pub fn RegCreateKeyA(
    ctx: &mut Context,
    hKey: HKEY,
    lpSubKey: Ptr<u8>,
    phkResult: Ptr<HKEY>,
) -> u32 {
    let sub_key = read_opt_str(ctx, lpSubKey);
    open_key(ctx, hKey, &sub_key, true, phkResult)
}

#[win32_derive::dllexport]
pub fn RegCreateKeyExA(
    ctx: &mut Context,
    hKey: HKEY,
    lpSubKey: Ptr<u8>,
    _Reserved: u32,
    _lpClass: u32,
    _dwOptions: u32,
    _samDesired: u32,
    _lpSecurityAttributes: u32,
    phkResult: Ptr<HKEY>,
    lpdwDisposition: Ptr<u32>,
) -> u32 /* WIN32_ERROR */ {
    const REG_CREATED_NEW_KEY: u32 = 1;
    const REG_OPENED_EXISTING_KEY: u32 = 2;
    let sub_key = read_opt_str(ctx, lpSubKey);
    let existed = {
        let lock = registry();
        let registry = lock.as_ref().unwrap();
        registry
            .resolve(hKey, &sub_key)
            .is_some_and(|path| registry.key_exists(&path))
    };
    let ret = open_key(ctx, hKey, &sub_key, true, phkResult);
    if ret == ERROR_SUCCESS && lpdwDisposition.addr != 0 {
        let disposition = if existed {
            REG_OPENED_EXISTING_KEY
        } else {
            REG_CREATED_NEW_KEY
        };
        lpdwDisposition.write(&mut ctx.memory, disposition);
    }
    ret
}

#[win32_derive::dllexport]
pub fn RegCreateKeyExW(
    ctx: &mut Context,
    hKey: HKEY,
    lpSubKey: Ptr<u16>,
    _Reserved: u32,
    _lpClass: u32,
    _dwOptions: u32,
    _samDesired: u32,
    _lpSecurityAttributes: u32,
    phkResult: Ptr<HKEY>,
    _lpdwDisposition: u32,
) -> u32 /* WIN32_ERROR */ {
    let sub_key = if lpSubKey.addr == 0 {
        String::new()
    } else {
        ctx.memory.read_wstr(lpSubKey.addr).to_string_lossy()
    };
    open_key(ctx, hKey, &sub_key, true, phkResult)
}

/// Copy a value out to the caller's buffer, following RegQueryValueEx's
/// protocol for sizes.
fn query_value(
    ctx: &mut Context,
    hkey: HKEY,
    name: &str,
    lpType: Ptr<u32>,
    lpData: u32,
    lpcbData: Ptr<u32>,
    wide: bool,
) -> u32 {
    let value = {
        let lock = registry();
        let registry = lock.as_ref().unwrap();
        let Some(path) = registry.resolve(hkey, "") else {
            log::warn!("RegQueryValueEx: bad key handle {hkey:#x}");
            return ERROR_FILE_NOT_FOUND;
        };
        match registry.get(&path, name) {
            Some(value) => value.clone(),
            None => {
                log::warn!("RegQueryValueEx({path}\\{name}): not found");
                return ERROR_FILE_NOT_FOUND;
            }
        }
    };
    copy_value(ctx, &value, lpType, lpData, lpcbData, wide)
}

fn copy_value(
    ctx: &mut Context,
    value: &Value,
    lpType: Ptr<u32>,
    lpData: u32,
    lpcbData: Ptr<u32>,
    wide: bool,
) -> u32 {
    if lpType.addr != 0 {
        lpType.write(&mut ctx.memory, value.reg_type());
    }
    let bytes = value.to_bytes(wide);
    if lpcbData.addr == 0 {
        return ERROR_SUCCESS;
    }
    let size = lpcbData.read(&ctx.memory).unwrap();
    lpcbData.write(&mut ctx.memory, bytes.len() as u32);
    if lpData == 0 {
        return ERROR_SUCCESS;
    }
    if (size as usize) < bytes.len() {
        return ERROR_MORE_DATA;
    }
    ctx.memory[lpData..][..bytes.len()].copy_from_slice(&bytes);
    ERROR_SUCCESS
}

#[win32_derive::dllexport]
pub fn RegQueryInfoKeyA(
    ctx: &mut Context,
    key: HKEY,
    class: Ptr<u8>,
    class_len: Ptr<u32>,
    reserved: u32,
    subkeys: Ptr<u32>,
    max_subkey: Ptr<u32>,
    max_class: Ptr<u32>,
    values: Ptr<u32>,
    max_value_name: Ptr<u32>,
    max_value_data: Ptr<u32>,
    security: Ptr<u32>,
    last_write: Ptr<u64>,
) -> u32 {
    let fits = |addr: u32, length: usize| {
        addr == 0
            || (addr >= 0x1000 && (addr as usize).saturating_add(length) <= ctx.memory.bytes.len())
    };
    let outputs = [
        subkeys,
        max_subkey,
        max_class,
        values,
        max_value_name,
        max_value_data,
        security,
    ];
    if reserved != 0
        || (class.addr != 0 && class_len.addr == 0)
        || !fits(class.addr, 1)
        || !fits(class_len.addr, 4)
        || !fits(last_write.addr, 8)
        || outputs.iter().any(|out| !fits(out.addr, 4))
    {
        return ERROR_INVALID_PARAMETER;
    }
    let guard = registry();
    let registry = guard.as_ref().unwrap();
    let Some(path) = registry.resolve(key, "") else {
        return ERROR_INVALID_HANDLE;
    };
    let keys = registry.direct_subkeys(&path);
    let list = registry.keys.get(&normalize(&path)).map(|key| &key.values);
    let longest_name = list
        .into_iter()
        .flat_map(|list| list.values().map(|value| value.name.len()))
        .max()
        .unwrap_or(0);
    let longest_data = list
        .into_iter()
        .flat_map(|list| {
            list.values().map(|value| match &value.value {
                Value::Sz(s) => s.len() + 1,
                Value::Dword(_) => 4,
                Value::Binary(data) => data.len(),
            })
        })
        .max()
        .unwrap_or(0);
    let sizes = [
        keys.len(),
        keys.values().map(|name| name.len()).max().unwrap_or(0),
        0,
        list.map_or(0, BTreeMap::len),
        longest_name,
        longest_data,
        0,
    ];
    let class_buffer_full = class.addr != 0 && class_len.read(&ctx.memory) == Some(0);
    if class.addr != 0 && !class_buffer_full {
        class.write(&mut ctx.memory, 0);
    }
    if class_len.addr != 0 {
        class_len.write(&mut ctx.memory, 0);
    }
    if last_write.addr != 0 {
        last_write.write(&mut ctx.memory, 0);
    }
    for (out, size) in outputs.iter().zip(sizes) {
        if out.addr != 0 {
            out.write(&mut ctx.memory, size as u32);
        }
    }
    if class_buffer_full {
        ERROR_MORE_DATA
    } else {
        ERROR_SUCCESS
    }
}

#[win32_derive::dllexport]
pub fn RegEnumKeyA(ctx: &mut Context, key: HKEY, index: u32, name: Ptr<u8>, capacity: u32) -> u32 {
    let lock = registry();
    let registry = lock.as_ref().unwrap();
    let Some(path) = registry.resolve(key, "") else {
        return ERROR_INVALID_HANDLE;
    };
    let children = registry.direct_subkeys(&path);
    let Some(&child) = children.values().nth(index as usize) else {
        return ERROR_NO_MORE_ITEMS;
    };
    if capacity as usize <= child.len() {
        return ERROR_MORE_DATA;
    }
    let addr = name.addr as usize;
    let Some(out) = ctx
        .memory
        .bytes
        .get_mut(addr..addr.saturating_add(child.len() + 1))
    else {
        return ERROR_INVALID_PARAMETER;
    };
    if addr < 0x1000 {
        return ERROR_INVALID_PARAMETER;
    }
    out[..child.len()].copy_from_slice(child.as_bytes());
    out[child.len()] = 0;
    ERROR_SUCCESS
}

#[win32_derive::dllexport]
pub fn RegEnumValueA(
    ctx: &mut Context,
    hKey: HKEY,
    dwIndex: u32,
    lpValueName: Ptr<u8>,
    lpcchValueName: Ptr<u32>,
    lpReserved: u32,
    lpType: Ptr<u32>,
    lpData: u32,
    lpcbData: Ptr<u32>,
) -> u32 {
    if lpValueName.addr == 0
        || lpcchValueName.addr == 0
        || lpReserved != 0
        || (lpData != 0 && lpcbData.addr == 0)
    {
        return ERROR_INVALID_PARAMETER;
    }
    let lock = registry();
    let registry = lock.as_ref().unwrap();
    let Some(path) = registry.resolve(hKey, "") else {
        return ERROR_INVALID_HANDLE;
    };
    let Some(NamedValue { name, value }) = registry
        .keys
        .get(&normalize(&path))
        .and_then(|key| key.values.values().nth(dwIndex as usize))
    else {
        return ERROR_NO_MORE_ITEMS;
    };
    let capacity = lpcchValueName.read(&ctx.memory).unwrap_or(0);
    if capacity as usize <= name.len() {
        return ERROR_MORE_DATA;
    }
    let result = copy_value(ctx, value, lpType, lpData, lpcbData, false);
    if result == ERROR_SUCCESS {
        ctx.memory[lpValueName.addr..][..name.len()].copy_from_slice(name.as_bytes());
        ctx.memory.write(lpValueName.addr + name.len() as u32, 0u8);
        lpcchValueName.write(&mut ctx.memory, name.len() as u32);
    }
    result
}

#[win32_derive::dllexport]
pub fn RegQueryValueExA(
    ctx: &mut Context,
    hKey: HKEY,
    lpValueName: Ptr<u8>,
    _lpReserved: u32,
    lpType: Ptr<u32>,
    lpData: u32,
    lpcbData: Ptr<u32>,
) -> u32 /* WIN32_ERROR */ {
    let name = read_opt_str(ctx, lpValueName);
    query_value(ctx, hKey, &name, lpType, lpData, lpcbData, false)
}

#[win32_derive::dllexport]
pub fn RegQueryValueExW(
    ctx: &mut Context,
    hKey: HKEY,
    lpValueName: Ptr<u16>,
    _lpReserved: u32,
    lpType: Ptr<u32>,
    lpData: u32,
    lpcbData: Ptr<u32>,
) -> u32 /* WIN32_ERROR */ {
    let name = if lpValueName.addr == 0 {
        String::new()
    } else {
        ctx.memory.read_wstr(lpValueName.addr).to_string_lossy()
    };
    query_value(ctx, hKey, &name, lpType, lpData, lpcbData, true)
}

fn set_value(
    ctx: &mut Context,
    hkey: HKEY,
    name: &str,
    reg_type: u32,
    data: u32,
    size: u32,
    wide: bool,
) -> u32 {
    let Some(end) = data.checked_add(size) else {
        return ERROR_INVALID_PARAMETER;
    };
    let Some(bytes) = ctx.memory.bytes.get(data as usize..end as usize) else {
        return ERROR_INVALID_PARAMETER;
    };
    let bytes = bytes.to_vec();
    let value = match reg_type {
        REG_SZ | 2 if wide => {
            let words = bytes.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .take_while(|word| *word != 0).collect::<Vec<_>>();
            Value::Sz(String::from_utf16_lossy(&words))
        }
        REG_SZ | 2 /* REG_EXPAND_SZ */ => {
            let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
            Value::Sz(String::from_utf8_lossy(&bytes[..end]).to_string())
        }
        REG_DWORD if bytes.len() == 4 => Value::Dword(u32::from_le_bytes(bytes.try_into().unwrap())),
        _ => Value::Binary(bytes),
    };
    let mut lock = registry();
    let registry = lock.as_mut().unwrap();
    let Some(path) = registry.resolve(hkey, "") else {
        log::warn!("RegSetValueEx: bad key handle {hkey:#x}");
        return ERROR_FILE_NOT_FOUND;
    };
    log::info!("RegSetValueEx({path}\\{name}) = {value:?}");
    registry.set(&path, name, value);
    ERROR_SUCCESS
}

#[win32_derive::dllexport]
pub fn RegSetValueExA(
    ctx: &mut Context,
    hKey: HKEY,
    lpValueName: Ptr<u8>,
    _Reserved: u32,
    dwType: u32, /* REG_VALUE_TYPE */
    lpData: u32,
    cbData: u32,
) -> u32 /* WIN32_ERROR */ {
    let name = read_opt_str(ctx, lpValueName);
    set_value(ctx, hKey, &name, dwType, lpData, cbData, false)
}

#[win32_derive::dllexport]
pub fn RegSetValueExW(
    ctx: &mut Context,
    hKey: HKEY,
    lpValueName: Ptr<u16>,
    _Reserved: u32,
    dwType: u32, /* REG_VALUE_TYPE */
    lpData: u32,
    cbData: u32,
) -> u32 /* WIN32_ERROR */ {
    let name = if lpValueName.addr == 0 {
        String::new()
    } else {
        ctx.memory.read_wstr(lpValueName.addr).to_string_lossy()
    };
    set_value(ctx, hKey, &name, dwType, lpData, cbData, true)
}

#[win32_derive::dllexport]
pub fn RegDeleteKeyA(ctx: &mut Context, hKey: HKEY, lpSubKey: Ptr<u8>) -> u32 /* WIN32_ERROR */ {
    let sub_key = read_opt_str(ctx, lpSubKey);
    let mut lock = registry();
    let registry = lock.as_mut().unwrap();
    match registry.resolve(hKey, &sub_key) {
        Some(path) => {
            registry.keys.remove(&normalize(&path));
            ERROR_SUCCESS
        }
        None => ERROR_FILE_NOT_FOUND,
    }
}

#[win32_derive::dllexport]
pub fn RegDeleteValueA(ctx: &mut Context, hKey: HKEY, lpValueName: Ptr<u8>) -> u32 /* WIN32_ERROR */
{
    let name = read_opt_str(ctx, lpValueName).to_ascii_lowercase();
    let mut lock = registry();
    let registry = lock.as_mut().unwrap();
    let Some(path) = registry.handles.get(&hKey).cloned() else {
        return ERROR_FILE_NOT_FOUND;
    };
    match registry
        .keys
        .get_mut(&normalize(&path))
        .and_then(|key| key.values.remove(&name))
    {
        Some(_) => ERROR_SUCCESS,
        None => ERROR_FILE_NOT_FOUND,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_reg_file() {
        let mut registry = Registry::default();
        registry.load(
            r#"Windows Registry Editor Version 5.00

[HKEY_LOCAL_MACHINE\SOFTWARE\Vendor\Game]
"Path"="C:\\Games\\"
"Count"=dword:0000000a
@="default"
"#,
        );
        assert!(registry.key_exists("HKEY_LOCAL_MACHINE\\Software\\vendor\\game"));
        assert!(registry.key_exists("HKEY_LOCAL_MACHINE\\SOFTWARE\\Vendor"));
        assert!(!registry.key_exists("HKEY_LOCAL_MACHINE\\SOFTWARE\\Other"));
        match registry.get("HKEY_LOCAL_MACHINE\\SOFTWARE\\Vendor\\Game", "path") {
            Some(Value::Sz(s)) => assert_eq!(s, "C:\\Games\\"),
            other => panic!("{other:?}"),
        }
        match registry.get("HKEY_LOCAL_MACHINE\\SOFTWARE\\Vendor\\Game", "Count") {
            Some(Value::Dword(10)) => {}
            other => panic!("{other:?}"),
        }
        match registry.get("HKEY_LOCAL_MACHINE\\SOFTWARE\\Vendor\\Game", "") {
            Some(Value::Sz(s)) => assert_eq!(s, "default"),
            other => panic!("{other:?}"),
        }
    }
}
