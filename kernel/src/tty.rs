//! Terminal line discipline for the serial console and pseudo-terminal
//! slaves (see `fs/pty.rs`).

use crate::error::{Errno, KResult};
use crate::fs::vfs::{inode_any, Inode};
use crate::proc::{sched, signal, task::Pid};
use crate::sync::{SpinLock, WaitQueue};
use abi::signal::{SIGINT, SIGQUIT, SIGTSTP, SIGTTIN, SIGWINCH};
use abi::termios::*;
use alloc::collections::VecDeque;
use alloc::sync::Arc;
use alloc::vec::Vec;

const INPUT_MAX: usize = 4096;
/// Output a pty master has not read yet is dropped beyond this size.
const PTY_OUTPUT_MAX: usize = 256 * 1024;

/// Bytes written to a pty slave, waiting for the master to read them.
pub struct PtyOutput {
    pub buf: SpinLock<VecDeque<u8>>,
    pub readers: WaitQueue,
}

/// Where terminal output goes.
#[derive(Clone)]
enum Sink {
    Console,
    Pty(Arc<PtyOutput>),
}

impl Sink {
    fn write(&self, bytes: &[u8]) {
        match self {
            Sink::Console => crate::console::write_bytes(bytes),
            Sink::Pty(p) => {
                {
                    let mut b = p.buf.lock();
                    let room = PTY_OUTPUT_MAX.saturating_sub(b.len());
                    b.extend(&bytes[..bytes.len().min(room)]);
                }
                p.readers.wake_all();
                crate::fs::poll::notify();
            }
        }
    }
}

struct State {
    termios: Termios,
    winsize: WinSize,
    /// Data ready for `read` (complete lines in canonical mode).
    input: VecDeque<u8>,
    /// Line being edited (canonical mode).
    line: Vec<u8>,
    /// Pending end-of-file markers (^D on an empty line).
    eof: usize,
    session: Option<Pid>,
    fg_pgrp: Pid,
    sink: Sink,
}

pub struct Tty {
    state: SpinLock<State>,
    readers: WaitQueue,
    rdev: u32,
}

fn default_termios() -> Termios {
    let mut t = Termios {
        iflag: ICRNL | IXON,
        oflag: OPOST | ONLCR,
        cflag: 0o277, // B38400 | CS8 | CREAD
        lflag: ISIG | ICANON | ECHO | ECHOE | ECHOK | ECHOCTL | IEXTEN,
        line: 0,
        cc: [0; 19],
    };
    t.cc[VINTR] = 3;
    t.cc[VQUIT] = 0x1c;
    t.cc[VERASE] = 0x7f;
    t.cc[VKILL] = 0x15;
    t.cc[VEOF] = 4;
    t.cc[VMIN] = 1;
    t.cc[VSUSP] = 0x1a;
    t.cc[VWERASE] = 0x17;
    t
}

static CONSOLE_TTY: SpinLock<Option<Arc<Tty>>> = SpinLock::new(None);

fn new_tty(sink: Sink, rdev: u32, rows: u16, cols: u16) -> Arc<Tty> {
    Arc::new(Tty {
        state: SpinLock::new(State {
            termios: default_termios(),
            winsize: WinSize {
                rows,
                cols,
                xpixel: 0,
                ypixel: 0,
            },
            input: VecDeque::new(),
            line: Vec::new(),
            eof: 0,
            session: None,
            fg_pgrp: 0,
            sink,
        }),
        readers: WaitQueue::new(),
        rdev,
    })
}

pub fn console_tty() -> Arc<Tty> {
    CONSOLE_TTY
        .lock()
        .get_or_insert_with(|| new_tty(Sink::Console, crate::fs::dev::DEV_CONSOLE, 24, 80))
        .clone()
}

/// A pseudo-terminal slave whose output goes to `out`.
pub fn new_pty_slave(out: Arc<PtyOutput>, rdev: u32) -> Arc<Tty> {
    new_tty(Sink::Pty(out), rdev, 24, 80)
}

/// Terminal output with output post-processing.
fn output(sink: &Sink, t: &Termios, bytes: &[u8]) {
    if t.oflag & OPOST != 0 && t.oflag & ONLCR != 0 {
        let mut last = 0;
        for (i, &b) in bytes.iter().enumerate() {
            if b == b'\n' {
                sink.write(&bytes[last..i]);
                sink.write(b"\r\n");
                last = i + 1;
            }
        }
        sink.write(&bytes[last..]);
    } else {
        sink.write(bytes);
    }
}

fn echo_char(sink: &Sink, t: &Termios, b: u8) {
    if t.lflag & ECHO == 0 {
        return;
    }
    if t.lflag & ECHOCTL != 0 && b < 0x20 && b != b'\n' && b != b'\t' {
        output(sink, t, &[b'^', b + 0x40]);
    } else {
        output(sink, t, &[b]);
    }
}

