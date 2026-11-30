//! Processes: fork, exec, wait.

use crate::fs::cstr;
use crate::sys::{self, Errno, SysResult};
use alloc::string::String;
use alloc::vec::Vec;

/// Replaces the current program. Only returns on error.
pub fn exec(path: &str, args: &[&str]) -> Errno {
    let env = crate::env::envp_strings();
    let env_refs: Vec<&str> = env.iter().map(|s| s.as_str()).collect();
    exec_env(path, args, &env_refs)
}

/// Like `exec` with an explicit environment.
pub fn exec_env(path: &str, args: &[&str], env: &[&str]) -> Errno {
    let path_c = cstr(path);
    let args_c: Vec<Vec<u8>> = args.iter().map(|a| cstr(a)).collect();
    let env_c: Vec<Vec<u8>> = env.iter().map(|a| cstr(a)).collect();
    let mut argv: Vec<*const u8> = args_c.iter().map(|a| a.as_ptr()).collect();
    argv.push(core::ptr::null());
    let mut envp: Vec<*const u8> = env_c.iter().map(|a| a.as_ptr()).collect();
    envp.push(core::ptr::null());
    match sys::execve(&path_c, &argv, &envp) {
        Ok(()) => Errno(0),
        Err(e) => e,
    }
}

/// Resolves a command name through `$PATH` (names containing '/' are used
/// as-is).
pub fn find_in_path(name: &str) -> Option<String> {
    if name.contains('/') {
        return Some(String::from(name));
    }
    let path = crate::env::var("PATH").unwrap_or("/bin");
    for dir in path.split(':') {
        let cand = crate::fs::join(if dir.is_empty() { "." } else { dir }, name);
        if let Ok(st) = crate::fs::stat(&cand) {
            if st.mode & abi::mode::S_IFMT == abi::mode::S_IFREG {
                return Some(cand);
            }
        }
    }
    None
}

/// `exec` with a `$PATH` search. Only returns on error.
pub fn execvp(name: &str, args: &[&str]) -> Errno {
    match find_in_path(name) {
        Some(p) => exec(&p, args),
        None => Errno(abi::errno::ENOENT),
    }
}

pub fn fork() -> SysResult<u32> {
    sys::fork()
}

/// Forks and execs `name` (searched in `$PATH`); returns the child's pid.
pub fn spawn(name: &str, args: &[&str]) -> SysResult<u32> {
    let path = find_in_path(name).ok_or(Errno(abi::errno::ENOENT))?;
    let pid = sys::fork()?;
    if pid == 0 {
        let e = exec(&path, args);
        crate::eprintln!("{}: {}", name, e);
        sys::exit(127);
    }
    Ok(pid)
}

/// Waits for `pid` and returns its raw wait status.
pub fn wait(pid: u32) -> SysResult<i32> {
    loop {
        match sys::wait4(pid as i32, 0) {
            Ok((_, status)) => return Ok(status),
            Err(Errno(abi::errno::EINTR)) => continue,
            Err(e) => return Err(e),
        }
    }
}

/// Runs a command to completion; returns its exit code (128+n if killed by
/// signal n).
pub fn run(name: &str, args: &[&str]) -> SysResult<i32> {
    let pid = spawn(name, args)?;
    Ok(status_code(wait(pid)?))
}

/// Shell-style exit code of a wait status.
pub fn status_code(status: i32) -> i32 {
    use abi::wait::*;
    if if_exited(status) {
        exit_status(status)
    } else if if_signaled(status) {
        128 + term_sig(status) as i32
    } else {
        0
    }
}

pub fn exit(code: i32) -> ! {
    sys::exit(code)
}
