//! `cargo xtask web`: builds the browser version into target/web, serves it
//! locally, and runs the headless browser test.

use crate::{check, fail, root, Opts};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;

/// RAM and disk sizes of the web machine (kept small for phones).
const WEB_RAM_MB: u32 = 64;
const WEB_DISK_MB: u64 = 32;

fn fnv(data: &[u8], mut h: u64) -> u64 {
    for &b in data {
        h ^= b as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}

/// Encodes a disk image keeping only non-zero 4 KiB blocks.
pub fn sparse(img: &[u8]) -> Vec<u8> {
    const BS: usize = 4096;
    let blocks: Vec<usize> = (0..img.len() / BS)
        .filter(|&i| img[i * BS..(i + 1) * BS].iter().any(|&b| b != 0))
        .collect();
    let mut out = Vec::with_capacity(20 + blocks.len() * (BS + 4));
    out.extend_from_slice(b"RUXSPRS1");
    out.extend_from_slice(&(img.len() as u32).to_le_bytes());
    out.extend_from_slice(&(BS as u32).to_le_bytes());
    out.extend_from_slice(&(blocks.len() as u32).to_le_bytes());
    for i in blocks {
        out.extend_from_slice(&(i as u32).to_le_bytes());
        out.extend_from_slice(&img[i * BS..(i + 1) * BS]);
    }
    out
}

/// Builds everything into target/web and returns that directory.
pub fn build(_opts: &Opts) -> PathBuf {
    let release = Opts {
        release: true,
        emu: false,
        gdb: false,
        fresh: false,
        ram: false,
        gui: false,
        share: None,
    };
    let (kernel, files) = crate::build_all_files(&release);
    check(
        crate::cargo()
            .args([
                "build",
                "--package",
                "rux-emu-wasm",
                "--target",
                "wasm32-unknown-unknown",
                "--release",
            ])
            .status(),
        "WebAssembly build",
    );
    let out = root().join("target/web");
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).unwrap();

    let wasm_src = root().join("target/wasm32-unknown-unknown/release/rux_emu_wasm.wasm");
    check(
        Command::new(crate::llvm_tool("llvm-strip"))
            .arg("--strip-debug")
            .arg("-o")
            .arg(out.join("rux-emu.wasm"))
            .arg(&wasm_src)
            .status(),
        "llvm-strip (wasm)",
    );
    check(
        Command::new(crate::llvm_tool("llvm-strip"))
            .arg("--strip-debug")
            .arg("-o")
            .arg(out.join("kernel.elf"))
            .arg(&kernel)
            .status(),
        "llvm-strip (kernel)",
    );
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as u32)
        .unwrap_or(0);
    let img = mkfs_rux::build_image(WEB_DISK_MB, &files, now)
        .unwrap_or_else(|e| fail(&format!("mkfs: {e}")));
    std::fs::write(out.join("disk.sparse"), sparse(&img)).unwrap();

    // Version: hash of the OS image (changing it resets saved disk blocks
    // in visitors' browsers, since they would no longer match).
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for f in ["rux-emu.wasm", "kernel.elf", "disk.sparse"] {
        h = fnv(&std::fs::read(out.join(f)).unwrap(), h);
    }
    let version = format!("{h:016x}");
    std::fs::write(
        out.join("version.json"),
        format!("{{\"version\":\"{version}\",\"ram_mb\":{WEB_RAM_MB}}}\n"),
    )
    .unwrap();

    for e in std::fs::read_dir(root().join("web")).unwrap().flatten() {
        let p = e.path();
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        let mut data = std::fs::read(&p).unwrap();
        if name == "sw.js" {
            data = String::from_utf8(data)
                .unwrap()
                .replace("__RUX32_VERSION__", &version)
                .into_bytes();
        }
        std::fs::write(out.join(&name), data).unwrap();
    }
    let size: u64 = std::fs::read_dir(&out)
        .unwrap()
        .flatten()
        .map(|e| e.metadata().unwrap().len())
        .sum();
    println!("web build: {} ({} KiB total)", out.display(), size / 1024);
    out
}

fn content_type(p: &Path) -> &'static str {
    match p.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "wasm" => "application/wasm",
        _ => "application/octet-stream",
    }
}

/// Serves `dir` on 127.0.0.1:`port` (0 = any) in a background thread;
/// returns the URL.
pub fn serve(dir: PathBuf, port: u16) -> String {
    let listener =
        TcpListener::bind(("127.0.0.1", port)).unwrap_or_else(|e| fail(&format!("bind: {e}")));
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let dir = dir.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(&stream);
                let mut first = String::new();
                if reader.read_line(&mut first).is_err() {
                    return;
                }
                loop {
                    let mut l = String::new();
                    if reader.read_line(&mut l).is_err() || l == "\r\n" || l.is_empty() {
                        break;
                    }
                }
                let path = first.split_whitespace().nth(1).unwrap_or("/");
                let path = path.split('?').next().unwrap_or("/");
                let rel = if path == "/" {
                    "index.html"
                } else {
                    path.trim_start_matches('/')
                };
                let file = dir.join(rel);
                let mut s = &stream;
                if rel.contains("..") || !file.is_file() {
                    let _ = s.write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                    return;
                }
                let body = std::fs::read(&file).unwrap_or_default();
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n",
                    content_type(&file),
                    body.len()
                );
                let _ = s.write_all(head.as_bytes());
                let _ = s.write_all(&body);
            });
        }
    });
    format!("http://{addr}/")
}

pub fn web(opts: &Opts, args: &[String]) {
    let dir = build(opts);
    if args.iter().any(|a| a == "serve") {
        let url = serve(dir, 8032);
        println!("serving the Rux32 web version at {url} (Ctrl-C to stop)");
        loop {
            std::thread::park();
        }
    }
    if args.iter().any(|a| a == "test") {
        let url = serve(dir, 0);
        println!("==> browser test against {url}");
        check(
            Command::new("node")
                .arg(root().join("tests/web/smoke.cjs"))
                .arg(&url)
                .arg(root().join("target"))
                .status(),
            "browser test (node + playwright)",
        );
    }
}