fn erase_one(st: &mut State) {
    if let Some(c) = st.line.pop() {
        if st.termios.lflag & ECHO != 0 && st.termios.lflag & ECHOE != 0 {
            let w = if c < 0x20 && st.termios.lflag & ECHOCTL != 0 {
                2
            } else {
                1
            };
            for _ in 0..w {
                output(&st.sink, &st.termios, b"\x08 \x08");
            }
        }
    }
}

/// Ctrl-]: dumps the task table to the console (for debugging hangs).
const DUMP_KEY: u8 = 0x1d;

impl Tty {
    /// Feeds one received byte through the line discipline (called from the
    /// UART interrupt handler).
    pub fn input(&self, mut b: u8) {
        if b == DUMP_KEY {
            // Debug aid (Ctrl-]): print the task table.
            crate::proc::task::dump();
            return;
        }
        let mut st = self.state.lock();
        let t = st.termios;
        let sink = st.sink.clone();
        if t.iflag & ICRNL != 0 && b == b'\r' {
            b = b'\n';
        }
        if t.lflag & ISIG != 0 {
            let sig = if b == t.cc[VINTR] {
                Some(SIGINT)
            } else if b == t.cc[VQUIT] {
                Some(SIGQUIT)
            } else if b == t.cc[VSUSP] {
                Some(SIGTSTP)
            } else {
                None
            };
            if let Some(sig) = sig {
                st.line.clear();
                echo_char(&sink, &t, b);
                if t.lflag & ECHO != 0 {
                    output(&sink, &t, b"\n");
                }
                let pg = st.fg_pgrp;
                drop(st);
                if pg != 0 {
                    signal::kill_pgrp(pg, sig);
                }
                return;
            }
        }
        if t.lflag & ICANON != 0 {
            if b == t.cc[VERASE] || b == 0x08 {
                erase_one(&mut st);
            } else if b == t.cc[VWERASE] {
                while st.line.last() == Some(&b' ') {
                    erase_one(&mut st);
                }
                while st.line.last().is_some_and(|&c| c != b' ') {
                    erase_one(&mut st);
                }
            } else if b == t.cc[VKILL] {
                while !st.line.is_empty() {
                    erase_one(&mut st);
                }
            } else if b == t.cc[VEOF] {
                if st.line.is_empty() {
                    st.eof += 1;
                } else {
                    let line = core::mem::take(&mut st.line);
                    st.input.extend(line);
                }
                drop(st);
                self.readers.wake_all();
                crate::fs::poll::notify();
            } else if b == b'\n' {
                echo_char(&sink, &t, b);
                let mut line = core::mem::take(&mut st.line);
                line.push(b'\n');
                if st.input.len() + line.len() <= INPUT_MAX {
                    st.input.extend(line);
                }
                drop(st);
                self.readers.wake_all();
                crate::fs::poll::notify();
            } else if st.line.len() < INPUT_MAX - 1 {
                echo_char(&sink, &t, b);
                st.line.push(b);
            }
        } else {
            echo_char(&sink, &t, b);
            if st.input.len() < INPUT_MAX {
                st.input.push_back(b);
            }
            drop(st);
            self.readers.wake_all();
            crate::fs::poll::notify();
        }
    }

    /// The master side went away: hang up the session.
    pub fn hangup(&self) {
        let (session, pg) = {
            let st = self.state.lock();
            (st.session, st.fg_pgrp)
        };
        if pg != 0 {
            signal::kill_pgrp(pg, abi::signal::SIGHUP);
            signal::kill_pgrp(pg, abi::signal::SIGCONT);
        }
        if let Some(s) = session {
            if s != pg {
                signal::kill_pgrp(s, abi::signal::SIGHUP);
            }
        }
        self.state.lock().eof += 1;
        self.readers.wake_all();
        crate::fs::poll::notify();
    }

    /// Job control: background processes may not read from the terminal.
    fn check_background(&self) -> KResult<()> {
        let me = sched::current();
        let (pgid, sid) = {
            let i = me.inner.lock();
            (i.pgid, i.sid)
        };
        let st = self.state.lock();
        if st.session == Some(sid) && st.fg_pgrp != 0 && st.fg_pgrp != pgid {
            drop(st);
            signal::kill_pgrp(pgid, SIGTTIN);
            return Err(Errno::EINTR);
        }
        Ok(())
    }

    /// Makes this the controlling terminal of the caller's session.
    pub fn set_controlling(&self) {
        let me = sched::current();
        let (pgid, sid) = {
            let i = me.inner.lock();
            (i.pgid, i.sid)
        };
        let mut st = self.state.lock();
        st.session = Some(sid);
        st.fg_pgrp = pgid;
    }

