use runtime::Context;

use crate::{
    Ptr,
    kernel32::{SetLastError, lock},
};

pub type HMODULE = u32;

/// DLLs provides LoadLibrary and GetProcAddress implementations.
/// It's a trait so it can be hooked by unpackers that want to implement custom logic.
pub trait DLLs: Send {
    /// Register a function as available through GetProcAddress. Called from
    /// generated init code, once per function the translator reserved an
    /// address for.
    fn register_export(&mut self, dll: &str, func: &str, addr: u32);

    /// Register a translated image whose module handle is its guest base address.
    fn register_image(&mut self, _dll: &str, _base: HMODULE) {}

    fn load_library(&mut self, filename: &str) -> HMODULE;
    fn module_handle(&self, dll: &str) -> Option<HMODULE>;

    fn module_name(&self, _handle: HMODULE) -> Option<&str> {
        None
    }
    fn get_proc_address(&mut self, hmodule: HMODULE, proc_name: &str) -> u32;
}

/// Default implementation of DLLs.
/// Functions the translated program can look up by name at runtime.
///
/// A statically linked import is dispatched by the translator, but a program
/// that goes through LoadLibrary/GetProcAddress needs an actual address to
/// call. The translator picks one per function (the same synthetic addresses it
/// uses for imports, so they resolve through the block table) and registers it
/// here from the generated init code.
#[derive(Default)]
pub struct Exports {
    /// (dll, function) -> address, with dll lowercased and without ".dll".
    functions: Vec<(String, String, u32)>,
    /// Module handles handed out by LoadLibrary, in registration order.
    modules: Vec<(String, HMODULE)>,
}

/// Module handles are synthetic; the value only has to be non-null and
/// distinguishable.
const MODULE_HANDLE_BASE: HMODULE = 0xd11_0000;

fn normalize_module_name(name: &str) -> String {
    let name = name.rsplit(['\\', '/']).next().unwrap();
    // Lowercase first: stripping ".dll" before folding case misses "Foo.Dll".
    let name = name.to_ascii_lowercase();
    name.strip_suffix(".dll").unwrap_or(&name).to_string()
}

impl DLLs for Exports {
    /// Register a function as available through GetProcAddress. Called from
    /// generated init code, once per function the translator reserved an
    /// address for.
    fn register_export(&mut self, dll: &str, func: &str, addr: u32) {
        let dll = normalize_module_name(dll);
        if self.module_handle(&dll).is_none() {
            let handle = MODULE_HANDLE_BASE + self.modules.len() as u32;
            self.modules.push((dll.clone(), handle));
        }
        self.functions.push((dll, func.to_string(), addr));
    }

    fn register_image(&mut self, dll: &str, base: HMODULE) {
        self.modules.push((normalize_module_name(dll), base));
    }

    fn load_library(&mut self, filename: &str) -> HMODULE {
        let Some(hmodule) = self.module_handle(filename) else {
            return 0;
        };
        hmodule
    }

    fn module_handle(&self, name: &str) -> Option<HMODULE> {
        let name = normalize_module_name(name);
        let (_, handle) = self.modules.iter().find(|(module, _)| *module == name)?;
        Some(*handle)
    }

    fn module_name(&self, handle: HMODULE) -> Option<&str> {
        self.modules
            .iter()
            .find(|(_, candidate)| *candidate == handle)
            .map(|(name, _)| name.as_str())
    }

    fn get_proc_address(&mut self, hmodule: HMODULE, proc_name: &str) -> u32 {
        let Some((module, _)) = self.modules.iter().find(|(_, handle)| *handle == hmodule) else {
            return 0;
        };
        let Some((_, _, addr)) = self
            .functions
            .iter()
            .find(|(dll, name, _)| dll == module && name == proc_name)
        else {
            return 0;
        };

        *addr
    }
}

/// Register a translated image and its process-attach entry point.
pub fn register_image(dll: &str, base: HMODULE, init: u32) {
    let mut kernel32 = lock();
    kernel32.dlls.register_image(dll, base);
    if init != 0 {
        kernel32.dll_initializers.push((base, init));
    }
}

