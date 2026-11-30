fn fib_rec(n: u32) -> u32 {
    if n < 2 { n } else { fib_rec(n - 1) + fib_rec(n - 2) }
}

fn fib_iter(n: u32) -> u32 {
    let mut a = 0;
    let mut b = 1;
    let mut i = 0;
    while i < n {
        let t = a + b;
        a = b;
        b = t;
        i += 1;
    }
    a
}

fn main() {
    for n in 0..15 {
        print!("{} ", fib_rec(n));
    }
    println!();
    println!("fib(40) = {}", fib_iter(40));
    assert_eq!(fib_rec(20), fib_iter(20));
}
