fn reverse(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::new();
    let mut i = b.len();
    while i > 0 {
        i -= 1;
        out.push(b[i] as char);
    }
    out
}

fn count_vowels(s: &str) -> usize {
    let mut n = 0;
    let b = s.as_bytes();
    for i in 0..b.len() {
        let c = b[i] as char;
        if c == 'a' || c == 'e' || c == 'i' || c == 'o' || c == 'u' {
            n += 1;
        }
    }
    n
}

fn describe(word: &str) -> &str {
    match word {
        "rust" => "a language",
        "risc-v" => "an ISA",
        _ => "unknown",
    }
}

fn main() {
    let mut s = String::from("Hello");
    s.push_str(", ");
    s.push_str("world");
    s.push('!');
    println!("{} ({} bytes)", s, s.len());
    println!("reversed: {}", reverse(&s));
    println!("vowels: {}", count_vowels("operating system"));
    let a = String::from("abc");
    let b = "abc";
    println!("equal: {} {}", a == b, a.as_str() == "abd");
    println!("rust is {}", describe("rust"));
    println!("risc-v is {}", describe("risc-v"));
    println!("go is {}", describe("go"));
    let num = 1234;
    let t = format!("[{}|{}]", num, "x");
    println!("{} has len {}", t, t.len());
    println!("starts: {}", s.as_str().starts_with("Hell"));
    let u = 'é';
    let mut w = String::new();
    w.push(u);
    println!("{} is {} bytes", w, w.len());
}
