mod geometry {
    pub const UNIT: i32 = 10;

    pub struct Square {
        pub side: i32,
    }

    impl Square {
        pub fn area(&self) -> i32 {
            self.side * self.side
        }
    }

    pub mod util {
        pub fn double(x: i32) -> i32 {
            x * 2
        }
    }
}

use geometry::util::double;
use geometry::Square;

static GREETING: [u8; 3] = [72, 105, 33];
const LIMIT: usize = 3;

fn main() {
    let s = Square { side: geometry::UNIT };
    println!("area {}", s.area());
    println!("double {}", double(21));
    println!("path call {}", geometry::util::double(5));
    let mut out = String::new();
    for i in 0..LIMIT {
        out.push(GREETING[i] as char);
    }
    println!("{}", out);
}
