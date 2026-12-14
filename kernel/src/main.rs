//! Rux32 kernel.

#![no_std]
#![no_main]
// The ktest kernel never starts user space.
#![cfg_attr(feature = "ktest", allow(dead_code))]

extern crate alloc;

#[macro_use]
mod console;
mod arch;
mod drivers;
mod error;
mod fs;
mod initrd;
#[cfg(feature = "ktest")]
mod ktest;
mod mm;
mod net;
mod panic;
mod proc;
mod sbi;
mod sync;
mod syscall;
mod time;
mod timer;
mod trap;
mod tty;

use alloc::string::String;
use sync::SpinLock;

static HOSTNAME: SpinLock<Option<String>> = SpinLock::new(None);
static BOOTARGS: SpinLock<Option<String>> = SpinLock::new(None);

pub fn hostname() -> String {
    HOSTNAME
        .lock()
        .clone()
        .unwrap_or_else(|| String::from("rux32"))
}

pub fn set_hostname(name: &str) {
    *HOSTNAME.lock() = Some(String::from(name));
}

/// Kernel command line from the device tree.
pub fn bootargs() -> String {
    BOOTARGS.lock().clone().unwrap_or_default()
}

use arch::riscv32 as rv;

/// Marker the boot test (`cargo xtask test`) looks for on the serial output.
pub const BOOT_OK_MARKER: &str = "[rux32] boot ok";

/// Rust entry point, called from `_start` with `.bss` zeroed and a stack.
#[no_mangle]
pub extern "C" fn kmain(hart_id: usize, dtb: usize) -> ! {
    rv::trap::init();
    println!();
    println!(
        "Rux32 {} booting on hart {hart_id}",
        env!("CARGO_PKG_VERSION")
    );

    // SAFETY: OpenSBI passes the physical address of a valid DTB in a1; it
    // lies in RAM, which the boot page table maps at the direct-map address.
    let dtb_va = mm::phys_to_virt(dtb);
    let fdt = match unsafe { fdt::Fdt::from_ptr(dtb_va as *const u8) } {
        Ok(f) => f,
        Err(e) => panic!("invalid device tree at {dtb:#x}: {e:?}"),
    };
    let (ram_base, ram_size) = fdt.memory().expect("no memory node in DTB");
    let (ram_base, ram_end) = (ram_base as usize, (ram_base + ram_size) as usize);
    assert_eq!(
        ram_base,
        mm::RAM_PBASE,
        "RAM must start at {:#x}",
        mm::RAM_PBASE
    );
    mm::init((ram_base, ram_end), &[(dtb, dtb + fdt.total_size())]);
    kinfo!(
        "memory : {} MiB, {} KiB free after kernel",
        (ram_end - ram_base) >> 20,
        mm::frame::free_frames() * 4
    );

    if let Some(uart) = fdt.find_compatible("ns16550a") {
        if let Some((base, size)) = uart.reg().next() {
            let va = mm::paging::map_mmio(base as usize, size as usize);
            // SAFETY: the DTB describes an NS16550A at `base`, now mapped.
            unsafe { console::use_uart(va) };
            kinfo!("console: ns16550a at {base:#x} (mapped at {va:#x})");
        }
    }

    let (kstart, kend) = rv::kernel_range();
    kinfo!("kernel : {kstart:#010x}..{kend:#010x}");
    kinfo!("dtb    : {dtb:#010x} ({} bytes)", fdt.total_size());
    console::QUIET.store(
        fdt.bootargs()
            .unwrap_or("")
            .split_whitespace()
            .any(|a| a == "quiet"),
        core::sync::atomic::Ordering::Relaxed,
    );
    kinfo!("cmdline: {}", fdt.bootargs().unwrap_or(""));
    *BOOTARGS.lock() = Some(String::from(fdt.bootargs().unwrap_or("")));
    kinfo!("initrd : {} KiB", initrd::size() / 1024);
    match sbi::spec_version() {
        Some((major, minor)) => kinfo!("sbi    : v{major}.{minor}"),
        None => kinfo!("sbi    : legacy"),
    }
    for node in fdt.nodes() {
        let Some(compat) = node.prop_str("compatible") else {
            continue;
        };
        if let (Some((addr, size)), 2) = (node.reg().next(), node.depth()) {
            let irq = node
                .interrupt()
                .map(|i| alloc::format!(" irq {i}"))
                .unwrap_or_default();
            kinfo!("device : {:<28} {addr:#010x} +{size:#x}{irq}", compat);
        }
    }

    // Trap self-test: a breakpoint must come back through the trap handler.
    // SAFETY: `ebreak` traps into our handler, which skips it.
    unsafe { core::arch::asm!("ebreak") };

    let timebase = fdt.timebase_frequency().unwrap_or(10_000_000) as u64;
    timer::init(timebase);

    if let Some((base, size)) = fdt
        .find_compatible("riscv,plic0")
        .and_then(|n| n.reg().next())
    {
        let va = mm::paging::map_mmio(base as usize, size as usize);
        // SAFETY: the DTB describes a PLIC there, now mapped.
        unsafe { drivers::plic::init(va) };
        if let Some(irq) = fdt.find_compatible("ns16550a").and_then(|n| n.interrupt()) {
            drivers::plic::enable(irq, tty::uart_interrupt);
            console::enable_rx_interrupt();
        }
    }
    // virtio devices: disks, network, the display and input devices.
    let fb_size = fdt
        .bootargs()
        .unwrap_or("")
        .split_whitespace()
        .find_map(|a| {
            let (w, h) = a.strip_prefix("fb=")?.split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        });
    for node in fdt.all_compatible("virtio,mmio") {
        let Some((base, size)) = node.reg().next() else {
            continue;
        };
        let va = mm::paging::map_mmio(base as usize, size as usize);
        let irq = node.interrupt();
        // SAFETY: the DTB describes a virtio-mmio device there, now mapped.
        if let Some(disk) = unsafe { drivers::virtio::blk::VirtioBlk::probe(va) } {
            kinfo!(
                "disk   : virtio-blk at {base:#x}, {} MiB",
                (disk.capacity * 512) >> 20
            );
            if let Some(irq) = irq {
                drivers::plic::enable(irq, drivers::virtio::blk::interrupt);
            }
            fs::add_disk(disk);
        // SAFETY: as above.
        } else if let Some(nic) = unsafe { drivers::virtio::net::VirtioNet::probe(va) } {
            let m = nic.mac;
            let name = net::inet::add_device(nic);
            if let Some(irq) = node.interrupt() {
                drivers::plic::enable(irq, net::inet::interrupt);
            }
            kinfo!(
                "net    : {name}: virtio-net at {base:#x}, MAC {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
                m[0], m[1], m[2], m[3], m[4], m[5]
            );
        // SAFETY: as above.
        } else if let Some(gpu) = unsafe { drivers::virtio::gpu::Gpu::probe(va, fb_size) } {
            kinfo!(
                "display: virtio-gpu at {base:#x}, {}x{}",
                gpu.info.width,
                gpu.info.height
            );
            if let Some(irq) = irq {
                drivers::plic::enable(irq, drivers::virtio::gpu::interrupt);
            }
            fs::dev::register_char(
                "fb0",
                fs::dev::mkdev(fs::gfxdev::FB_MAJOR, 0),
                alloc::sync::Arc::new(fs::gfxdev::FbDevice(gpu)),
            );
        // SAFETY: as above.
        } else if let Some(share) = unsafe { drivers::virtio::p9::Virtio9p::probe(va) } {
            kinfo!("share  : 9p tag '{}' at {base:#x}", share.tag);
            if let Some(irq) = irq {
                drivers::plic::enable(irq, drivers::virtio::p9::interrupt);
            }
        // SAFETY: as above.
        } else if let Some(dev) = unsafe { drivers::virtio::input::InputDevice::probe(va) } {
            let n = drivers::virtio::input::devices().len() as u32 - 1;
            kinfo!("input  : event{n}: {} at {base:#x}", dev.name);
            if let Some(irq) = irq {
                drivers::plic::enable(irq, drivers::virtio::input::interrupt);
            }
            let minor = fs::gfxdev::EVENT_MINOR_BASE + n;
            fs::dev::register_char(
                &alloc::format!("input/event{n}"),
                fs::dev::mkdev(fs::gfxdev::INPUT_MAJOR, minor),
                alloc::sync::Arc::new(fs::gfxdev::EventDevice { dev, minor }),
            );
        }
    }
    if let Some((base, size)) = fdt
        .find_compatible("google,goldfish-rtc")
        .and_then(|n| n.reg().next())
    {
        let va = mm::paging::map_mmio(base as usize, size as usize);
        // SAFETY: the DTB describes a Goldfish RTC there, now mapped.
        unsafe { time::init_goldfish(va) };
    }

    proc::spawn_kernel_thread("netd", net::inet::netd);
    fs::pagecache::start_flusher();
    proc::spawn_kernel_thread("kinit", kinit);
    // This boot stack now becomes hart 0's scheduler stack.
    proc::sched::run()
}

