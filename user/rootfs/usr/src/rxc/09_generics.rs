struct Stack<T> {
    items: Vec<T>,
}

impl<T> Stack<T> {
    fn new() -> Stack<T> {
        Stack { items: Vec::new() }
    }
    fn push(&mut self, x: T) {
        self.items.push(x);
    }
    fn pop(&mut self) -> Option<T> {
        self.items.pop()
    }
    fn len(&self) -> usize {
        self.items.len()
    }
}

fn largest<T: PartialOrd + Copy>(v: &[T]) -> T {
    let mut m = v[0];
    for i in 1..v.len() {
        if v[i] > m {
            m = v[i];
        }
    }
    m
}

trait Area {
    fn area(&self) -> i32;
}

struct Sq(i32);
struct Tri(i32, i32);

impl Area for Sq {
    fn area(&self) -> i32 {
        self.0 * self.0
    }
}

impl Area for Tri {
    fn area(&self) -> i32 {
        self.0 * self.1 / 2
    }
}

fn total<T: Area>(items: &Vec<T>) -> i32 {
    let mut t = 0;
    for i in 0..items.len() {
        t += items[i].area();
    }
    t
}

fn pair<A, B>(a: A, b: B) -> (B, A) {
    (b, a)
}

fn main() {
    let mut s: Stack<i32> = Stack::new();
    for i in 0..5 {
        s.push(i * 10);
    }
    println!("len {}", s.len());
    println!("pop {}", s.pop().unwrap());
    let mut names = Stack::new();
    names.push("a");
    names.push("b");
    println!("top {}", names.pop().unwrap());
    println!("largest {}", largest(&[3, 9, 2, 7]));
    println!("largest char {}", largest(&['q', 'z', 'a']));
    println!("squares {}", total(&vec![Sq(2), Sq(3)]));
    println!("triangles {}", total(&vec![Tri(4, 5), Tri(2, 2)]));
    let (x, y) = pair(1u8, "one");
    println!("pair {} {}", x, y);
}
