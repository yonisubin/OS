//! service: start, stop and inspect system services.
//!
//! Usage: service list
//!        service NAME start|stop|restart|status
//!        service reload
//!
//! Services are defined by files in /etc/services.d (see `man init`) and
//! supervised by init: a service that exits is restarted as its file
//! says. `status` exits 3 when the service is not running. Changing
//! anything needs root; `list` and `status` work for everyone.
#![no_std]
#![no_main]

use apps::initctl::{request, Status};
#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let a: Vec<&str> = args[1..].iter().map(|s| s.as_str()).collect();
    let req = match a.as_slice() {
        ["list"] | [] => String::from("list"),
        ["reload"] => String::from("reload"),
        [name, cmd @ ("start" | "stop" | "restart" | "status")] => format!("{cmd} {name}"),
        _ => {
            eprintln!(
                "usage: service list | service NAME start|stop|restart|status | service reload"
            );
            return 2;
        }
    };
    match request(&req) {
        Ok((st, msg)) => {
            if req == "list" && st == Status::Ok {
                println!("{:<12} {:<9} STATE", "SERVICE", "BOOT");
            }
            match st {
                Status::Ok => {
                    print!("{msg}");
                    0
                }
                Status::Stopped => {
                    print!("{msg}");
                    3
                }
                Status::Err => {
                    eprint!("service: {msg}");
                    1
                }
            }
        }
        Err(e) => {
            eprintln!("service: {e}");
            1
        }
    }
}
