//! Program loading (`execve`).

use super::sched;
use crate::arch::riscv32::trap::TrapFrame;
use crate::error::{Errno, KResult};
use crate::mm::aspace::{AddressSpace, VmaKind, USER_STACK_MAX, USER_STACK_TOP};
use crate::mm::paging::{PTE_R, PTE_W, PTE_X};
use crate::mm::{page_round_down, page_round_up, PAGE_SIZE};
use abi::auxv::*;
use alloc::string::String;
use alloc::vec::Vec;

/// Limit on the total size of argument and environment strings.
const ARG_MAX: usize = 128 * 1024;

/// Builds a new address space for the ELF image `data`.
/// Returns (address space, entry point, initial stack pointer).
pub fn load(
    data: &[u8],
    argv: &[String],
    envp: &[String],
) -> KResult<(AddressSpace, usize, usize)> {
    let elf = elf::Elf::parse(data).map_err(|_| Errno::ENOEXEC)?;
    let mut aspace = AddressSpace::new()?;
    let mut max_end = 0;
    for ph in elf.program_headers().filter(|p| p.kind == elf::PT_LOAD) {
        if ph.memsz == 0 {
            continue;
        }
        let mut perm = 0;
        if ph.flags & elf::PF_R != 0 {
            perm |= PTE_R;
        }
        if ph.flags & elf::PF_W != 0 {
            perm |= PTE_W | PTE_R;
        }
        if ph.flags & elf::PF_X != 0 {
            perm |= PTE_X;
        }
        let start = page_round_down(ph.vaddr as usize);
        let end = page_round_up((ph.vaddr + ph.memsz) as usize);
        aspace
            .add_vma(start, end, perm, VmaKind::Anon)
            .map_err(|_| Errno::ENOEXEC)?;
        aspace.load_bytes(ph.vaddr as usize, elf.segment_data(&ph))?;
        // Pre-fault the zero-filled tail (bss) so it is not left lazily
        // mapped with stale permissions.
        max_end = max_end.max(end);
    }
    if max_end == 0 {
        return Err(Errno::ENOEXEC);
    }
    aspace.brk_start = max_end;
    aspace.brk = max_end;
    aspace.add_vma(
        USER_STACK_TOP - USER_STACK_MAX,
        USER_STACK_TOP,
        PTE_R | PTE_W,
        VmaKind::Stack,
    )?;
    let sp = setup_stack(&mut aspace, argv, envp, &elf)?;
    Ok((aspace, elf.entry as usize, sp))
}

fn setup_stack(
    aspace: &mut AddressSpace,
    argv: &[String],
    envp: &[String],
    elf: &elf::Elf,
) -> KResult<usize> {
    let total: usize = argv.iter().chain(envp).map(|s| s.len() + 1).sum();
    if total > ARG_MAX {
        return Err(Errno::E2BIG);
    }
    let mut sp = USER_STACK_TOP;
    let mut push_str = |aspace: &mut AddressSpace, s: &str| -> KResult<usize> {
        sp -= s.len() + 1;
        let mut b = Vec::with_capacity(s.len() + 1);
        b.extend_from_slice(s.as_bytes());
        b.push(0);
        aspace.copy_out(sp, &b)?;
        Ok(sp)
    };
    let mut env_ptrs = Vec::new();
    for e in envp.iter().rev() {
        env_ptrs.push(push_str(aspace, e)?);
    }
    env_ptrs.reverse();
    let mut arg_ptrs = Vec::new();
    for a in argv.iter().rev() {
        arg_ptrs.push(push_str(aspace, a)?);
    }
    arg_ptrs.reverse();

    let mut words: Vec<usize> = Vec::new();
    words.push(argv.len());
    words.extend(&arg_ptrs);
    words.push(0);
    words.extend(&env_ptrs);
    words.push(0);
    let mut aux = |k: usize, v: usize| {
        words.push(k);
        words.push(v);
    };
    aux(AT_PAGESZ, PAGE_SIZE);
    aux(AT_ENTRY, elf.entry as usize);
    aux(AT_PHNUM, elf.phnum as usize);
    aux(AT_PHENT, elf.phentsize as usize);
    if let Some(ph) = elf.phdr_vaddr() {
        aux(AT_PHDR, ph as usize);
    }
    aux(AT_UID, 0);
    aux(AT_GID, 0);
    aux(AT_NULL, 0);

    let mut sp = (sp & !15) - words.len() * 4;
    sp &= !15;
    let bytes: Vec<u8> = words
        .iter()
        .flat_map(|w| (*w as u32).to_le_bytes())
        .collect();
    aspace.copy_out(sp, &bytes)?;
    Ok(sp)
}

/// Replaces the current task's program. On success, the task's trap frame
/// starts the new program when the task next returns to user mode.
pub fn exec(path: &str, argv: &[String], envp: &[String]) -> KResult<()> {
    let (data, st) = crate::fs::read_exec_stat(path)?;
    let (aspace, entry, sp) = load(&data, argv, envp)?;
    drop(data);

    // The new program starts with one thread.
    super::process::kill_other_threads();
    let task = sched::current();
    task.clear_child_tid
        .store(0, core::sync::atomic::Ordering::Relaxed);
    let name = path.rsplit('/').next().unwrap_or(path);
    *task.name.lock() = String::from(name);
    *task.cmdline.lock() = argv.join("\0");
    if !task.is_leader() {
        // /proc shows the process through its leader.
        let leader = task.leader();
        *leader.name.lock() = String::from(name);
        *leader.cmdline.lock() = argv.join("\0");
    }
    let old = {
        let mut mm = task.mm.lock();
        let old = mm.replace(aspace);
        mm.as_ref().unwrap().pt.activate();
        old
    };
    drop(old);
    task.files.lock().close_on_exec();
    // Set-user-ID and set-group-ID programs run with the file's owner.
    {
        let mut i = task.inner.lock();
        if st.mode & abi::mode::S_ISUID != 0 {
            i.euid = st.uid;
        }
        if st.mode & abi::mode::S_ISGID != 0 {
            i.egid = st.gid;
        }
    }
    super::signal::reset_on_exec(&mut task.sigactions.lock());

    let tf = TrapFrame {
        sepc: entry,
        sstatus: crate::arch::riscv32::csr::SSTATUS_SPIE,
        ..Default::default()
    };
    // SAFETY: the trap frame slot at the top of our own kernel stack.
    unsafe {
        let p = task.trap_frame();
        *p = tf;
        (*p).regs[2] = sp;
    }
    Ok(())
}
