//! Minimal Supervisor Binary Interface (SBI) calls to OpenSBI.

use core::arch::asm;

const EID_BASE: usize = 0x10;
const EID_DBCN: usize = 0x4442_434E; // Debug Console
const EID_SRST: usize = 0x5352_5354; // System Reset
const EID_TIME: usize = 0x5449_4D45; // Timer
const EID_LEGACY_SET_TIMER: usize = 0x00;
const EID_LEGACY_GETCHAR: usize = 0x02;
const EID_LEGACY_PUTCHAR: usize = 0x01;
const EID_LEGACY_SHUTDOWN: usize = 0x08;

struct SbiRet {
    error: isize,
    value: usize,
}

#[inline(always)]
fn call(eid: usize, fid: usize, a0: usize, a1: usize, a2: usize) -> SbiRet {
    let (error, value);
    // SAFETY: `ecall` traps into M-mode firmware, which follows the SBI
    // calling convention and only clobbers a0/a1.
    unsafe {
        asm!(
            "ecall",
            inlateout("a0") a0 => error,
            inlateout("a1") a1 => value,
            in("a2") a2,
            in("a6") fid,
            in("a7") eid,
            options(nostack)
        );
    }
    SbiRet { error, value }
}

#[inline(always)]
fn legacy_call(eid: usize, a0: usize) -> isize {
    let ret;
    // SAFETY: as above, legacy SBI v0.1 calling convention.
    unsafe {
        asm!("ecall", inlateout("a0") a0 => ret, in("a7") eid, options(nostack));
    }
    ret
}

/// Returns the SBI specification version, or `None` for legacy firmware.
pub fn spec_version() -> Option<(usize, usize)> {
    let r = call(EID_BASE, 0, 0, 0, 0);
    if r.error != 0 {
        return None;
    }
    Some(((r.value >> 24) & 0x7f, r.value & 0x00ff_ffff))
}

fn probe(eid: usize) -> bool {
    let r = call(EID_BASE, 3, eid, 0, 0);
    r.error == 0 && r.value != 0
}

/// Writes one byte to the firmware debug console.
pub fn console_putchar(byte: u8) {
    use core::sync::atomic::{AtomicU8, Ordering};
    // 0 = unknown, 1 = DBCN available, 2 = legacy only.
    static MODE: AtomicU8 = AtomicU8::new(0);
    let mut mode = MODE.load(Ordering::Relaxed);
    if mode == 0 {
        mode = if probe(EID_DBCN) { 1 } else { 2 };
        MODE.store(mode, Ordering::Relaxed);
    }
    if mode == 1 {
        call(EID_DBCN, 2, byte as usize, 0, 0); // sbi_debug_console_write_byte
    } else {
        legacy_call(EID_LEGACY_PUTCHAR, byte as usize);
    }
}

/// Powers the machine off. `failure` reports a system failure to the
/// platform (QEMU then exits with a non-zero status where supported).
pub fn shutdown(failure: bool) -> ! {
    let reason = if failure { 1 } else { 0 };
    call(EID_SRST, 0, 0, reason, 0); // reset_type = shutdown
    legacy_call(EID_LEGACY_SHUTDOWN, 0);
    loop {
        // SAFETY: waiting for an interrupt has no memory effects.
        unsafe { asm!("wfi") };
    }
}

/// Programs the next timer interrupt at absolute `time` value `stime`.
pub fn set_timer(stime: u64) {
    let lo = stime as usize;
    let hi = (stime >> 32) as usize;
    let r = call(EID_TIME, 0, lo, hi, 0);
    if r.error != 0 {
        // SAFETY: legacy SBI v0.1 set_timer takes the 64-bit value in a0/a1.
        unsafe {
            asm!("ecall", inlateout("a0") lo => _, in("a1") hi,
                 in("a7") EID_LEGACY_SET_TIMER, options(nostack));
        }
    }
}

/// Reads one byte from the firmware console, if available.
#[allow(dead_code)]
pub fn console_getchar() -> Option<u8> {
    let r = legacy_call(EID_LEGACY_GETCHAR, 0);
    if r < 0 {
        None
    } else {
        Some(r as u8)
    }
}

/// Reboots the machine.
pub fn reboot() -> ! {
    call(EID_SRST, 0, 1, 0, 0); // reset_type = cold reboot
    shutdown(false)
}
