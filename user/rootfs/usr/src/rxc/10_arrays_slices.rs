fn sum(v: &[i32]) -> i32 {
    let mut s = 0;
    for i in 0..v.len() {
        s += v[i];
    }
    s
}

fn bubble_sort(v: &mut Vec<i32>) {
    let n = v.len();
    for i in 0..n {
        for j in 0..n - 1 - i {
            if v[j] > v[j + 1] {
                v.swap(j, j + 1);
            }
        }
    }
}

fn main() {
    let arr = [5, 3, 8, 1, 9, 2];
    println!("sum {} len {}", sum(&arr), arr.len());
    println!("middle {}", sum(&arr[1..4]));
    let mut v = vec![10, -2, 33, 4, 0, 7];
    bubble_sort(&mut v);
    for i in 0..v.len() {
        print!("{} ", v[i]);
    }
    println!();
    println!("tail sum {}", sum(&v[3..]));
    let mut grid = [[0; 4]; 3];
    for r in 0..3 {
        for c in 0..4 {
            grid[r][c] = r * 4 + c;
        }
    }
    println!("grid[2][3] = {}", grid[2][3]);
    let words = ["alpha", "beta", "gamma"];
    for i in 0..words.len() {
        print!("{}:{} ", words[i], words[i].len());
    }
    println!();
    let empty: [i32; 0] = [];
    println!("empty sum {}", sum(&empty));
}
