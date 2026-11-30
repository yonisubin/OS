//! Tests against a DTB dumped from `qemu-system-riscv32 -machine virt -m 128M`
//! with `-append "console=ttyS0 init.test=1"`.

use fdt::{Error, Fdt};

const DTB: &[u8] = include_bytes!("virt.dtb");

#[test]
fn rejects_garbage() {
    assert_eq!(Fdt::new(&[0u8; 64]).err(), Some(Error::BadMagic));
    assert_eq!(Fdt::new(&[0xd0]).err(), Some(Error::Truncated));
}

#[test]
fn memory_and_timebase() {
    let fdt = Fdt::new(DTB).unwrap();
    assert_eq!(fdt.memory(), Some((0x8000_0000, 128 * 1024 * 1024)));
    assert_eq!(fdt.timebase_frequency(), Some(10_000_000));
}

#[test]
fn bootargs() {
    let fdt = Fdt::new(DTB).unwrap();
    assert_eq!(fdt.bootargs(), Some("console=ttyS0 init.test=1"));
}

#[test]
fn devices() {
    let fdt = Fdt::new(DTB).unwrap();
    let uart = fdt.find_compatible("ns16550a").unwrap();
    assert_eq!(uart.reg().next(), Some((0x1000_0000, 0x100)));
    assert_eq!(uart.interrupt(), Some(10));

    let plic = fdt.find_compatible("riscv,plic0").unwrap();
    assert_eq!(plic.reg().next(), Some((0x0c00_0000, 0x60_0000)));

    let virtio: Vec<_> = fdt
        .all_compatible("virtio,mmio")
        .map(|n| n.reg().next().unwrap().0)
        .collect();
    assert_eq!(virtio.len(), 8);
    assert!(virtio.contains(&0x1000_1000));

    let rtc = fdt.find_compatible("google,goldfish-rtc").unwrap();
    assert_eq!(rtc.reg().next(), Some((0x10_1000, 0x1000)));
}

#[test]
fn paths() {
    let fdt = Fdt::new(DTB).unwrap();
    assert!(fdt.find_path("/cpus").is_some());
    assert!(fdt.find_path("/cpus/cpu@0").is_some());
    assert_eq!(fdt.find_path("/cpus/cpu").unwrap().name(), "cpu@0");
    assert!(fdt.find_path("/nonexistent").is_none());
    assert_eq!(fdt.find_path("/").unwrap().depth(), 0);
}
