//! Text and data processing shared by Rux32 user programs: POSIX regular
//! expressions, message digests and checksums, and DEFLATE/gzip.
//! `no_std` + `alloc`, so it is tested on the host and runs in Rux32.

#![no_std]

extern crate alloc;

pub mod crypt;
pub mod deflate;
pub mod fmath;
pub mod hash;
pub mod regex;
