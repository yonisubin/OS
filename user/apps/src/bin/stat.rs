//! stat: display file status.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let (_, files) = parse_flags(env::args());
    let mut st = 0;
    for f in &files {
        match fs::lstat(f) {
            Ok(s) => {
                let kind = match s.mode & abi::mode::S_IFMT {
                    abi::mode::S_IFDIR => "directory",
                    abi::mode::S_IFREG => "regular file",
                    abi::mode::S_IFLNK => "symbolic link",
                    abi::mode::S_IFCHR => "character device",
                    abi::mode::S_IFBLK => "block device",
                    abi::mode::S_IFIFO => "fifo",
                    _ => "unknown",
                };
                println!("  File: {f}");
                println!(
                    "  Size: {:<10} Blocks: {:<6} IO Block: {} {kind}",
                    s.size, s.blocks, s.blksize
                );
                println!(
                    "Device: {:<10} Inode: {:<8} Links: {}",
                    s.dev, s.ino, s.nlink
                );
                println!(
                    "Access: ({:04o}/{})  Uid: {}  Gid: {}",
                    s.mode & 0o7777,
                    fs::mode_string(s.mode),
                    s.uid,
                    s.gid
                );
                let (y, mo, d, h, mi, se, _) = ulib::time::civil(s.mtime);
                println!("Modify: {y}-{mo:02}-{d:02} {h:02}:{mi:02}:{se:02}");
            }
            Err(e) => {
                eprintln!("stat: {f}: {e}");
                st = 1;
            }
        }
    }
    st
}
