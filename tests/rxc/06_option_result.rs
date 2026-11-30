fn parse_digit(c: char) -> Option<u32> {
    if c >= '0' && c <= '9' {
        Some(c as u32 - '0' as u32)
    } else {
        None
    }
}

fn parse_number(s: &str) -> Result<u32, String> {
    let bytes = s.as_bytes();
    if bytes.len() == 0 {
        return Err(String::from("empty"));
    }
    let mut v = 0;
    for i in 0..bytes.len() {
        let d = match parse_digit(bytes[i] as char) {
            Some(d) => d,
            None => return Err(format!("bad digit at {}", i)),
        };
        v = v * 10 + d;
    }
    Ok(v)
}

fn sum_two(a: &str, b: &str) -> Result<u32, String> {
    let x = parse_number(a)?;
    let y = parse_number(b)?;
    Ok(x + y)
}

fn first_even(v: &Vec<i32>) -> Option<i32> {
    for i in 0..v.len() {
        if v[i] % 2 == 0 {
            return Some(v[i]);
        }
    }
    None
}

fn main() {
    match sum_two("123", "877") {
        Ok(v) => println!("sum = {}", v),
        Err(e) => println!("error: {}", e),
    }
    match sum_two("12x", "1") {
        Ok(v) => println!("sum = {}", v),
        Err(e) => println!("error: {}", e),
    }
    if let Err(e) = parse_number("") {
        println!("error: {}", e);
    }
    let v = vec![3, 5, 8, 9];
    println!("first even: {}", first_even(&v).unwrap_or(-1));
    println!("none: {}", first_even(&vec![1, 3]).is_none());
    let mut stack = vec![1, 2, 3];
    while let Some(top) = stack.pop() {
        print!("{} ", top);
    }
    println!();
    let r: Result<i32, String> = Ok(7);
    println!("ok? {} value {}", r.is_ok(), r.unwrap());
}
