use runtime::Context;

use crate::{Ptr, dllexport::win32flags};

#[win32_derive::dllexport]
pub fn GetACP(_ctx: &mut Context) -> u32 {
    1252 // windows-1252
}

#[win32_derive::dllexport]
pub fn IsDBCSLeadByte(_ctx: &mut Context, _TestChar: u32) -> bool {
    // The emulated ACP is Windows-1252, which has no lead bytes.
    false
}

const DEFAULT_LCID: u32 = 0x0409; // English (United States)

#[win32_derive::dllexport]
pub fn GetUserDefaultLCID(_ctx: &mut Context) -> u32 {
    DEFAULT_LCID
}

#[win32_derive::dllexport]
pub fn GetThreadLocale(_ctx: &mut Context) -> u32 {
    DEFAULT_LCID
}

fn locale_text(kind: u32) -> Option<&'static str> {
    Some(match kind {
        0x0001 => "0409",                         // LOCALE_ILANGUAGE
        0x0002 => "English (United States)",      // LOCALE_SLANGUAGE
        0x0003 => "ENU",                          // LOCALE_SABBREVLANGNAME
        0x0004 => "English",                      // LOCALE_SNATIVELANGNAME
        0x0005 => "1",                            // LOCALE_ICOUNTRY
        0x0006 | 0x0008 => "United States",       // LOCALE_SCOUNTRY, LOCALE_SNATIVECTRYNAME
        0x0007 => "USA",                          // LOCALE_SABBREVCTRYNAME
        0x0009 => "0409",                         // LOCALE_IDEFAULTLANGUAGE
        0x000a => "1",                            // LOCALE_IDEFAULTCOUNTRY
        0x000b => "437",                          // LOCALE_IDEFAULTCODEPAGE
        0x000c => ",",                            // LOCALE_SLIST
        0x000d => "1",                            // LOCALE_IMEASURE
        0x000e => ".",                            // LOCALE_SDECIMAL
        0x000f => ",",                            // LOCALE_STHOUSAND
        0x0010 => "3;0",                          // LOCALE_SGROUPING
        0x0011 => "2",                            // LOCALE_IDIGITS
        0x0012 => "1",                            // LOCALE_ILZERO
        0x0014 => "$",                            // LOCALE_SCURRENCY
        0x0015 => "USD",                          // LOCALE_SINTLSYMBOL
        0x0016 => ".",                            // LOCALE_SMONDECIMALSEP
        0x0017 => ",",                            // LOCALE_SMONTHOUSANDSEP
        0x0018 => "3;0",                          // LOCALE_SMONGROUPING
        0x0019 | 0x001a => "2",                   // LOCALE_ICURRDIGITS, LOCALE_IINTLCURRDIGITS
        0x001b | 0x001c => "0",                   // LOCALE_ICURRENCY, LOCALE_INEGCURR
        0x001d => "/",                            // LOCALE_SDATE
        0x001e => ":",                            // LOCALE_STIME
        0x001f => "M/d/yy",                       // LOCALE_SSHORTDATE
        0x0020 => "dddd, MMMM d, yyyy",           // LOCALE_SLONGDATE
        0x0021 | 0x0022 | 0x0023 | 0x0025 => "0", // Date order and time formatting
        0x0028 => "AM",                           // LOCALE_S1159
        0x0029 => "PM",                           // LOCALE_S2359
        0x1003 => "h:mm:ss tt",                   // LOCALE_STIMEFORMAT
        0x1004 => "1252",                         // LOCALE_IDEFAULTANSICODEPAGE
        0x1010 => "1",                            // LOCALE_INEGNUMBER
        _ => return None,
    })
}

fn nls_error(ctx: &mut Context, error: u32) -> i32 {
    super::SetLastError(ctx, error);
    0
}

