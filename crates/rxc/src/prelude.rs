//! The Rux-Rust prelude (standard library), compiled with every program.
//! Written in the supported subset on top of a few intrinsics.

use alloc::format;
use alloc::string::String;

const CORE: &str = r#"
pub enum Option<T> { None, Some(T) }
use Option::None;
use Option::Some;

impl<T> Option<T> {
    pub fn is_some(&self) -> bool { match self { Some(_) => true, None => false } }
    pub fn is_none(&self) -> bool { match self { Some(_) => false, None => true } }
    pub fn unwrap(self) -> T {
        match self { Some(x) => x, None => __panic("called `Option::unwrap()` on a `None` value") }
    }
    pub fn expect(self, msg: &str) -> T { match self { Some(x) => x, None => __panic(msg) } }
    pub fn unwrap_or(self, d: T) -> T { match self { Some(x) => x, None => d } }
}

pub enum Result<T, E> { Ok(T), Err(E) }
use Result::Ok;
use Result::Err;

impl<T, E> Result<T, E> {
    pub fn is_ok(&self) -> bool { match self { Ok(_) => true, Err(_) => false } }
    pub fn is_err(&self) -> bool { match self { Ok(_) => false, Err(_) => true } }
    pub fn unwrap(self) -> T {
        match self { Ok(x) => x, Err(_) => __panic("called `Result::unwrap()` on an `Err` value") }
    }
    pub fn expect(self, msg: &str) -> T { match self { Ok(x) => x, Err(_) => __panic(msg) } }
    pub fn unwrap_or(self, d: T) -> T { match self { Ok(x) => x, Err(_) => d } }
}

// ---- memory: bump allocator on top of brk ----
static mut HEAP_NEXT: usize = 0;
static mut HEAP_END: usize = 0;

pub fn __alloc(size: usize, align: usize) -> *mut u8 {
    unsafe {
        if HEAP_END == 0 {
            let b = __syscall(214, 0, 0, 0) as usize;
            HEAP_NEXT = b;
            HEAP_END = b;
        }
        let a = if align == 0 { 1 } else { align };
        let p = (HEAP_NEXT + a - 1) / a * a;
        let end = p + size;
        if end > HEAP_END {
            let want = (end + 65535) / 65536 * 65536;
            let got = __syscall(214, want, 0, 0) as usize;
            if got < want { __panic("out of memory"); }
            HEAP_END = got;
        }
        HEAP_NEXT = end;
        p as *mut u8
    }
}

impl<T> *mut T {
    pub fn add(self, n: usize) -> *mut T { (self as usize + n * __size_of::<T>()) as *mut T }
    pub fn is_null(self) -> bool { self as usize == 0 }
}

impl<T> *const T {
    pub fn add(self, n: usize) -> *const T { (self as usize + n * __size_of::<T>()) as *const T }
    pub fn is_null(self) -> bool { self as usize == 0 }
}

pub struct Box<T> { ptr: *mut T }

impl<T> Box<T> {
    pub fn new(x: T) -> Box<T> {
        let p = __alloc(__size_of::<T>(), __align_of::<T>()) as *mut T;
        unsafe { *p = x; }
        Box { ptr: p }
    }
}

// ---- Vec ----
pub struct Vec<T> { ptr: *mut T, cap: usize, len: usize }

