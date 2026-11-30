fn show(v: &Vec<i32>) {
    print!("[");
    for i in 0..v.len() {
        if i > 0 {
            print!(", ");
        }
        print!("{}", v[i]);
    }
    println!("]");
}

fn main() {
    let mut v = vec![1, 2, 3];
    v.insert(0, 0);
    v.insert(4, 4);
    show(&v);
    let removed = v.remove(2);
    println!("removed {}", removed);
    show(&v);
    println!("contains 3: {}, 9: {}", v.contains(&3), v.contains(&9));
    v.reverse();
    show(&v);
    let mut w = v.clone();
    w.push(100);
    show(&v);
    show(&w);
    w.extend_from_slice(&[7, 8]);
    show(&w);
    println!("last {} first {}", w.last().unwrap(), w.first().unwrap());
    println!("get 1 {} get 99 {}", w.get(1).is_some(), w.get(99).is_some());
    w.truncate(2);
    show(&w);
    w.clear();
    println!("empty {}", w.is_empty());
    let mut strs: Vec<String> = Vec::new();
    for i in 0..3 {
        strs.push(format!("item{}", i));
    }
    for i in 0..strs.len() {
        print!("{} ", strs[i]);
    }
    println!();
}
