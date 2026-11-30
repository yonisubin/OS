fn caesar(s: &str, k: u8) -> String {
    let b = s.as_bytes();
    let mut out = String::new();
    for i in 0..b.len() {
        let c = b[i];
        if c >= b'a' && c <= b'z' {
            out.push(((c - b'a' + k) % 26 + b'a') as char);
        } else if c >= b'A' && c <= b'Z' {
            out.push(((c - b'A' + k) % 26 + b'A') as char);
        } else {
            out.push(c as char);
        }
    }
    out
}

fn main() {
    let msg = "Hello, RISC-V!";
    let enc = caesar(msg, 3);
    println!("{} -> {} -> {}", msg, enc, caesar(&enc, 23));
    let c = 'q';
    println!("{} {} {}", c.is_ascii_alphabetic(), c.to_ascii_uppercase(), c as u32);
    println!("{} {}", '7'.is_ascii_digit(), ' '.is_ascii_whitespace());
    println!("{}", (b'a' + 2) as char);
    let mut digits = 0;
    let text = "a1b22c333";
    let tb = text.as_bytes();
    for i in 0..tb.len() {
        if (tb[i] as char).is_ascii_digit() {
            digits += 1;
        }
    }
    println!("digits {}", digits);
    println!("{:?} {:?}", 'x', "quoted");
}
