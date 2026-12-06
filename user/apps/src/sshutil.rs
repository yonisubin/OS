//! Helpers shared by sshd, ssh and ssh-keygen: key files, randomness
//! and socket I/O.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use ssh::keys::Ed25519Key;
use ulib::{fs, sys};

pub const HOST_KEY: &str = "/etc/ssh/ssh_host_ed25519_key";

pub fn seed() -> [u8; 32] {
    let mut s = [0u8; 32];
    ulib::rand::fill(&mut s);
    s
}

pub fn generate(comment: &str) -> Ed25519Key {
    Ed25519Key::from_seed(seed(), comment)
}

/// Writes `key` to `path` (mode 600) and `path.pub` (mode 644).
pub fn save_key(key: &Ed25519Key, path: &str) -> Result<(), String> {
    let mut check = [0u8; 4];
    ulib::rand::fill(&mut check);
    let pem = key.to_pem(u32::from_le_bytes(check));
    let _ = fs::remove_file(path);
    fs::write(path, pem.as_bytes()).map_err(|e| format!("{path}: {e}"))?;
    let _ = fs::chmod(path, 0o600);
    let pubf = format!("{path}.pub");
    fs::write(&pubf, format!("{}\n", key.public_line()).as_bytes())
        .map_err(|e| format!("{pubf}: {e}"))?;
    let _ = fs::chmod(&pubf, 0o644);
    Ok(())
}

pub fn load_key(path: &str) -> Result<Ed25519Key, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    Ed25519Key::from_pem(&text).map_err(|e| format!("{path}: {e}"))
}

/// The host key, created on first use.
pub fn host_key(path: &str) -> Result<Ed25519Key, String> {
    if fs::exists(path) {
        return load_key(path);
    }
    let _ = fs::mkdir(fs::dirname(path), 0o755);
    let key = generate(&format!("root@{}", hostname()));
    save_key(&key, path)?;
    Ok(key)
}

pub fn hostname() -> String {
    fs::read_to_string("/etc/hostname")
        .map(|s| String::from(s.trim()))
        .unwrap_or_else(|_| String::from("rux32"))
}

/// Writes all of `d` to a file descriptor.
pub fn write_fd(fd: i32, mut d: &[u8]) -> Result<(), ulib::Errno> {
    while !d.is_empty() {
        let n = sys::write(fd, d)?;
        if n == 0 {
            return Err(ulib::Errno(abi::errno::EIO));
        }
        d = &d[n..];
    }
    Ok(())
}

pub fn set_nonblocking(fd: i32) {
    if let Ok(fl) = sys::fcntl(fd, abi::fcntl::F_GETFL, 0) {
        let _ = sys::fcntl(
            fd,
            abi::fcntl::F_SETFL,
            fl | abi::fcntl::O_NONBLOCK as usize,
        );
    }
}

/// Lines of a file, empty when it cannot be read.
pub fn read_lines(path: &str) -> Vec<String> {
    fs::read_to_string(path)
        .map(|t| t.lines().map(String::from).collect())
        .unwrap_or_default()
}
