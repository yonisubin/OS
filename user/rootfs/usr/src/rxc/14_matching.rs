fn classify(n: i32) -> &'static str {
    match n {
        i32::MIN..=-1 => "negative",
        0 => "zero",
        1 | 2 | 3 => "small",
        x if x % 2 == 0 => "even",
        _ => "odd",
    }
}

enum Msg {
    Quit,
    Move { x: i32, y: i32 },
    Write(String),
    Color(u8, u8, u8),
}

fn handle(m: &Msg) -> String {
    match m {
        Msg::Quit => String::from("quit"),
        Msg::Move { x, y: 0 } => format!("move horizontally to {}", x),
        Msg::Move { x, y } => format!("move to {},{}", x, y),
        Msg::Write(s) => format!("write '{}'", s),
        Msg::Color(r, _, b) if *r == *b => String::from("symmetric color"),
        Msg::Color(r, g, b) => format!("color {} {} {}", r, g, b),
    }
}

fn main() {
    let nums = [-5, 0, 2, 10, 11];
    for i in 0..nums.len() {
        println!("{} is {}", nums[i], classify(nums[i]));
    }
    let msgs = vec![
        Msg::Quit,
        Msg::Move { x: 3, y: 0 },
        Msg::Move { x: 1, y: 2 },
        Msg::Write(String::from("hi")),
        Msg::Color(9, 1, 9),
        Msg::Color(1, 2, 3),
    ];
    for i in 0..msgs.len() {
        println!("{}", handle(&msgs[i]));
    }
    let pair = (3, -3);
    match pair {
        (x, y) if x + y == 0 => println!("opposites"),
        (x, _) if x % 2 == 0 => println!("even first"),
        _ => println!("other"),
    }
    let n = 7;
    let size = match n {
        small @ 0..=9 => small * 100,
        _ => 0,
    };
    println!("size {}", size);
    let opt = Some(Some(5));
    if let Some(Some(v)) = opt {
        println!("nested {}", v);
    }
}
