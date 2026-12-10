//! EXE loading.

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use anyhow::{Context, bail};
use exe::pe::{IMAGE_DIRECTORY_ENTRY, IMAGE_SCN};
use runtime::{SegOfs, segofs};

use crate::{DOSModule, Import, Module, WindowsDll, WindowsModule, memory::Memory};

// TODO: change load api to first load a dos exe then a windows one
// so we don't have this weird load param
pub fn load_exe(mem: &mut Memory, buf: Vec<u8>, load_segment: Option<u16>) -> Module {
    match exe::parse(&buf).unwrap() {
        exe::Parse::PE(pe) => {
            mem.mappings.alloc("null page".into(), 0x1000);
            let base = pe.opt_header.ImageBase;
            Module::Windows(load_pe(mem, &buf, &pe, base).unwrap())
        }
        exe::Parse::DOS(dos) => Module::DOS(load_dos(mem, &buf, dos, load_segment)),
    }
}

fn load_dos(
    mem: &mut Memory,
    buf: &[u8],
    dos_header: exe::DOS,
    load_segment: Option<u16>,
) -> DOSModule {
    let (psp_segment, image_segment) = match load_segment {
        Some(seg) => (0, seg),
        None => {
            let psp_segment = dos::DOSBOX_SEG;
            mem.reserve("psp".into(), segofs(psp_segment, 0), 0x100);
            (psp_segment, psp_segment + 0x10)
        }
    };

    let dos_header: &exe::DOS = &dos_header;
    let load_addr = SegOfs::new(image_segment, 0).abs();
    let data = dos_header.image(buf);

    mem.reserve("dos image".into(), load_addr, data.len() as u32);

    mem.slice_mut(load_addr, data.len() as u32)
        .copy_from_slice(data);
    dos_header.apply_relocations(image_segment, &mut mem.bytes[load_addr as usize..]);
    let code_memory = load_addr..load_addr + data.len() as u32;

    DOSModule {
        is_com: false,
        psp_segment,
        load_segment: psp_segment + 0x10 + dos_header.header.initial_cs,
        stack_segment: image_segment + dos_header.header.initial_ss,
        stack_pointer: dos_header.header.initial_sp,
        entry_point: dos_header.header.entry_point,
        code_memory,
    }
}

fn load_pe(mem: &mut Memory, buf: &[u8], pe: &exe::PE, base: u32) -> anyhow::Result<WindowsModule> {
    let opt = &pe.opt_header;
    let headers = buf
        .get(..opt.SizeOfHeaders as usize)
        .context("truncated PE headers")?;
    mem.reserve(
        "PE headers".into(),
        base,
        runtime::round_to_page(opt.SizeOfHeaders),
    );
    mem.write_bytes(base, headers);

    let mut previous_end = runtime::round_to_page(opt.SizeOfHeaders);
    let mut code_memory = Vec::new();
    for sec in &pe.sections {
        let start = sec.VirtualAddress;
        let size = runtime::round_to_page(sec.SizeOfRawData.max(sec.VirtualSize));
        if size == 0 {
            continue;
        }
        let end = start
            .checked_add(size)
            .context("PE section address overflow")?;
        if start < previous_end || end > opt.SizeOfImage {
            bail!(
                "PE section {} overlaps another section or exceeds the image",
                sec.name()?
            );
        }
        if start > previous_end {
            mem.reserve(
                "PE section gap".into(),
                base + previous_end,
                start - previous_end,
            );
        }
        let addr = base + start;
        mem.reserve(sec.name()?.into(), addr, size);
        previous_end = end;

        let offset = sec.PointerToRawData as usize;
        let data = buf
            .get(offset..offset + sec.SizeOfRawData as usize)
            .context("truncated PE section")?;
        mem.write_bytes(addr, data);
        let flags = sec.characteristics()?;
        if flags.intersects(IMAGE_SCN::CODE | IMAGE_SCN::MEM_EXECUTE) && sec.SizeOfRawData != 0 {
            code_memory.push(addr..addr + sec.SizeOfRawData);
        }
    }
    if previous_end < opt.SizeOfImage {
        mem.reserve(
            "PE image padding".into(),
            base + previous_end,
            opt.SizeOfImage - previous_end,
        );
    }

    let mut pointers = BTreeSet::new();
    let reloc_directory = pe.get_data_directory(IMAGE_DIRECTORY_ENTRY::BASERELOC);
    if base != opt.ImageBase && reloc_directory.is_none() {
        bail!("PE image has no relocation directory");
    }
    if let Some(dir) = reloc_directory.filter(|_| {
        base != opt.ImageBase || pe.header.Characteristics.contains(exe::pe::IMAGE_FILE::DLL)
    }) {
        let image = mem.slice_mut(base, opt.SizeOfImage);
        let relocs = dir
            .as_slice(image)
            .context("invalid PE relocation directory")?
            .to_vec();
        let image = RefCell::new(image);
        exe::apply_relocs(
            opt.ImageBase,
            base,
            &relocs,
            |rva| u32::from_le_bytes(image.borrow()[rva as usize..][..4].try_into().unwrap()),
            |rva, value| {
                image.borrow_mut()[rva as usize..][..4].copy_from_slice(&value.to_le_bytes());
                // Data fixups include callback pointers and CRT initializers. Code
                // fixups also cover instruction operands, which are scanned separately.
                let slot = base + rva;
                if !code_memory.iter().any(|range| range.contains(&slot))
                    && code_memory.iter().any(|range| range.contains(&value))
                {
                    pointers.insert(value);
                }
            },
        );
    }

    let resources = pe
        .get_data_directory(IMAGE_DIRECTORY_ENTRY::RESOURCE)
        .map(|dir| {
            let addr = base + dir.VirtualAddress;
            addr..addr + dir.Size
        });
    Ok(WindowsModule {
        imports: read_imports(pe, mem, base),
        image_base: base,
        entry_point: base + opt.AddressOfEntryPoint,
        code_memory,
        relocated_code_pointers: pointers.into_iter().collect(),
        resources,
        ..Default::default()
    })
}

