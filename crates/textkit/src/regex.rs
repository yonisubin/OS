//! POSIX regular expressions (basic and extended syntax).
//!
//! A backtracking matcher over characters. Supports literals, `.`,
//! bracket expressions with ranges and `[:class:]`, anchors, `*`, `+`, `?`,
//! `{m,n}`, groups, alternation, back-references (`\1`..`\9`), `\<` `\>`
//! `\b` word boundaries, `\w \W \s \S \d`, and case-insensitive matching.
//! Repetition of single-character atoms is iterative, so long lines do not
//! exhaust the stack.

use alloc::boxed::Box;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

#[derive(Debug, Clone)]
enum Class {
    Set {
        negated: bool,
        items: Vec<ClassItem>,
    },
}

#[derive(Debug, Clone)]
enum ClassItem {
    Char(char),
    Range(char, char),
    Named(fn(char) -> bool),
}

#[derive(Debug, Clone)]
enum Node {
    Char(char),
    Any,
    Class(Box<Class>),
    Start,
    End,
    WordStart,
    WordEnd,
    WordBoundary,
    NotWordBoundary,
    Group(Box<Node>, usize),
    Concat(Vec<Node>),
    Alt(Vec<Node>),
    Repeat(Box<Node>, u32, Option<u32>),
    Backref(usize),
}

/// A compiled regular expression.
#[derive(Debug, Clone)]
pub struct Regex {
    node: Node,
    groups: usize,
    icase: bool,
    /// The pattern starts with `^` (only position 0 can match).
    anchored: bool,
}

/// Capture positions (character indices); index 0 is the whole match.
pub type Captures = Vec<Option<(usize, usize)>>;

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn named_class(name: &str) -> Option<fn(char) -> bool> {
    Some(match name {
        "alpha" => |c: char| c.is_alphabetic(),
        "digit" => |c: char| c.is_ascii_digit(),
        "alnum" => |c: char| c.is_alphanumeric(),
        "upper" => |c: char| c.is_uppercase(),
        "lower" => |c: char| c.is_lowercase(),
        "space" => |c: char| c.is_whitespace(),
        "blank" => |c: char| c == ' ' || c == '\t',
        "punct" => |c: char| c.is_ascii_punctuation(),
        "print" => |c: char| !c.is_control(),
        "graph" => |c: char| !c.is_control() && c != ' ',
        "cntrl" => |c: char| c.is_control(),
        "xdigit" => |c: char| c.is_ascii_hexdigit(),
        "word" => is_word,
        _ => return None,
    })
}

