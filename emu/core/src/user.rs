//! User-mode program runner: executes a single Rux32 ELF program in U-mode
//! (MMU off, flat memory) and services its system calls on the host side.
//! Used to test compiled programs quickly (`rux-emu --user prog`).

use crate::bus::Bus;
use crate::cpu::{Cpu, Event, Mode};

/// Low memory for program text, data and heap.
const LOW_SIZE: u32 = 64 << 20;
/// Stack region just below 0xBFFF_0000 (like Rux32).
const STACK_TOP: u32 = 0xBFFF_0000;
const STACK_SIZE: u32 = 4 << 20;
const TRAP_VECTOR: u32 = 0xFFFF_F000;

pub struct UserResult {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub exit_code: i32,
    /// Set when the program faulted or ran out of instructions.
    pub error: Option<String>,
    pub instructions: u64,
}

struct Mem {
    low: Vec<u8>,
    stack: Vec<u8>,
}

impl Mem {
    fn slice(&mut self, a: u32, n: u32) -> Option<&mut [u8]> {
        let end = a.checked_add(n)?;
        if end <= LOW_SIZE {
            return self.low.get_mut(a as usize..end as usize);
        }
        let base = STACK_TOP - STACK_SIZE;
        if a >= base && end <= STACK_TOP {
            return self
                .stack
                .get_mut((a - base) as usize..(end - base) as usize);
        }
        None
    }
}

pub fn run_user_program(elf: &[u8], args: &[&str], stdin: &[u8], max_insns: u64) -> UserResult {
    let mut res = UserResult {
        stdout: Vec::new(),
        stderr: Vec::new(),
        exit_code: -1,
        error: None,
        instructions: 0,
    };
    let mut mem = Mem {
        low: vec![0; LOW_SIZE as usize],
        stack: vec![0; STACK_SIZE as usize],
    };
    // Load segments.
    let rd16 = |o: usize| u16::from_le_bytes([elf[o], elf[o + 1]]);
    let rd32 = |o: usize| u32::from_le_bytes(elf[o..o + 4].try_into().unwrap());
    if elf.len() < 52 || &elf[..4] != b"\x7fELF" {
        res.error = Some("not an ELF file".into());
        return res;
    }
    let entry = rd32(24);
    let (phoff, phentsize, phnum) = (rd32(28) as usize, rd16(42) as usize, rd16(44) as usize);
    let mut brk = 0u32;
    for i in 0..phnum {
        let ph = phoff + i * phentsize;
        if rd32(ph) != 1 {
            continue;
        }
        let (off, vaddr, filesz, memsz) = (
            rd32(ph + 4) as usize,
            rd32(ph + 8),
            rd32(ph + 16) as usize,
            rd32(ph + 20),
        );
        match mem.slice(vaddr, memsz) {
            Some(dst) => {
                dst[..filesz].copy_from_slice(&elf[off..off + filesz]);
            }
            None => {
                res.error = Some("segment outside user memory".into());
                return res;
            }
        }
        brk = brk.max((vaddr + memsz + 0xfff) & !0xfff);
    }
    // Initial stack: argc, argv..., NULL, envp NULL, auxv AT_NULL.
    let mut sp = STACK_TOP;
    let mut ptrs = Vec::new();
    for a in args.iter().rev() {
        sp -= a.len() as u32 + 1;
        let s = mem.slice(sp, a.len() as u32 + 1).unwrap();
        s[..a.len()].copy_from_slice(a.as_bytes());
        s[a.len()] = 0;
        ptrs.push(sp);
    }
    ptrs.reverse();
    let mut words = vec![args.len() as u32];
    words.extend(&ptrs);
    words.extend([0, 0, 0, 0]);
    sp = (sp & !15) - words.len() as u32 * 4;
    sp &= !15;
    for (i, w) in words.iter().enumerate() {
        mem.slice(sp + i as u32 * 4, 4)
            .unwrap()
            .copy_from_slice(&w.to_le_bytes());
    }

    // The CPU accesses memory through the Bus; give it a bus whose RAM is
    // unused and route user memory through a custom access path by
    // running instruction by instruction against a scratch bus mirror.
    let mut bus = Bus::new(0);
    bus.user = Some(crate::bus::UserMem {
        low: std::mem::take(&mut mem.low),
        stack: std::mem::take(&mut mem.stack),
        stack_base: STACK_TOP - STACK_SIZE,
    });
    let mut cpu = Cpu::new();
    cpu.mode = Mode::User;
    cpu.pc = entry;
    cpu.x[2] = sp;
    cpu.stvec = TRAP_VECTOR;
    let mut input = stdin.to_vec();
    let mut n = 0u64;
    loop {
        if n >= max_insns {
            res.error = Some("instruction limit reached".into());
            break;
        }
        n += 1;
        if let Event::Sbi | Event::Wfi = cpu.step(&mut bus) {
            res.error = Some("unexpected privileged event".into());
            break;
        }
        if cpu.pc == TRAP_VECTOR {
            let cause = cpu.scause;
            if cause != 8 {
                res.error = Some(format!(
                    "trap: cause {cause} at pc {:#x}, tval {:#x}",
                    cpu.sepc, cpu.stval
                ));
                break;
            }
            let x = &mut cpu.x;
            let (a0, a1, a2) = (x[10], x[11], x[12]);
            let ret: i32 = match x[17] {
                63 => {
                    // read(fd, buf, len)
                    let take = (a2 as usize).min(input.len());
                    let data: Vec<u8> = input.drain(..take).collect();
                    match bus.user.as_mut().unwrap().slice(a1, take as u32) {
                        Some(dst) => {
                            dst.copy_from_slice(&data);
                            take as i32
                        }
                        None => -14,
                    }
                }
                64 => {
                    // write(fd, buf, len)
                    match bus.user.as_mut().unwrap().slice(a1, a2) {
                        Some(src) => {
                            let data = src.to_vec();
                            match a0 {
                                1 => res.stdout.extend(data),
                                2 => res.stderr.extend(data),
                                _ => {}
                            }
                            a2 as i32
                        }
                        None => -14,
                    }
                }
                93 | 94 => {
                    res.exit_code = a0 as i32;
                    break;
                }
                214 => {
                    // brk
                    if a0 == 0 || a0 >= LOW_SIZE {
                        brk as i32
                    } else {
                        brk = a0;
                        brk as i32
                    }
                }
                _ => -38, // ENOSYS
            };
            cpu.x[10] = ret as u32;
            cpu.pc = cpu.sepc + 4;
            cpu.mode = Mode::User;
        }
    }
    res.instructions = n;
    res
}