/// Link the explicitly provided PE32 DLLs into the executable's address space.
pub fn link_dlls(
    mem: &mut Memory,
    exe: &mut WindowsModule,
    paths: &[String],
) -> anyhow::Result<()> {
    let mut loaded: Vec<(WindowsDll, Vec<Import>)> = Vec::new();
    for path in paths {
        let name = Path::new(path)
            .file_name()
            .and_then(|name| name.to_str())
            .context("invalid DLL filename")?;
        let name = import_module_name(name);
        if loaded.iter().any(|(dll, _)| dll.name == name) {
            bail!("DLL supplied more than once: {name}");
        }
        let (dll, image) = load_dll(mem, name, path).with_context(|| format!("loading {path}"))?;
        exe.code_memory.extend(image.code_memory);
        exe.relocated_code_pointers
            .extend(image.relocated_code_pointers);
        loaded.push((dll, image.imports));
    }

    // Bind guest imports before allocating synthetic addresses for builtin APIs.
    let order = dll_attach_order(&loaded);
    let mut imports = std::mem::take(&mut exe.imports);
    imports.extend(
        loaded
            .iter_mut()
            .flat_map(|(_, imports)| std::mem::take(imports)),
    );
    for imp in imports {
        let Some((dll, _)) = loaded.iter().find(|(dll, _)| dll.name == imp.dll) else {
            exe.imports.push(imp);
            continue;
        };
        let addr = dll
            .exports
            .get(&imp.func)
            .with_context(|| format!("unresolved DLL import {}!{}", imp.dll, imp.func))?;
        mem.write(imp.iat_addr, *addr);
    }

    let mut dlls: Vec<_> = loaded.into_iter().map(|(dll, _)| Some(dll)).collect();
    exe.dlls = order
        .into_iter()
        .map(|index| dlls[index].take().unwrap())
        .collect();
    Ok(())
}

fn dll_attach_order(loaded: &[(WindowsDll, Vec<Import>)]) -> Vec<usize> {
    fn visit(
        index: usize,
        loaded: &[(WindowsDll, Vec<Import>)],
        visited: &mut [bool],
        order: &mut Vec<usize>,
    ) {
        if std::mem::replace(&mut visited[index], true) {
            return;
        }
        for imp in &loaded[index].1 {
            if let Some(dep) = loaded.iter().position(|(dll, _)| dll.name == imp.dll) {
                visit(dep, loaded, visited, order);
            }
        }
        order.push(index);
    }
    let mut visited = vec![false; loaded.len()];
    let mut order = Vec::with_capacity(loaded.len());
    for index in 0..loaded.len() {
        visit(index, loaded, &mut visited, &mut order);
    }
    order
}

