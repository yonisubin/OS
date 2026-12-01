//! WebAssembly interface of rux-emu (plain C ABI, no bindings generator).
//!
//! JavaScript copies inputs into buffers obtained from `wasm_alloc`, then
//! drives the machine with `machine_run` and reads output and dirty disk
//! sectors from linear memory. See `web/worker.js`.

mod webnet;

use rux_emu_core::netgw::Event;
use rux_emu_core::{Config, Machine, RunState};
use std::cell::RefCell;

/// Connects a new machine's network card to the browser backend.
fn attach_net(m: &mut Machine) {
    let net = webnet::NET.with(|n| n.clone());
    m.set_net_backend(Box::new(webnet::WebBackend(net)));
}

struct State {
    machine: Option<Machine>,
    kernel: Vec<u8>,
    bootargs: String,
    ram_mb: u32,
    output: Vec<u8>,
    dirty: Vec<u32>,
    wake_at_ms: f64,
}

thread_local! {
    static STATE: RefCell<State> = const { RefCell::new(State {
        machine: None,
        kernel: Vec::new(),
        bootargs: String::new(),
        ram_mb: 64,
        output: Vec::new(),
        dirty: Vec::new(),
        wake_at_ms: 0.0,
    }) };
}

/// Allocates `len` bytes for JavaScript to fill.
#[no_mangle]
pub extern "C" fn wasm_alloc(len: usize) -> *mut u8 {
    let mut v = vec![0u8; len.max(1)];
    let p = v.as_mut_ptr();
    std::mem::forget(v);
    p
}

/// Frees a buffer from `wasm_alloc`.
///
/// # Safety
/// `ptr`/`len` must come from `wasm_alloc` and not be used afterwards.
#[no_mangle]
pub unsafe extern "C" fn wasm_free(ptr: *mut u8, len: usize) {
    // SAFETY: reconstructs the Vec leaked by `wasm_alloc`.
    drop(unsafe { Vec::from_raw_parts(ptr, len.max(1), len.max(1)) });
}

/// # Safety
/// `ptr` must point to `len` readable bytes (or be null with `len == 0`).
unsafe fn bytes(ptr: *const u8, len: usize) -> Vec<u8> {
    if len == 0 {
        return Vec::new();
    }
    // SAFETY: guaranteed by the caller.
    unsafe { std::slice::from_raw_parts(ptr, len).to_vec() }
}

/// Creates the machine. Returns 1 on success, 0 if the kernel is invalid.
///
/// # Safety
/// The pointers must describe readable buffers of the given lengths.
#[no_mangle]
pub unsafe extern "C" fn machine_new(
    kernel: *const u8,
    kernel_len: usize,
    disk: *const u8,
    disk_len: usize,
    args: *const u8,
    args_len: usize,
    ram_mb: u32,
) -> u32 {
    // SAFETY: forwarded from the caller.
    let (kernel, disk, args) = unsafe {
        (
            bytes(kernel, kernel_len),
            bytes(disk, disk_len),
            bytes(args, args_len),
        )
    };
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.kernel = kernel;
        s.bootargs = String::from_utf8_lossy(&args).into_owned();
        s.ram_mb = ram_mb;
        let cfg = Config {
            kernel: s.kernel.clone(),
            disk: (!disk.is_empty()).then_some(disk),
            bootargs: s.bootargs.clone(),
            ram_mb,
            net: true,
        };
        match Machine::new(&cfg) {
            Ok(mut m) => {
                attach_net(&mut m);
                s.machine = Some(m);
                1
            }
            Err(_) => 0,
        }
    })
}

/// Restarts the machine (same kernel and disk), optionally with new boot
/// arguments (`args_len == 0` keeps the old ones).
///
/// # Safety
/// `args` must point to `args_len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn machine_reboot(args: *const u8, args_len: usize) -> u32 {
    // SAFETY: forwarded from the caller.
    let args = unsafe { bytes(args, args_len) };
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if !args.is_empty() {
            s.bootargs = String::from_utf8_lossy(&args).into_owned();
        }
        let disk = s
            .machine
            .as_ref()
            .map(|m| m.disk().to_vec())
            .filter(|d| !d.is_empty());
        let cfg = Config {
            kernel: s.kernel.clone(),
            disk,
            bootargs: s.bootargs.clone(),
            ram_mb: s.ram_mb,
            net: true,
        };
        match Machine::new(&cfg) {
            Ok(mut m) => {
                attach_net(&mut m);
                s.machine = Some(m);
                1
            }
            Err(_) => 0,
        }
    })
}

