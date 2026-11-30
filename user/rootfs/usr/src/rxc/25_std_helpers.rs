use std::cmp;
use std::mem;

fn main() {
    let mut a = 1;
    let mut b = 2;
    mem::swap(&mut a, &mut b);
    println!("a {} b {}", a, b);
    println!("max {} min {}", cmp::max(3, 8), cmp::min(3, 8));
    let mut s1 = String::from("left");
    let mut s2 = String::from("right");
    std::mem::swap(&mut s1, &mut s2);
    println!("{} {}", s1, s2);
    let n: i32 = -17;
    println!("signum {} abs {}", n.signum(), n.abs());
    println!("to_string {}", 255u8.to_string());
}