impl<T> Vec<T> {
    pub fn new() -> Vec<T> { Vec { ptr: 0 as *mut T, cap: 0, len: 0 } }
    pub fn with_capacity(n: usize) -> Vec<T> {
        let mut v = Vec { ptr: 0 as *mut T, cap: 0, len: 0 };
        v.reserve(n);
        v
    }
    pub fn reserve(&mut self, extra: usize) {
        if self.len + extra > self.cap {
            let mut nc = self.cap * 2;
            if nc < self.len + extra { nc = self.len + extra; }
            if nc < 4 { nc = 4; }
            let sz = __size_of::<T>();
            let np = __alloc(nc * sz, __align_of::<T>()) as *mut T;
            if self.len > 0 {
                __memcpy(np as *mut u8, self.ptr as *const u8, self.len * sz);
            }
            self.ptr = np;
            self.cap = nc;
        }
    }
    pub fn push(&mut self, x: T) {
        self.reserve(1);
        unsafe { *self.ptr.add(self.len) = x; }
        self.len += 1;
    }
    pub fn pop(&mut self) -> Option<T> {
        if self.len == 0 { return None; }
        self.len -= 1;
        unsafe { Some(*self.ptr.add(self.len)) }
    }
    pub fn len(&self) -> usize { self.len }
    pub fn is_empty(&self) -> bool { self.len == 0 }
    pub fn clear(&mut self) { self.len = 0; }
    pub fn truncate(&mut self, n: usize) { if n < self.len { self.len = n; } }
    pub fn insert(&mut self, i: usize, x: T) {
        if i > self.len { __panic_bounds(); }
        self.reserve(1);
        let mut k = self.len;
        while k > i {
            unsafe { *self.ptr.add(k) = *self.ptr.add(k - 1); }
            k -= 1;
        }
        unsafe { *self.ptr.add(i) = x; }
        self.len += 1;
    }
    pub fn remove(&mut self, i: usize) -> T {
        if i >= self.len { __panic_bounds(); }
        let x = unsafe { *self.ptr.add(i) };
        let mut k = i;
        while k + 1 < self.len {
            unsafe { *self.ptr.add(k) = *self.ptr.add(k + 1); }
            k += 1;
        }
        self.len -= 1;
        x
    }
    pub fn swap(&mut self, a: usize, b: usize) {
        if a >= self.len || b >= self.len { __panic_bounds(); }
        unsafe {
            let t = *self.ptr.add(a);
            *self.ptr.add(a) = *self.ptr.add(b);
            *self.ptr.add(b) = t;
        }
    }
    pub fn reverse(&mut self) {
        let mut i = 0;
        while i < self.len / 2 {
            let j = self.len - 1 - i;
            self.swap(i, j);
            i += 1;
        }
    }
    pub fn first(&self) -> Option<&T> {
        if self.len == 0 { None } else { unsafe { Some(&*self.ptr) } }
    }
    pub fn last(&self) -> Option<&T> {
        if self.len == 0 { None } else { unsafe { Some(&*self.ptr.add(self.len - 1)) } }
    }
    pub fn get(&self, i: usize) -> Option<&T> {
        if i >= self.len { None } else { unsafe { Some(&*self.ptr.add(i)) } }
    }
    pub fn as_slice(&self) -> &[T] { __slice_from_raw::<T>(self.ptr as *const T, self.len) }
    pub fn clone(&self) -> Vec<T> {
        let mut v = Vec::with_capacity(self.len);
        if self.len > 0 {
            __memcpy(v.ptr as *mut u8, self.ptr as *const u8, self.len * __size_of::<T>());
        }
        v.len = self.len;
        v
    }
    pub fn extend_from_slice(&mut self, s: &[T]) {
        let mut i = 0;
        while i < s.len() {
            self.push(s[i]);
            i += 1;
        }
    }
    pub fn contains(&self, x: &T) -> bool {
        let mut i = 0;
        while i < self.len {
            if unsafe { *self.ptr.add(i) == *x } { return true; }
            i += 1;
        }
        false
    }
    pub fn sort(&mut self) {
        let mut i = 1;
        while i < self.len {
            let mut j = i;
            while j > 0 && unsafe { *self.ptr.add(j) < *self.ptr.add(j - 1) } {
                self.swap(j, j - 1);
                j -= 1;
            }
            i += 1;
        }
    }
}

pub fn __vec_from_elem<T>(x: T, n: usize) -> Vec<T> {
    let mut v = Vec::with_capacity(n);
    let mut i = 0;
    while i < n {
        v.push(x);
        i += 1;
    }
    v
}

impl<T> [T] {
    pub fn len(&self) -> usize { __slice_len::<T>(self) }
    pub fn is_empty(&self) -> bool { __slice_len::<T>(self) == 0 }
}

// ---- strings ----
pub struct String { vec: Vec<u8> }

