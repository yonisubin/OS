use std::path::PathBuf;

fn main() {
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    println!("cargo:rustc-link-arg-bins=-T{dir}/linker.ld");
    println!("cargo:rerun-if-changed=linker.ld");

    // The initial RAM archive (built by `cargo xtask`) is embedded into the
    // kernel. Without one, an empty archive is used.
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("initrd.bin");
    println!("cargo:rerun-if-env-changed=RUX32_INITRD");
    match std::env::var("RUX32_INITRD") {
        Ok(path) if !path.is_empty() => {
            println!("cargo:rerun-if-changed={path}");
            std::fs::copy(&path, &out).expect("copy initrd");
        }
        _ => std::fs::write(&out, b"").unwrap(),
    }
}
