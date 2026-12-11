use runtime::Context;

#[win32_derive::dllexport]
pub fn GetTickCount(_ctx: &mut Context) -> u32 {
    host::host().time()
}

#[win32_derive::dllexport]
pub fn Sleep(_ctx: &mut Context, dwMilliseconds: u32) {
    std::thread::sleep(std::time::Duration::from_millis(dwMilliseconds as u64));
}

#[win32_derive::dllexport]
pub fn GetTimeZoneInformation(ctx: &mut Context, lpTimeZoneInformation: crate::Ptr<u8>) -> u32 /* TIME_ZONE_ID */
{
    // TIME_ZONE_INFORMATION is 172 bytes; report UTC by zeroing it.
    ctx.memory[lpTimeZoneInformation.addr..][..172].fill(0);
    0 // TIME_ZONE_ID_UNKNOWN
}

#[win32_derive::dllexport]
pub fn FileTimeToLocalFileTime(
    ctx: &mut Context,
    lpFileTime: crate::Ptr<u64>,
    lpLocalFileTime: crate::Ptr<u64>,
) -> bool {
    let time = lpFileTime.read(&ctx.memory).unwrap_or(0);
    lpLocalFileTime.write(&mut ctx.memory, time).is_some()
}

const FIRST_YEAR: u64 = 1601;
// The signed FILETIME limit falls partway through this calendar year.
const LAST_YEAR: u64 = 30_828;
const TICKS_PER_MILLISECOND: u64 = 10_000;
const MILLIS_PER_DAY: u64 = 86_400_000;

fn days_before_year(year: u64) -> u64 {
    let completed = year - 1;
    completed * 365 + completed / 4 - completed / 100 + completed / 400
}

fn month_lengths(year: u64) -> [u64; 12] {
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    [
        31,
        28 + u64::from(leap),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ]
}

pub(super) fn filetime_from_calendar(fields: [u16; 8]) -> Option<u64> {
    let [year, month, _, day, hour, minute, second, millis] = fields.map(u64::from);
    if !(FIRST_YEAR..=LAST_YEAR).contains(&year)
        || !(1..=12).contains(&month)
        || hour >= 24
        || minute >= 60
        || second >= 60
        || millis >= 1000
    {
        return None;
    }
    let months = month_lengths(year);
    let month_index = month as usize - 1;
    if !(1..=months[month_index]).contains(&day) {
        return None;
    }
    let days = days_before_year(year) - days_before_year(FIRST_YEAR)
        + months[..month_index].iter().sum::<u64>()
        + day
        - 1;
    let ms = days * MILLIS_PER_DAY + ((hour * 60 + minute) * 60 + second) * 1000 + millis;
    let time = ms * TICKS_PER_MILLISECOND;
    (time <= i64::MAX as u64).then_some(time)
}

pub(super) fn calendar_from_filetime(time: u64) -> Option<[u16; 8]> {
    if time > i64::MAX as u64 {
        return None;
    }
    let ms = time / TICKS_PER_MILLISECOND;
    let days = ms / MILLIS_PER_DAY;
    let absolute_days = days + days_before_year(FIRST_YEAR);
    let mut year = FIRST_YEAR;
    let mut next = LAST_YEAR + 1;
    while next - year > 1 {
        let middle = year + (next - year) / 2;
        if days_before_year(middle) <= absolute_days {
            year = middle;
        } else {
            next = middle;
        }
    }
    let mut day = absolute_days - days_before_year(year);
    let mut month = 1;
    for length in month_lengths(year) {
        if day < length {
            break;
        }
        month += 1;
        day -= length;
    }
    let seconds = (ms % MILLIS_PER_DAY) / 1000;
    Some(
        [
            year,
            month,
            (days + 1) % 7,
            day + 1,
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60,
            ms % 1000,
        ]
        .map(|field| field as u16),
    )
}

#[win32_derive::dllexport]
pub fn FileTimeToSystemTime(
    ctx: &mut Context,
    file: crate::Ptr<u64>,
    system: crate::Ptr<[u16; 8]>,
) -> bool {
    if let Some(fields) = file.read(&ctx.memory).and_then(calendar_from_filetime)
        && system.write(&mut ctx.memory, fields).is_some()
    {
        return true;
    }
    super::SetLastError(ctx, 87);
    false
}

