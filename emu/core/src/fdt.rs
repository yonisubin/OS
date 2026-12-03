//! Minimal flattened device tree writer.

use std::collections::HashMap;

pub struct FdtBuilder {
    structs: Vec<u8>,
    strings: Vec<u8>,
    offsets: HashMap<String, u32>,
}

impl Default for FdtBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl FdtBuilder {
    pub fn new() -> Self {
        FdtBuilder {
            structs: Vec::new(),
            strings: Vec::new(),
            offsets: HashMap::new(),
        }
    }

    fn u32(&mut self, v: u32) {
        self.structs.extend_from_slice(&v.to_be_bytes());
    }

    fn pad(&mut self) {
        while !self.structs.len().is_multiple_of(4) {
            self.structs.push(0);
        }
    }

    pub fn begin(&mut self, name: &str) -> &mut Self {
        self.u32(1);
        self.structs.extend_from_slice(name.as_bytes());
        self.structs.push(0);
        self.pad();
        self
    }

    pub fn end(&mut self) -> &mut Self {
        self.u32(2);
        self
    }

    fn name_off(&mut self, name: &str) -> u32 {
        if let Some(&o) = self.offsets.get(name) {
            return o;
        }
        let o = self.strings.len() as u32;
        self.strings.extend_from_slice(name.as_bytes());
        self.strings.push(0);
        self.offsets.insert(name.to_string(), o);
        o
    }

    pub fn prop(&mut self, name: &str, value: &[u8]) -> &mut Self {
        let off = self.name_off(name);
        self.u32(3);
        self.u32(value.len() as u32);
        self.u32(off);
        self.structs.extend_from_slice(value);
        self.pad();
        self
    }

    pub fn cells(&mut self, name: &str, cells: &[u32]) -> &mut Self {
        let v: Vec<u8> = cells.iter().flat_map(|c| c.to_be_bytes()).collect();
        self.prop(name, &v)
    }

    pub fn str(&mut self, name: &str, s: &str) -> &mut Self {
        let mut v = s.as_bytes().to_vec();
        v.push(0);
        self.prop(name, &v)
    }

    pub fn strs(&mut self, name: &str, list: &[&str]) -> &mut Self {
        let mut v = Vec::new();
        for s in list {
            v.extend_from_slice(s.as_bytes());
            v.push(0);
        }
        self.prop(name, &v)
    }

    pub fn finish(mut self) -> Vec<u8> {
        self.u32(9);
        let header = 40;
        let rsv = 16;
        let off_struct = header + rsv;
        let off_strings = off_struct + self.structs.len();
        let total = off_strings + self.strings.len();
        let mut out = Vec::with_capacity(total);
        for v in [
            0xd00d_feed,
            total as u32,
            off_struct as u32,
            off_strings as u32,
            header as u32,
            17,
            16,
            0,
            self.strings.len() as u32,
            self.structs.len() as u32,
        ] {
            out.extend_from_slice(&u32::to_be_bytes(v));
        }
        out.extend_from_slice(&[0u8; 16]);
        out.extend_from_slice(&self.structs);
        out.extend_from_slice(&self.strings);
        out
    }
}

/// Device tree describing the emulated machine (QEMU `virt` addresses).
pub fn machine_dtb(
    ram_size: u32,
    bootargs: &str,
    has_disk: bool,
    has_net: bool,
    has_display: bool,
    has_share: bool,
) -> Vec<u8> {
    use crate::bus::*;
    let mut b = FdtBuilder::new();
    b.begin("")
        .cells("#address-cells", &[2])
        .cells("#size-cells", &[2])
        .str("compatible", "riscv-virtio")
        .str("model", "rux-emu,virt");
    b.begin("chosen")
        .str("bootargs", bootargs)
        .str("stdout-path", "/soc/serial@10000000")
        .end();
    b.begin("memory@80000000")
        .str("device_type", "memory")
        .cells("reg", &[0, RAM_BASE, 0, ram_size])
        .end();
    b.begin("cpus")
        .cells("#address-cells", &[1])
        .cells("#size-cells", &[0])
        .cells("timebase-frequency", &[crate::TIMEBASE_HZ as u32]);
    b.begin("cpu@0")
        .str("device_type", "cpu")
        .cells("reg", &[0])
        .str("status", "okay")
        .str("compatible", "riscv")
        .str("riscv,isa", "rv32imac_zicsr_zifencei")
        .str("mmu-type", "riscv,sv32");
    b.begin("interrupt-controller")
        .cells("#interrupt-cells", &[1])
        .prop("interrupt-controller", &[])
        .str("compatible", "riscv,cpu-intc")
        .cells("phandle", &[1])
        .end();
    b.end().end(); // cpu@0, cpus
    b.begin("soc")
        .cells("#address-cells", &[2])
        .cells("#size-cells", &[2])
        .str("compatible", "simple-bus")
        .prop("ranges", &[]);
    b.begin("rtc@101000")
        .cells("interrupts", &[RTC_IRQ])
        .cells("interrupt-parent", &[2])
        .cells("reg", &[0, RTC_BASE, 0, 0x1000])
        .str("compatible", "google,goldfish-rtc")
        .end();
    b.begin("serial@10000000")
        .cells("interrupts", &[UART_IRQ])
        .cells("interrupt-parent", &[2])
        .cells("clock-frequency", &[0x384000])
        .cells("reg", &[0, UART_BASE, 0, 0x100])
        .str("compatible", "ns16550a")
        .end();
    b.begin("test@100000")
        .cells("reg", &[0, SYSCON_BASE, 0, 0x1000])
        .strs("compatible", &["sifive,test1", "sifive,test0", "syscon"])
        .end();
    let mut slots = Vec::new();
    if has_disk {
        slots.push(BLK_SLOT);
    }
    if has_net {
        slots.push(NET_SLOT);
    }
    if has_display {
        slots.extend([GPU_SLOT, KEYBOARD_SLOT, TABLET_SLOT]);
    }
    if has_share {
        slots.push(SHARE_SLOT);
    }
    for slot in slots {
        let base = VIRTIO_BASE + slot * 0x1000;
        b.begin(&format!("virtio_mmio@{base:x}"))
            .cells("interrupts", &[VIRTIO_IRQ + slot])
            .cells("interrupt-parent", &[2])
            .cells("reg", &[0, base, 0, 0x1000])
            .str("compatible", "virtio,mmio")
            .end();
    }
    b.begin("plic@c000000")
        .cells("phandle", &[2])
        .cells("riscv,ndev", &[0x5f])
        .cells("reg", &[0, PLIC_BASE, 0, PLIC_SIZE])
        .cells("interrupts-extended", &[1, 11, 1, 9])
        .prop("interrupt-controller", &[])
        .strs("compatible", &["sifive,plic-1.0.0", "riscv,plic0"])
        .cells("#interrupt-cells", &[1])
        .cells("#address-cells", &[0])
        .end();
    b.end(); // soc
    b.end(); // root
    b.finish()
}
