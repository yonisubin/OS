//! mkfs-rux: create and inspect Rux32 ext2 images.
//!
//!   mkfs-rux new <image> <size-MiB> [<directory>]
//!   mkfs-rux ls <image> [<path>]
//!   mkfs-rux cat <image> <path>

use std::path::Path;

fn collect(base: &Path, dir: &Path, out: &mut Vec<mkfs_rux::FileSpec>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        let rel = format!("/{}", p.strip_prefix(base).unwrap().to_string_lossy());
        if p.is_dir() {
            out.push((rel, 0o040755, Vec::new()));
            collect(base, &p, out);
        } else {
            out.push((rel, 0o100644, std::fs::read(&p).unwrap()));
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let usage =
        "usage: mkfs-rux new <image> <size-MiB> [<dir>] | ls <image> [<path>] | cat <image> <path>";
    match args.get(1).map(|s| s.as_str()) {
        Some("new") if args.len() >= 4 => {
            let size: u64 = args[3].parse().expect("size in MiB");
            let mut files = Vec::new();
            if let Some(d) = args.get(4) {
                collect(Path::new(d), Path::new(d), &mut files);
            }
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as u32)
                .unwrap_or(0);
            let img = mkfs_rux::build_image(size, &files, now).unwrap_or_else(|e| {
                eprintln!("mkfs-rux: {e}");
                std::process::exit(1)
            });
            std::fs::write(&args[2], img).unwrap();
        }
        Some("ls") if args.len() >= 3 => {
            let img = std::fs::read(&args[2]).unwrap();
            let path = args.get(3).map(|s| s.as_str()).unwrap_or("/");
            match mkfs_rux::list(img, path) {
                Ok(entries) => {
                    for (name, size) in entries {
                        println!("{size:>10} {name}");
                    }
                }
                Err(e) => {
                    eprintln!("mkfs-rux: {e}");
                    std::process::exit(1);
                }
            }
        }
        Some("cat") if args.len() >= 4 => {
            let img = std::fs::read(&args[2]).unwrap();
            match mkfs_rux::cat(img, &args[3]) {
                Ok(data) => {
                    use std::io::Write;
                    std::io::stdout().write_all(&data).unwrap();
                }
                Err(e) => {
                    eprintln!("mkfs-rux: {e}");
                    std::process::exit(1);
                }
            }
        }
        _ => {
            eprintln!("{usage}");
            std::process::exit(2);
        }
    }
}
