//! test / [: evaluate conditional expressions.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

fn file_test(op: &str, path: &str) -> bool {
    let st = if op == "-h" || op == "-L" {
        fs::lstat(path)
    } else {
        fs::stat(path)
    };
    let Ok(s) = st else { return false };
    let fmt = s.mode & abi::mode::S_IFMT;
    match op {
        "-e" => true,
        "-f" => fmt == abi::mode::S_IFREG,
        "-d" => fmt == abi::mode::S_IFDIR,
        "-h" | "-L" => fmt == abi::mode::S_IFLNK,
        "-c" => fmt == abi::mode::S_IFCHR,
        "-p" => fmt == abi::mode::S_IFIFO,
        "-s" => s.size > 0,
        "-r" => fs::access(path, abi::fcntl::R_OK).is_ok(),
        "-w" => fs::access(path, abi::fcntl::W_OK).is_ok(),
        "-x" => fs::access(path, abi::fcntl::X_OK).is_ok(),
        _ => false,
    }
}

fn eval(a: &[String]) -> Result<bool, String> {
    if let Some(i) = a.iter().position(|x| x == "-o") {
        return Ok(eval(&a[..i])? || eval(&a[i + 1..])?);
    }
    if let Some(i) = a.iter().position(|x| x == "-a") {
        return Ok(eval(&a[..i])? && eval(&a[i + 1..])?);
    }
    match a.len() {
        0 => Ok(false),
        1 => Ok(!a[0].is_empty()),
        2 if a[0] == "!" => Ok(!eval(&a[1..])?),
        2 => match a[0].as_str() {
            "-n" => Ok(!a[1].is_empty()),
            "-z" => Ok(a[1].is_empty()),
            op => Ok(file_test(op, &a[1])),
        },
        3 if a[0] == "!" => Ok(!eval(&a[1..])?),
        3 => {
            let (l, op, r) = (&a[0], a[1].as_str(), &a[2]);
            let num = |s: &str| {
                s.trim()
                    .parse::<i64>()
                    .map_err(|_| format!("{s}: integer expected"))
            };
            Ok(match op {
                "=" | "==" => l == r,
                "!=" => l != r,
                "-eq" => num(l)? == num(r)?,
                "-ne" => num(l)? != num(r)?,
                "-lt" => num(l)? < num(r)?,
                "-le" => num(l)? <= num(r)?,
                "-gt" => num(l)? > num(r)?,
                "-ge" => num(l)? >= num(r)?,
                _ => return Err(format!("{op}: unknown operator")),
            })
        }
        _ => Err(String::from("too many arguments")),
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut a: Vec<String> = args[1..].to_vec();
    if args[0].ends_with('[') {
        if a.last().map(|s| s.as_str()) != Some("]") {
            eprintln!("[: missing ]");
            return 2;
        }
        a.pop();
    }
    match eval(&a) {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(e) => {
            eprintln!("test: {e}");
            2
        }
    }
}
