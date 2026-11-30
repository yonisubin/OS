//! rxc (host build): `rxc main.rs [-o output]`.

use std::path::{Path, PathBuf};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut input = None;
    let mut output = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-o" => {
                output = args.get(i + 1).cloned();
                i += 1;
            }
            "-h" | "--help" => {
                println!("usage: rxc main.rs [-o output]");
                return;
            }
            a => input = Some(a.to_string()),
        }
        i += 1;
    }
    let Some(input) = input else {
        eprintln!("usage: rxc main.rs [-o output]");
        std::process::exit(2);
    };
    let src = std::fs::read_to_string(&input).unwrap_or_else(|e| {
        eprintln!("rxc: {input}: {e}");
        std::process::exit(1)
    });
    let dir: PathBuf = Path::new(&input)
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_default();
    let mut loader = |rel: &str| -> Option<String> {
        std::fs::read_to_string(dir.join(format!("{rel}.rs")))
            .or_else(|_| std::fs::read_to_string(dir.join(rel).join("mod.rs")))
            .ok()
    };
    match rxc::compile(&input, &src, &mut loader) {
        Ok(elf) => {
            let out = output.unwrap_or_else(|| {
                Path::new(&input)
                    .file_stem()
                    .unwrap()
                    .to_string_lossy()
                    .to_string()
            });
            std::fs::write(&out, elf).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&out, std::fs::Permissions::from_mode(0o755));
            }
        }
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}
