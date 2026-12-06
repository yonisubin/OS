//! open: opens files with their default applications.
//!
//!   open FILE...             open each file
//!   open -a APP FILE...      open with an application (id or name)
//!   open -l FILE             list the applications that open FILE
//!   open -d TYPE APP         make APP the default for TYPE (".txt", ...)
#![no_std]
#![no_main]

extern crate alloc;

use gui::{apps, assoc};
use ulib::prelude::*;

fn usage() -> i32 {
    eprintln!("usage: open FILE... | open -a APP FILE... | open -l FILE | open -d TYPE APP");
    2
}

fn find_app(name: &str) -> Option<apps::App> {
    apps::installed()
        .into_iter()
        .find(|a| a.id == name || a.name.eq_ignore_ascii_case(name) || a.path == name)
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut rest: Vec<String> = args.iter().skip(1).cloned().collect();
    if rest.is_empty() {
        return usage();
    }
    match rest[0].as_str() {
        "-l" => {
            let Some(f) = rest.get(1) else { return usage() };
            println!("types: {}", assoc::file_types(f).join(" "));
            for (i, a) in assoc::apps_for(f).iter().enumerate() {
                let mark = if i == 0 { " (default)" } else { "" };
                println!("{}\t{}{}", a.id, a.name, mark);
            }
            0
        }
        "-d" => {
            let (Some(t), Some(a)) = (rest.get(1), rest.get(2)) else {
                return usage();
            };
            let Some(app) = find_app(a) else {
                eprintln!("open: no application {a}");
                return 1;
            };
            match assoc::set_default(t, &app.id) {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("open: {e}");
                    1
                }
            }
        }
        "-a" => {
            if rest.len() < 2 {
                return usage();
            }
            let Some(app) = find_app(&rest[1]) else {
                eprintln!("open: no application {}", rest[1]);
                return 1;
            };
            let files: Vec<String> = rest.drain(2..).collect();
            if files.is_empty() {
                return match gui::spawn(&app.path, &[]) {
                    Ok(_) => 0,
                    Err(e) => {
                        eprintln!("open: {e}");
                        1
                    }
                };
            }
            let mut status = 0;
            for f in files {
                if let Err(e) = assoc::open_with(&app, &f) {
                    eprintln!("open: {e}");
                    status = 1;
                }
            }
            status
        }
        _ => {
            let mut status = 0;
            for f in &rest {
                if !fs::exists(f) {
                    eprintln!("open: {f}: no such file or directory");
                    status = 1;
                    continue;
                }
                if let Err(e) = assoc::open(f) {
                    eprintln!("open: {e}");
                    status = 1;
                }
            }
            status
        }
    }
}
