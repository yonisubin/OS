fn main() {
    let x = 5;
    let x = x * 2;
    {
        let x = "inner";
        println!("inner x = {}", x);
    }
    println!("x = {}", x);
    let y = {
        let a = 3;
        let b = 4;
        a * a + b * b
    };
    println!("y = {}", y);
    let parity = if y % 2 == 0 { "even" } else { "odd" };
    println!("{} is {}", y, parity);
}