/// First kernel thread: finishes bring-up once scheduling works, then
/// becomes the first user process (pid 1).
fn kinit() {
    timer::sleep_ticks(5);
    kinfo!(
        "timer  : {} ticks at {} Hz, uptime {} ms, {} context switches",
        timer::ticks(),
        timer::HZ,
        timer::uptime_ns() / 1_000_000,
        proc::sched::context_switches()
    );

    #[cfg(feature = "ktest")]
    {
        ktest::run_all();
        sbi::shutdown(false)
    }
    #[cfg(not(feature = "ktest"))]
    start_userspace()
}

/// Mounts the root file system and runs init as pid 1.
#[cfg(not(feature = "ktest"))]
fn start_userspace() -> ! {
    let ram_only = bootargs().split_whitespace().any(|a| a == "root=initrd");
    if ram_only || !fs::try_disk_root() {
        fs::init_ramfs_root();
        kinfo!("root   : initramfs");
    } else {
        kinfo!("root   : /dev/vda (ext2)");
    }
    println!("{BOOT_OK_MARKER}");
    tty::configure_from_bootargs(&bootargs());

    // Standard streams on the console (no controlling terminal for init).
    let flags = abi::fcntl::O_RDWR | abi::fcntl::O_NOCTTY;
    for _ in 0..3 {
        let f = fs::open("/dev/console", flags, 0).expect("open /dev/console");
        proc::current().files.lock().insert(f, false).unwrap();
    }

    // init.<word> boot arguments are passed to init as arguments.
    let mut argv = alloc::vec![String::from("init")];
    for a in bootargs().split_whitespace() {
        if let Some(rest) = a.strip_prefix("init.") {
            argv.push(String::from(rest));
        }
    }
    let envp = alloc::vec![
        String::from("PATH=/bin:/sbin"),
        String::from("HOME=/root"),
        String::from("TERM=vt100"),
    ];
    for path in ["/sbin/init", "/bin/init"] {
        if let Err(e) = proc::exec_user(path, &argv, &envp) {
            println!("kinit: cannot run {path}: {e:?}");
        }
    }
    panic!("no init program found");
}