fn write_format(ctx: &mut Context, out: Ptr<u16>, capacity: i32, text: &str) -> i32 {
    let utf16: Vec<_> = text.encode_utf16().chain([0]).collect();
    let count = utf16.len() as i32;
    if capacity == 0 {
        return count;
    }
    if capacity < 0 {
        return nls_error(ctx, 87); // ERROR_INVALID_PARAMETER
    }
    if capacity < count || out.addr < 0x1000 {
        return nls_error(ctx, 122); // ERROR_INSUFFICIENT_BUFFER
    }
    let Some(bytes) = ctx
        .memory
        .bytes
        .get_mut(out.addr as usize..)
        .and_then(|bytes| bytes.get_mut(..utf16.len() * 2))
    else {
        return nls_error(ctx, 87);
    };
    for (dst, ch) in bytes.chunks_exact_mut(2).zip(utf16) {
        dst.copy_from_slice(&ch.to_le_bytes());
    }
    count
}

fn date_time_fields(ctx: &Context, value: Ptr<[u16; 8]>) -> Option<[u16; 8]> {
    if value.addr == 0 {
        super::time::calendar_from_filetime(super::time::filetime_from_host(
            std::time::SystemTime::now(),
        ))
    } else {
        value.read(&ctx.memory)
    }
}

/// Expand runs of format letters, leaving quoted text and unknown letters
/// unchanged. Empty replacements omit a field and its adjacent separator.
fn format_picture(picture: &str, field: impl Fn(char, usize) -> Option<String>) -> String {
    let mut chars = picture.chars().peekable();
    let mut out = String::new();
    let mut literal = String::new();
    let mut omit_separator = false;
    while let Some(ch) = chars.next() {
        if ch == '\'' {
            while let Some(next) = chars.next() {
                if next == '\'' {
                    if chars.next_if_eq(&'\'').is_some() {
                        literal.push('\'');
                    } else {
                        break;
                    }
                } else {
                    literal.push(next);
                }
            }
            continue;
        }
        let mut count = 1;
        while chars.next_if_eq(&ch).is_some() {
            count += 1;
        }
        match field(ch, count) {
            Some(part) if part.is_empty() => {
                literal.clear();
                omit_separator = true;
            }
            Some(part) => {
                if !omit_separator || !out.is_empty() {
                    out += &literal;
                }
                literal.clear();
                out += &part;
                omit_separator = false;
            }
            None => literal.extend(std::iter::repeat_n(ch, count)),
        }
    }
    if !omit_separator {
        out += &literal;
    }
    out
}

#[win32_derive::dllexport]
pub fn GetDateFormatW(
    ctx: &mut Context,
    locale: u32,
    flags: u32,
    date: Ptr<[u16; 8]>,
    pattern: Ptr<u16>,
    out: Ptr<u16>,
    capacity: i32,
) -> i32 {
    const DAYS: [&str; 7] = [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ];
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    if !matches!(locale, 0 | 0x7f | 0x400 | 0x800 | DEFAULT_LCID) {
        return nls_error(ctx, 87);
    }
    let Some([year, month, _, day, ..]) = date_time_fields(ctx, date) else {
        return nls_error(ctx, 87);
    };
    let Some([_, _, weekday, ..]) =
        super::time::filetime_from_calendar([year, month, 0, day, 0, 0, 0, 0])
            .and_then(super::time::calendar_from_filetime)
    else {
        return nls_error(ctx, 87);
    };
    if flags & !0xc000_000f != 0 || (pattern.addr != 0 && flags & !0x4000_0000 != 0) {
        return nls_error(ctx, 1004); // ERROR_INVALID_FLAGS
    }
    let picture = if pattern.addr != 0 {
        ctx.memory.read_wstr(pattern.addr).to_string_lossy()
    } else {
        match flags & 0x0b {
            0 | 1 => locale_text(0x001f).unwrap(),
            2 => locale_text(0x0020).unwrap(),
            8 => "MMMM yyyy",
            _ => return nls_error(ctx, 1004),
        }
        .to_owned()
    };
    let weekday = DAYS[weekday as usize];
    let month_name = MONTHS[month as usize - 1];
    let text = format_picture(&picture, |ch, count| {
        Some(match (ch, count) {
            ('d', 1) => day.to_string(),
            ('d', 2) => format!("{day:02}"),
            ('d', 3) => weekday[..3].to_owned(),
            ('d', _) => weekday.to_owned(),
            ('M', 1) => month.to_string(),
            ('M', 2) => format!("{month:02}"),
            ('M', 3) => month_name[..3].to_owned(),
            ('M', _) => month_name.to_owned(),
            ('y', 1 | 2) => format!("{:02}", year % 100),
            ('y', _) => format!("{year:04}"),
            ('g', _) => "A.D.".to_owned(),
            _ => return None,
        })
    });
    write_format(ctx, out, capacity, &text)
}

