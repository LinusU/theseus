//! Drive a program from another process, one JSON request per line on stdin
//! and one reply per line on stdout: `{"id", "method", "params"}` in,
//! `{"id", "result"}` or `{"id", "error"}` out.
//!
//! The guest only runs when asked to, and stops at the next frame it presents,
//! so its memory can be read while it holds still. Its clock stops with it.
//!
//! Methods:
//! - `open {root, reg?, overlay?, audio?}`: get ready to run in `root`, the
//!   directory that is the guest's C: drive. `reg` lists `.reg` files that seed
//!   the registry; `overlay` takes the guest's file writes and its registry
//!   changes (see `THESEUS_OVERLAY`), a temporary directory if not given;
//!   `audio: "device"` plays its sound.
//! - `run {seconds, until_present?}`: let the guest run for up to `seconds` of
//!   its own time, or until it presents a frame or reaches a breakpoint.
//!   Replies with `virtual_s`, `frames_presented`, `cursor {x, y, sets}` (where
//!   the cursor is, and how often the guest has put it somewhere itself) and
//!   `stop`: `"Halted"`, `{"Exited": {"code"}}`, `{"Breakpoint": {"addr"}}` or
//!   null.
//! - `breakpoint.add {addr}`, `breakpoint.remove {addr}`: stop the guest before
//!   the instruction at `addr`, which must have been translated with
//!   `tc --probe`.
//! - `regs.get`: the registers of the guest stopped at a breakpoint.
//! - `state`: `virtual_s`, `frames_presented`, and `halt`, why the guest stopped.
//! - `report`: the same, for keeping when the guest halts.
//! - `memory.read {addr, len}`: guest memory as `hex`.
//! - `memory.write {addr, hex}`: change guest memory.
//! - `input {events}`: queue `mouse_move {x, y}`, `mouse_button {button: 0 left,
//!   1 right, 2 middle, down}`, `wheel {delta}` and `key {vk, scan, extended, down}`.
//! - `screenshot`: the last presented frame, as `width`, `height` and RGBA
//!   pixels in `rgba_base64`.
//! - `shutdown`: end the process.

use std::{
    collections::BTreeSet,
    io::{BufRead, Write},
    sync::{Condvar, Mutex, MutexGuard},
    time::Duration,
};

use runtime::EXEData;
use serde_json::{Value, json};

enum Stop {
    Exited(u32),
    Halted(String),
}

#[derive(Default)]
struct Control {
    /// The guest may run (until its next frame, if `until_present`).
    running: bool,
    until_present: bool,
    frames: u64,
    /// The last presented frame: RGBA pixels, width, height.
    frame: Option<(Vec<u8>, u32, u32)>,
    stop: Option<Stop>,
    /// Instructions the guest stops before.
    breakpoints: BTreeSet<u32>,
    /// The breakpoint the guest is stopped at, until it runs again.
    at: Option<Break>,
}

struct Break {
    addr: u32,
    regs: Value,
    /// No `run` has said so yet.
    unreported: bool,
}

static CONTROL: Mutex<Control> = Mutex::new(Control {
    running: false,
    until_present: false,
    frames: 0,
    frame: None,
    stop: None,
    breakpoints: BTreeSet::new(),
    at: None,
});
static CHANGED: Condvar = Condvar::new();

fn control() -> MutexGuard<'static, Control> {
    CONTROL.lock().unwrap_or_else(|e| e.into_inner())
}

/// Hold the calling guest thread until the guest may run again. The guest's
/// clock stands still meanwhile.
fn hold(mut ctl: MutexGuard<'static, Control>) {
    if ctl.running && ctl.stop.is_none() {
        return;
    }
    host::control::pause_clock();
    CHANGED.notify_all();
    while !ctl.running || ctl.stop.is_some() {
        ctl = CHANGED.wait(ctl).unwrap_or_else(|e| e.into_inner());
    }
    host::control::resume_clock();
}

fn on_present(pixels: &[u8], width: u32, height: u32) {
    let mut ctl = control();
    ctl.frames += 1;
    match &mut ctl.frame {
        Some((buf, w, h)) => {
            buf.clear();
            buf.extend_from_slice(pixels);
            (*w, *h) = (width, height);
        }
        None => ctl.frame = Some((pixels.to_vec(), width, height)),
    }
    if ctl.until_present {
        ctl.running = false;
    }
    CHANGED.notify_all();
    hold(ctl);
}

fn on_probe(ctx: &mut runtime::Context, addr: u32) {
    let mut ctl = control();
    if !ctl.breakpoints.contains(&addr) {
        return;
    }
    let r = &ctx.cpu.regs;
    let regs = json!({
        "eax": r.eax, "ecx": r.ecx, "edx": r.edx, "ebx": r.ebx,
        "esp": r.esp, "ebp": r.ebp, "esi": r.esi, "edi": r.edi,
        "eip": addr,
    });
    ctl.at = Some(Break {
        addr,
        regs,
        unreported: true,
    });
    ctl.running = false;
    CHANGED.notify_all();
    hold(ctl);
}

