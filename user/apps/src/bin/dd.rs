//! dd: copy and convert. if= of= bs= ibs= obs= count= skip= seek=
//! conv=notrunc,ucase,lcase,sync,noerror status=none|progress.
#![no_std]
#![no_main]

use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let (mut inf, mut outf) = (None::<String>, None::<String>);
    let (mut ibs, mut obs) = (512usize, 512usize);
    let (mut count, mut skip, mut seek) = (u64::MAX, 0u64, 0u64);
    let mut conv: Vec<String> = Vec::new();
    let mut quiet = false;
    for a in &env::args()[1..] {
        let Some((k, v)) = a.split_once('=') else {
            eprintln!("dd: unrecognized operand '{a}'");
            return 1;
        };
        let n = || apps::parse_size(v).unwrap_or(0);
        match k {
            "if" => inf = Some(String::from(v)),
            "of" => outf = Some(String::from(v)),
            "bs" => {
                ibs = n() as usize;
                obs = ibs;
            }
            "ibs" => ibs = n() as usize,
            "obs" => obs = n() as usize,
            "count" => count = n(),
            "skip" => skip = n(),
            "seek" => seek = n(),
            "conv" => conv = v.split(',').map(String::from).collect(),
            "status" => quiet = v == "none",
            _ => {
                eprintln!("dd: unrecognized operand '{a}'");
                return 1;
            }
        }
    }
    let ibs = ibs.max(1);
    let obs = obs.max(1);
    use abi::fcntl::*;
    let ifd = match &inf {
        Some(f) => match sys::openat(AT_FDCWD, &fs::cstr(f), O_RDONLY, 0) {
            Ok(fd) => fd,
            Err(e) => {
                eprintln!("dd: {f}: {e}");
                return 1;
            }
        },
        None => 0,
    };
    let ofd = match &outf {
        Some(f) => {
            let trunc = if conv.iter().any(|c| c == "notrunc") || seek > 0 {
                0
            } else {
                O_TRUNC
            };
            match sys::openat(AT_FDCWD, &fs::cstr(f), O_WRONLY | O_CREAT | trunc, 0o644) {
                Ok(fd) => fd,
                Err(e) => {
                    eprintln!("dd: {f}: {e}");
                    return 1;
                }
            }
        }
        None => 1,
    };
    if skip > 0 && sys::lseek(ifd, (skip * ibs as u64) as i64, SEEK_SET).is_err() {
        let mut junk = vec![0u8; ibs];
        for _ in 0..skip {
            let _ = sys::read(ifd, &mut junk);
        }
    }
    if seek > 0 {
        let _ = sys::lseek(ofd, (seek * obs as u64) as i64, SEEK_SET);
    }
    let (mut full_in, mut part_in, mut bytes) = (0u64, 0u64, 0u64);
    let mut buf = vec![0u8; ibs];
    let mut pending: Vec<u8> = Vec::new();
    let t0 = ulib::time::uptime_ms();
    while full_in + part_in < count {
        let mut got = 0;
        while got < ibs {
            match sys::read(ifd, &mut buf[got..]) {
                Ok(0) => break,
                Ok(n) => got += n,
                Err(e) => {
                    if conv.iter().any(|c| c == "noerror") {
                        break;
                    }
                    eprintln!("dd: read error: {e}");
                    return 1;
                }
            }
            if ifd == 0 {
                break;
            }
        }
        if got == 0 {
            break;
        }
        if got == ibs {
            full_in += 1;
        } else {
            part_in += 1;
        }
        let mut blk = buf[..got].to_vec();
        if conv.iter().any(|c| c == "sync") {
            blk.resize(ibs, 0);
        }
        if conv.iter().any(|c| c == "ucase") {
            blk.make_ascii_uppercase();
        }
        if conv.iter().any(|c| c == "lcase") {
            blk.make_ascii_lowercase();
        }
        pending.extend(blk);
        while pending.len() >= obs {
            let _ = io::write_all(ofd, &pending[..obs]);
            bytes += obs as u64;
            pending.drain(..obs);
        }
    }
    if !pending.is_empty() {
        let _ = io::write_all(ofd, &pending);
        bytes += pending.len() as u64;
    }
    if !quiet {
        let ms = (ulib::time::uptime_ms() - t0).max(1);
        eprintln!("{full_in}+{part_in} records in");
        eprintln!(
            "{}+{} records out",
            bytes / obs as u64,
            u64::from(bytes % obs as u64 != 0)
        );
        eprintln!(
            "{bytes} bytes copied, {}.{:03} s, {} B/s",
            ms / 1000,
            ms % 1000,
            bytes * 1000 / ms
        );
    }
    0
}
