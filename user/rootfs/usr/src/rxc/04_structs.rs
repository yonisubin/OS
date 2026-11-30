struct Point {
    x: i32,
    y: i32,
}

impl Point {
    fn new(x: i32, y: i32) -> Point {
        Point { x, y }
    }
    fn dist2(&self, other: &Point) -> i32 {
        let dx = self.x - other.x;
        let dy = self.y - other.y;
        dx * dx + dy * dy
    }
    fn shift(&mut self, dx: i32, dy: i32) {
        self.x += dx;
        self.y += dy;
    }
}

struct Meters(u32);

struct Rect {
    origin: Point,
    w: i32,
    h: i32,
}

impl Rect {
    fn area(&self) -> i32 {
        self.w * self.h
    }
    fn contains(&self, p: &Point) -> bool {
        p.x >= self.origin.x && p.x < self.origin.x + self.w && p.y >= self.origin.y && p.y < self.origin.y + self.h
    }
}

fn main() {
    let a = Point::new(1, 2);
    let mut b = Point { x: 4, y: 6 };
    println!("dist2 = {}", a.dist2(&b));
    b.shift(-3, -4);
    println!("b = ({}, {})", b.x, b.y);
    let m = Meters(42);
    println!("meters = {}", m.0);
    let r = Rect { origin: Point::new(0, 0), w: 10, h: 5 };
    println!("area = {}", r.area());
    println!("contains (3,3): {}, (11,1): {}", r.contains(&Point::new(3, 3)), r.contains(&Point::new(11, 1)));
    let r2 = Rect { w: 2, ..r };
    println!("r2 area = {} origin.y = {}", r2.area(), r2.origin.y);
}
