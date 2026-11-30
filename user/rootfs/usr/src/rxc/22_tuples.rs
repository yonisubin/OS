fn min_max(v: &[i32]) -> (i32, i32) {
    let mut lo = v[0];
    let mut hi = v[0];
    for i in 1..v.len() {
        if v[i] < lo {
            lo = v[i];
        }
        if v[i] > hi {
            hi = v[i];
        }
    }
    (lo, hi)
}

fn divmod(a: u32, b: u32) -> (u32, u32) {
    (a / b, a % b)
}

fn main() {
    let (lo, hi) = min_max(&[4, -2, 9, 0]);
    println!("lo {} hi {}", lo, hi);
    let t = divmod(17, 5);
    println!("17 = 5*{} + {}", t.0, t.1);
    let nested = ((1, 2), (3, (4, 5)));
    let ((a, _), (c, (d, e))) = nested;
    println!("{} {} {} {}", a, c, d, e);
    let mut pair = (1, 2);
    pair = (pair.1, pair.0);
    println!("swapped {} {}", pair.0, pair.1);
    let points = vec![(0, 0), (3, 4), (6, 8)];
    let mut total = 0;
    for i in 0..points.len() {
        let (x, y) = points[i];
        total += x + y;
    }
    println!("total {}", total);
}