impl String {
    pub fn new() -> String { String { vec: Vec::new() } }
    pub fn with_capacity(n: usize) -> String { String { vec: Vec::with_capacity(n) } }
    pub fn from(s: &str) -> String {
        let mut r = String::new();
        r.push_str(s);
        r
    }
    pub fn push_str(&mut self, s: &str) {
        let n = __str_len(s);
        if n == 0 { return; }
        self.vec.reserve(n);
        __memcpy(self.vec.ptr.add(self.vec.len), __str_ptr(s), n);
        self.vec.len += n;
    }
    pub fn push(&mut self, c: char) {
        let v = c as u32;
        if v < 0x80 {
            self.vec.push(v as u8);
        } else if v < 0x800 {
            self.vec.push((0xc0 | (v >> 6)) as u8);
            self.vec.push((0x80 | (v & 0x3f)) as u8);
        } else if v < 0x10000 {
            self.vec.push((0xe0 | (v >> 12)) as u8);
            self.vec.push((0x80 | ((v >> 6) & 0x3f)) as u8);
            self.vec.push((0x80 | (v & 0x3f)) as u8);
        } else {
            self.vec.push((0xf0 | (v >> 18)) as u8);
            self.vec.push((0x80 | ((v >> 12) & 0x3f)) as u8);
            self.vec.push((0x80 | ((v >> 6) & 0x3f)) as u8);
            self.vec.push((0x80 | (v & 0x3f)) as u8);
        }
    }
    pub fn len(&self) -> usize { self.vec.len }
    pub fn is_empty(&self) -> bool { self.vec.len == 0 }
    pub fn clear(&mut self) { self.vec.len = 0; }
    pub fn as_str(&self) -> &str { __str_from_raw(self.vec.ptr as *const u8, self.vec.len) }
    pub fn as_bytes(&self) -> &[u8] { __slice_from_raw::<u8>(self.vec.ptr as *const u8, self.vec.len) }
    pub fn clone(&self) -> String { String::from(self.as_str()) }
    pub fn to_string(&self) -> String { String::from(self.as_str()) }
    pub fn __fmt(&self, out: &mut String) { out.push_str(self.as_str()); }
    pub fn __fmt_debug(&self, out: &mut String) { self.as_str().__fmt_debug(out); }
}

impl str {
    pub fn len(&self) -> usize { __str_len(self) }
    pub fn is_empty(&self) -> bool { __str_len(self) == 0 }
    pub fn as_str(&self) -> &str { self }
    pub fn as_bytes(&self) -> &[u8] { __slice_from_raw::<u8>(__str_ptr(self), __str_len(self)) }
    pub fn to_string(&self) -> String { String::from(self) }
    pub fn starts_with(&self, p: &str) -> bool {
        let n = __str_len(p);
        if n > __str_len(self) { return false; }
        __str_eq(__str_from_raw(__str_ptr(self), n), p)
    }
    pub fn __fmt(&self, out: &mut String) { out.push_str(self); }
    pub fn __fmt_debug(&self, out: &mut String) {
        out.push_str("\"");
        out.push_str(self);
        out.push_str("\"");
    }
}

pub fn __str_eq(a: &str, b: &str) -> bool {
    let n = __str_len(a);
    if n != __str_len(b) { return false; }
    let pa = __str_ptr(a);
    let pb = __str_ptr(b);
    let mut i = 0;
    while i < n {
        if unsafe { *pa.add(i) != *pb.add(i) } { return false; }
        i += 1;
    }
    true
}

impl bool {
    pub fn __fmt(&self, out: &mut String) { if *self { out.push_str("true"); } else { out.push_str("false"); } }
    pub fn __fmt_debug(&self, out: &mut String) { self.__fmt(out); }
}

impl char {
    pub fn __fmt(&self, out: &mut String) { out.push(*self); }
    pub fn __fmt_debug(&self, out: &mut String) { out.push_str("'"); out.push(*self); out.push_str("'"); }
    pub fn is_ascii_digit(&self) -> bool { *self >= '0' && *self <= '9' }
    pub fn is_ascii_alphabetic(&self) -> bool { (*self >= 'a' && *self <= 'z') || (*self >= 'A' && *self <= 'Z') }
    pub fn is_ascii_alphanumeric(&self) -> bool { self.is_ascii_digit() || self.is_ascii_alphabetic() }
    pub fn is_ascii_whitespace(&self) -> bool { *self == ' ' || *self == '\n' || *self == '\t' || *self == '\r' }
    pub fn is_ascii_uppercase(&self) -> bool { *self >= 'A' && *self <= 'Z' }
    pub fn is_ascii_lowercase(&self) -> bool { *self >= 'a' && *self <= 'z' }
    pub fn to_ascii_uppercase(&self) -> char {
        if *self >= 'a' && *self <= 'z' { ((*self as u32) - 32) as u8 as char } else { *self }
    }
    pub fn to_ascii_lowercase(&self) -> char {
        if *self >= 'A' && *self <= 'Z' { ((*self as u32) + 32) as u8 as char } else { *self }
    }
}

