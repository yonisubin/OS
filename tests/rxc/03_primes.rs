fn sieve(n: usize) -> Vec<usize> {
    let mut is_prime = vec![true; n + 1];
    is_prime[0] = false;
    is_prime[1] = false;
    let mut i = 2;
    while i * i <= n {
        if is_prime[i] {
            let mut j = i * i;
            while j <= n {
                is_prime[j] = false;
                j += i;
            }
        }
        i += 1;
    }
    let mut out = Vec::new();
    for k in 0..=n {
        if is_prime[k] {
            out.push(k);
        }
    }
    out
}

fn main() {
    let p = sieve(100);
    println!("{} primes below 100", p.len());
    for i in 0..p.len() {
        print!("{}", p[i]);
        if i + 1 < p.len() {
            print!(",");
        }
    }
    println!();
    let big = sieve(20000);
    println!("largest below 20000: {}", big[big.len() - 1]);
}
