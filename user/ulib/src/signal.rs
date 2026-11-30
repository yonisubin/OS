//! Signal handling.

use crate::sys;
use abi::signal::*;

core::arch::global_asm!(
    r#"
    .section .text
    .globl __ulib_sigreturn
__ulib_sigreturn:
    li      a7, 139
    ecall
    "#
);

extern "C" {
    fn __ulib_sigreturn();
}

pub enum Handler {
    Default,
    Ignore,
    Func(extern "C" fn(u32)),
}

/// Installs a handler for `sig`.
pub fn signal(sig: u32, handler: Handler) -> sys::SysResult<()> {
    let h = match handler {
        Handler::Default => SIG_DFL,
        Handler::Ignore => SIG_IGN,
        Handler::Func(f) => f as usize,
    };
    let act = SigAction {
        handler: h,
        flags: SA_RESTORER | SA_RESTART,
        restorer: __ulib_sigreturn as *const () as usize,
        mask: 0,
    };
    sys::rt_sigaction(sig, Some(&act), None)
}

pub fn block(mask: u32) -> sys::SysResult<u32> {
    sys::rt_sigprocmask(SIG_BLOCK, Some(mask))
}

pub fn unblock(mask: u32) -> sys::SysResult<u32> {
    sys::rt_sigprocmask(SIG_UNBLOCK, Some(mask))
}

pub fn set_mask(mask: u32) -> sys::SysResult<u32> {
    sys::rt_sigprocmask(SIG_SETMASK, Some(mask))
}

pub const fn bit(sig: u32) -> u32 {
    1 << (sig - 1)
}
