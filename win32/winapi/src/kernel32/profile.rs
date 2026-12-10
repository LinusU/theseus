use runtime::Context;

use crate::Ptr;

fn read_profile(ctx: &Context, file: Ptr<u8>) -> String {
    let path = if file.addr == 0 {
        String::from("C:\\Windows\\win.ini")
    } else {
        ctx.memory.read_str(file.addr)
    };
    host::fs::read(super::resolve_path(&path))
        .map(|data| String::from_utf8_lossy(&data).into_owned())
        .unwrap_or_default()
}

fn section_name(line: &str) -> Option<&str> {
    Some(line.strip_prefix('[')?.strip_suffix(']')?.trim())
}

fn section_entries<'a>(
    profile: &'a str,
    section: &str,
) -> impl Iterator<Item = (&'a str, &'a str)> {
    profile
        .lines()
        .map(str::trim)
        .skip_while(|line| {
            !section_name(line).is_some_and(|name| name.eq_ignore_ascii_case(section))
        })
        .skip(1)
        .take_while(|line| section_name(line).is_none())
        .filter(|line| !line.starts_with(';'))
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| {
            let value = value.trim();
            let value = value
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
                .unwrap_or(value);
            (key.trim(), value)
        })
}

fn lookup<'a>(profile: &'a str, section: &str, key: &str) -> Option<&'a str> {
    section_entries(profile, section)
        .find_map(|(name, value)| name.eq_ignore_ascii_case(key).then_some(value))
}

#[win32_derive::dllexport]
pub fn GetPrivateProfileIntA(
    ctx: &mut Context,
    section: Ptr<u8>,
    key: Ptr<u8>,
    default: i32,
    file: Ptr<u8>,
) -> u32 {
    if section.addr == 0 || key.addr == 0 {
        return default as u32;
    }
    let profile = read_profile(ctx, file);
    let section = ctx.memory.read_str(section.addr);
    let key = ctx.memory.read_str(key.addr);
    lookup(&profile, &section, &key)
        .and_then(|value| {
            if let Some(hex) = value
                .strip_prefix("0x")
                .or_else(|| value.strip_prefix("0X"))
            {
                u32::from_str_radix(hex, 16).ok()
            } else {
                value
                    .parse::<u32>()
                    .ok()
                    .or_else(|| value.parse::<i32>().ok().map(|n| n as u32))
            }
        })
        .unwrap_or(default as u32)
}

#[win32_derive::dllexport]
pub fn GetProfileIntA(ctx: &mut Context, section: Ptr<u8>, key: Ptr<u8>, default: i32) -> u32 {
    GetPrivateProfileIntA(ctx, section, key, default, Ptr::new(0))
}

#[win32_derive::dllexport]
pub fn GetPrivateProfileStringA(
    ctx: &mut Context,
    section: Ptr<u8>,
    key: Ptr<u8>,
    default: Ptr<u8>,
    out: Ptr<u8>,
    size: u32,
    file: Ptr<u8>,
) -> u32 {
    let Some(buffer) = ctx
        .memory
        .bytes
        .get(out.addr as usize..)
        .and_then(|buf| buf.get(..size as usize))
    else {
        return 0;
    };
    if out.addr == 0 || buffer.is_empty() {
        return 0;
    }
    let profile = read_profile(ctx, file);
    let section = (section.addr != 0).then(|| ctx.memory.read_str(section.addr));
    let key = (key.addr != 0).then(|| ctx.memory.read_str(key.addr));
    if let (Some(section), Some(key)) = (&section, key) {
        let default = (default.addr != 0)
            .then(|| ctx.memory.read_str(default.addr))
            .unwrap_or_default();
        let value =
            lookup(&profile, section, &key).unwrap_or_else(|| default.trim_end_matches(' '));
        let len = value.len().min(size as usize - 1);
        ctx.memory[out.addr..][..len].copy_from_slice(&value.as_bytes()[..len]);
        ctx.memory.write(out.addr + len as u32, 0u8);
        return len as u32;
    }

    let mut list = Vec::new();
    let mut append = |name: &str| {
        list.extend_from_slice(name.as_bytes());
        list.push(0);
    };
    if let Some(section) = section {
        for (key, _) in section_entries(&profile, &section) {
            append(key);
        }
    } else {
        for name in profile.lines().map(str::trim).filter_map(section_name) {
            append(name);
        }
    }
    let len = if list.len() < size as usize {
        list.len()
    } else {
        size.saturating_sub(2) as usize
    };
    ctx.memory[out.addr..][..len].copy_from_slice(&list[..len]);
    ctx.memory[out.addr + len as u32..][..(size as usize - len).min(2)].fill(0);
    len as u32
}