#[win32_derive::dllexport]
pub fn GetTimeFormatW(
    ctx: &mut Context,
    locale: u32,
    flags: u32,
    time: Ptr<[u16; 8]>,
    pattern: Ptr<u16>,
    out: Ptr<u16>,
    capacity: i32,
) -> i32 {
    const NO_MINUTES_OR_SECONDS: u32 = 1;
    const NO_SECONDS: u32 = 2;
    const NO_MARKER: u32 = 4;
    const FORCE_24_HOURS: u32 = 8;
    if !matches!(locale, 0 | 0x7f | 0x400 | 0x800 | DEFAULT_LCID) {
        return nls_error(ctx, 87);
    }
    if flags & !0xc000_000f != 0 || (pattern.addr != 0 && flags & 0x8000_0000 != 0) {
        return nls_error(ctx, 1004);
    }
    let Some([_, _, _, _, hour, minute, second, millis]) = date_time_fields(ctx, time) else {
        return nls_error(ctx, 87);
    };
    if hour >= 24 || minute >= 60 || second >= 60 || millis >= 1000 {
        return nls_error(ctx, 87);
    }
    let picture = if pattern.addr == 0 {
        locale_text(0x1003).unwrap().to_owned()
    } else {
        ctx.memory.read_wstr(pattern.addr).to_string_lossy()
    };
    let marker = locale_text(if hour < 12 { 0x0028 } else { 0x0029 }).unwrap();
    let text = format_picture(&picture, |ch, count| {
        let value = match ch {
            'm' if flags & NO_MINUTES_OR_SECONDS != 0 => return Some(String::new()),
            's' if flags & (NO_MINUTES_OR_SECONDS | NO_SECONDS) != 0 => return Some(String::new()),
            't' if flags & NO_MARKER != 0 => return Some(String::new()),
            't' if count == 1 => return Some(marker[..1].to_owned()),
            't' => return Some(marker.to_owned()),
            'h' if flags & FORCE_24_HOURS == 0 => (hour + 11) % 12 + 1,
            'h' | 'H' => hour,
            'm' => minute,
            's' => second,
            _ => return None,
        };
        Some(if count == 1 {
            value.to_string()
        } else {
            format!("{value:02}")
        })
    });
    write_format(ctx, out, capacity, &text)
}