/// Runs up to `budget` instructions. Returns 0 = running, 1 = idle (see
/// `machine_wake_at`), 2 = powered off, 3 = reboot requested.
#[no_mangle]
pub extern "C" fn machine_run(budget: u32, mono_ms: f64, real_ms: f64) -> u32 {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let s = &mut *s;
        let Some(m) = s.machine.as_mut() else {
            return 2;
        };
        let state = m.run(
            budget as u64,
            (mono_ms * 1e6) as u64,
            (real_ms * 1e6) as u64,
        );
        s.output.extend(m.take_output());
        s.dirty
            .extend(m.take_dirty_sectors().into_iter().map(|x| x as u32));
        match state {
            RunState::Running => 0,
            RunState::Idle { wake_at_ns } => {
                s.wake_at_ms = wake_at_ns as f64 / 1e6;
                1
            }
            RunState::PowerOff => 2,
            RunState::Reboot => 3,
        }
    })
}

/// Monotonic time (ms) at which an idle machine wants to run again.
#[no_mangle]
pub extern "C" fn machine_wake_at() -> f64 {
    STATE.with(|s| s.borrow().wake_at_ms)
}

/// Queues keyboard input.
///
/// # Safety
/// `ptr` must point to `len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn machine_input(ptr: *const u8, len: usize) {
    // SAFETY: forwarded from the caller.
    let b = unsafe { bytes(ptr, len) };
    STATE.with(|s| {
        if let Some(m) = s.borrow_mut().machine.as_mut() {
            m.push_input(&b);
        }
    });
}

/// Moves pending console output into the output buffer; returns its length.
/// Read it at `output_ptr()`, then call `output_clear()`.
#[no_mangle]
pub extern "C" fn output_len() -> usize {
    STATE.with(|s| s.borrow().output.len())
}

#[no_mangle]
pub extern "C" fn output_ptr() -> *const u8 {
    STATE.with(|s| s.borrow().output.as_ptr())
}

#[no_mangle]
pub extern "C" fn output_clear() {
    STATE.with(|s| s.borrow_mut().output.clear());
}

/// Number of dirty 512-byte sectors (list at `dirty_ptr()` as u32s).
#[no_mangle]
pub extern "C" fn dirty_len() -> usize {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.dirty.sort_unstable();
        s.dirty.dedup();
        s.dirty.len()
    })
}

#[no_mangle]
pub extern "C" fn dirty_ptr() -> *const u32 {
    STATE.with(|s| s.borrow().dirty.as_ptr())
}

#[no_mangle]
pub extern "C" fn dirty_clear() {
    STATE.with(|s| s.borrow_mut().dirty.clear());
}

/// Pointer to the disk contents (valid until the next call that may
/// allocate).
#[no_mangle]
pub extern "C" fn disk_ptr() -> *const u8 {
    STATE.with(|s| {
        s.borrow()
            .machine
            .as_ref()
            .map_or(std::ptr::null(), |m| m.disk().as_ptr())
    })
}

#[no_mangle]
pub extern "C" fn disk_len() -> usize {
    STATE.with(|s| s.borrow().machine.as_ref().map_or(0, |m| m.disk().len()))
}

// ---- the browser network backend (see webnet.rs) ----

/// Takes the next HTTP request for `fetch`: returns its id (0: none) and
/// leaves it serialized at `net_request_ptr`/`net_request_len`.
#[no_mangle]
pub extern "C" fn net_next_request() -> u32 {
    webnet::NET.with(|n| {
        let mut n = n.borrow_mut();
        match n.pending.pop_front() {
            Some((id, r)) => {
                n.current = webnet::serialize(&r);
                id as u32
            }
            None => 0,
        }
    })
}

#[no_mangle]
pub extern "C" fn net_request_ptr() -> *const u8 {
    webnet::NET.with(|n| n.borrow().current.as_ptr())
}

#[no_mangle]
pub extern "C" fn net_request_len() -> usize {
    webnet::NET.with(|n| n.borrow().current.len())
}

/// Delivers the response to request `id`. `meta` holds the reason phrase
/// and the headers (see `webnet::response`).
///
/// # Safety
/// The pointers must describe readable buffers of the given lengths.
#[no_mangle]
pub unsafe extern "C" fn net_response(
    id: u32,
    status: u32,
    meta: *const u8,
    meta_len: usize,
    body: *const u8,
    body_len: usize,
) {
    // SAFETY: forwarded from the caller.
    let (meta, body) = unsafe { (bytes(meta, meta_len), bytes(body, body_len)) };
    let r = webnet::response(status, &meta, body);
    webnet::NET.with(|n| n.borrow_mut().events.push(Event::Http(id as u64, r)));
}