/// Register a function as available through GetProcAddress; the entry point
/// the generated init code calls.
pub fn register_export(dll: &str, func: &str, addr: u32) {
    lock().dlls.register_export(dll, func, addr);
}

fn module_path(module: HMODULE) -> Option<String> {
    let state = lock();
    if module == 0 || module == state.image_base {
        return Some(state.image_path.clone());
    }
    state
        .dlls
        .module_name(module)
        .map(|name| format!("C:\\{name}.dll"))
}

fn write_module_path<T: zerocopy::IntoBytes + zerocopy::Immutable + Default + Copy>(
    ctx: &mut Context,
    filename: Ptr<T>,
    capacity: u32,
    path: &[T],
) -> u32 {
    if capacity == 0 {
        SetLastError(ctx, 122); // ERROR_INSUFFICIENT_BUFFER
        return 0;
    }
    let length = path.len().min(capacity as usize - 1);
    let stride = std::mem::size_of::<T>();
    let addr = filename.addr as usize;
    if addr < 0x1000
        || addr
            .checked_add((length + 1) * stride)
            .is_none_or(|end| end > ctx.memory.bytes.len())
    {
        SetLastError(ctx, 87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    for (index, value) in path[..length]
        .iter()
        .copied()
        .chain([T::default()])
        .enumerate()
    {
        ctx.memory.write((addr + index * stride) as u32, value);
    }
    if length != path.len() {
        SetLastError(ctx, 122);
        return capacity;
    }
    length as u32
}

#[win32_derive::dllexport]
pub fn GetModuleFileNameA(
    ctx: &mut Context,
    module: HMODULE,
    filename: Ptr<u8>,
    capacity: u32,
) -> u32 {
    let Some(path) = module_path(module) else {
        SetLastError(ctx, 126); // ERROR_MOD_NOT_FOUND
        return 0;
    };
    write_module_path(ctx, filename, capacity, path.as_bytes())
}

#[win32_derive::dllexport]
pub fn GetModuleFileNameW(
    ctx: &mut Context,
    module: HMODULE,
    filename: Ptr<u16>,
    capacity: u32,
) -> u32 {
    let Some(path) = module_path(module) else {
        SetLastError(ctx, 126); // ERROR_MOD_NOT_FOUND
        return 0;
    };
    let path: Vec<_> = path.encode_utf16().collect();
    write_module_path(ctx, filename, capacity, &path)
}

#[win32_derive::dllexport]
pub fn GetModuleHandleA(ctx: &mut Context, lpModuleName: Ptr<u8>) -> HMODULE {
    let kernel32 = lock();
    let Some(name) = (lpModuleName.addr != 0).then(|| ctx.memory.read_str(lpModuleName.addr))
    else {
        // A null name asks for the running executable itself.
        return kernel32.image_base;
    };
    match kernel32.dlls.module_handle(&name) {
        Some(handle) => handle,
        None => {
            log::warn!("GetModuleHandleA({name}): not loaded");
            0
        }
    }
}

#[win32_derive::dllexport]
pub fn LoadLibraryA(ctx: &mut Context, lpLibFileName: Ptr<u8>) -> HMODULE {
    let filename = ctx.memory.read_str(lpLibFileName.addr);
    let addr = lock().dlls.load_library(&filename);
    if addr == 0 {
        log::warn!("LoadLibrary({filename}): not supported, returning null");
    }
    addr
}

#[win32_derive::dllexport]
pub fn FreeLibrary(_ctx: &mut Context, _hLibModule: HMODULE) -> bool {
    // Our modules are always resident.
    true
}

#[win32_derive::dllexport]
pub fn GetProcAddress(ctx: &mut Context, hModule: HMODULE, lpProcName: Ptr<u8>) -> u32 {
    // A name below 0x1000 is really an ordinal, per the API's convention.
    let name = if lpProcName.addr < 0x1000 {
        format!("ordinal{}", lpProcName.addr)
    } else {
        ctx.memory.read_str(lpProcName.addr)
    };
    let addr = lock().dlls.get_proc_address(hModule, &name);
    if addr == 0 {
        log::warn!("GetProcAddress({hModule:#x}, {name}): not supported, returning null");
    }
    addr
}
