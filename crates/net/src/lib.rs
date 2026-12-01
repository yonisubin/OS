//! Rux32's TCP/IP stack: Ethernet, ARP, IPv4 (with reassembly), ICMP,
//! UDP and TCP, without I/O of its own. Used by the kernel (sockets) and
//! by the emulator's NAT gateway. `no_std` + `alloc`.

#![no_std]

extern crate alloc;

pub mod dhcp;
pub mod dns;
pub mod stack;
pub mod tcp;
pub mod wire;

pub use stack::{Error, Iface, Result, Route, Stack};
pub use wire::{Ip, Mac};

#[cfg(test)]
mod tests;
