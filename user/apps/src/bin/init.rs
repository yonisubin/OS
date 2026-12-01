//! PID 1: runs boot self-tests or starts (and restarts) the login shell,
//! and reaps orphaned processes.

#![no_std]
#![no_main]

use ulib::prelude::*;

const TEST_PASS_MARKER: &str = "[init] all tests passed";

fn efault_check() -> bool {
    // A bad pointer must be rejected without harming the kernel.
    // SAFETY: deliberately passes an invalid buffer to the kernel.
    let r = unsafe { sys::syscall6(abi::nr::WRITE, [1, 0x10, 16, 0, 0, 0]) };
    r == -(abi::errno::EFAULT as isize)
}

fn run_tests() -> bool {
    let mut ok = true;
    if efault_check() {
        println!("init: EFAULT check ok");
    } else {
        println!("init: EFAULT check FAILED");
        ok = false;
    }
    for t in ["/bin/forktest", "/bin/selftest"] {
        if !fs::exists(t) {
            continue;
        }
        match process::run(t, &[t]) {
            Ok(0) => {}
            Ok(code) => {
                println!("init: {t} failed with status {code}");
                ok = false;
            }
            Err(e) => {
                println!("init: cannot run {t}: {e}");
                ok = false;
            }
        }
    }
    ok
}

/// Starts `login` (or a pre-authenticated login for `autologin`) in its
/// own session with the console as its controlling terminal.
fn spawn_shell(autologin: Option<&str>) -> Option<u32> {
    match process::fork() {
        Ok(0) => {
            let _ = sys::setsid();
            if let Ok(f) = fs::File::open_with("/dev/console", abi::fcntl::O_RDWR, 0) {
                let fd = f.into_raw();
                for i in 0..3 {
                    let _ = sys::dup2(fd, i);
                }
                if fd > 2 {
                    let _ = sys::close(fd);
                }
            }
            let _ = fs::chdir("/");
            let e = match autologin {
                Some(u) => process::exec("/bin/login", &["login", "-f", u]),
                None => process::exec("/bin/login", &["login"]),
            };
            eprintln!("init: cannot run /bin/login ({e}); starting a root shell");
            let _ = fs::chdir("/root");
            let e = process::exec("/bin/sh", &["-sh"]);
            eprintln!("init: cannot run /bin/sh: {e}");
            process::exit(127);
        }
        Ok(pid) => Some(pid),
        Err(e) => {
            eprintln!("init: fork: {e}");
            None
        }
    }
}

/// Starts the window server (`/bin/wsd`) in its own session when there is
/// a display. Boot argument `init.gui=0` turns this off. Terminals it opens
/// log in as the autologin user (`GUI_USER`), or show a login prompt.
fn spawn_gui(autologin: Option<&str>) -> Option<u32> {
    if !fs::exists("/dev/fb0") || !fs::exists("/bin/wsd") {
        return None;
    }
    match process::fork() {
        Ok(0) => {
            let _ = sys::setsid();
            let _ = fs::chdir("/");
            if let Some(u) = autologin {
                env::set_var("GUI_USER", u);
            }
            let e = process::exec("/bin/wsd", &["wsd"]);
            eprintln!("init: cannot run /bin/wsd: {e}");
            process::exit(127);
        }
        Ok(pid) => Some(pid),
        Err(_) => None,
    }
}

/// Runs the boot script /etc/rc (network set-up and the like).
fn run_rc() {
    if fs::exists("/etc/rc") {
        if let Err(e) = process::run("/bin/sh", &["sh", "/etc/rc"]) {
            eprintln!("init: /etc/rc: {e}");
        }
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let test_mode = env::args().iter().any(|a| a == "test=1" || a == "test");
    let autologin: Option<String> = env::args()
        .iter()
        .find_map(|a| a.strip_prefix("autologin=").map(String::from));
    println!("init: hello from user space (pid {})", sys::getpid());
    run_rc();
    if test_mode {
        if run_tests() {
            println!("{TEST_PASS_MARKER}");
        } else {
            println!("[init] tests FAILED");
        }
        let _ = sys::reboot(abi::reboot::CMD_POWER_OFF);
        return 0;
    }
    if let Ok(motd) = fs::read_to_string("/etc/motd") {
        print!("{motd}");
    }
    let mut shell = spawn_shell(autologin.as_deref());
    let gui_enabled = !env::args().iter().any(|a| a == "gui=0");
    let mut gui = if gui_enabled {
        spawn_gui(autologin.as_deref())
    } else {
        None
    };
    let mut gui_restarts = 0;
    loop {
        match sys::wait4(-1, 0) {
            Ok((pid, _)) => {
                if Some(pid) == gui {
                    // Restart the window server a few times if it dies.
                    gui_restarts += 1;
                    gui = if gui_restarts <= 3 {
                        spawn_gui(autologin.as_deref())
                    } else {
                        None
                    };
                }
                if Some(pid) == shell {
                    if autologin.is_some() {
                        println!("init: shell exited; starting a new one");
                    }
                    shell = spawn_shell(autologin.as_deref());
                }
            }
            Err(_) => {
                let _ = time::sleep_ms(1000);
            }
        }
    }
}

use ulib::time;
