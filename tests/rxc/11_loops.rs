fn main() {
    let mut n = 27u32;
    let steps = loop {
        if n == 1 {
            break 0;
        }
        let mut count = 0;
        while n != 1 {
            n = if n % 2 == 0 { n / 2 } else { 3 * n + 1 };
            count += 1;
        }
        break count;
    };
    println!("collatz(27) steps = {}", steps);
    let mut found = (0, 0);
    'outer: for a in 1..20 {
        for b in a..20 {
            if a * a + b * b == 13 * 13 {
                found = (a, b);
                break 'outer;
            }
        }
    }
    println!("found {} {}", found.0, found.1);
    let mut odds = 0;
    for i in 0..20 {
        if i % 2 == 0 {
            continue;
        }
        odds += i;
    }
    println!("odds {}", odds);
    let mut x = 0;
    while x < 100 {
        x += 7;
    }
    println!("x {}", x);
    let mut countdown = 3;
    loop {
        print!("{}..", countdown);
        countdown -= 1;
        if countdown == 0 {
            break;
        }
    }
    println!("liftoff");
}