/// The guest has stopped for good: hold this thread forever.
fn end(stop: Stop) -> ! {
    let mut ctl = control();
    if ctl.stop.is_none() {
        ctl.stop = Some(stop);
    }
    CHANGED.notify_all();
    loop {
        ctl = CHANGED.wait(ctl).unwrap_or_else(|e| e.into_inner());
    }
}

fn virtual_s() -> f64 {
    host::host().performance_counter() as f64 / 1e6
}

/// Serve requests on stdio for `exe`, which runs on the calling thread once
/// opened. `probes` are the instructions it was translated with `--probe` at,
/// the ones breakpoints can be put on. Does not return.
pub fn stdio(exe: &'static EXEData, probes: &'static [u32]) -> ! {
    let replies = reply_stream();
    let (opened_tx, opened_rx) = std::sync::mpsc::channel::<Value>();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<usize, String>>();
    std::thread::Builder::new()
        .name("serve".into())
        .spawn(move || serve(replies, probes, opened_tx, ready_rx))
        .unwrap();

    let params = opened_rx.recv().unwrap_or_else(|_| std::process::exit(0));
    if let Err(err) = configure(&params) {
        let _ = ready_tx.send(Err(err));
        loop {
            std::thread::park();
        }
    }
    let mut ctx = crate::load(exe);
    host::control::set_present_hook(Box::new(on_present));
    runtime::set_probe(on_probe);
    host::control::set_exit_hook(Box::new(|code| end(Stop::Exited(code))));
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        default_hook(info);
        let mut ctl = control();
        if ctl.stop.is_none() {
            ctl.stop = Some(Stop::Halted(info.to_string()));
        }
        CHANGED.notify_all();
    }));
    // The guest starts held, like at a frame, until the first `run`.
    let memory = ctx.memory.bytes.as_ptr() as usize;
    let _ = ready_tx.send(Ok(memory));
    hold(control());

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        crate::start(&mut ctx, exe);
    }));
    match result {
        Ok(()) => end(Stop::Exited(0)),
        Err(_) => end(Stop::Halted(String::new())),
    }
}

