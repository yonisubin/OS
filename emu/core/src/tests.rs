use crate::bus::{Bus, RAM_BASE};
use crate::cpu::{expand_compressed, Cpu};

/// Runs `prog` (32-bit words) from the start of RAM in S-mode with the MMU
/// off; returns the CPU after `steps` instructions.
fn run(prog: &[u32], steps: usize) -> Cpu {
    let mut bus = Bus::new(1 << 20);
    for (i, w) in prog.iter().enumerate() {
        bus.ram[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
    }
    let mut cpu = Cpu::new();
    cpu.pc = RAM_BASE;
    for _ in 0..steps {
        cpu.step(&mut bus);
    }
    cpu
}

// Encoders for the test programs.
fn addi(rd: u32, rs1: u32, imm: i32) -> u32 {
    ((imm as u32 & 0xfff) << 20) | (rs1 << 15) | (rd << 7) | 0x13
}
fn r(f7: u32, rs2: u32, rs1: u32, f3: u32, rd: u32) -> u32 {
    (f7 << 25) | (rs2 << 20) | (rs1 << 15) | (f3 << 12) | (rd << 7) | 0x33
}

#[test]
fn arithmetic_and_m_extension() {
    let cpu = run(
        &[
            addi(1, 0, -7),
            addi(2, 0, 2),
            r(1, 2, 1, 4, 3),    // div x3 = -7 / 2 = -3
            r(1, 2, 1, 6, 4),    // rem x4 = -1
            r(1, 0, 1, 4, 5),    // div by zero = -1
            r(1, 0, 1, 7, 6),    // remu by zero = dividend
            r(1, 2, 1, 0, 7),    // mul = -14
            r(1, 1, 1, 3, 8),    // mulhu(-7,-7)
            r(0x20, 2, 1, 0, 9), // sub = -9
        ],
        9,
    );
    assert_eq!(cpu.x[3] as i32, -3);
    assert_eq!(cpu.x[4] as i32, -1);
    assert_eq!(cpu.x[5], u32::MAX);
    assert_eq!(cpu.x[6] as i32, -7);
    assert_eq!(cpu.x[7] as i32, -14);
    assert_eq!(cpu.x[8], ((0xffff_fff9u64 * 0xffff_fff9u64) >> 32) as u32);
    assert_eq!(cpu.x[9] as i32, -9);
}

#[test]
fn compressed_expansion() {
    // c.li a0, -1      -> addi a0, x0, -1
    assert_eq!(expand_compressed(0x557d), Some(addi(10, 0, -1)));
    // c.addi sp, -16   -> addi sp, sp, -16
    assert_eq!(expand_compressed(0x1141), Some(addi(2, 2, -16)));
    // c.mv a0, a1      -> add a0, x0, a1
    assert_eq!(expand_compressed(0x852e), Some(r(0, 11, 0, 0, 10)));
    // c.addi16sp sp, -64
    assert_eq!(expand_compressed(0x7139), Some(addi(2, 2, -64)));
    // c.lwsp ra, 12(sp) -> lw ra, 12(sp)
    assert_eq!(
        expand_compressed(0x40b2),
        Some((12 << 20) | (2 << 15) | (2 << 12) | (1 << 7) | 0x03)
    );
    // c.swsp ra, 12(sp) -> sw ra, 12(sp)
    assert_eq!(
        expand_compressed(0xc606),
        Some((1 << 20) | (2 << 15) | (2 << 12) | (12 << 7) | 0x23)
    );
    // c.jr ra -> jalr x0, 0(ra)
    assert_eq!(expand_compressed(0x8082), Some((1 << 15) | 0x67));
    // Illegal all-zero instruction.
    assert_eq!(expand_compressed(0x0000), None);
}

#[test]
fn illegal_instruction_traps_to_stvec() {
    let mut cpu = run(&[addi(1, 0, 1), 0xffff_ffff], 0);
    cpu.stvec = RAM_BASE + 0x100;
    let mut bus = Bus::new(1 << 20);
    bus.ram[..4].copy_from_slice(&addi(1, 0, 1).to_le_bytes());
    bus.ram[4..8].copy_from_slice(&0xffff_ffffu32.to_le_bytes());
    cpu.step(&mut bus);
    cpu.step(&mut bus);
    assert_eq!(cpu.scause, 2);
    assert_eq!(cpu.sepc, RAM_BASE + 4);
    assert_eq!(cpu.pc, RAM_BASE + 0x100);
}

#[test]
fn device_tree_parses() {
    let dtb = crate::fdt::machine_dtb(128 << 20, "quiet", true, true, false, false);
    // Spot-check the header and that strings are present.
    assert_eq!(&dtb[..4], &[0xd0, 0x0d, 0xfe, 0xed]);
    let s = String::from_utf8_lossy(&dtb);
    for needle in [
        "ns16550a",
        "virtio,mmio",
        "riscv,plic0",
        "google,goldfish-rtc",
        "quiet",
    ] {
        assert!(s.contains(needle), "{needle}");
    }
}

#[test]
fn device_tree_lists_display_devices() {
    let dtb = crate::fdt::machine_dtb(128 << 20, "", true, false, true, false);
    let fdt = fdt::Fdt::new(&dtb).unwrap();
    let devs: Vec<(u64, u32)> = fdt
        .all_compatible("virtio,mmio")
        .map(|n| (n.reg().next().unwrap().0, n.interrupt().unwrap()))
        .collect();
    assert_eq!(
        devs,
        [
            (0x1000_1000, 1),
            (0x1000_3000, 3),
            (0x1000_4000, 4),
            (0x1000_5000, 5)
        ]
    );
}