struct Parser<'a> {
    p: &'a [char],
    i: usize,
    ere: bool,
    groups: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.p.get(self.i).copied()
    }

    fn at_alt(&self) -> bool {
        if self.ere {
            self.peek() == Some('|')
        } else {
            self.peek() == Some('\\') && self.p.get(self.i + 1) == Some(&'|')
        }
    }

    fn at_close(&self) -> bool {
        if self.ere {
            self.peek() == Some(')')
        } else {
            self.peek() == Some('\\') && self.p.get(self.i + 1) == Some(&')')
        }
    }

    fn alt(&mut self, depth: usize) -> Result<Node, String> {
        let mut branches = vec![self.concat(depth)?];
        while self.at_alt() {
            self.i += if self.ere { 1 } else { 2 };
            branches.push(self.concat(depth)?);
        }
        Ok(if branches.len() == 1 {
            branches.pop().unwrap()
        } else {
            Node::Alt(branches)
        })
    }

    fn concat(&mut self, depth: usize) -> Result<Node, String> {
        let mut items: Vec<Node> = Vec::new();
        while self.i < self.p.len() && !self.at_alt() && !(depth > 0 && self.at_close()) {
            let start_of_branch =
                items.is_empty() || (items.len() == 1 && matches!(items[0], Node::Start));
            let atom = self.atom(start_of_branch, depth)?;
            let atom = self.postfix(atom)?;
            items.push(atom);
        }
        Ok(if items.len() == 1 {
            items.pop().unwrap()
        } else {
            Node::Concat(items)
        })
    }

    fn postfix(&mut self, mut atom: Node) -> Result<Node, String> {
        if matches!(atom, Node::Start | Node::End) {
            // `^*` is a literal star after the anchor.
            return Ok(atom);
        }
        loop {
            let c = self.peek();
            let (min, max) = match c {
                Some('*') => {
                    self.i += 1;
                    (0, None)
                }
                Some('+') if self.ere => {
                    self.i += 1;
                    (1, None)
                }
                Some('?') if self.ere => {
                    self.i += 1;
                    (0, Some(1))
                }
                Some('{') if self.ere => {
                    self.i += 1;
                    self.bounds('}')?
                }
                Some('\\') if !self.ere => match self.p.get(self.i + 1) {
                    Some('{') => {
                        self.i += 2;
                        self.bounds('\\')?
                    }
                    Some('+') => {
                        self.i += 2;
                        (1, None)
                    }
                    Some('?') => {
                        self.i += 2;
                        (0, Some(1))
                    }
                    _ => return Ok(atom),
                },
                _ => return Ok(atom),
            };
            if matches!(atom, Node::Start | Node::End) {
                return Err(String::from("repetition of an anchor"));
            }
            atom = Node::Repeat(Box::new(atom), min, max);
        }
    }

    /// `m}`, `m,}`, `m,n}` (BRE: `\}`).
    fn bounds(&mut self, close: char) -> Result<(u32, Option<u32>), String> {
        let num = |s: &mut Self| {
            let st = s.i;
            while s.peek().is_some_and(|c| c.is_ascii_digit()) {
                s.i += 1;
            }
            let t: String = s.p[st..s.i].iter().collect();
            t.parse::<u32>().ok()
        };
        let min = num(self).unwrap_or(0);
        let max = if self.peek() == Some(',') {
            self.i += 1;
            num(self)
        } else {
            Some(min)
        };
        if close == '\\' {
            if self.peek() != Some('\\') || self.p.get(self.i + 1) != Some(&'}') {
                return Err(String::from("unmatched \\{"));
            }
            self.i += 2;
        } else {
            if self.peek() != Some('}') {
                return Err(String::from("unmatched {"));
            }
            self.i += 1;
        }
        if max.is_some_and(|m| m < min) || min > 1000 {
            return Err(String::from("invalid repetition count"));
        }
        Ok((min, max))
    }

    fn atom(&mut self, start_of_branch: bool, depth: usize) -> Result<Node, String> {
        let c = self.peek().unwrap();
        self.i += 1;
        Ok(match c {
            '.' => Node::Any,
            '[' => Node::Class(Box::new(self.bracket()?)),
            '^' if self.ere || start_of_branch => Node::Start,
            '$' if self.ere
                || self.i == self.p.len()
                || self.at_alt()
                || (depth > 0 && self.at_close()) =>
            {
                Node::End
            }
            '*' if start_of_branch => Node::Char('*'),
            '(' if self.ere => self.group(depth)?,
            ')' if self.ere && depth == 0 => Node::Char(')'),
            '{' if self.ere && start_of_branch => Node::Char('{'),
            '\\' => {
                let Some(e) = self.peek() else {
                    return Err(String::from("trailing backslash"));
                };
                self.i += 1;
                match e {
                    '(' if !self.ere => self.group(depth)?,
                    '1'..='9' => Node::Backref(e as usize - '0' as usize),
                    '<' => Node::WordStart,
                    '>' => Node::WordEnd,
                    'b' => Node::WordBoundary,
                    'B' => Node::NotWordBoundary,
                    'w' | 'W' | 's' | 'S' | 'd' | 'D' => {
                        let f: fn(char) -> bool = match e.to_ascii_lowercase() {
                            'w' => is_word,
                            's' => |c: char| c.is_whitespace(),
                            _ => |c: char| c.is_ascii_digit(),
                        };
                        Node::Class(Box::new(Class::Set {
                            negated: e.is_uppercase(),
                            items: vec![ClassItem::Named(f)],
                        }))
                    }
                    'n' => Node::Char('\n'),
                    't' => Node::Char('\t'),
                    other => Node::Char(other),
                }
            }
            other => Node::Char(other),
        })
    }

    fn group(&mut self, depth: usize) -> Result<Node, String> {
        self.groups += 1;
        let idx = self.groups;
        let inner = if self.at_close() {
            Node::Concat(Vec::new())
        } else {
            self.alt(depth + 1)?
        };
        if !self.at_close() {
            return Err(String::from("unmatched ("));
        }
        self.i += if self.ere { 1 } else { 2 };
        Ok(Node::Group(Box::new(inner), idx))
    }

    fn bracket(&mut self) -> Result<Class, String> {
        let mut negated = false;
        if self.peek() == Some('^') {
            negated = true;
            self.i += 1;
        }
        let mut items = Vec::new();
        let mut first = true;
        loop {
            let Some(c) = self.peek() else {
                return Err(String::from("unmatched ["));
            };
            if c == ']' && !first {
                self.i += 1;
                break;
            }
            first = false;
            if c == '[' && self.p.get(self.i + 1) == Some(&':') {
                let rest: String = self.p[self.i + 2..].iter().collect();
                if let Some(end) = rest.find(":]") {
                    let name = &rest[..end];
                    let f = named_class(name)
                        .ok_or_else(|| alloc::format!("unknown class [:{name}:]"))?;
                    items.push(ClassItem::Named(f));
                    self.i += 2 + name.chars().count() + 2;
                    continue;
                }
            }
            self.i += 1;
            if self.peek() == Some('-') && self.p.get(self.i + 1).is_some_and(|&n| n != ']') {
                let hi = self.p[self.i + 1];
                self.i += 2;
                items.push(ClassItem::Range(c, hi));
            } else {
                items.push(ClassItem::Char(c));
            }
        }
        Ok(Class::Set { negated, items })
    }
}

