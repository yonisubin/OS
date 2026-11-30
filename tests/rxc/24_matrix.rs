fn mul(a: &Vec<Vec<i32>>, b: &Vec<Vec<i32>>) -> Vec<Vec<i32>> {
    let n = a.len();
    let m = b[0].len();
    let k = b.len();
    let mut c = Vec::new();
    for i in 0..n {
        let mut row = Vec::new();
        for j in 0..m {
            let mut s = 0;
            for x in 0..k {
                s += a[i][x] * b[x][j];
            }
            row.push(s);
        }
        c.push(row);
    }
    c
}

fn main() {
    let a = vec![vec![1, 2], vec![3, 4]];
    let b = vec![vec![5, 6], vec![7, 8]];
    let c = mul(&a, &b);
    for i in 0..c.len() {
        for j in 0..c[i].len() {
            print!("{} ", c[i][j]);
        }
        println!();
    }
    let mut id = vec![vec![0; 3]; 3];
    for i in 0..3 {
        id[i][i] = 1;
    }
    let p = mul(&id, &id);
    println!("trace {}", p[0][0] + p[1][1] + p[2][2]);
}
