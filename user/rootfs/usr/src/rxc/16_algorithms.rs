fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

fn binary_search(v: &Vec<i32>, target: i32) -> Option<usize> {
    let mut lo = 0;
    let mut hi = v.len();
    while lo < hi {
        let mid = (lo + hi) / 2;
        if v[mid] == target {
            return Some(mid);
        } else if v[mid] < target {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    None
}

fn is_palindrome(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() == 0 {
        return true;
    }
    let mut i = 0;
    let mut j = b.len() - 1;
    while i < j {
        if b[i] != b[j] {
            return false;
        }
        i += 1;
        j -= 1;
    }
    true
}

fn main() {
    println!("gcd {} {}", gcd(1071, 462), gcd(17, 5));
    let mut v = Vec::new();
    let mut seed: u32 = 7;
    for _ in 0..50 {
        seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
        v.push(((seed >> 16) % 1000) as i32);
    }
    v.sort();
    println!("min {} max {}", v[0], v[v.len() - 1]);
    let target = v[17];
    match binary_search(&v, target) {
        Some(i) => println!("found {} (value check {})", v[i] == target, i <= 17),
        None => println!("not found"),
    }
    println!("missing {}", binary_search(&v, 5000).is_none());
    println!("{} {} {}", is_palindrome("racecar"), is_palindrome("rux32"), is_palindrome(""));
}