fn load_dll(
    mem: &mut Memory,
    name: String,
    path: &str,
) -> anyhow::Result<(WindowsDll, WindowsModule)> {
    let buf = std::fs::read(path)?;
    let exe::Parse::PE(pe) = exe::parse(&buf)? else {
        bail!("expected a PE32 DLL");
    };
    if !pe.header.Characteristics.contains(exe::pe::IMAGE_FILE::DLL) {
        bail!("PE image is not a DLL");
    }
    let opt = &pe.opt_header;
    // Keep relocatable DLLs together above the executable, within guest memory.
    let preferred = opt.ImageBase;
    let preferred_end = preferred
        .checked_add(opt.SizeOfImage)
        .context("DLL image size overflow")?;
    let base = if preferred != 0
        && preferred_end <= winapi::GUEST_MEMORY_SIZE
        && !mem
            .mappings
            .vec()
            .iter()
            .any(|map| preferred < map.range().end && map.addr < preferred_end)
    {
        preferred
    } else {
        let end = mem.mappings.vec().last().unwrap().range().end;
        (end + 0xffff) & !0xffff
    };
    if base
        .checked_add(opt.SizeOfImage)
        .is_none_or(|end| end > winapi::GUEST_MEMORY_SIZE)
    {
        bail!("DLL image exceeds the guest address space");
    }

    let image = load_pe(mem, &buf, &pe, base)?;
    let dll = WindowsDll {
        name,
        image_base: base,
        init: (opt.AddressOfEntryPoint != 0).then_some(image.entry_point),
        resources: image.resources.clone(),
        exports: read_exports(&pe, mem.slice(base, opt.SizeOfImage), base)?,
    };
    Ok((dll, image))
}

fn read_exports(pe: &exe::PE, image: &[u8], base: u32) -> anyhow::Result<BTreeMap<String, u32>> {
    let Some(dir) = pe.get_data_directory(IMAGE_DIRECTORY_ENTRY::EXPORT) else {
        return Ok(BTreeMap::new());
    };
    let table = exe::read_exports(
        dir.as_slice(image)
            .context("invalid DLL export directory")?,
    );
    let dir_range = dir.VirtualAddress..dir.VirtualAddress + dir.Size;
    let addresses: Vec<_> = table
        .fns(image)
        .map(|rva| {
            // Forwarded exports point to strings within the export directory.
            (rva != 0 && !dir_range.contains(&rva)).then_some(base + rva)
        })
        .collect();
    let mut exports = BTreeMap::new();
    for (index, addr) in addresses.iter().enumerate() {
        if let Some(addr) = addr {
            exports.insert(format!("ordinal{}", table.Base + index as u32), *addr);
        }
    }
    for (name, index) in table.names(image) {
        if let Some(Some(addr)) = addresses.get(index as usize) {
            exports.insert(std::str::from_utf8(name)?.to_owned(), *addr);
        }
    }
    Ok(exports)
}

fn import_module_name(name: &str) -> String {
    // Builtin module names double as Rust module paths. Drop the extension
    // (.dll, or .drv for winspool).
    name.rsplit_once('.')
        .map_or(name, |(stem, _)| stem)
        .to_ascii_lowercase()
}

fn is_data(dll: &str, func: &str) -> bool {
    if dll == "msvcrt" {
        return matches!(func, "_adjust_fdiv" | "_acmdln");
    }
    false
}

/// Read the file's imported symbols.
fn read_imports(pe_file: &exe::PE, mem: &Memory, image_base: u32) -> Vec<Import> {
    let mut imports = vec![];
    let Some(dir) = pe_file.get_data_directory(exe::pe::IMAGE_DIRECTORY_ENTRY::IMPORT) else {
        return imports;
    };
    let image = mem.slice_all(image_base);
    for imp in exe::read_imports(dir.as_slice(image).unwrap()) {
        let name = import_module_name(std::str::from_utf8(imp.image_name(image)).unwrap());
        for (addr, entry) in imp.iat_iter(image) {
            let func = match entry.as_import_symbol(image) {
                exe::ImportSymbol::Name(name) => std::str::from_utf8(name).unwrap().to_string(),
                exe::ImportSymbol::Ordinal(n) => format!("ordinal{n}"),
            };
            let data = is_data(&name, &func);
            imports.push(Import {
                dll: name.to_string(),
                func,
                iat_addr: image_base + addr,
                addr: 0,
                data,
            });
        }
    }
    imports
}
