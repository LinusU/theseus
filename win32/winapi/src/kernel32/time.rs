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

#[win32_derive::dllexport]
pub fn FileTimeToSystemTime(
    ctx: &mut Context,
    _lpFileTime: crate::Ptr<u64>,
    lpSystemTime: crate::Ptr<u8>,
) -> bool {
    // SYSTEMTIME is 16 bytes; the game only shows these values incidentally.
    ctx.memory[lpSystemTime.addr..][..16].fill(0);
    true
}

#[win32_derive::dllexport]
pub fn GetSystemTimeAsFileTime(ctx: &mut Context, file_time: crate::Ptr<u64>) {
    let time = filetime_from_host(std::time::SystemTime::now());
    file_time.write(&mut ctx.memory, time);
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