#[win32_derive::dllexport]
pub fn FileTimeToDosDateTime(
    ctx: &mut Context,
    file: crate::Ptr<u64>,
    date: crate::Ptr<u16>,
    time: crate::Ptr<u16>,
) -> bool {
    let fits = |address: u32, length: usize| {
        address >= 0x1000 && (address as usize).saturating_add(length) <= ctx.memory.bytes.len()
    };
    if fits(file.addr, 8)
        && fits(date.addr, 2)
        && fits(time.addr, 2)
        && let Some([year, month, _, day, hour, minute, second, _]) =
            file.read(&ctx.memory).and_then(calendar_from_filetime)
        && (1980..=2107).contains(&year)
    {
        let dos_date = (year - 1980) << 9 | month << 5 | day;
        let dos_time = hour << 11 | minute << 5 | second / 2;
        date.write(&mut ctx.memory, dos_date);
        time.write(&mut ctx.memory, dos_time);
        return true;
    }
    super::SetLastError(ctx, 87);
    false
}

#[win32_derive::dllexport]
pub fn SystemTimeToFileTime(
    ctx: &mut Context,
    system: crate::Ptr<[u16; 8]>,
    file: crate::Ptr<u64>,
) -> bool {
    if let Some(time) = system.read(&ctx.memory).and_then(filetime_from_calendar)
        && file.write(&mut ctx.memory, time).is_some()
    {
        return true;
    }
    super::SetLastError(ctx, 87);
    false
}

#[win32_derive::dllexport]
pub fn GetSystemTimeAsFileTime(ctx: &mut Context, file_time: crate::Ptr<u64>) {
    let time = filetime_from_host(std::time::SystemTime::now());
    file_time.write(&mut ctx.memory, time);
}

#[win32_derive::dllexport]
pub fn GetSystemTime(ctx: &mut Context, output: crate::Ptr<[u16; 8]>) {
    let time = filetime_from_host(std::time::SystemTime::now());
    if let Some(fields) = calendar_from_filetime(time) {
        let _ = output.write(&mut ctx.memory, fields);
    }
}

#[win32_derive::dllexport]
pub fn GetLocalTime(ctx: &mut Context, output: crate::Ptr<[u16; 8]>) {
    // The guest time zone is UTC.
    GetSystemTime(ctx, output);
}

#[win32_derive::dllexport]
pub fn QueryPerformanceCounter(ctx: &mut Context, counter: crate::Ptr<u64>) -> bool {
    counter
        .write(&mut ctx.memory, host::host().performance_counter())
        .is_some()
}

#[win32_derive::dllexport]
pub fn QueryPerformanceFrequency(ctx: &mut Context, frequency: crate::Ptr<u64>) -> bool {
    // Both host backends return a monotonic counter in microseconds.
    frequency.write(&mut ctx.memory, 1_000_000).is_some()
}

// FILETIME counts 100 ns units since 1601-01-01 UTC.
pub(super) fn filetime_from_host(time: std::time::SystemTime) -> u64 {
    let offset = match time.duration_since(std::time::UNIX_EPOCH) {
        Ok(elapsed) => elapsed.as_nanos() as i128,
        Err(earlier) => -(earlier.duration().as_nanos() as i128),
    };
    (offset.div_euclid(100) + 116_444_736_000_000_000).clamp(0, i128::from(u64::MAX)) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_times_round_trip_gregorian_dates() {
        assert_eq!(calendar_from_filetime(0), Some([1601, 1, 1, 1, 0, 0, 0, 0]));
        let unix_epoch = 116_444_736_000_000_000;
        assert_eq!(
            calendar_from_filetime(unix_epoch),
            Some([1970, 1, 4, 1, 0, 0, 0, 0])
        );
        assert_eq!(
            filetime_from_calendar([1970, 1, 0, 1, 0, 0, 0, 0]),
            Some(unix_epoch)
        );
        let leap = [2000, 2, 2, 29, 23, 59, 59, 999];
        assert_eq!(
            filetime_from_calendar(leap).and_then(calendar_from_filetime),
            Some(leap)
        );
        assert_eq!(filetime_from_calendar([1900, 2, 0, 29, 0, 0, 0, 0]), None);
        let last = i64::MAX as u64;
        let last_millisecond = last - last % TICKS_PER_MILLISECOND;
        assert_eq!(
            calendar_from_filetime(last).and_then(filetime_from_calendar),
            Some(last_millisecond)
        );
        assert_eq!(calendar_from_filetime(1 << 63), None);
    }
}

