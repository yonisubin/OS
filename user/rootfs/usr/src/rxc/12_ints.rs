fn main() {
    let a: u8 = 250;
    let b = a.wrapping_add(10);
    println!("u8 wrap {}", b);
    let c: i8 = -128;
    println!("i8 {} as u8 {}", c, c as u8);
    let d: u32 = 0xdead_beef;
    println!("hex parts {} {}", d >> 16, d & 0xffff);
    println!("shifts {} {}", 1u32 << 31, -16i32 >> 2);
    println!("div {} rem {} {}", -7 / 2, -7 % 2, 7 % -2);
    println!("unsigned div {}", 4000000000u32 / 3);
    println!("max {} min {}", i32::MAX, i32::MIN);
    println!("u16 {}", 65535u16 as i16);
    println!("casts {} {} {}", 300i32 as u8, -1i32 as u32, 200u8 as i8);
    println!("abs {} pow {}", (-42i32).abs(), 3i32.pow(5));
    println!("min {} max {}", 4.min(9), 4.max(9));
    let x: usize = 17;
    println!("usize {} pow2 {}", x * 3, 64usize.is_power_of_two());
    println!("bits {} {} {}", 0b1010 & 0b0110, 0b1010 | 0b0110, 0b1010 ^ 0b0110);
    println!("not {}", !0u8);
    let big = 1_000_000;
    println!("mul {}", big * 1000);
}