/// Set up the environment the host and winapi read as they start.
fn configure(params: &Value) -> Result<(), String> {
    if !params["restore"].is_null() {
        return Err("checkpoints are not supported".into());
    }
    let root = params["root"].as_str().ok_or("open: no root")?;
    std::env::set_current_dir(root).map_err(|e| format!("{root}: {e}"))?;
    // Safety: the only other thread is the one serving requests, which reads
    // no environment variables.
    unsafe {
        std::env::set_var("THESEUS_HEADLESS", "1");
        if params["audio"].as_str() == Some("device") {
            std::env::set_var("THESEUS_AUDIO", "device");
        }
        // Without an overlay of its own the guest writes to a passing one,
        // never to `root`.
        let overlay = match params["overlay"].as_str() {
            Some(overlay) => std::path::PathBuf::from(overlay),
            None => std::env::temp_dir().join(format!("theseus-overlay-{}", std::process::id())),
        };
        std::fs::create_dir_all(&overlay).map_err(|e| format!("{}: {e}", overlay.display()))?;
        std::env::set_var("THESEUS_OVERLAY", overlay.join("files"));
        std::env::set_var("THESEUS_REGISTRY_STATE", overlay.join("registry.reg"));
        let reg: Vec<&str> = params["reg"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        if !reg.is_empty() {
            // The registry reads one seed file, and skips the header lines of
            // the ones joined after the first.
            let mut seed = String::new();
            for path in reg {
                seed += &std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
                seed.push('\n');
            }
            let path =
                std::env::temp_dir().join(format!("theseus-seed-{}.reg", std::process::id()));
            std::fs::write(&path, seed).map_err(|e| format!("{}: {e}", path.display()))?;
            std::env::set_var("THESEUS_REGISTRY", path);
        }
    }
    Ok(())
}

/// Where replies go: the process's stdout as it was, which from here on is
/// stderr for everyone else, since the guest and the log write to stdout too.
fn reply_stream() -> std::fs::File {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    unsafe {
        use std::os::fd::FromRawFd;
        let out = libc::dup(1);
        assert!(out >= 0, "dup stdout");
        libc::dup2(2, 1);
        std::fs::File::from_raw_fd(out)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    compile_error!("serve needs a way to keep replies apart from the guest's output");
}

fn serve(
    mut stdout: std::fs::File,
    probes: &[u32],
    opened: std::sync::mpsc::Sender<Value>,
    ready: std::sync::mpsc::Receiver<Result<usize, String>>,
) {
    let mut opened = Some(opened);
    let mut memory: Option<usize> = None;
    let mut input = Input::default();
    let stdin = std::io::stdin();
    let mut stdout = std::io::BufWriter::new(&mut stdout);
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let Ok(req) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let id = req["id"].clone();
        let params = &req["params"];
        let result: Result<Value, String> = match req["method"].as_str().unwrap_or("") {
            "shutdown" => {
                crate::advapi32::save_state();
                std::process::exit(0);
            }
            "open" => match opened.take() {
                None => Err("already open".into()),
                Some(tx) => {
                    let _ = tx.send(params.clone());
                    match ready.recv() {
                        Ok(Ok(addr)) => {
                            memory = Some(addr);
                            Ok(json!({ "virtual_s": virtual_s() }))
                        }
                        Ok(Err(err)) => Err(err),
                        Err(_) => Err("the guest did not start".into()),
                    }
                }
            },
            _ if memory.is_none() => Err("not open".into()),
            "run" => Ok(run(
                params["seconds"].as_f64().unwrap_or(0.0),
                params["until_present"].as_bool().unwrap_or(false),
            )),
            "state" | "report" => Ok(state()),
            "memory.read" => read(memory.unwrap(), params),
            "memory.write" => write(memory.unwrap(), params),
            "breakpoint.add" => match params["addr"].as_u64().map(|a| a as u32) {
                Some(addr) if probes.contains(&addr) => {
                    control().breakpoints.insert(addr);
                    Ok(json!({}))
                }
                Some(addr) => Err(format!(
                    "breakpoint.add: {addr:#x} was not translated with --probe"
                )),
                None => Err("breakpoint.add: needs addr".into()),
            },
            "breakpoint.remove" => match params["addr"].as_u64() {
                Some(addr) => {
                    let removed = control().breakpoints.remove(&(addr as u32));
                    Ok(json!({ "removed": removed }))
                }
                None => Err("breakpoint.remove: needs addr".into()),
            },
            "regs.get" => match &control().at {
                Some(at) => Ok(json!({ "regs": at.regs })),
                None => Err("regs.get: the guest is not at a breakpoint".into()),
            },
            "input" => {
                for event in params["events"].as_array().into_iter().flatten() {
                    input.deliver(event);
                }
                Ok(json!({}))
            }
            "screenshot" => match &control().frame {
                Some((pixels, w, h)) => Ok(json!({
                    "width": w,
                    "height": h,
                    "rgba_base64": base64(pixels),
                })),
                None => Err("no frame presented yet".into()),
            },
            method => Err(format!("unknown method {method:?}")),
        };
        let reply = match result {
            Ok(result) => json!({ "id": id, "result": result }),
            Err(err) => json!({ "id": id, "error": err }),
        };
        if writeln!(stdout, "{reply}")
            .and_then(|_| stdout.flush())
            .is_err()
        {
            break;
        }
    }
    // Whoever drove us is gone.
    crate::advapi32::save_state();
    std::process::exit(0);
}

fn run(seconds: f64, until_present: bool) -> Value {
    let deadline = virtual_s() + seconds;
    let mut ctl = control();
    let frames = ctl.frames;
    // The guest went on after the last run to a breakpoint: that is where this
    // one stops.
    if !ctl.at.as_ref().is_some_and(|at| at.unreported) {
        ctl.at = None;
        ctl.running = true;
        ctl.until_present = until_present;
        CHANGED.notify_all();
    }
    loop {
        if ctl.stop.is_some() || ctl.at.is_some() || (until_present && ctl.frames != frames) {
            break;
        }
        let left = deadline - virtual_s();
        if left <= 0.0 {
            break;
        }
        ctl = CHANGED
            .wait_timeout(ctl, Duration::from_secs_f64(left.min(0.05)))
            .unwrap_or_else(|e| e.into_inner())
            .0;
    }
    // Out of time without a frame: the guest holds at its next one.
    ctl.running = false;
    ctl.until_present = true;
    let ctl = &mut *ctl;
    let stop = match (&ctl.stop, &mut ctl.at) {
        (Some(Stop::Exited(code)), _) => json!({ "Exited": { "code": code } }),
        (Some(Stop::Halted(_)), _) => json!("Halted"),
        (None, Some(at)) => {
            at.unreported = false;
            json!({ "Breakpoint": { "addr": at.addr } })
        }
        (None, None) => Value::Null,
    };
    let (x, y, sets) = crate::user32::cursor();
    json!({
        "virtual_s": virtual_s(),
        "frames_presented": ctl.frames,
        "stop": stop,
        "cursor": { "x": x, "y": y, "sets": sets },
    })
}

fn state() -> Value {
    let ctl = control();
    let halt = match &ctl.stop {
        Some(Stop::Halted(why)) => json!(why),
        _ => Value::Null,
    };
    json!({ "virtual_s": virtual_s(), "frames_presented": ctl.frames, "halt": halt })
}

fn read(memory: usize, params: &Value) -> Result<Value, String> {
    let (Some(addr), Some(len)) = (params["addr"].as_u64(), params["len"].as_u64()) else {
        return Err("memory.read: needs addr and len".into());
    };
    let size = crate::guest_memory_size() as u64;
    if addr.checked_add(len).is_none_or(|end| end > size) {
        return Err(format!(
            "memory.read: {addr:#x}+{len:#x} is outside guest memory"
        ));
    }
    let mut bytes = vec![0u8; len as usize];
    // Safety: in bounds of the guest memory, which lives for the process. The
    // guest may be writing it meanwhile from a thread of its own; the bytes
    // are then whatever they were, as on a real machine.
    unsafe {
        std::ptr::copy_nonoverlapping(
            (memory + addr as usize) as *const u8,
            bytes.as_mut_ptr(),
            bytes.len(),
        );
    }
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let hex: String = bytes
        .iter()
        .flat_map(|b| {
            [
                HEX[(b >> 4) as usize] as char,
                HEX[(b & 15) as usize] as char,
            ]
        })
        .collect();
    Ok(json!({ "hex": hex }))
}

fn write(memory: usize, params: &Value) -> Result<Value, String> {
    let (Some(addr), Some(hex)) = (params["addr"].as_u64(), params["hex"].as_str()) else {
        return Err("memory.write: needs addr and hex".into());
    };
    let digit = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let bytes = hex
        .as_bytes()
        .chunks(2)
        .map(|pair| match pair {
            [hi, lo] => Some(digit(*hi)? << 4 | digit(*lo)?),
            _ => None,
        })
        .collect::<Option<Vec<u8>>>()
        .ok_or("memory.write: hex is not whole bytes of hex digits")?;
    let size = crate::guest_memory_size() as u64;
    if addr
        .checked_add(bytes.len() as u64)
        .is_none_or(|end| end > size)
    {
        return Err(format!(
            "memory.write: {addr:#x}+{:#x} is outside guest memory",
            bytes.len()
        ));
    }
    // Safety: as in `read`.
    unsafe {
        std::ptr::copy_nonoverlapping(
            bytes.as_ptr(),
            (memory + addr as usize) as *mut u8,
            bytes.len(),
        );
    }
    Ok(json!({ "written": bytes.len() }))
}

fn base64(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(TABLE[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Turns protocol input events into host messages, keeping the mouse state
/// that button and wheel events leave out.
#[derive(Default)]
struct Input {
    x: u32,
    y: u32,
    buttons: host::MouseButton,
}

impl Input {
    fn mouse(&self, button: host::MouseButton) -> host::MouseMessage {
        host::MouseMessage {
            x: self.x,
            y: self.y,
            button,
            buttons: self.buttons,
        }
    }

    fn deliver(&mut self, event: &Value) {
        let num = |key: &str| event[key].as_i64().unwrap_or(0);
        let down = event["down"].as_bool().unwrap_or(false);
        let message = match event["type"].as_str().unwrap_or("") {
            "mouse_move" => {
                (self.x, self.y) = (num("x").max(0) as u32, num("y").max(0) as u32);
                host::Message::MouseMove(self.mouse(host::MouseButton::empty()))
            }
            "mouse_button" => {
                let button = match num("button") {
                    0 => host::MouseButton::Left,
                    1 => host::MouseButton::Right,
                    2 => host::MouseButton::Middle,
                    _ => return,
                };
                self.buttons.set(button, down);
                match down {
                    true => host::Message::MouseDown(self.mouse(button)),
                    false => host::Message::MouseUp(self.mouse(button)),
                }
            }
            "wheel" => host::Message::MouseWheel(
                self.mouse(host::MouseButton::empty()),
                num("delta").clamp(i16::MIN as i64, i16::MAX as i64) as i16,
            ),
            "key" => {
                let scancode = num("scan") as u8;
                let extended = event["extended"].as_bool().unwrap_or(false);
                // The host speaks the side-specific codes of the modifiers.
                let vkey = match num("vk") as u8 {
                    0x10 if scancode == 0x36 => 0xa1,
                    0x10 => 0xa0,
                    0x11 => 0xa2 + extended as u8,
                    0x12 => 0xa4 + extended as u8,
                    vk => vk,
                };
                let key = host::KeyMessage {
                    scancode,
                    vkey,
                    extended,
                    repeat: false,
                };
                match down {
                    true => host::Message::KeyDown(key),
                    false => host::Message::KeyUp(key),
                }
            }
            _ => return,
        };
        host::control::inject(message);
    }
}
