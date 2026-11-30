fn main() {
    let name = "rux";
    let n = 32;
    println!("{}{}", name, n);
    println!("{name} has {n} bits");
    println!("{{literal}} braces and {}", true);
    println!("{0} {1} {0}", "a", "b");
    print!("no newline, ");
    print!("then ");
    println!("newline");
    let s = format!("{}-{}-{}", 1, 'x', false);
    println!("{} ({})", s, s.len());
    println!("debug {:?} {:?} {:?}", 42, "str", 'c');
    eprintln!("this goes to stderr");
    let v = vec![1, 2];
    println!("len {}", v.len());
    println!("{}", -0);
    println!("{}", u32::MAX);
}