/// Format a SYSTEMTIME (or now, if `time` is null) with a Windows date or
/// time picture such as "dd/MM/yyyy" or "HH:mm:ss", in English.
fn format_time(ctx: &mut Context, time: crate::Ptr<[u16; 8]>, picture: &str) -> String {
    let fields = if time.addr != 0 {
        time.read(&ctx.memory).unwrap_or_default()
    } else {
        calendar_from_filetime(filetime_from_host(std::time::SystemTime::now())).unwrap_or_default()
    };
    let [year, month, weekday, day, hour, minute, second, _] = fields.map(u32::from);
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
    const DAYS: [&str; 7] = [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ];
    let month_name = MONTHS[(month.clamp(1, 12) - 1) as usize];
    let day_name = DAYS[(weekday % 7) as usize];
    let hour12 = if hour % 12 == 0 { 12 } else { hour % 12 };
    let mut out = String::new();
    let chars: Vec<char> = picture.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\'' {
            let end = chars[i + 1..]
                .iter()
                .position(|&c| c == '\'')
                .map_or(chars.len(), |p| i + 1 + p);
            out.extend(&chars[i + 1..end]);
            i = end + 1;
            continue;
        }
        let run = chars[i..].iter().take_while(|&&r| r == c).count();
        let n = run;
        i += run;
        match (c, n) {
            ('d', 1) => out += &day.to_string(),
            ('d', 2) => out += &format!("{day:02}"),
            ('d', 3) => out += &day_name[..3],
            ('d', _) => out += day_name,
            ('M', 1) => out += &month.to_string(),
            ('M', 2) => out += &format!("{month:02}"),
            ('M', 3) => out += &month_name[..3],
            ('M', _) => out += month_name,
            ('y', 1) => out += &(year % 100).to_string(),
            ('y', 2) => out += &format!("{:02}", year % 100),
            ('y', _) => out += &year.to_string(),
            ('g', _) => out += "A.D.",
            ('h', 1) => out += &hour12.to_string(),
            ('h', _) => out += &format!("{hour12:02}"),
            ('H', 1) => out += &hour.to_string(),
            ('H', _) => out += &format!("{hour:02}"),
            ('m', 1) => out += &minute.to_string(),
            ('m', _) => out += &format!("{minute:02}"),
            ('s', 1) => out += &second.to_string(),
            ('s', _) => out += &format!("{second:02}"),
            ('t', 1) => out += if hour < 12 { "A" } else { "P" },
            ('t', _) => out += if hour < 12 { "AM" } else { "PM" },
            _ => out.extend(std::iter::repeat_n(c, n)),
        }
    }
    out
}

/// Write `text` for a Get*FormatA caller: its length with the NUL, or the
/// length it needs when `size` is 0.
fn put_formatted(ctx: &mut Context, out: crate::Ptr<u8>, size: u32, text: &str) -> u32 {
    let len = text.len() as u32 + 1;
    if size == 0 {
        return len;
    }
    if size < len {
        super::SetLastError(ctx, 122); // ERROR_INSUFFICIENT_BUFFER
        return 0;
    }
    ctx.memory[out.addr..][..text.len()].copy_from_slice(text.as_bytes());
    ctx.memory.write::<u8>(out.addr + text.len() as u32, 0);
    len
}

#[win32_derive::dllexport]
pub fn GetDateFormatA(
    ctx: &mut Context,
    _Locale: u32,
    dwFlags: u32,
    lpDate: crate::Ptr<[u16; 8]>,
    lpFormat: crate::Ptr<u8>,
    lpDateStr: crate::Ptr<u8>,
    cchDate: u32,
) -> u32 {
    const DATE_LONGDATE: u32 = 2;
    let picture = if lpFormat.addr != 0 {
        ctx.memory.read_str(lpFormat.addr)
    } else if dwFlags & DATE_LONGDATE != 0 {
        "dddd, MMMM dd, yyyy".into()
    } else {
        "M/d/yyyy".into()
    };
    let text = format_time(ctx, lpDate, &picture);
    put_formatted(ctx, lpDateStr, cchDate, &text)
}

#[win32_derive::dllexport]
pub fn GetTimeFormatA(
    ctx: &mut Context,
    _Locale: u32,
    dwFlags: u32,
    lpTime: crate::Ptr<[u16; 8]>,
    lpFormat: crate::Ptr<u8>,
    lpTimeStr: crate::Ptr<u8>,
    cchTime: u32,
) -> u32 {
    const TIME_NOSECONDS: u32 = 2;
    let picture = if lpFormat.addr != 0 {
        ctx.memory.read_str(lpFormat.addr)
    } else if dwFlags & TIME_NOSECONDS != 0 {
        "h:mm tt".into()
    } else {
        "h:mm:ss tt".into()
    };
    let text = format_time(ctx, lpTime, &picture);
    put_formatted(ctx, lpTimeStr, cchTime, &text)
}
