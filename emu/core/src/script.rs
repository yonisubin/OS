//! Input scripts: timed keyboard and pointer events for headless runs and
//! tests (`rux-emu --input-script FILE`).
//!
//! One step per line, `#` starts a comment. Each line starts with a time in
//! milliseconds since boot, then an action:
//!
//! ```text
//! 1500 key 30 1          # key code 30 (A) down; 0 = up
//! 1600 type ls -l\n      # type text (US layout, \n = Enter, \\ = \)
//! 2000 move 100 200      # pointer to pixel (100, 200)
//! 2000 button left 1     # left/right/middle, 1 = down, 0 = up
//! 2050 click 120 40      # move there, press and release the left button
//! 2100 wheel -1          # scroll
//! 3000 screenshot a.ppm  # save the screen
//! 0 wait wsd:            # pause until the console prints "wsd:"
//! ```
//!
//! After a `wait` step, the times of the following steps count from the
//! moment the text appeared.

use crate::input::{BTN_LEFT, BTN_MIDDLE, BTN_RIGHT};
use crate::Machine;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Key(u16, bool),
    Type(String),
    Move(u32, u32),
    Button(u16, bool),
    Click(u32, u32),
    Wheel(i32),
    Screenshot(String),
    /// Pause until the console output contains this text.
    WaitOutput(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub at_ms: u64,
    pub action: Action,
}

fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('e') => out.push('\x1b'),
            Some('b') => out.push('\x08'),
            Some(o) => out.push(o),
            None => out.push('\\'),
        }
    }
    out
}

/// Parses a script; errors name the offending line.
pub fn parse(text: &str) -> Result<Vec<Step>, String> {
    let mut steps = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let err = |m: &str| format!("line {}: {m}", i + 1);
        let line = line.trim_start();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (time, rest) = line.split_once(' ').ok_or_else(|| err("missing action"))?;
        let at_ms = time.parse().map_err(|_| err("bad time"))?;
        let rest = rest.trim_start();
        let (verb, args) = rest.split_once(' ').unwrap_or((rest, ""));
        if verb == "type" {
            steps.push(Step {
                at_ms,
                action: Action::Type(unescape(args)),
            });
            continue;
        }
        let args = args.split('#').next().unwrap().trim();
        let words: Vec<&str> = args.split_whitespace().collect();
        let num = |k: usize| -> Result<i64, String> {
            words
                .get(k)
                .and_then(|w| w.parse().ok())
                .ok_or_else(|| err("bad or missing number"))
        };
        let action = match verb {
            "key" => Action::Key(num(0)? as u16, num(1)? != 0),
            "move" => Action::Move(num(0)? as u32, num(1)? as u32),
            "click" => Action::Click(num(0)? as u32, num(1)? as u32),
            "wheel" => Action::Wheel(num(0)? as i32),
            "button" => {
                let b = match words.first().copied() {
                    Some("left") => BTN_LEFT,
                    Some("right") => BTN_RIGHT,
                    Some("middle") => BTN_MIDDLE,
                    _ => return Err(err("button must be left, right or middle")),
                };
                Action::Button(b, num(1)? != 0)
            }
            "screenshot" if !args.is_empty() => Action::Screenshot(args.to_string()),
            "wait" if !args.is_empty() => Action::WaitOutput(args.to_string()),
            _ => return Err(err(&format!("unknown action `{verb}`"))),
        };
        steps.push(Step { at_ms, action });
    }
    // Sort by time within each stretch between `wait` steps.
    let mut out = Vec::with_capacity(steps.len());
    let mut chunk: Vec<Step> = Vec::new();
    for st in steps {
        let wait = matches!(st.action, Action::WaitOutput(_));
        chunk.push(st);
        if wait {
            let w = chunk.pop().unwrap();
            chunk.sort_by_key(|s| s.at_ms);
            out.append(&mut chunk);
            out.push(w);
        }
    }
    chunk.sort_by_key(|s| s.at_ms);
    out.append(&mut chunk);
    Ok(out)
}

/// Performs an input action on the machine. Screenshots are left to the
/// caller (returns the path).
pub fn apply(m: &mut Machine, a: &Action) -> Option<String> {
    match a {
        Action::Key(code, down) => m.key(*code, *down),
        Action::Type(text) => m.type_text(text),
        Action::Move(x, y) => m.pointer_move(*x, *y),
        Action::Button(b, down) => m.pointer_button(*b, *down),
        Action::Click(x, y) => {
            m.pointer_move(*x, *y);
            m.pointer_button(BTN_LEFT, true);
            m.pointer_button(BTN_LEFT, false);
        }
        Action::Wheel(d) => m.wheel(*d),
        Action::Screenshot(path) => return Some(path.clone()),
        Action::WaitOutput(_) => {}
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_actions() {
        let s = parse(
            "# demo\n\
             2000 move 1 2\n\
             1500 key 30 1\n\
             1600 type ls -l\\n # not a comment\n\
             2000 button right 0 # comment\n\
             \n\
             2050 click 3 4\n\
             2100 wheel -1\n\
             3000 screenshot out dir/a.ppm\n",
        )
        .unwrap();
        let a: Vec<_> = s.iter().map(|s| (s.at_ms, s.action.clone())).collect();
        assert_eq!(
            a,
            [
                (1500, Action::Key(30, true)),
                (1600, Action::Type("ls -l\n # not a comment".into())),
                (2000, Action::Move(1, 2)),
                (2000, Action::Button(BTN_RIGHT, false)),
                (2050, Action::Click(3, 4)),
                (2100, Action::Wheel(-1)),
                (3000, Action::Screenshot("out dir/a.ppm".into())),
            ]
        );
    }

    #[test]
    fn waits_split_the_timeline() {
        let s = parse("500 key 1 1\n0 wait ready\n300 key 2 1\n100 key 3 1\n").unwrap();
        let a: Vec<_> = s.iter().map(|s| s.action.clone()).collect();
        assert_eq!(
            a,
            [
                Action::Key(1, true),
                Action::WaitOutput("ready".into()),
                Action::Key(3, true),
                Action::Key(2, true),
            ]
        );
    }

    #[test]
    fn reports_errors() {
        assert_eq!(
            parse("10 jump").unwrap_err(),
            "line 1: unknown action `jump`"
        );
        assert_eq!(parse("\nx key 1 1").unwrap_err(), "line 2: bad time");
        assert_eq!(
            parse("5 key 1").unwrap_err(),
            "line 1: bad or missing number"
        );
        assert!(parse("5 button up 1").is_err());
        assert!(parse("5").is_err());
    }
}
