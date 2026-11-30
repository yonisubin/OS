enum Shape {
    Circle { r: i32 },
    Rect(i32, i32),
    Dot,
}

fn area(s: &Shape) -> i32 {
    match s {
        Shape::Circle { r } => 3 * r * r,
        Shape::Rect(w, h) => w * h,
        Shape::Dot => 0,
    }
}

fn name(s: &Shape) -> &str {
    match s {
        Shape::Circle { .. } => "circle",
        Shape::Rect(..) => "rect",
        Shape::Dot => "dot",
    }
}

#[derive(Clone, Copy)]
enum Dir {
    North = 1,
    East = 2,
    South = 4,
    West = 8,
}

fn turn(d: Dir) -> Dir {
    match d {
        Dir::North => Dir::East,
        Dir::East => Dir::South,
        Dir::South => Dir::West,
        Dir::West => Dir::North,
    }
}

fn main() {
    let shapes = vec![Shape::Circle { r: 2 }, Shape::Rect(3, 4), Shape::Dot];
    let mut total = 0;
    for i in 0..shapes.len() {
        let s = &shapes[i];
        println!("{} has area {}", name(s), area(s));
        total += area(s);
    }
    println!("total {}", total);
    let mut d = Dir::North;
    for _ in 0..5 {
        print!("{} ", d as i32);
        d = turn(d);
    }
    println!();
}