pub fn __fmt_u32(out: &mut String, v: u32) {
    if v == 0 { out.push_str("0"); return; }
    let mut buf = [0u8; 10];
    let mut i = 10;
    let mut x = v;
    while x > 0 {
        i -= 1;
        buf[i] = b'0' + (x % 10) as u8;
        x = x / 10;
    }
    while i < 10 {
        out.vec.push(buf[i]);
        i += 1;
    }
}

pub fn __fmt_i32(out: &mut String, v: i32) {
    if v < 0 {
        out.push_str("-");
        __fmt_u32(out, !(v as u32) + 1);
    } else {
        __fmt_u32(out, v as u32);
    }
}

// ---- output, panics, process ----
pub fn __write_str(fd: i32, s: &str) {
    __syscall(64, fd as usize, __str_ptr(s) as usize, __str_len(s));
}

pub fn __panic(msg: &str) -> ! {
    __write_str(2, "thread 'main' panicked: ");
    __write_str(2, msg);
    __write_str(2, "\n");
    __abort(101)
}

pub fn __panic_bounds() -> ! { __panic("index out of bounds") }
pub fn __panic_match() -> ! { __panic("no match arm matched") }
pub fn __panic_refutable() -> ! { __panic("refutable pattern did not match") }

pub mod process {
    pub fn exit(code: i32) -> ! { __abort(code) }
}

pub mod cmp {
    pub fn max<T>(a: T, b: T) -> T { if a > b { a } else { b } }
    pub fn min<T>(a: T, b: T) -> T { if a < b { a } else { b } }
}

pub mod mem {
    pub fn swap<T>(a: &mut T, b: &mut T) {
        let t = *a;
        *a = *b;
        *b = t;
    }
}
"#;

/// Methods shared by every integer type (generated per type).
fn int_impl(t: &str, signed: bool) -> String {
    let fmt = if signed {
        "__fmt_i32(out, *self as i32);"
    } else {
        "__fmt_u32(out, *self as u32);"
    };
    let abs = if signed {
        format!("pub fn abs(self) -> {t} {{ if self < 0 {{ 0 - self }} else {{ self }} }}\n    pub fn signum(self) -> {t} {{ if self < 0 {{ 0 - 1 }} else if self > 0 {{ 1 }} else {{ 0 }} }}")
    } else {
        String::from(
            "pub fn is_power_of_two(self) -> bool { self != 0 && (self & (self - 1)) == 0 }",
        )
    };
    format!(
        r#"
impl {t} {{
    pub fn __fmt(&self, out: &mut String) {{ {fmt} }}
    pub fn __fmt_debug(&self, out: &mut String) {{ {fmt} }}
    pub fn min(self, o: {t}) -> {t} {{ if self < o {{ self }} else {{ o }} }}
    pub fn max(self, o: {t}) -> {t} {{ if self > o {{ self }} else {{ o }} }}
    pub fn pow(self, e: u32) -> {t} {{
        let mut r: {t} = 1;
        let mut i = 0;
        while i < e {{ r = r * self; i += 1; }}
        r
    }}
    pub fn wrapping_add(self, o: {t}) -> {t} {{ self + o }}
    pub fn wrapping_sub(self, o: {t}) -> {t} {{ self - o }}
    pub fn wrapping_mul(self, o: {t}) -> {t} {{ self * o }}
    pub fn to_string(&self) -> String {{ let mut s = String::new(); self.__fmt(&mut s); s }}
    {abs}
}}
"#
    )
}

pub fn source() -> String {
    let mut s = String::from(CORE);
    for (t, signed) in [
        ("i8", true),
        ("u8", false),
        ("i16", true),
        ("u16", false),
        ("i32", true),
        ("u32", false),
        ("isize", true),
        ("usize", false),
    ] {
        s.push_str(&int_impl(t, signed));
    }
    s
}
