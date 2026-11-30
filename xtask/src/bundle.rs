//! `cargo xtask bundle`: a self-contained release bundle for the host
//! platform (kernel, disk image, rux-emu, launcher), archived as
//! target/bundle/rux32-<platform>.tar.gz (or .zip on Windows).

use crate::{check, fail, root, Opts};
use std::path::PathBuf;
use std::process::Command;

const DISK_MB: u64 = 64;

pub fn platform() -> String {
    if let Ok(p) = std::env::var("RUX32_PLATFORM") {
        return p;
    }
    let os = match std::env::consts::OS {
        "macos" => "macos",
        "windows" => "windows",
        _ => "linux",
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "aarch64",
        a => a,
    };
    format!("{os}-{arch}")
}

pub fn bundle(_opts: &Opts) -> PathBuf {
    let release = Opts {
        release: true,
        emu: false,
        gdb: false,
        fresh: false,
        ram: false,
    };
    let (kernel, files) = crate::build_all_files(&release);
    check(
        crate::cargo()
            .args(["build", "--package", "rux-emu", "--release"])
            .status(),
        "rux-emu build",
    );
    let windows = cfg!(windows);
    let name = format!("rux32-{}", platform());
    let out = root().join("target/bundle");
    let dir = out.join(&name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    std::fs::create_dir_all(dir.join("share")).unwrap();

    let exe = if windows { "rux-emu.exe" } else { "rux-emu" };
    std::fs::copy(
        root().join("target/release").join(exe),
        dir.join("bin").join(exe),
    )
    .unwrap_or_else(|e| fail(&format!("copy rux-emu: {e}")));
    check(
        Command::new(crate::llvm_tool("llvm-strip"))
            .arg("--strip-debug")
            .arg("-o")
            .arg(dir.join("share/kernel.elf"))
            .arg(&kernel)
            .status(),
        "llvm-strip",
    );
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as u32)
        .unwrap_or(0);
    let img =
        mkfs_rux::build_image(DISK_MB, &files, now).unwrap_or_else(|e| fail(&format!("mkfs: {e}")));
    std::fs::write(dir.join("share/disk.img"), img).unwrap();
    let launcher = if windows { "rux32.cmd" } else { "rux32" };
    std::fs::copy(root().join("install").join(launcher), dir.join(launcher)).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join(launcher);
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let version = std::env::var("RUX32_VERSION")
        .unwrap_or_else(|_| format!("Rux32 {}", env!("CARGO_PKG_VERSION")));
    std::fs::write(dir.join("VERSION"), format!("{version} ({})\n", platform())).unwrap();
    std::fs::write(
        dir.join("README.txt"),
        "Rux32: a UNIX-like operating system for 32-bit RISC-V, written in Rust.\n\n\
         Start it with the `rux32` launcher (rux32.cmd on Windows):\n\
         \x20 rux32          boot Rux32 (your disk is kept between runs)\n\
         \x20 rux32 test     run the built-in self-tests\n\
         \x20 rux32 reset    start over with a fresh disk\n\n\
         Inside Rux32 type `help`, `ls /bin`, and `poweroff` to quit.\n\
         Source and documentation: https://github.com/yonisubin/OS\n",
    )
    .unwrap();

    let archive = if windows {
        let a = out.join(format!("{name}.zip"));
        let _ = std::fs::remove_file(&a);
        check(
            Command::new("powershell")
                .args(["-NoProfile", "-Command"])
                .arg(format!(
                    "Compress-Archive -Path '{}' -DestinationPath '{}'",
                    dir.display(),
                    a.display()
                ))
                .status(),
            "Compress-Archive",
        );
        a
    } else {
        let a = out.join(format!("{name}.tar.gz"));
        check(
            Command::new("tar")
                .current_dir(&out)
                .args(["-czf"])
                .arg(&a)
                .arg(&name)
                .status(),
            "tar",
        );
        a
    };
    println!(
        "bundle: {} ({} KiB)",
        archive.display(),
        std::fs::metadata(&archive)
            .map(|m| m.len() / 1024)
            .unwrap_or(0)
    );
    archive
}