fn get_locale_info(
    ctx: &mut Context,
    locale: u32,
    kind: u32,
    addr: u32,
    capacity: i32,
    wide: bool,
) -> i32 {
    const LOCALE_RETURN_NUMBER: u32 = 0x2000_0000;
    const LOCALE_USE_CP_ACP: u32 = 0x4000_0000;
    const LOCALE_NOUSEROVERRIDE: u32 = 0x8000_0000;
    let field = kind & !(LOCALE_RETURN_NUMBER | LOCALE_USE_CP_ACP | LOCALE_NOUSEROVERRIDE);
    let text = if matches!(locale, 0 | 0x400 | 0x800 | DEFAULT_LCID) {
        locale_text(field)
    } else {
        None
    };
    let Some(text) = text else {
        super::SetLastError(ctx, 87); // ERROR_INVALID_PARAMETER
        return 0;
    };
    let unit_size = if wide { 2 } else { 1 };
    let numeric = kind & LOCALE_RETURN_NUMBER != 0;
    let number = if numeric {
        let radix = if matches!(field, 0x0001 | 0x0009) {
            16
        } else {
            10
        };
        let Ok(value) = u32::from_str_radix(text, radix) else {
            super::SetLastError(ctx, 1004); // ERROR_INVALID_FLAGS
            return 0;
        };
        value
    } else {
        0
    };
    let needed = if numeric {
        4 / unit_size
    } else {
        text.len() as i32 + 1
    };
    if capacity == 0 {
        return needed;
    }
    if capacity < 0 || addr < 0x1000 {
        super::SetLastError(ctx, 87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    if capacity < needed {
        super::SetLastError(ctx, 122); // ERROR_INSUFFICIENT_BUFFER
        return 0;
    }
    if numeric {
        ctx.memory.write(addr, number);
    } else if wide {
        for (index, ch) in text.encode_utf16().chain([0]).enumerate() {
            ctx.memory.write(addr + 2 * index as u32, ch);
        }
    } else {
        ctx.memory[addr..][..text.len()].copy_from_slice(text.as_bytes());
        ctx.memory.write::<u8>(addr + text.len() as u32, 0);
    }
    needed
}

#[win32_derive::dllexport]
pub fn GetLocaleInfoA(
    ctx: &mut Context,
    locale: u32,
    kind: u32,
    out: Ptr<u8>,
    capacity: i32,
) -> i32 {
    get_locale_info(ctx, locale, kind, out.addr, capacity, false)
}

#[win32_derive::dllexport]
pub fn GetLocaleInfoW(
    ctx: &mut Context,
    locale: u32,
    kind: u32,
    out: Ptr<u16>,
    capacity: i32,
) -> i32 {
    get_locale_info(ctx, locale, kind, out.addr, capacity, true)
}

#[repr(C)]
#[derive(Debug, Default, zerocopy::IntoBytes, zerocopy::Immutable)]
pub struct CPINFO {
    pub MaxCharSize: u32,
    pub DefaultChar: [u8; 2],
    pub LeadByte: [u8; 12],
    /// Windows' CPINFO is 20 bytes: the three fields above come to 18, and the
    /// u32 alignment rounds it up. Spelled out because zerocopy won't derive
    /// IntoBytes for a struct that has padding it cannot see.
    pub _pad: [u8; 2],
}

#[win32_derive::dllexport]
pub fn GetCPInfo(ctx: &mut Context, _CodePage: u32, lpCPInfo: Ptr<CPINFO>) -> bool {
    // A single-byte codepage, so no lead byte ranges.
    let info = CPINFO {
        MaxCharSize: 1,
        DefaultChar: [b'?', 0],
        LeadByte: [0; 12],
        _pad: [0; 2],
    };
    ctx.memory.write(lpCPInfo.addr, info);
    true
}

// CT_CTYPE1 character classification bits.
win32flags! {
    pub struct C1 {
        const UPPER  = 0x001;
        const LOWER  = 0x002;
        const DIGIT  = 0x004;
        const SPACE  = 0x008;
        const PUNCT  = 0x010;
        const CNTRL  = 0x020;
        const BLANK  = 0x040;
        const XDIGIT = 0x080;
        const ALPHA  = 0x100;
    }
}

/// CT_CTYPE1 character classification of an ASCII-ish character.
fn ctype1(c: u32) -> C1 {
    if c > 0xff {
        return C1::ALPHA; // close enough
    }
    let c = c as u8;
    let mut t = C1::empty();
    t.set(C1::UPPER, c.is_ascii_uppercase());
    t.set(C1::LOWER, c.is_ascii_lowercase());
    t.set(C1::DIGIT, c.is_ascii_digit());
    t.set(C1::SPACE, c == b' ' || (0x9..=0xd).contains(&c));
    t.set(C1::PUNCT, c.is_ascii_punctuation());
    t.set(C1::CNTRL, c < 0x20 || c == 0x7f);
    t.set(C1::BLANK, c == b' ' || c == 0x9);
    t.set(C1::XDIGIT, c.is_ascii_hexdigit());
    t.set(C1::ALPHA, c.is_ascii_alphabetic() || c >= 0x80);
    t
}

#[win32_derive::dllexport]
pub fn GetStringTypeA(
    ctx: &mut Context,
    _Locale: u32,
    dwInfoType: u32,
    lpSrcStr: Ptr<u8>,
    cchSrc: i32,
    lpCharType: Ptr<u16>,
) -> bool {
    if dwInfoType != 1 {
        log::warn!("GetStringTypeA: unimplemented type {dwInfoType}");
        return false;
    }
    let len = if cchSrc < 0 {
        ctx.memory.read_cstr(lpSrcStr.addr).len() + 1
    } else {
        cchSrc as usize
    };
    for i in 0..len as u32 {
        let c = ctx.memory.read::<u8>(lpSrcStr.addr + i);
        ctx.memory
            .write::<u16>(lpCharType.addr + i * 2, ctype1(c as u32).bits() as u16);
    }
    true
}

#[win32_derive::dllexport]
pub fn GetStringTypeW(
    ctx: &mut Context,
    dwInfoType: u32,
    lpSrcStr: Ptr<u16>,
    cchSrc: i32,
    lpCharType: Ptr<u16>,
) -> bool {
    if dwInfoType != 1 {
        log::warn!("GetStringTypeW: unimplemented type {dwInfoType}");
        return false;
    }
    let len = if cchSrc < 0 {
        let mut n = 0;
        while ctx.memory.read::<u16>(lpSrcStr.addr + n * 2) != 0 {
            n += 1;
        }
        n + 1
    } else {
        cchSrc as u32
    };
    for i in 0..len {
        let c = ctx.memory.read::<u16>(lpSrcStr.addr + i * 2);
        ctx.memory
            .write::<u16>(lpCharType.addr + i * 2, ctype1(c as u32).bits() as u16);
    }
    true
}

/// ASCII-only character mapping for LCMapString*.
fn lcmap_char(c: u32, flags: u32) -> u32 {
    const LCMAP_LOWERCASE: u32 = 0x100;
    const LCMAP_UPPERCASE: u32 = 0x200;
    if c < 0x80 {
        if flags & LCMAP_LOWERCASE != 0 {
            return (c as u8).to_ascii_lowercase() as u32;
        }
        if flags & LCMAP_UPPERCASE != 0 {
            return (c as u8).to_ascii_uppercase() as u32;
        }
    }
    c
}

#[win32_derive::dllexport]
pub fn LCMapStringA(
    ctx: &mut Context,
    _Locale: u32,
    dwMapFlags: u32,
    lpSrcStr: Ptr<u8>,
    cchSrc: i32,
    lpDestStr: Ptr<u8>,
    cchDest: i32,
) -> i32 {
    let len = if cchSrc < 0 {
        ctx.memory.read_cstr(lpSrcStr.addr).len() as u32 + 1
    } else {
        cchSrc as u32
    };
    if cchDest == 0 {
        return len as i32;
    }
    if (cchDest as u32) < len {
        return 0;
    }
    for i in 0..len {
        let c = ctx.memory.read::<u8>(lpSrcStr.addr + i);
        ctx.memory
            .write::<u8>(lpDestStr.addr + i, lcmap_char(c as u32, dwMapFlags) as u8);
    }
    len as i32
}

#[win32_derive::dllexport]
pub fn LCMapStringW(
    ctx: &mut Context,
    _Locale: u32,
    dwMapFlags: u32,
    lpSrcStr: Ptr<u16>,
    cchSrc: i32,
    lpDestStr: Ptr<u16>,
    cchDest: i32,
) -> i32 {
    let len = if cchSrc < 0 {
        let mut n = 0;
        while ctx.memory.read::<u16>(lpSrcStr.addr + n * 2) != 0 {
            n += 1;
        }
        n + 1
    } else {
        cchSrc as u32
    };
    if cchDest == 0 {
        return len as i32;
    }
    if (cchDest as u32) < len {
        return 0;
    }
    for i in 0..len {
        let c = ctx.memory.read::<u16>(lpSrcStr.addr + i * 2);
        ctx.memory.write::<u16>(
            lpDestStr.addr + i * 2,
            lcmap_char(c as u32, dwMapFlags) as u16,
        );
    }
    len as i32
}

const CP1252: [u16; 128] = [
    0x20ac, 0x0081, 0x201a, 0x0192, 0x201e, 0x2026, 0x2020, 0x2021, 0x02c6, 0x2030, 0x0160, 0x2039,
    0x0152, 0x008d, 0x017d, 0x008f, 0x0090, 0x2018, 0x2019, 0x201c, 0x201d, 0x2022, 0x2013, 0x2014,
    0x02dc, 0x2122, 0x0161, 0x203a, 0x0153, 0x009d, 0x017e, 0x0178, 0x00a0, 0x00a1, 0x00a2, 0x00a3,
    0x00a4, 0x00a5, 0x00a6, 0x00a7, 0x00a8, 0x00a9, 0x00aa, 0x00ab, 0x00ac, 0x00ad, 0x00ae, 0x00af,
    0x00b0, 0x00b1, 0x00b2, 0x00b3, 0x00b4, 0x00b5, 0x00b6, 0x00b7, 0x00b8, 0x00b9, 0x00ba, 0x00bb,
    0x00bc, 0x00bd, 0x00be, 0x00bf, 0x00c0, 0x00c1, 0x00c2, 0x00c3, 0x00c4, 0x00c5, 0x00c6, 0x00c7,
    0x00c8, 0x00c9, 0x00ca, 0x00cb, 0x00cc, 0x00cd, 0x00ce, 0x00cf, 0x00d0, 0x00d1, 0x00d2, 0x00d3,
    0x00d4, 0x00d5, 0x00d6, 0x00d7, 0x00d8, 0x00d9, 0x00da, 0x00db, 0x00dc, 0x00dd, 0x00de, 0x00df,
    0x00e0, 0x00e1, 0x00e2, 0x00e3, 0x00e4, 0x00e5, 0x00e6, 0x00e7, 0x00e8, 0x00e9, 0x00ea, 0x00eb,
    0x00ec, 0x00ed, 0x00ee, 0x00ef, 0x00f0, 0x00f1, 0x00f2, 0x00f3, 0x00f4, 0x00f5, 0x00f6, 0x00f7,
    0x00f8, 0x00f9, 0x00fa, 0x00fb, 0x00fc, 0x00fd, 0x00fe, 0x00ff,
];

const CP437: [u16; 128] = [
    0x00c7, 0x00fc, 0x00e9, 0x00e2, 0x00e4, 0x00e0, 0x00e5, 0x00e7, 0x00ea, 0x00eb, 0x00e8, 0x00ef,
    0x00ee, 0x00ec, 0x00c4, 0x00c5, 0x00c9, 0x00e6, 0x00c6, 0x00f4, 0x00f6, 0x00f2, 0x00fb, 0x00f9,
    0x00ff, 0x00d6, 0x00dc, 0x00a2, 0x00a3, 0x00a5, 0x20a7, 0x0192, 0x00e1, 0x00ed, 0x00f3, 0x00fa,
    0x00f1, 0x00d1, 0x00aa, 0x00ba, 0x00bf, 0x2310, 0x00ac, 0x00bd, 0x00bc, 0x00a1, 0x00ab, 0x00bb,
    0x2591, 0x2592, 0x2593, 0x2502, 0x2524, 0x2561, 0x2562, 0x2556, 0x2555, 0x2563, 0x2551, 0x2557,
    0x255d, 0x255c, 0x255b, 0x2510, 0x2514, 0x2534, 0x252c, 0x251c, 0x2500, 0x253c, 0x255e, 0x255f,
    0x255a, 0x2554, 0x2569, 0x2566, 0x2560, 0x2550, 0x256c, 0x2567, 0x2568, 0x2564, 0x2565, 0x2559,
    0x2558, 0x2552, 0x2553, 0x256b, 0x256a, 0x2518, 0x250c, 0x2588, 0x2584, 0x258c, 0x2590, 0x2580,
    0x03b1, 0x00df, 0x0393, 0x03c0, 0x03a3, 0x03c3, 0x00b5, 0x03c4, 0x03a6, 0x0398, 0x03a9, 0x03b4,
    0x221e, 0x03c6, 0x03b5, 0x2229, 0x2261, 0x00b1, 0x2265, 0x2264, 0x2320, 0x2321, 0x00f7, 0x2248,
    0x00b0, 0x2219, 0x00b7, 0x221a, 0x207f, 0x00b2, 0x25a0, 0x00a0,
];

const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const ERROR_NO_UNICODE_TRANSLATION: u32 = 1113;
const CP_UTF8: u32 = 65001;

fn single_byte_table(code_page: u32) -> Option<&'static [u16; 128]> {
    match code_page {
        0 | 3 | 1252 => Some(&CP1252), // ACP and THREAD_ACP
        1 | 437 => Some(&CP437),       // OEMCP
        _ => None,
    }
}

fn conversion_error(ctx: &mut Context, error: u32) -> i32 {
    super::SetLastError(ctx, error);
    0
}

#[win32_derive::dllexport]
pub fn MultiByteToWideChar(
    ctx: &mut Context,
    code_page: u32,
    flags: u32,
    source: Ptr<u8>,
    source_len: i32,
    dest: Ptr<u16>,
    dest_len: i32,
) -> i32 {
    if source.addr < 0x1000 || source_len == 0 || source_len < -1 || dest_len < 0 {
        return conversion_error(ctx, ERROR_INVALID_PARAMETER);
    }
    let source_len = if source_len == -1 {
        ctx.memory.read_cstr(source.addr).len() + 1
    } else {
        source_len as usize
    };
    let Some(source) = ctx
        .memory
        .bytes
        .get(source.addr as usize..)
        .and_then(|b| b.get(..source_len))
    else {
        return conversion_error(ctx, ERROR_INVALID_PARAMETER);
    };
    let words: Vec<u16> = if code_page == CP_UTF8 {
        if flags & 8 != 0 && std::str::from_utf8(source).is_err() {
            return conversion_error(ctx, ERROR_NO_UNICODE_TRANSLATION);
        }
        String::from_utf8_lossy(source).encode_utf16().collect()
    } else if let Some(table) = single_byte_table(code_page) {
        source
            .iter()
            .map(|&byte| {
                if byte < 128 {
                    u16::from(byte)
                } else {
                    table[(byte - 128) as usize]
                }
            })
            .collect()
    } else {
        return conversion_error(ctx, ERROR_INVALID_PARAMETER);
    };
    if dest_len == 0 {
        return words.len() as i32;
    }
    if (dest_len as usize) < words.len() {
        return conversion_error(ctx, ERROR_INSUFFICIENT_BUFFER);
    }
    if dest.addr < 0x1000 || dest.addr as usize + words.len() * 2 > ctx.memory.bytes.len() {
        return conversion_error(ctx, ERROR_INVALID_PARAMETER);
    }
    for (i, &word) in words.iter().enumerate() {
        ctx.memory.write(dest.addr + i as u32 * 2, word);
    }
    words.len() as i32
}

#[win32_derive::dllexport]
pub fn WideCharToMultiByte(
    ctx: &mut Context,
    code_page: u32,
    flags: u32,
    source: Ptr<u16>,
    source_len: i32,
    dest: Ptr<u8>,
    dest_len: i32,
    default_char: Ptr<u8>,
    used_default: Ptr<u32>,
) -> i32 {
    if source.addr < 0x1000 || source_len == 0 || source_len < -1 || dest_len < 0 {
        return conversion_error(ctx, ERROR_INVALID_PARAMETER);
    }
    let words = if source_len == -1 {
        let mut words = ctx.memory.read_wstr(source.addr).into_vec();
        words.push(0);
        words
    } else {
        let Some(source) = ctx
            .memory
            .bytes
            .get(source.addr as usize..)
            .and_then(|b| b.get(..source_len as usize * 2))
        else {
            return conversion_error(ctx, ERROR_INVALID_PARAMETER);
        };
        source
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect()
    };
    let mut substituted = false;
    let bytes = if code_page == CP_UTF8 {
        if default_char.addr != 0 || used_default.addr != 0 {
            return conversion_error(ctx, ERROR_INVALID_PARAMETER);
        }
        match String::from_utf16(&words) {
            Ok(text) => text.into_bytes(),
            Err(_) if flags & 0x80 != 0 => {
                return conversion_error(ctx, ERROR_NO_UNICODE_TRANSLATION);
            }
            Err(_) => String::from_utf16_lossy(&words).into_bytes(),
        }
    } else if let Some(table) = single_byte_table(code_page) {
        let default = if default_char.addr == 0 {
            b'?'
        } else {
            ctx.memory.read(default_char.addr)
        };
        char::decode_utf16(words)
            .map(|value| {
                let byte = value.ok().and_then(|c| {
                    if c.is_ascii() {
                        Some(c as u8)
                    } else {
                        table
                            .iter()
                            .position(|&word| u32::from(word) == u32::from(c))
                            .map(|index| index as u8 + 128)
                    }
                });
                byte.unwrap_or_else(|| {
                    substituted = true;
                    default
                })
            })
            .collect()
    } else {
        return conversion_error(ctx, ERROR_INVALID_PARAMETER);
    };
    if dest_len != 0 {
        if (dest_len as usize) < bytes.len() {
            return conversion_error(ctx, ERROR_INSUFFICIENT_BUFFER);
        }
        if dest.addr < 0x1000 || dest.addr as usize + bytes.len() > ctx.memory.bytes.len() {
            return conversion_error(ctx, ERROR_INVALID_PARAMETER);
        }
        ctx.memory[dest.addr..][..bytes.len()].copy_from_slice(&bytes);
    }
    if used_default.addr != 0 {
        used_default.write(&mut ctx.memory, u32::from(substituted));
    }
    bytes.len() as i32
}

#[win32_derive::dllexport]
pub fn GetOEMCP(_ctx: &mut Context) -> u32 {
    437
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_windows_1252_with_the_terminator() {
        let mut ctx = Context {
            cpu: Default::default(),
            thread_handle: 0,
            thread_id: 1,
            memory: runtime::Memory::leak_new(0x4000),
            blocks: &[],
            cache: Default::default(),
            recent: [Context::return_from_x86; 4],
        };
        ctx.memory[0x1000..][..3].copy_from_slice(&[b'a', 0x80, 0]);
        assert_eq!(
            MultiByteToWideChar(&mut ctx, 1252, 0, Ptr::new(0x1000), -1, Ptr::new(0x2000), 3),
            3
        );
        assert_eq!(
            ctx.memory.read::<[u16; 3]>(0x2000),
            [b'a' as u16, 0x20ac, 0]
        );
        assert_eq!(
            WideCharToMultiByte(
                &mut ctx,
                0,
                0,
                Ptr::new(0x2000),
                -1,
                Ptr::new(0),
                0,
                Ptr::new(0),
                Ptr::new(0)
            ),
            3
        );
        assert_eq!(
            WideCharToMultiByte(
                &mut ctx,
                0,
                0,
                Ptr::new(0x2000),
                -1,
                Ptr::new(0x3000),
                3,
                Ptr::new(0),
                Ptr::new(0)
            ),
            3
        );
        assert_eq!(ctx.memory.read::<[u8; 3]>(0x3000), [b'a', 0x80, 0]);
    }
}
