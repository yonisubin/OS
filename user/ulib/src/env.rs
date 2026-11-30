//! Program arguments and environment.

use alloc::string::String;
use alloc::vec::Vec;
use core::cell::UnsafeCell;

struct EnvState {
    args: Vec<String>,
    vars: Vec<(String, String)>,
}

struct Cell(UnsafeCell<Option<EnvState>>);
// SAFETY: single-threaded processes.
unsafe impl Sync for Cell {}

static ENV: Cell = Cell(UnsafeCell::new(None));

fn state() -> &'static mut EnvState {
    // SAFETY: initialized in `init` before `main`; single-threaded.
    unsafe { (*ENV.0.get()).as_mut().expect("env not initialized") }
}

unsafe fn cstr(p: *const u8) -> String {
    let mut len = 0;
    // SAFETY: the kernel placed NUL-terminated strings on the stack.
    unsafe {
        while *p.add(len) != 0 {
            len += 1;
        }
        String::from_utf8_lossy(core::slice::from_raw_parts(p, len)).into_owned()
    }
}

/// # Safety
/// `sp` must point to the initial process stack (argc, argv..., envp...).
pub(crate) unsafe fn init(sp: *const usize) {
    // SAFETY: SysV initial stack layout set up by the kernel.
    unsafe {
        let argc = *sp;
        let argv = sp.add(1) as *const *const u8;
        let mut args = Vec::with_capacity(argc);
        for i in 0..argc {
            args.push(cstr(*argv.add(i)));
        }
        let mut envp = argv.add(argc + 1);
        let mut vars = Vec::new();
        while !(*envp).is_null() {
            let s = cstr(*envp);
            if let Some((k, v)) = s.split_once('=') {
                vars.push((String::from(k), String::from(v)));
            }
            envp = envp.add(1);
        }
        *ENV.0.get() = Some(EnvState { args, vars });
    }
}

pub fn args() -> &'static [String] {
    &state().args
}

pub fn program_name() -> &'static str {
    // `env::init` may not have run if we panic very early.
    // SAFETY: read-only peek at the cell.
    match unsafe { &*ENV.0.get() } {
        Some(s) => s.args.first().map(|s| s.as_str()).unwrap_or("?"),
        None => "?",
    }
}

pub fn var(key: &str) -> Option<&'static str> {
    state()
        .vars
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

pub fn set_var(key: &str, value: &str) {
    let vars = &mut state().vars;
    match vars.iter_mut().find(|(k, _)| k == key) {
        Some(e) => e.1 = String::from(value),
        None => vars.push((String::from(key), String::from(value))),
    }
}

pub fn remove_var(key: &str) {
    state().vars.retain(|(k, _)| k != key);
}

pub fn vars() -> &'static [(String, String)] {
    &state().vars
}

/// `KEY=VALUE` strings for `execve`.
pub fn envp_strings() -> Vec<String> {
    state()
        .vars
        .iter()
        .map(|(k, v)| alloc::format!("{k}={v}"))
        .collect()
}
