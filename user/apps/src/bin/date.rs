//! date: print the date and time (UTC).
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let t = ulib::time::now();
    if env::args().get(1).map(|s| s.as_str()) == Some("+%s") {
        println!("{t}");
        return 0;
    }
    let (y, mo, d, h, mi, s, wd) = ulib::time::civil(t);
    const W: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const M: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    println!(
        "{} {} {:>2} {h:02}:{mi:02}:{s:02} UTC {y}",
        W[wd as usize],
        M[(mo - 1) as usize],
        d
    );
    0
}