    /// Called when a session leader opens the terminal without O_NOCTTY.
    pub fn on_open(&self) {
        let me = sched::current();
        let is_leader = me.inner.lock().sid == me.pid;
        let free = {
            let st = self.state.lock();
            match st.session {
                None => true,
                Some(s) => crate::proc::task::find(s)
                    .is_none_or(|t| t.state() == crate::proc::task::State::Zombie),
            }
        };
        if is_leader && free {
            self.set_controlling();
        }
    }
}

impl Inode for Tty {
    fn stat(&self) -> abi::Stat {
        abi::Stat {
            mode: abi::mode::S_IFCHR | 0o620,
            rdev: self.rdev,
            nlink: 1,
            blksize: 1024,
            ..Default::default()
        }
    }

    fn read_at(&self, _: u64, buf: &mut [u8], flags: u32) -> KResult<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        self.check_background()?;
        let mut result = Ok(0);
        let ok = self.readers.wait_until_or(
            || {
                let mut st = self.state.lock();
                let canon = st.termios.lflag & ICANON != 0;
                if !st.input.is_empty() {
                    let mut n = 0;
                    while n < buf.len() {
                        let Some(c) = st.input.pop_front() else { break };
                        buf[n] = c;
                        n += 1;
                        if canon && c == b'\n' {
                            break;
                        }
                    }
                    result = Ok(n);
                    return true;
                }
                if st.eof > 0 {
                    st.eof -= 1;
                    result = Ok(0);
                    return true;
                }
                if flags & abi::fcntl::O_NONBLOCK != 0 {
                    result = Err(Errno::EAGAIN);
                    return true;
                }
                false
            },
            signal::has_pending,
        );
        if !ok {
            return Err(Errno::EINTR);
        }
        result
    }

    fn poll(&self) -> u16 {
        use abi::poll::*;
        let st = self.state.lock();
        if !st.input.is_empty() || st.eof > 0 {
            POLLIN | POLLOUT
        } else {
            POLLOUT
        }
    }

    fn write_at(&self, _: u64, buf: &[u8], _: u32) -> KResult<usize> {
        let (t, sink) = {
            let st = self.state.lock();
            (st.termios, st.sink.clone())
        };
        output(&sink, &t, buf);
        Ok(buf.len())
    }

    fn ioctl(&self, req: u32, arg: usize) -> KResult<usize> {
        use crate::syscall::{read_user, write_user};
        use abi::ioctl::*;
        match req {
            TCGETS => {
                let t = self.state.lock().termios;
                write_user(arg, &t)?;
            }
            TCSETS | TCSETSW | TCSETSF => {
                let t: Termios = read_user(arg)?;
                let mut st = self.state.lock();
                let was_canon = st.termios.lflag & ICANON != 0;
                st.termios = t;
                if req == TCSETSF {
                    st.input.clear();
                    st.line.clear();
                }
                if was_canon && t.lflag & ICANON == 0 {
                    // Pending partial line becomes readable in raw mode.
                    let line = core::mem::take(&mut st.line);
                    st.input.extend(line);
                }
                drop(st);
                self.readers.wake_all();
                crate::fs::poll::notify();
            }
            TIOCGPGRP => {
                let pg = self.state.lock().fg_pgrp;
                write_user(arg, &pg)?;
            }
            TIOCSPGRP => {
                let pg: u32 = read_user(arg)?;
                self.state.lock().fg_pgrp = pg;
            }
            TIOCGWINSZ => {
                let w = self.state.lock().winsize;
                write_user(arg, &w)?;
            }
            TIOCSWINSZ => {
                let w: WinSize = read_user(arg)?;
                let pg = {
                    let mut st = self.state.lock();
                    st.winsize = w;
                    st.fg_pgrp
                };
                if pg != 0 {
                    signal::kill_pgrp(pg, SIGWINCH);
                }
            }
            TIOCSCTTY => self.set_controlling(),
            _ => return Err(Errno::ENOTTY),
        }
        Ok(0)
    }

    inode_any!();
}

/// Applies `tty.rows=N` and `tty.cols=N` boot arguments (the console's
/// size cannot be detected over a serial line; front ends pass it).
pub fn configure_from_bootargs(args: &str) {
    let tty = console_tty();
    let mut st = tty.state.lock();
    for a in args.split_whitespace() {
        if let Some(v) = a.strip_prefix("tty.rows=").and_then(|v| v.parse().ok()) {
            st.winsize.rows = v;
        }
        if let Some(v) = a.strip_prefix("tty.cols=").and_then(|v| v.parse().ok()) {
            st.winsize.cols = v;
        }
    }
}

/// UART receive interrupt: feed all available bytes to the console TTY.
pub fn uart_interrupt() {
    let tty = console_tty();
    while let Some(b) = crate::console::getc() {
        tty.input(b);
    }
}