impl Class {
    fn matches(&self, c: char, icase: bool) -> bool {
        let Class::Set { negated, items } = self;
        let test = |c: char| {
            items.iter().any(|it| match it {
                ClassItem::Char(x) => *x == c,
                ClassItem::Range(a, b) => (*a..=*b).contains(&c),
                ClassItem::Named(f) => f(c),
            })
        };
        let mut hit = test(c);
        if !hit && icase {
            hit = test(lower(c)) || test(upper(c));
        }
        hit != *negated
    }
}

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

fn upper(c: char) -> char {
    c.to_uppercase().next().unwrap_or(c)
}

struct Matcher<'a> {
    s: &'a [char],
    icase: bool,
    steps: u32,
}

const STEP_LIMIT: u32 = 2_000_000;

impl Matcher<'_> {
    fn single(&self, n: &Node, i: usize) -> bool {
        let Some(&c) = self.s.get(i) else {
            return false;
        };
        match n {
            Node::Char(x) => *x == c || (self.icase && lower(*x) == lower(c)),
            Node::Any => c != '\n',
            Node::Class(cl) => cl.matches(c, self.icase),
            _ => false,
        }
    }

    /// Matches `n` at `i`, then calls `k` with the end position.
    fn m(
        &mut self,
        n: &Node,
        i: usize,
        caps: &mut Captures,
        k: &mut dyn FnMut(&mut Self, usize, &mut Captures) -> bool,
    ) -> bool {
        self.steps += 1;
        if self.steps > STEP_LIMIT {
            return false;
        }
        match n {
            Node::Char(_) | Node::Any | Node::Class(_) => self.single(n, i) && k(self, i + 1, caps),
            Node::Start => (i == 0 || self.s[i - 1] == '\n') && k(self, i, caps),
            Node::End => (i == self.s.len() || self.s[i] == '\n') && k(self, i, caps),
            Node::WordStart => {
                let before = i > 0 && is_word(self.s[i - 1]);
                let after = i < self.s.len() && is_word(self.s[i]);
                !before && after && k(self, i, caps)
            }
            Node::WordEnd => {
                let before = i > 0 && is_word(self.s[i - 1]);
                let after = i < self.s.len() && is_word(self.s[i]);
                before && !after && k(self, i, caps)
            }
            Node::WordBoundary | Node::NotWordBoundary => {
                let before = i > 0 && is_word(self.s[i - 1]);
                let after = i < self.s.len() && is_word(self.s[i]);
                ((before != after) == matches!(n, Node::WordBoundary)) && k(self, i, caps)
            }
            Node::Group(inner, idx) => {
                let idx = *idx;
                let saved = caps[idx];
                let ok = self.m(
                    inner,
                    i,
                    caps,
                    &mut |me: &mut Self, e, caps: &mut Captures| {
                        let prev = caps[idx];
                        caps[idx] = Some((i, e));
                        if k(me, e, caps) {
                            return true;
                        }
                        caps[idx] = prev;
                        false
                    },
                );
                if !ok {
                    caps[idx] = saved;
                }
                ok
            }
            Node::Concat(items) => self.seq(items, i, caps, k),
            Node::Alt(branches) => {
                for b in branches {
                    if self.m(b, i, caps, k) {
                        return true;
                    }
                }
                false
            }
            Node::Backref(g) => {
                let Some(Some((a, b))) = caps.get(*g).copied() else {
                    return k(self, i, caps);
                };
                let len = b - a;
                if i + len > self.s.len() {
                    return false;
                }
                for j in 0..len {
                    let (x, y) = (self.s[a + j], self.s[i + j]);
                    if x != y && !(self.icase && lower(x) == lower(y)) {
                        return false;
                    }
                }
                k(self, i + len, caps)
            }
            Node::Repeat(inner, min, max) => {
                let (min, max) = (*min as usize, max.map(|m| m as usize));
                if matches!(**inner, Node::Char(_) | Node::Any | Node::Class(_)) {
                    // Greedy, iterative.
                    let mut n = 0;
                    while max.is_none_or(|m| n < m) && self.single(inner, i + n) {
                        n += 1;
                    }
                    if n < min {
                        return false;
                    }
                    let mut j = n;
                    loop {
                        if k(self, i + j, caps) {
                            return true;
                        }
                        if j == min {
                            return false;
                        }
                        j -= 1;
                    }
                }
                self.rep(inner, min, max, 0, i, usize::MAX, caps, k)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn rep(
        &mut self,
        inner: &Node,
        min: usize,
        max: Option<usize>,
        count: usize,
        i: usize,
        last: usize,
        caps: &mut Captures,
        k: &mut dyn FnMut(&mut Self, usize, &mut Captures) -> bool,
    ) -> bool {
        // Try one more iteration (greedy), refusing empty iterations.
        if max.is_none_or(|m| count < m) && i != last {
            let ok = self.m(
                inner,
                i,
                caps,
                &mut |me: &mut Self, e, caps: &mut Captures| {
                    me.rep(inner, min, max, count + 1, e, i, caps, k)
                },
            );
            if ok {
                return true;
            }
        }
        count >= min && k(self, i, caps)
    }

    fn seq(
        &mut self,
        items: &[Node],
        i: usize,
        caps: &mut Captures,
        k: &mut dyn FnMut(&mut Self, usize, &mut Captures) -> bool,
    ) -> bool {
        match items.split_first() {
            None => k(self, i, caps),
            Some((first, rest)) => self.m(
                first,
                i,
                caps,
                &mut |me: &mut Self, e, caps: &mut Captures| me.seq(rest, e, caps, k),
            ),
        }
    }
}

impl Regex {
    /// Compiles `pattern` (extended syntax if `ere`).
    pub fn new(pattern: &str, ere: bool, icase: bool) -> Result<Regex, String> {
        let chars: Vec<char> = pattern.chars().collect();
        let mut p = Parser {
            p: &chars,
            i: 0,
            ere,
            groups: 0,
        };
        let node = p.alt(0)?;
        if p.i < chars.len() {
            return Err(if ere {
                String::from("unmatched )")
            } else {
                String::from("unmatched \\)")
            });
        }
        let anchored = match &node {
            Node::Start => true,
            Node::Concat(v) => matches!(v.first(), Some(Node::Start)),
            _ => false,
        };
        Ok(Regex {
            node,
            groups: p.groups,
            icase,
            anchored,
        })
    }

    /// A pattern that matches `text` literally (for `grep -F`).
    pub fn literal(text: &str, icase: bool) -> Regex {
        Regex {
            node: Node::Concat(text.chars().map(Node::Char).collect()),
            groups: 0,
            icase,
            anchored: false,
        }
    }

    pub fn groups(&self) -> usize {
        self.groups
    }

    /// Finds the leftmost match starting at or after `start` (character
    /// index into `s`). Among matches at the same position, the longest
    /// one found by the greedy search is returned.
    pub fn captures_at(&self, s: &[char], start: usize) -> Option<Captures> {
        let last = if self.anchored {
            start.min(s.len())
        } else {
            s.len()
        };
        for i in start..=last {
            if self.anchored && i != 0 && s[i - 1] != '\n' {
                continue;
            }
            let mut m = Matcher {
                s,
                icase: self.icase,
                steps: 0,
            };
            let mut caps: Captures = vec![None; self.groups + 1];
            let mut end = None;
            let ok = m.m(&self.node, i, &mut caps, &mut |_, e, _| {
                end = Some(e);
                true
            });
            if ok {
                caps[0] = Some((i, end.unwrap()));
                return Some(caps);
            }
        }
        None
    }

    pub fn find_at(&self, s: &[char], start: usize) -> Option<(usize, usize)> {
        self.captures_at(s, start).and_then(|c| c[0])
    }

    pub fn is_match(&self, s: &str) -> bool {
        let chars: Vec<char> = s.chars().collect();
        self.find_at(&chars, 0).is_some()
    }

    /// Replaces matches in `s`. `rep` may use `&` and `\1`..`\9`; `global`
    /// replaces all matches, otherwise only the `nth` (1-based).
    pub fn replace(&self, s: &str, rep: &str, global: bool, nth: usize) -> (String, bool) {
        let chars: Vec<char> = s.chars().collect();
        let mut out = String::new();
        let mut pos = 0;
        let mut count = 0;
        let mut changed = false;
        while pos <= chars.len() {
            let Some(caps) = self.captures_at(&chars, pos) else {
                break;
            };
            let (a, b) = caps[0].unwrap();
            count += 1;
            let take = if global { count >= nth } else { count == nth };
            out.extend(&chars[pos..a]);
            if take {
                changed = true;
                expand_replacement(rep, &chars, &caps, &mut out);
            } else {
                out.extend(&chars[a..b]);
            }
            if b == a {
                if a < chars.len() {
                    out.push(chars[a]);
                }
                pos = a + 1;
            } else {
                pos = b;
            }
            if !global && take {
                break;
            }
        }
        if pos < chars.len() {
            out.extend(&chars[pos..]);
        }
        (out, changed)
    }
}

fn expand_replacement(rep: &str, s: &[char], caps: &Captures, out: &mut String) {
    let mut it = rep.chars().peekable();
    let group = |g: usize, out: &mut String| {
        if let Some(Some((a, b))) = caps.get(g) {
            out.extend(&s[*a..*b]);
        }
    };
    while let Some(c) = it.next() {
        match c {
            '&' => group(0, out),
            '\\' => match it.next() {
                Some(d @ '0'..='9') => group(d as usize - '0' as usize, out),
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(o) => out.push(o),
                None => out.push('\\'),
            },
            _ => out.push(c),
        }
    }
}

impl core::fmt::Display for Regex {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        f.write_str(&alloc::format!("{:?}", self.node).to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(p: &str, s: &str) -> bool {
        Regex::new(p, true, false).unwrap().is_match(s)
    }

    fn b(p: &str, s: &str) -> bool {
        Regex::new(p, false, false).unwrap().is_match(s)
    }

    fn find(p: &str, s: &str) -> Option<(usize, usize)> {
        let c: Vec<char> = s.chars().collect();
        Regex::new(p, true, false).unwrap().find_at(&c, 0)
    }

    #[test]
    fn basics() {
        assert!(m("abc", "xxabcxx"));
        assert!(!m("abd", "xxabcxx"));
        assert!(m("^ab", "abc"));
        assert!(!m("^bc", "abc"));
        assert!(m("bc$", "abc"));
        assert!(m("a.c", "abc"));
        assert!(m("a[bx]c", "axc"));
        assert!(!m("a[^bx]c", "axc"));
        assert!(m("[[:digit:]]+", "ab12"));
        assert!(m("colou?r", "color"));
        assert!(m("(ab)+c", "ababc"));
        assert!(m("x{2,3}", "axxb"));
        assert!(!m("^x{2,3}$", "xxxx"));
        assert!(m("cat|dog", "hotdog"));
        assert!(m("^(a|b)*$", "abba"));
        assert!(m("\\bword\\b", "a word here"));
        assert!(!m("\\bword\\b", "swordfish"));
        assert!(m("é.", "café!"));
    }

    #[test]
    fn bre_syntax() {
        assert!(b("a\\(b\\)*c", "abbc"));
        assert!(b("a+b", "a+b"));
        assert!(!b("a+b", "aab"));
        assert!(b("x\\{2\\}", "xx"));
        assert!(b("^*a", "*a"));
        assert!(b("\\(ab\\)\\1", "abab"));
        assert!(!b("\\(ab\\)\\1", "abba"));
        assert!(b("a\\|b", "b"));
    }

    #[test]
    fn positions_and_replace() {
        assert_eq!(find("o+", "foo boo"), Some((1, 3)));
        assert_eq!(find("x*", "abc"), Some((0, 0)));
        let r = Regex::new("o", true, false).unwrap();
        assert_eq!(r.replace("foo boo", "0", true, 1).0, "f00 b00");
        assert_eq!(r.replace("foo boo", "0", false, 2).0, "fo0 boo");
        let r = Regex::new("([a-z]+)@([a-z]+)", true, false).unwrap();
        assert_eq!(
            r.replace("me@host", "\\2 at \\1 (&)", false, 1).0,
            "host at me (me@host)"
        );
        let r = Regex::new("x*", true, false).unwrap();
        assert_eq!(r.replace("abc", "-", true, 1).0, "-a-b-c-");
    }

    #[test]
    fn icase_and_long_lines() {
        let r = Regex::new("hello", true, true).unwrap();
        assert!(r.is_match("Say HELLO"));
        let long: String = core::iter::repeat_n('a', 100_000).collect();
        assert!(m("a*$", &long));
        assert!(m("^(a|b)*$", &long[..2000]));
    }

    #[test]
    fn errors() {
        assert!(Regex::new("(ab", true, false).is_err());
        assert!(Regex::new("[ab", true, false).is_err());
        assert!(Regex::new("a{3,1}", true, false).is_err());
    }
}
