//! Code generation: typed AST -> RV32IM machine code.
//!
//! Simple and predictable: every local and temporary lives in the stack
//! frame. A scalar result is left in `a0`; an aggregate result (structs,
//! enums, tuples, arrays, fat pointers) is left as an address in `a0`
//! pointing at a frame temporary that holds the value.

use crate::asm::*;
use crate::ast::*;
use crate::check::*;
use crate::sema::*;
use crate::{err, Result, Span};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

pub struct Codegen<'p> {
    pub prog: &'p Program,
    pub asm: Asm,
    labels: BTreeMap<Instance, Label>,
    queue: Vec<Instance>,
    statics: BTreeMap<u32, u32>,
    strings: BTreeMap<String, u32>,
    memcpy: Label,
    pub next_id: NodeId,
}

struct LoopCtx {
    name: Option<String>,
    brk: Label,
    cont: Label,
    depth: i32,
    result: Option<(i32, Ty)>,
}

struct FnGen<'a, 'p> {
    g: &'a mut Codegen<'p>,
    info: &'a FnInfo,
    local_off: Vec<i32>,
    frame: i32,
    depth: i32,
    loops: Vec<LoopCtx>,
    ret_label: Label,
    aggregate_ret: bool,
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Repr {
    Zero,
    Scalar,
    Aggregate,
}

fn is_scalar(t: &Ty) -> bool {
    match t {
        Ty::Int(_) | Ty::Bool | Ty::Char => true,
        Ty::Ref(i, _) | Ty::Ptr(i, _) => !i.is_unsized(),
        _ => false,
    }
}

impl<'p> Codegen<'p> {
    pub fn new(prog: &'p Program, next_id: NodeId) -> Self {
        let mut asm = Asm::new();
        let memcpy = asm.new_label();
        Codegen {
            prog,
            asm,
            labels: BTreeMap::new(),
            queue: Vec::new(),
            statics: BTreeMap::new(),
            strings: BTreeMap::new(),
            memcpy,
            next_id,
        }
    }

    fn label_for(&mut self, inst: &Instance) -> Label {
        if let Some(l) = self.labels.get(inst) {
            return *l;
        }
        let l = self.asm.new_label();
        self.labels.insert(inst.clone(), l);
        self.queue.push(inst.clone());
        l
    }

    fn std_instance(&mut self, name: &str) -> Result<Label> {
        match self.prog.mods[self.prog.std as usize].names.get(name) {
            Some(Def::Fn(f)) => {
                let inst = Instance {
                    fn_id: *f,
                    args: vec![],
                };
                Ok(self.label_for(&inst))
            }
            _ => Err(err(
                Span::default(),
                &format!("prelude function `{name}` missing"),
            )),
        }
    }

    /// Compiles the whole program starting at `main`; returns the ELF.
    pub fn compile(mut self, main: FnId) -> Result<Vec<u8>> {
        let start = self.asm.new_label();
        self.asm.bind(start);
        let main_l = self.label_for(&Instance {
            fn_id: main,
            args: vec![],
        });
        self.asm.call(main_l);
        self.asm.li(A0, 0);
        self.asm.li(A7, 94);
        self.asm.ecall();
        // memcpy(a0 = dst, a1 = src, a2 = len): byte loop.
        let m = self.memcpy;
        self.asm.bind(m);
        let done = self.asm.new_label();
        let top = self.asm.new_label();
        self.asm.bind(top);
        self.asm.beqz(A2, done);
        self.asm.load(T2, A1, 0, 1, false);
        self.asm.store(T2, A0, 0, 1);
        self.asm.addi(A0, A0, 1);
        self.asm.addi(A1, A1, 1);
        self.asm.addi(A2, A2, -1);
        self.asm.j(top);
        self.asm.bind(done);
        self.asm.ret();

        while let Some(inst) = self.queue.pop() {
            let label = self.labels[&inst];
            let mut id = self.next_id;
            let info = Checker::new(self.prog, &mut id).check_fn(&inst)?;
            self.next_id = id;
            self.asm.bind(label);
            let f = &self.prog.fns[inst.fn_id as usize];
            let body = f.def.body.as_ref().unwrap();
            let mut fg = FnGen {
                g: &mut self,
                info: &info,
                local_off: Vec::new(),
                frame: 0,
                depth: 0,
                loops: Vec::new(),
                ret_label: 0,
                aggregate_ret: false,
            };
            fg.function(body)?;
        }
        self.asm.finish(start).map_err(|e| err(Span::default(), e))
    }

    fn string_data(&mut self, s: &str) -> u32 {
        if let Some(o) = self.strings.get(s) {
            return *o;
        }
        let o = self.asm.data(s.as_bytes(), 1);
        self.strings.insert(String::from(s), o);
        o
    }

    /// Compile-time evaluation of a constant/static initializer into
    /// bytes (integers, bool, char, &str, arrays and tuples of those).
    fn const_bytes(&mut self, m: ModId, e: &Expr, ty: &Ty, out: &mut Vec<u8>) -> Result<()> {
        let (size, align) = self.prog.layout(ty);
        while !out.len().is_multiple_of(align as usize) {
            out.push(0);
        }
        match (ty, &e.kind) {
            (Ty::Ref(inner, _), ExprKind::Str(s)) if **inner == Ty::Str => {
                let off = self.string_data(s);
                // Absolute address is only known at link time: store the
                // data-relative offset and let the loader-independent
                // runtime fix it up? Instead, strings in statics are
                // patched by `static_ref_fixups`.
                out.extend_from_slice(&off.to_le_bytes());
                out.extend_from_slice(&(s.len() as u32).to_le_bytes());
                return Err(err(
                    e.span,
                    "string slices in statics/consts are not supported yet",
                ));
            }
            (Ty::Array(el, n), ExprKind::Array(v)) if v.len() as u32 == *n => {
                for x in v {
                    self.const_bytes(m, x, el, out)?;
                }
            }
            (Ty::Array(el, n), ExprKind::ArrayRepeat(x, _)) => {
                for _ in 0..*n {
                    self.const_bytes(m, x, el, out)?;
                }
            }
            (Ty::Tuple(ts), ExprKind::Tuple(v)) if ts.len() == v.len() => {
                let start = out.len();
                let (offs, size, _) = self.prog.fields_layout(ts);
                for ((x, t), o) in v.iter().zip(ts).zip(offs) {
                    while out.len() < start + o as usize {
                        out.push(0);
                    }
                    self.const_bytes(m, x, t, out)?;
                }
                while out.len() < start + size as usize {
                    out.push(0);
                }
            }
            (Ty::Bool, ExprKind::Bool(b)) => out.push(*b as u8),
            (Ty::Int(_) | Ty::Char, _) => {
                let v = self.const_int_expr(m, e)?;
                out.extend_from_slice(&(v as u32).to_le_bytes()[..size as usize]);
            }
            _ => return Err(err(e.span, "unsupported constant initializer")),
        }
        Ok(())
    }

    fn const_int_expr(&self, m: ModId, e: &Expr) -> Result<i64> {
        if let Some(v) = const_int(e) {
            return Ok(v);
        }
        match &e.kind {
            ExprKind::Path(p) => match self.prog.resolve_path(m, p)? {
                Resolved::Def(Def::Const(c)) => {
                    let ci = &self.prog.consts[c as usize];
                    self.const_int_expr(ci.module, &ci.value)
                }
                Resolved::Assoc(TypeExpr::Path(tp), name) => {
                    let i = IntTy::from_name(tp.last())
                        .ok_or_else(|| err(e.span, "unsupported constant"))?;
                    let (min, max) = i.min_max();
                    Ok(if name == "MAX" { max } else { min })
                }
                _ => Err(err(e.span, "unsupported constant expression")),
            },
            ExprKind::Binary(op, a, b) => {
                let (a, b) = (self.const_int_expr(m, a)?, self.const_int_expr(m, b)?);
                Ok(match op {
                    BinOp::Add => a + b,
                    BinOp::Sub => a - b,
                    BinOp::Mul => a * b,
                    BinOp::Div if b != 0 => a / b,
                    BinOp::Rem if b != 0 => a % b,
                    BinOp::Shl => a << b,
                    BinOp::Shr => a >> b,
                    BinOp::BitAnd => a & b,
                    BinOp::BitOr => a | b,
                    BinOp::BitXor => a ^ b,
                    _ => return Err(err(e.span, "unsupported constant expression")),
                })
            }
            ExprKind::Cast(x, _) => self.const_int_expr(m, x),
            ExprKind::Unary(UnOp::Neg, x) => Ok(-self.const_int_expr(m, x)?),
            _ => Err(err(e.span, "unsupported constant expression")),
        }
    }

    fn static_offset(&mut self, s: u32) -> Result<u32> {
        if let Some(o) = self.statics.get(&s) {
            return Ok(*o);
        }
        let si = &self.prog.statics[s as usize];
        let ty = self.prog.lower_type(si.module, &si.ty, &BTreeMap::new())?;
        let mut bytes = Vec::new();
        self.const_bytes(si.module, &si.value, &ty, &mut bytes)?;
        let (size, align) = self.prog.layout(&ty);
        bytes.resize(size as usize, 0);
        let o = self.asm.data(&bytes, align.max(4) as usize);
        self.statics.insert(s, o);
        Ok(o)
    }
}

impl<'a, 'p> FnGen<'a, 'p> {
    fn a(&mut self) -> &mut Asm {
        &mut self.g.asm
    }

    fn ty(&self, e: &Expr) -> Ty {
        self.info.ty.get(&e.id).cloned().unwrap_or(Ty::Unit)
    }

    fn layout(&self, t: &Ty) -> (u32, u32) {
        self.g.prog.layout(t)
    }

    fn repr(&self, t: &Ty) -> Repr {
        if matches!(t, Ty::Never | Ty::Unit) || self.layout(t).0 == 0 && !is_scalar(t) {
            Repr::Zero
        } else if is_scalar(t) {
            Repr::Scalar
        } else {
            Repr::Aggregate
        }
    }

    fn slot(&mut self, size: u32, align: u32) -> i32 {
        let a = align.max(4) as i32;
        self.frame += size.max(4) as i32;
        self.frame = (self.frame + a - 1) / a * a;
        -self.frame
    }

    fn temp(&mut self, t: &Ty) -> i32 {
        let (s, a) = self.layout(t);
        self.slot(s, a)
    }

    fn push(&mut self, r: u32) {
        self.a().push(r);
        self.depth += 1;
    }

    fn pop(&mut self, r: u32) {
        self.a().pop(r);
        self.depth -= 1;
    }

    /// `rd = fp + off`.
    fn frame_addr(&mut self, rd: u32, off: i32) {
        self.a().addi(rd, FP, off);
    }

    // ---- moving values ----

    /// Copies `size` bytes from [src] to [dst] (registers are clobbered;
    /// uses a0..a2, t2).
    fn copy(&mut self, dst: u32, src: u32, size: u32, align: u32) {
        if size == 0 {
            return;
        }
        if size <= 32 {
            let step = if align >= 4 && size.is_multiple_of(4) {
                4
            } else if align >= 2 && size.is_multiple_of(2) {
                2
            } else {
                1
            };
            let mut o = 0;
            while o < size {
                self.a().load(T2, src, o as i32, step, false);
                self.a().store(T2, dst, o as i32, step);
                o += step;
            }
            return;
        }
        if dst != A0 || src != A1 {
            self.a().mv(T3, src);
            self.a().mv(A0, dst);
            self.a().mv(A1, T3);
        }
        self.a().li(A2, size as i32);
        let m = self.g.memcpy;
        self.push(RA);
        self.a().call(m);
        self.pop(RA);
    }

    /// Stores the value in a0 (scalar, or address of an aggregate) to the
    /// address in a1.
    fn store_value(&mut self, t: &Ty) {
        match self.repr(t) {
            Repr::Zero => {}
            Repr::Scalar => {
                let (s, _) = self.layout(t);
                self.a().store(A0, A1, 0, s);
            }
            Repr::Aggregate => {
                let (s, al) = self.layout(t);
                self.a().mv(T4, A1);
                self.copy(T4, A0, s, al);
            }
        }
    }

    /// Loads the value at the address in a0 into the value convention.
    fn load_value(&mut self, t: &Ty) {
        match self.repr(t) {
            Repr::Zero => {}
            Repr::Scalar => {
                let (s, _) = self.layout(t);
                let signed = matches!(t, Ty::Int(i) if i.signed());
                self.a().load(A0, A0, 0, s, signed);
            }
            Repr::Aggregate => {
                let off = self.temp(t);
                let (s, al) = self.layout(t);
                self.a().mv(T4, A0);
                self.frame_addr(T5, off);
                self.copy(T5, T4, s, al);
                self.frame_addr(A0, off);
            }
        }
    }

    /// Normalizes a value in a0 to the canonical representation of `t`.
    fn normalize(&mut self, t: &Ty) {
        if let Ty::Int(i) = t {
            match (i.bytes(), i.signed()) {
                (1, false) => self.a().opi(7, A0, A0, 0xff),
                (1, true) => {
                    self.a().opi(1, A0, A0, 24);
                    self.a().opi(5, A0, A0, 0x400 | 24);
                }
                (2, false) => {
                    self.a().opi(1, A0, A0, 16);
                    self.a().opi(5, A0, A0, 16);
                }
                (2, true) => {
                    self.a().opi(1, A0, A0, 16);
                    self.a().opi(5, A0, A0, 0x400 | 16);
                }
                _ => {}
            }
        }
    }

    // ---- functions ----

    fn function(&mut self, body: &Block) -> Result<()> {
        let info = self.info;
        let ret = info.ret.clone();
        self.aggregate_ret = self.repr(&ret) == Repr::Aggregate;
        self.ret_label = self.a().new_label();
        // prologue
        self.a().addi(SP, SP, -8);
        self.a().store(RA, SP, 4, 4);
        self.a().store(FP, SP, 0, 4);
        self.a().mv(FP, SP);
        let patch_at = self.a().here();
        self.a().emit(0); // lui t0, hi (patched)
        self.a().emit(0); // addi t0, t0, lo (patched)
        self.a().sub(SP, SP, T0);
        // locals: parameters live in the caller's argument area
        self.local_off = vec![0; info.locals.len()];
        let mut off = 8 + if self.aggregate_ret { 4 } else { 0 };
        for &p in &info.params {
            let t = info.locals[p as usize].ty.clone();
            let (s, _) = self.layout(&t);
            self.local_off[p as usize] = off;
            off += (s.max(1) as i32 + 3) & !3;
        }
        for (i, l) in info.locals.iter().enumerate() {
            if info.params.contains(&(i as u32)) {
                continue;
            }
            let (s, a) = self.layout(&l.ty);
            self.local_off[i] = self.slot(s, a);
        }
        self.gen_block(body)?;
        if let Some(tail) = &body.tail {
            if self.ty(tail) != Ty::Never {
                self.apply_coercion(tail);
                self.emit_return_value(&ret);
            }
        }
        let rl = self.ret_label;
        self.a().bind(rl);
        self.a().mv(SP, FP);
        self.a().load(RA, SP, 4, 4, false);
        self.a().load(FP, SP, 0, 4, false);
        self.a().addi(SP, SP, 8);
        self.a().ret();
        // patch frame size
        let frame = (self.frame + 15) & !15;
        let lo = (frame << 20) >> 20;
        let hi = (frame.wrapping_sub(lo) as u32) & 0xffff_f000;
        self.a().code[patch_at] = hi | (T0 << 7) | 0x37;
        self.a().code[patch_at + 1] = (((lo as u32) & 0xfff) << 20) | (T0 << 15) | (T0 << 7) | 0x13;
        Ok(())
    }

    /// Value of the return type is in the value convention: store it.
    fn emit_return_value(&mut self, ret: &Ty) {
        if self.aggregate_ret {
            self.a().load(A1, FP, 8, 4, false);
            let (s, al) = self.layout(ret);
            self.a().mv(T4, A1);
            self.copy(T4, A0, s, al);
        }
    }

    // ---- blocks and statements ----

    fn gen_block(&mut self, b: &Block) -> Result<()> {
        for s in &b.stmts {
            match s {
                Stmt::Let(pat, _, init) => {
                    if let Some(e) = init {
                        self.gen_coerced(e)?;
                        if self.ty(e) == Ty::Never {
                            continue;
                        }
                        let pt = self.info.ty.get(&pat.id).cloned().unwrap_or(Ty::Unit);
                        let place = self.materialize(&pt);
                        let fail = self.a().new_label();
                        let ok = self.a().new_label();
                        self.match_pat(pat, place, fail)?;
                        self.a().j(ok);
                        self.a().bind(fail);
                        let l = self.g.std_instance("__panic_refutable")?;
                        self.a().call(l);
                        self.a().bind(ok);
                    }
                }
                Stmt::Expr(e) => self.gen(e)?,
                Stmt::Item(_) => {}
            }
        }
        if let Some(t) = &b.tail {
            self.gen(t)?;
        }
        Ok(())
    }

    /// Saves the value in a0 to a fresh frame slot and returns the slot
    /// holding the *address* of the value (a place).
    fn materialize(&mut self, t: &Ty) -> i32 {
        let addr_slot = self.slot(4, 4);
        match self.repr(t) {
            Repr::Aggregate => {
                self.a().store(A0, FP, addr_slot, 4);
            }
            Repr::Scalar => {
                let v = self.temp(t);
                let (s, _) = self.layout(t);
                self.a().store(A0, FP, v, s);
                self.frame_addr(A0, v);
                self.a().store(A0, FP, addr_slot, 4);
            }
            Repr::Zero => {
                let v = self.slot(4, 4);
                self.frame_addr(A0, v);
                self.a().store(A0, FP, addr_slot, 4);
            }
        }
        addr_slot
    }

    // ---- expressions ----

    fn gen_coerced(&mut self, e: &Expr) -> Result<()> {
        self.gen(e)?;
        self.apply_coercion(e);
        Ok(())
    }

    fn vec_fields(&self, vec_ty: &Ty) -> (u32, u32) {
        // (ptr offset, len offset) inside Vec<T>
        let Ty::Adt(id, args) = vec_ty else {
            return (0, 8);
        };
        let names = self.g.prog.struct_fields(*id);
        let tys = self.g.prog.struct_field_tys(*id, args);
        let (offs, _, _) = self.g.prog.fields_layout(&tys);
        let find = |n: &str| {
            names
                .iter()
                .position(|(x, _)| x == n)
                .map(|i| offs[i])
                .unwrap_or(0)
        };
        (find("ptr"), find("len"))
    }

    /// Builds a fat pointer (ptr in t0, len in t1) in a temp; a0 = its address.
    fn make_fat(&mut self) {
        let off = self.slot(8, 4);
        self.a().store(T0, FP, off, 4);
        self.a().store(T1, FP, off + 4, 4);
        self.frame_addr(A0, off);
    }

    fn apply_coercion(&mut self, e: &Expr) {
        let Some(c) = self.info.coerce.get(&e.id).copied() else {
            return;
        };
        match c {
            Coercion::ArrayToSlice(n) => {
                self.a().mv(T0, A0);
                self.a().li(T1, n as i32);
                self.make_fat();
            }
            Coercion::VecToSlice | Coercion::StringToStr => {
                // String { vec: Vec<u8> } has the Vec at offset 0.
                let vec_ty = match c {
                    Coercion::VecToSlice => match &self.ty(e) {
                        Ty::Ref(inner, _) => (**inner).clone(),
                        t => t.clone(),
                    },
                    _ => Ty::Adt(self.g.prog.vec_id, vec![Ty::Int(IntTy::U8)]),
                };
                let (po, lo) = self.vec_fields(&vec_ty);
                self.a().load(T0, A0, po as i32, 4, false);
                self.a().load(T1, A0, lo as i32, 4, false);
                self.make_fat();
            }
            Coercion::BoxDeref => {
                self.a().load(A0, A0, 0, 4, false);
            }
        }
    }

    pub fn gen(&mut self, e: &Expr) -> Result<()> {
        if let Some(x) = self.info.expanded.get(&e.id) {
            let x = x.clone();
            return self.gen(&x);
        }
        let t = self.ty(e);
        match &e.kind {
            ExprKind::Int(v, _) => {
                let v = *v as u32 as i32;
                self.a().li(A0, v);
                self.normalize(&t);
            }
            ExprKind::Bool(b) => self.a().li(A0, *b as i32),
            ExprKind::Char(c) => self.a().li(A0, *c as i32),
            ExprKind::Byte(b) => self.a().li(A0, *b as i32),
            ExprKind::Str(s) => {
                let off = self.g.string_data(s);
                self.a().la_data(T0, off);
                self.a().li(T1, s.len() as i32);
                self.make_fat();
            }
            ExprKind::Path(_) => match self.info.path.get(&e.id).cloned() {
                Some(PathRes::Local(_)) | Some(PathRes::Static(_)) => {
                    self.gen_place(e)?;
                    self.load_value(&t);
                }
                Some(PathRes::Unit(ty, variant)) => self.build_adt(&ty, variant, &[])?,
                Some(PathRes::Const(c)) => {
                    let ci = &self.g.prog.consts[c as usize];
                    let mut bytes = Vec::new();
                    let m = ci.module;
                    let value = ci.value.clone();
                    self.g.const_bytes(m, &value, &t, &mut bytes)?;
                    let (_, al) = self.layout(&t);
                    let off = self.g.asm.data(&bytes, al.max(4) as usize);
                    self.a().la_data(A0, off);
                    self.load_value(&t);
                }
                Some(PathRes::Value(v)) => self.a().li(A0, v as u32 as i32),
                None => return Err(err(e.span, "internal: unresolved path")),
            },
            ExprKind::Call(_, args) => {
                let callee = self
                    .info
                    .call
                    .get(&e.id)
                    .cloned()
                    .ok_or_else(|| err(e.span, "internal: unresolved call"))?;
                match callee {
                    Callee::Fn(inst) => {
                        let l = self.g.label_for(&inst);
                        let vals: Vec<&Expr> = args.iter().collect();
                        self.call(l, &vals, None, &t)?;
                    }
                    Callee::Ctor(ty, variant) => {
                        let vals: Vec<&Expr> = args.iter().collect();
                        self.build_adt(&ty, variant, &vals)?;
                    }
                    Callee::Intrinsic(name, targs) => self.intrinsic(&name, &targs, args, &t)?,
                }
            }
            ExprKind::MethodCall(recv, _, args) => self.gen_method(e, recv, args, &t)?,
            ExprKind::Field(..) | ExprKind::Index(..) | ExprKind::Deref(_) => {
                if let ExprKind::Index(_, idx) = &e.kind {
                    if matches!(idx.kind, ExprKind::Range(..)) {
                        return Err(err(e.span, "slicing must be borrowed: use `&v[a..b]`"));
                    }
                }
                self.gen_place(e)?;
                self.load_value(&t);
            }
            ExprKind::Unary(op, x) => {
                self.gen(x)?;
                let xt = self.ty(x);
                match op {
                    UnOp::Neg => self.a().sub(A0, ZERO, A0),
                    UnOp::Not => {
                        if xt == Ty::Bool {
                            self.a().opi(4, A0, A0, 1);
                        } else {
                            self.a().opi(4, A0, A0, -1);
                        }
                    }
                }
                self.normalize(&t);
            }
            ExprKind::Ref(_, x) => self.gen_ref(x)?,
            ExprKind::Binary(op, l, r) => self.gen_binary(*op, l, r, &t)?,
            ExprKind::Assign(lhs, rhs) => {
                let lt = self.ty(lhs);
                self.gen_coerced(rhs)?;
                if self.repr(&lt) == Repr::Zero {
                    return Ok(());
                }
                self.push(A0);
                self.gen_place(lhs)?;
                self.a().mv(A1, A0);
                self.pop(A0);
                self.store_value(&lt);
            }
            ExprKind::AssignOp(op, lhs, rhs) => {
                let lt = self.ty(lhs);
                self.gen_place(lhs)?;
                self.push(A0);
                self.gen_coerced(rhs)?;
                let rt = self.ty(rhs);
                self.deref_scalar(&rt);
                self.a().mv(T1, A0);
                self.pop(A1);
                self.push(A1);
                self.a().mv(A0, A1);
                self.load_value(&lt);
                self.a().mv(T0, A0);
                self.arith(*op, &lt)?;
                self.normalize(&lt);
                self.pop(A1);
                self.store_value(&lt);
            }
            ExprKind::Cast(x, _) => {
                self.gen(x)?;
                if let Ty::Adt(..) = self.ty(x) {
                    // fieldless enum: its value is the tag
                    self.a().load(A0, A0, 0, 4, false);
                }
                if let ExprKind::Int(..) = x.kind {
                    // literal already has the target type
                }
                self.normalize(&t);
            }
            ExprKind::If(c, then, els) => {
                let l_else = self.a().new_label();
                let l_end = self.a().new_label();
                self.gen(c)?;
                self.a().beqz(A0, l_else);
                self.gen_block(then)?;
                if let Some(tail) = &then.tail {
                    self.apply_coercion(tail);
                }
                self.a().j(l_end);
                self.a().bind(l_else);
                if let Some(x) = els {
                    self.gen(x)?;
                    self.apply_coercion(x);
                }
                self.a().bind(l_end);
            }
            ExprKind::IfLet(pat, scrut, then, els) => {
                let l_else = self.a().new_label();
                let l_end = self.a().new_label();
                self.gen(scrut)?;
                let st = self.ty(scrut);
                let place = self.materialize(&st);
                self.match_pat(pat, place, l_else)?;
                self.gen_block(then)?;
                if let Some(tail) = &then.tail {
                    self.apply_coercion(tail);
                }
                self.a().j(l_end);
                self.a().bind(l_else);
                if let Some(x) = els {
                    self.gen(x)?;
                    self.apply_coercion(x);
                }
                self.a().bind(l_end);
            }
            ExprKind::While(label, c, body) => {
                let top = self.a().new_label();
                let end = self.a().new_label();
                self.a().bind(top);
                self.gen(c)?;
                self.a().beqz(A0, end);
                self.loop_body(label, body, top, end, None)?;
                self.a().j(top);
                self.a().bind(end);
            }
            ExprKind::WhileLet(label, pat, scrut, body) => {
                let top = self.a().new_label();
                let end = self.a().new_label();
                self.a().bind(top);
                self.gen(scrut)?;
                let st = self.ty(scrut);
                let place = self.materialize(&st);
                self.match_pat(pat, place, end)?;
                self.loop_body(label, body, top, end, None)?;
                self.a().j(top);
                self.a().bind(end);
            }
            ExprKind::Loop(label, body) => {
                let top = self.a().new_label();
                let end = self.a().new_label();
                let result = if self.repr(&t) != Repr::Zero {
                    Some((self.temp(&t), t.clone()))
                } else {
                    None
                };
                self.a().bind(top);
                self.loop_body(label, body, top, end, result.clone())?;
                self.a().j(top);
                self.a().bind(end);
                if let Some((off, rt)) = result {
                    self.frame_addr(A0, off);
                    self.load_value(&rt);
                }
            }
            ExprKind::For(label, pat, range, body) => {
                let ExprKind::Range(Some(lo), Some(hi), inclusive) = &range.kind else {
                    return Err(err(e.span, "unsupported for loop"));
                };
                let it = self.ty(lo);
                let signed = matches!(it, Ty::Int(i) if i.signed());
                let var = self.slot(4, 4);
                let end_v = self.slot(4, 4);
                self.gen(lo)?;
                self.a().store(A0, FP, var, 4);
                self.gen(hi)?;
                self.a().store(A0, FP, end_v, 4);
                let top = self.a().new_label();
                let cont = self.a().new_label();
                let end = self.a().new_label();
                self.a().bind(top);
                self.a().load(T0, FP, var, 4, false);
                self.a().load(T1, FP, end_v, 4, false);
                // exit if !(i < end) (or !(i <= end))
                let f3 = match (inclusive, signed) {
                    (false, true) => 5,  // bge -> exit
                    (false, false) => 7, // bgeu
                    (true, true) => 4,   // blt end,i -> exit
                    (true, false) => 6,
                };
                if *inclusive {
                    self.a().branch(f3, T1, T0, end);
                } else {
                    self.a().branch(f3, T0, T1, end);
                }
                // bind the loop variable from a copy of the counter
                self.a().load(A0, FP, var, 4, false);
                let place = self.materialize(&it);
                let fail = self.a().new_label();
                self.match_pat(pat, place, fail)?;
                self.a().bind(fail);
                self.loop_body(label, body, cont, end, None)?;
                self.a().bind(cont);
                self.a().load(T0, FP, var, 4, false);
                if *inclusive {
                    // stop after the last value without overflowing
                    self.a().load(T1, FP, end_v, 4, false);
                    self.a().branch(0, T0, T1, end);
                }
                self.a().addi(T0, T0, 1);
                self.a().store(T0, FP, var, 4);
                self.a().j(top);
                self.a().bind(end);
            }
            ExprKind::Match(scrut, arms) => {
                self.gen(scrut)?;
                let st = self.ty(scrut);
                let place = self.materialize(&st);
                let end = self.a().new_label();
                for arm in arms {
                    let next = self.a().new_label();
                    self.match_pat(&arm.pat, place, next)?;
                    if let Some(g) = &arm.guard {
                        self.gen(g)?;
                        self.a().beqz(A0, next);
                    }
                    self.gen(&arm.body)?;
                    self.apply_coercion(&arm.body);
                    self.a().j(end);
                    self.a().bind(next);
                }
                let l = self.g.std_instance("__panic_match")?;
                self.a().call(l);
                self.a().bind(end);
            }
            ExprKind::Block(b) => {
                self.gen_block(b)?;
                if let Some(tail) = &b.tail {
                    self.apply_coercion(tail);
                }
            }
            ExprKind::Return(v) => {
                if let Some(x) = v {
                    self.gen_coerced(x)?;
                    let ret = self.info.ret.clone();
                    self.emit_return_value(&ret);
                }
                let rl = self.ret_label;
                self.a().j(rl);
            }
            ExprKind::Break(label, v) => {
                let i = self.find_loop(label.as_deref());
                if let Some(x) = v {
                    self.gen_coerced(x)?;
                    if let Some((off, rt)) = self.loops[i].result.clone() {
                        self.frame_addr(A1, off);
                        self.store_value(&rt);
                    }
                }
                let (depth, brk) = (self.loops[i].depth, self.loops[i].brk);
                let diff = self.depth - depth;
                if diff != 0 {
                    self.a().addi(SP, SP, diff * 4);
                }
                self.a().j(brk);
            }
            ExprKind::Continue(label) => {
                let i = self.find_loop(label.as_deref());
                let (depth, cont) = (self.loops[i].depth, self.loops[i].cont);
                let diff = self.depth - depth;
                if diff != 0 {
                    self.a().addi(SP, SP, diff * 4);
                }
                self.a().j(cont);
            }
            ExprKind::Struct(_, fields, base) => {
                let Some(Callee::Ctor(ty, variant)) = self.info.call.get(&e.id).cloned() else {
                    return Err(err(e.span, "internal: struct literal"));
                };
                let off = self.temp(&ty);
                if let Some(b) = base {
                    self.gen(b)?;
                    self.frame_addr(A1, off);
                    self.store_value(&ty);
                }
                let (offs, tys) = self.field_offsets(&ty, variant);
                let names = match (&ty, variant) {
                    (Ty::Adt(a, _), Some(v)) => self.g.prog.variant_fields(*a, v),
                    (Ty::Adt(a, _), None) => self.g.prog.struct_fields(*a),
                    _ => Vec::new(),
                };
                if let (Ty::Adt(a, _), Some(v)) = (&ty, variant) {
                    let d = self.g.prog.discriminant(*a, v);
                    self.a().li(T0, d as i32);
                    self.a().store(T0, FP, off, 4);
                }
                for (n, x) in fields {
                    let i = names.iter().position(|(f, _)| f == n).unwrap();
                    self.gen_coerced(x)?;
                    self.frame_addr(A1, off + offs[i] as i32);
                    self.store_value(&tys[i]);
                }
                self.frame_addr(A0, off);
            }
            ExprKind::Tuple(v) => {
                if v.is_empty() {
                    return Ok(());
                }
                let Ty::Tuple(tys) = t.clone() else {
                    return Err(err(e.span, "internal: tuple"));
                };
                let off = self.temp(&t);
                let (offs, _, _) = self.g.prog.fields_layout(&tys);
                for ((x, ft), o) in v.iter().zip(tys.iter()).zip(offs) {
                    self.gen_coerced(x)?;
                    self.frame_addr(A1, off + o as i32);
                    self.store_value(ft);
                }
                self.frame_addr(A0, off);
            }
            ExprKind::Array(v) => {
                let Ty::Array(el, _) = t.clone() else {
                    return Err(err(e.span, "internal: array"));
                };
                let off = self.temp(&t);
                let (es, _) = self.layout(&el);
                for (i, x) in v.iter().enumerate() {
                    self.gen_coerced(x)?;
                    self.frame_addr(A1, off + (i as u32 * es) as i32);
                    self.store_value(&el);
                }
                self.frame_addr(A0, off);
            }
            ExprKind::ArrayRepeat(x, _) => {
                let Ty::Array(el, n) = t.clone() else {
                    return Err(err(e.span, "internal: array"));
                };
                let off = self.temp(&t);
                let (es, _) = self.layout(&el);
                self.gen_coerced(x)?;
                let src = self.materialize(&el);
                // loop i in 0..n: copy element
                let i_slot = self.slot(4, 4);
                self.a().li(T0, 0);
                self.a().store(T0, FP, i_slot, 4);
                let top = self.a().new_label();
                let end = self.a().new_label();
                self.a().bind(top);
                self.a().load(T0, FP, i_slot, 4, false);
                self.a().li(T1, n as i32);
                self.a().branch(7, T0, T1, end);
                self.a().li(T1, es as i32);
                self.a().op(1, 0, T0, T0, T1);
                self.frame_addr(A1, off);
                self.a().add(A1, A1, T0);
                self.a().load(A0, FP, src, 4, false);
                self.load_value(&el);
                self.store_value(&el);
                self.a().load(T0, FP, i_slot, 4, false);
                self.a().addi(T0, T0, 1);
                self.a().store(T0, FP, i_slot, 4);
                self.a().j(top);
                self.a().bind(end);
                self.frame_addr(A0, off);
            }
            ExprKind::Range(..) => {
                return Err(err(
                    e.span,
                    "ranges are only supported in for loops and slicing",
                ))
            }
            ExprKind::Try(x) => self.gen_try(e, x, &t)?,
            ExprKind::Macro(..) => return Err(err(e.span, "internal: unexpanded macro")),
        }
        Ok(())
    }

    fn find_loop(&self, label: Option<&str>) -> usize {
        match label {
            None => self.loops.len() - 1,
            Some(l) => self
                .loops
                .iter()
                .rposition(|c| c.name.as_deref() == Some(l))
                .unwrap_or(0),
        }
    }

    fn loop_body(
        &mut self,
        label: &Option<String>,
        body: &Block,
        cont: Label,
        end: Label,
        result: Option<(i32, Ty)>,
    ) -> Result<()> {
        self.loops.push(LoopCtx {
            name: label.clone(),
            brk: end,
            cont,
            depth: self.depth,
            result,
        });
        self.gen_block(body)?;
        self.loops.pop();
        Ok(())
    }

    /// Loads through references until the value is a scalar.
    fn deref_scalar(&mut self, t: &Ty) {
        let mut t = t.clone();
        while let Ty::Ref(inner, _) = t {
            let (s, _) = self.layout(&inner);
            let signed = matches!(*inner, Ty::Int(i) if i.signed());
            if is_scalar(&inner) {
                self.a().load(A0, A0, 0, s, signed);
            }
            t = *inner;
        }
    }

    fn arith(&mut self, op: BinOp, t: &Ty) -> Result<()> {
        let signed = matches!(t, Ty::Int(i) if i.signed());
        let a = self.a();
        match op {
            BinOp::Add => a.add(A0, T0, T1),
            BinOp::Sub => a.sub(A0, T0, T1),
            BinOp::Mul => a.op(1, 0, A0, T0, T1),
            BinOp::Div => a.op(1, if signed { 4 } else { 5 }, A0, T0, T1),
            BinOp::Rem => a.op(1, if signed { 6 } else { 7 }, A0, T0, T1),
            BinOp::BitAnd => a.op(0, 7, A0, T0, T1),
            BinOp::BitOr => a.op(0, 6, A0, T0, T1),
            BinOp::BitXor => a.op(0, 4, A0, T0, T1),
            BinOp::Shl => a.op(0, 1, A0, T0, T1),
            BinOp::Shr => a.op(if signed { 0x20 } else { 0 }, 5, A0, T0, T1),
            _ => return Err(err(Span::default(), "internal: bad arithmetic operator")),
        }
        Ok(())
    }

    fn gen_binary(&mut self, op: BinOp, l: &Expr, r: &Expr, t: &Ty) -> Result<()> {
        if matches!(op, BinOp::And | BinOp::Or) {
            let end = self.a().new_label();
            self.gen(l)?;
            if op == BinOp::And {
                self.a().beqz(A0, end);
            } else {
                self.a().bnez(A0, end);
            }
            self.gen(r)?;
            self.a().bind(end);
            return Ok(());
        }
        let lt = self.ty(l);
        self.gen(l)?;
        self.deref_scalar(&lt);
        self.push(A0);
        let rt = self.ty(r);
        self.gen(r)?;
        self.deref_scalar(&rt);
        self.a().mv(T1, A0);
        self.pop(T0);
        let mut base = lt.clone();
        while let Ty::Ref(i, _) = base {
            base = *i;
        }
        let signed = matches!(base, Ty::Int(i) if i.signed());
        let a = self.a();
        match op {
            BinOp::Eq => {
                a.sub(A0, T0, T1);
                a.opi(3, A0, A0, 1); // sltiu a0, a0, 1
            }
            BinOp::Ne => {
                a.sub(A0, T0, T1);
                a.op(0, 3, A0, ZERO, A0); // sltu a0, zero, a0
            }
            BinOp::Lt => a.op(0, if signed { 2 } else { 3 }, A0, T0, T1),
            BinOp::Gt => a.op(0, if signed { 2 } else { 3 }, A0, T1, T0),
            BinOp::Le => {
                a.op(0, if signed { 2 } else { 3 }, A0, T1, T0);
                a.opi(4, A0, A0, 1);
            }
            BinOp::Ge => {
                a.op(0, if signed { 2 } else { 3 }, A0, T0, T1);
                a.opi(4, A0, A0, 1);
            }
            _ => {
                self.arith(op, &base)?;
                self.normalize(t);
            }
        }
        Ok(())
    }

    // ---- places ----

    /// Leaves the address of the place denoted by `e` in a0 (rvalues are
    /// materialized into a temporary).
    fn gen_place(&mut self, e: &Expr) -> Result<()> {
        if let Some(x) = self.info.expanded.get(&e.id) {
            let x = x.clone();
            return self.gen_place(&x);
        }
        match &e.kind {
            ExprKind::Path(_) => match self.info.path.get(&e.id).cloned() {
                Some(PathRes::Local(l)) => {
                    let off = self.local_off[l as usize];
                    self.frame_addr(A0, off);
                    return Ok(());
                }
                Some(PathRes::Static(s)) => {
                    let off = self.g.static_offset(s)?;
                    self.a().la_data(A0, off);
                    return Ok(());
                }
                _ => {}
            },
            ExprKind::Deref(x) => {
                let xt = self.ty(x);
                self.gen(x)?;
                if let Ty::Adt(b, _) = xt {
                    if b == self.g.prog.box_id {
                        // a0 = address of the box value; load its pointer
                        self.a().load(A0, A0, 0, 4, false);
                    }
                }
                return Ok(());
            }
            ExprKind::Field(base, _) => {
                let (adjs, idx) = self.info.field.get(&e.id).cloned().unwrap();
                self.gen_place(base)?;
                let bt = self.ty(base);
                let t = self.apply_adjs(&bt, &adjs, false);
                let (offs, _) = self.field_offsets(&t, None);
                let o = offs[idx as usize] as i32;
                if o != 0 {
                    self.a().addi(A0, A0, o);
                }
                return Ok(());
            }
            ExprKind::Index(base, idx) => {
                let el = self.ty(e);
                self.indexable(e, base)?; // t0 = ptr, t1 = len
                self.push(T0);
                self.push(T1);
                self.gen(idx)?;
                self.pop(T1);
                self.pop(T0);
                let ok = self.a().new_label();
                self.a().branch(6, A0, T1, ok); // a0 < len
                let l = self.g.std_instance("__panic_bounds")?;
                self.a().call(l);
                self.a().bind(ok);
                let (es, _) = self.layout(&el);
                self.a().li(T1, es as i32);
                self.a().op(1, 0, A0, A0, T1);
                self.a().add(A0, A0, T0);
                return Ok(());
            }
            _ => {}
        }
        // rvalue: evaluate and materialize
        let t = self.ty(e);
        self.gen_coerced(e)?;
        let slot = self.materialize(&t);
        self.a().load(A0, FP, slot, 4, false);
        Ok(())
    }

    /// Applies auto-deref adjustments to the place in a0; returns the
    /// resulting type. With `keep_unsized`, a final deref to an unsized
    /// type is skipped (a0 then points at the fat pointer).
    fn apply_adjs(&mut self, t: &Ty, adjs: &[Adj], keep_unsized: bool) -> Ty {
        let mut t = t.clone();
        for (i, a) in adjs.iter().enumerate() {
            let last = i + 1 == adjs.len();
            match a {
                Adj::Deref => {
                    let inner = match &t {
                        Ty::Ref(x, _) | Ty::Ptr(x, _) => (**x).clone(),
                        _ => t.clone(),
                    };
                    if inner.is_unsized() && (keep_unsized || last) {
                        return t;
                    }
                    self.a().load(A0, A0, 0, 4, false);
                    t = inner;
                }
                Adj::DerefBox => {
                    let inner = match &t {
                        Ty::Adt(_, args) => args[0].clone(),
                        _ => t.clone(),
                    };
                    self.a().load(A0, A0, 0, 4, false);
                    t = inner;
                }
                Adj::Unsize(_) => {}
            }
        }
        t
    }

    /// For indexing: t0 = element pointer base, t1 = length.
    fn indexable(&mut self, e: &Expr, base: &Expr) -> Result<()> {
        let adjs = self.info.index.get(&e.id).cloned().unwrap_or_default();
        self.gen_place(base)?;
        let bt = self.ty(base);
        let t = self.apply_adjs(&bt, &adjs, true);
        match &t {
            Ty::Array(_, n) => {
                self.a().mv(T0, A0);
                self.a().li(T1, *n as i32);
            }
            Ty::Ref(inner, _) if inner.is_unsized() => {
                self.a().load(T0, A0, 0, 4, false);
                self.a().load(T1, A0, 4, 4, false);
            }
            Ty::Slice(_) | Ty::Str => {
                // reached through a fat pointer kept by apply_adjs
                self.a().load(T0, A0, 0, 4, false);
                self.a().load(T1, A0, 4, 4, false);
            }
            Ty::Adt(id, _) => {
                let vec_ty = if *id == self.g.prog.string_id {
                    Ty::Adt(self.g.prog.vec_id, vec![Ty::Int(IntTy::U8)])
                } else {
                    t.clone()
                };
                let (po, lo) = self.vec_fields(&vec_ty);
                self.a().load(T0, A0, po as i32, 4, false);
                self.a().load(T1, A0, lo as i32, 4, false);
            }
            _ => return Err(err(e.span, "internal: cannot index")),
        }
        Ok(())
    }

    fn gen_ref(&mut self, x: &Expr) -> Result<()> {
        // &v[a..b]: build a fat pointer
        if let ExprKind::Index(base, idx) = &x.kind {
            if let ExprKind::Range(lo, hi, incl) = &idx.kind {
                let el = match self.ty(x) {
                    Ty::Slice(t) => *t,
                    _ => Ty::Int(IntTy::U8),
                };
                let (es, _) = self.layout(&el);
                self.indexable(x, base)?;
                let ptr = self.slot(4, 4);
                let len = self.slot(4, 4);
                self.a().store(T0, FP, ptr, 4);
                self.a().store(T1, FP, len, 4);
                let lo_s = self.slot(4, 4);
                match lo {
                    Some(l) => self.gen(l)?,
                    None => self.a().li(A0, 0),
                }
                self.a().store(A0, FP, lo_s, 4);
                match hi {
                    Some(h) => {
                        self.gen(h)?;
                        if *incl {
                            self.a().addi(A0, A0, 1);
                        }
                    }
                    None => self.a().load(A0, FP, len, 4, false),
                }
                // check lo <= hi <= len
                self.a().load(T0, FP, lo_s, 4, false);
                self.a().load(T1, FP, len, 4, false);
                let bad = self.a().new_label();
                let ok = self.a().new_label();
                self.a().branch(6, T1, A0, bad); // len < hi
                self.a().branch(6, A0, T0, bad); // hi < lo
                self.a().j(ok);
                self.a().bind(bad);
                let l = self.g.std_instance("__panic_bounds")?;
                self.a().call(l);
                self.a().bind(ok);
                self.a().sub(T1, A0, T0); // len
                self.a().li(T2, es as i32);
                self.a().op(1, 0, T0, T0, T2);
                self.a().load(T2, FP, ptr, 4, false);
                self.a().add(T0, T0, T2);
                self.make_fat();
                return Ok(());
            }
        }
        // &*fat  => the fat pointer itself
        if let ExprKind::Deref(inner) = &x.kind {
            if self.ty(x).is_unsized() {
                return self.gen(inner);
            }
        }
        self.gen_place(x)
    }

    // ---- aggregates ----

    /// (field offsets, field types) of a struct, tuple, or enum variant
    /// (offsets include the enum payload offset).
    fn field_offsets(&self, t: &Ty, variant: Option<u32>) -> (Vec<u32>, Vec<Ty>) {
        match t {
            Ty::Tuple(ts) => (self.g.prog.fields_layout(ts).0, ts.clone()),
            Ty::Adt(a, args) => match variant {
                None => {
                    let tys = self.g.prog.struct_field_tys(*a, args);
                    (self.g.prog.fields_layout(&tys).0, tys)
                }
                Some(v) => {
                    let tys = self.g.prog.variant_field_tys(*a, v, args);
                    let base = self.g.prog.enum_payload_offset(t);
                    let offs = self
                        .g
                        .prog
                        .fields_layout(&tys)
                        .0
                        .into_iter()
                        .map(|o| o + base)
                        .collect();
                    (offs, tys)
                }
            },
            _ => (Vec::new(), Vec::new()),
        }
    }

    fn build_adt(&mut self, ty: &Ty, variant: Option<u32>, args: &[&Expr]) -> Result<()> {
        if self.repr(ty) == Repr::Zero {
            for a in args {
                self.gen(a)?;
            }
            return Ok(());
        }
        let off = self.temp(ty);
        if let (Ty::Adt(a, _), Some(v)) = (ty, variant) {
            let d = self.g.prog.discriminant(*a, v);
            self.a().li(T0, d as i32);
            self.a().store(T0, FP, off, 4);
        }
        let (offs, tys) = self.field_offsets(ty, variant);
        for (i, x) in args.iter().enumerate() {
            self.gen_coerced(x)?;
            self.frame_addr(A1, off + offs[i] as i32);
            self.store_value(&tys[i]);
        }
        self.frame_addr(A0, off);
        Ok(())
    }

    // ---- calls ----

    /// Calls `label` with `args` (and an optional receiver already
    /// evaluated into a frame slot holding the value: (slot, type)).
    fn call(
        &mut self,
        label: Label,
        args: &[&Expr],
        recv: Option<(i32, Ty)>,
        ret: &Ty,
    ) -> Result<()> {
        // evaluate arguments into temporaries
        let mut vals: Vec<(i32, Ty)> = Vec::new();
        if let Some(r) = recv {
            vals.push(r);
        }
        for a in args {
            let t = self.arg_ty(a);
            self.gen_coerced(a)?;
            let slot = self.temp(&t);
            self.frame_addr(A1, slot);
            self.store_value(&t);
            vals.push((slot, t));
        }
        let agg = self.repr(ret) == Repr::Aggregate;
        let mut area = if agg { 4 } else { 0 };
        for (_, t) in &vals {
            area += (self.layout(t).0.max(1) as i32 + 3) & !3;
        }
        let area = (area + 15) & !15;
        let ret_slot = if agg { Some(self.temp(ret)) } else { None };
        self.a().addi(SP, SP, -area);
        self.depth += area / 4;
        let mut off = 0;
        if let Some(rs) = ret_slot {
            self.frame_addr(T0, rs);
            self.a().store(T0, SP, 0, 4);
            off = 4;
        }
        for (slot, t) in &vals {
            let (s, al) = self.layout(t);
            self.frame_addr(T5, *slot);
            self.a().addi(T4, SP, off);
            self.copy(T4, T5, s, al);
            off += (s.max(1) as i32 + 3) & !3;
        }
        self.a().call(label);
        self.a().addi(SP, SP, area);
        self.depth -= area / 4;
        if let Some(rs) = ret_slot {
            self.frame_addr(A0, rs);
        }
        Ok(())
    }

    /// Type of an argument after coercion.
    fn arg_ty(&self, a: &Expr) -> Ty {
        let t = self.ty(a);
        match self.info.coerce.get(&a.id) {
            Some(Coercion::ArrayToSlice(_)) | Some(Coercion::VecToSlice) => match &t {
                Ty::Ref(inner, m) => {
                    let el = match &**inner {
                        Ty::Array(e, _) => (**e).clone(),
                        Ty::Adt(_, args) => args[0].clone(),
                        _ => Ty::Unit,
                    };
                    Ty::Ref(Box::new(Ty::Slice(Box::new(el))), *m)
                }
                _ => t,
            },
            Some(Coercion::StringToStr) => Ty::str_ref(),
            Some(Coercion::BoxDeref) => match &t {
                Ty::Ref(inner, m) => match &**inner {
                    Ty::Adt(_, args) => Ty::Ref(Box::new(args[0].clone()), *m),
                    _ => t,
                },
                _ => t,
            },
            None => t,
        }
    }

    fn gen_method(&mut self, e: &Expr, recv: &Expr, args: &[Expr], ret: &Ty) -> Result<()> {
        let (inst, adjs, autoref) = self.info.method.get(&e.id).cloned().unwrap();
        let label = self.g.label_for(&inst);
        let rt = self.ty(recv);
        // Compute the receiver place, then adjust.
        self.gen_place(recv)?;
        let mut t = rt.clone();
        let n = adjs.len();
        let mut skip_last_deref = false;
        for (i, a) in adjs.iter().enumerate() {
            let last = i + 1 == n;
            match a {
                Adj::Deref => {
                    if last && autoref == AutoRef::Ref {
                        skip_last_deref = true;
                        break;
                    }
                    let inner = match &t {
                        Ty::Ref(x, _) | Ty::Ptr(x, _) => (**x).clone(),
                        _ => t.clone(),
                    };
                    self.a().load(A0, A0, 0, 4, false);
                    t = inner;
                }
                Adj::DerefBox => {
                    let inner = match &t {
                        Ty::Adt(_, a) => a[0].clone(),
                        _ => t.clone(),
                    };
                    self.a().load(A0, A0, 0, 4, false);
                    t = inner;
                }
                Adj::Unsize(len) => {
                    // array place -> &[T] fat pointer
                    self.a().mv(T0, A0);
                    self.a().li(T1, *len as i32);
                    self.make_fat();
                    let el = match &t {
                        Ty::Array(x, _) => (**x).clone(),
                        _ => Ty::Unit,
                    };
                    let st = Ty::Ref(Box::new(Ty::Slice(Box::new(el))), false);
                    let slot = self.temp(&st);
                    self.frame_addr(A1, slot);
                    self.store_value(&st);
                    let vals: Vec<&Expr> = args.iter().collect();
                    return self.call(label, &vals, Some((slot, st)), ret);
                }
            }
        }
        // a0 = address of the receiver place (or of the reference to it)
        let (val_ty, is_value_already) = if skip_last_deref {
            (t.clone(), false) // the place holds the reference: load it as a value
        } else if autoref == AutoRef::Ref {
            (Ty::Ref(Box::new(t.clone()), false), true) // the address is the value
        } else {
            (t.clone(), false)
        };
        let slot = self.temp(&val_ty);
        if is_value_already {
            self.a().store(A0, FP, slot, 4);
        } else {
            self.load_value(&val_ty);
            self.frame_addr(A1, slot);
            self.store_value(&val_ty);
        }
        let vals: Vec<&Expr> = args.iter().collect();
        self.call(label, &vals, Some((slot, val_ty)), ret)
    }

    fn intrinsic(&mut self, name: &str, targs: &[Ty], args: &[Expr], _ret: &Ty) -> Result<()> {
        let gen_all = |s: &mut Self| -> Result<()> {
            for a in args {
                s.gen_coerced(a)?;
                s.push(A0);
            }
            Ok(())
        };
        match name {
            "__syscall" => {
                gen_all(self)?;
                self.pop(A3);
                self.pop(A2);
                self.pop(A1);
                self.pop(A7);
                self.a().mv(A0, A1);
                self.a().mv(A1, A2);
                self.a().mv(A2, A3);
                self.a().ecall();
            }
            "__size_of" => {
                let s = self.layout(&targs[0]).0;
                self.a().li(A0, s as i32);
            }
            "__align_of" => {
                let a = self.layout(&targs[0]).1;
                self.a().li(A0, a as i32);
            }
            "__memcpy" => {
                gen_all(self)?;
                self.pop(A2);
                self.pop(A1);
                self.pop(A0);
                let m = self.g.memcpy;
                self.push(RA);
                self.a().call(m);
                self.pop(RA);
            }
            "__str_from_raw" | "__slice_from_raw" | "__slice_from_raw_mut" => {
                gen_all(self)?;
                self.pop(T1);
                self.pop(T0);
                self.make_fat();
            }
            "__str_ptr" | "__slice_ptr" => {
                self.gen_coerced(&args[0])?;
                self.a().load(A0, A0, 0, 4, false);
            }
            "__str_len" | "__slice_len" => {
                self.gen_coerced(&args[0])?;
                self.a().load(A0, A0, 4, 4, false);
            }
            "__abort" => {
                self.gen(&args[0])?;
                self.a().li(A7, 94);
                self.a().ecall();
            }
            _ => return Err(err(Span::default(), &format!("unknown intrinsic {name}"))),
        }
        Ok(())
    }

    fn gen_try(&mut self, e: &Expr, x: &Expr, t: &Ty) -> Result<()> {
        let xt = self.ty(x);
        self.gen(x)?;
        let place = self.materialize(&xt);
        let Ty::Adt(id, args) = &xt else {
            return Err(err(e.span, "internal: ?"));
        };
        let is_option = *id == self.g.prog.option_id;
        // Option: None = 0, Some = 1; Result: Ok = 0, Err = 1.
        let fail_tag = if is_option { 0 } else { 1 };
        let ok = self.a().new_label();
        self.a().load(A0, FP, place, 4, false);
        self.a().load(T0, A0, 0, 4, false);
        self.a().li(T1, fail_tag);
        self.a().branch(1, T0, T1, ok);
        // early return
        let ret = self.info.ret.clone();
        if is_option {
            self.build_adt(&ret, Some(0), &[])?;
        } else {
            // Err(e): copy the error payload into the function's Result.
            let err_ty = args[1].clone();
            let payload = self.g.prog.enum_payload_offset(&xt) as i32;
            let off = self.temp(&ret);
            self.a().li(T0, 1);
            self.a().store(T0, FP, off, 4);
            self.a().load(A0, FP, place, 4, false);
            self.a().addi(A0, A0, payload);
            self.load_value(&err_ty);
            let rp = self.g.prog.enum_payload_offset(&ret) as i32;
            self.frame_addr(A1, off + rp);
            self.store_value(&err_ty);
            self.frame_addr(A0, off);
        }
        self.emit_return_value(&ret);
        let rl = self.ret_label;
        self.a().j(rl);
        self.a().bind(ok);
        let payload = self.g.prog.enum_payload_offset(&xt) as i32;
        self.a().load(A0, FP, place, 4, false);
        self.a().addi(A0, A0, payload);
        self.load_value(t);
        Ok(())
    }

    // ---- patterns ----

    /// Tests `pat` against the value whose address is stored in frame slot
    /// `place`; jumps to `fail` on mismatch; binds variables on the way.
    fn match_pat(&mut self, pat: &Pat, place: i32, fail: Label) -> Result<()> {
        let mut place = place;
        if let Some(n) = self.info.pat_deref.get(&pat.id).copied() {
            self.a().load(A0, FP, place, 4, false);
            for _ in 0..n {
                self.a().load(A0, A0, 0, 4, false);
            }
            place = self.slot(4, 4);
            self.a().store(A0, FP, place, 4);
        }
        let t = self.info.ty.get(&pat.id).cloned().unwrap_or(Ty::Unit);
        match &pat.kind {
            PatKind::Wild | PatKind::Rest => {}
            PatKind::Bind { sub, .. } => {
                if let Some(res) = self.info.pat_res.get(&pat.id).cloned() {
                    return self.match_res(&res, &t, place, fail, &[]);
                }
                if let Some(s) = sub {
                    self.match_pat(s, place, fail)?;
                }
                if let Some(&l) = self.info.pat_bind.get(&pat.id) {
                    let lt = self.info.locals[l as usize].ty.clone();
                    self.a().load(A0, FP, place, 4, false);
                    let by_ref = matches!(&lt, Ty::Ref(inner, _) if **inner == t) && lt != t;
                    if !by_ref {
                        self.load_value(&lt);
                    }
                    let off = self.local_off[l as usize];
                    self.frame_addr(A1, off);
                    self.store_value(&lt);
                }
            }
            PatKind::Lit(l) => {
                if let Some(PatRes::StrEq(inst)) = self.info.pat_res.get(&pat.id).cloned() {
                    let label = self.g.label_for(&inst);
                    let st = Ty::str_ref();
                    let a = self.temp(&st);
                    self.a().load(A0, FP, place, 4, false);
                    self.load_value(&st);
                    self.frame_addr(A1, a);
                    self.store_value(&st);
                    self.gen(l)?;
                    let b = self.temp(&st);
                    self.frame_addr(A1, b);
                    self.store_value(&st);
                    // call __str_eq(a, b)
                    self.call_slots(label, &[(a, st.clone()), (b, st)])?;
                    self.a().beqz(A0, fail);
                    return Ok(());
                }
                self.gen(l)?;
                self.a().mv(T1, A0);
                self.push(T1);
                self.a().load(A0, FP, place, 4, false);
                self.load_value(&t);
                self.pop(T1);
                self.a().branch(1, A0, T1, fail);
            }
            PatKind::Range(lo, hi) => {
                let signed = matches!(t, Ty::Int(i) if i.signed());
                self.a().load(A0, FP, place, 4, false);
                self.load_value(&t);
                self.push(A0);
                self.gen(lo)?;
                self.a().mv(T1, A0);
                self.pop(T0);
                self.push(T0);
                self.a().branch(if signed { 4 } else { 6 }, T0, T1, fail); // v < lo
                self.gen(hi)?;
                self.a().mv(T1, A0);
                self.pop(T0);
                self.a().branch(if signed { 4 } else { 6 }, T1, T0, fail); // hi < v
            }
            PatKind::Tuple(ps) => {
                let (offs, _) = self.field_offsets(&t, None);
                self.match_fields(ps, &offs, place, fail)?;
            }
            PatKind::TupleStruct(_, ps) => {
                let res = self.info.pat_res.get(&pat.id).cloned().unwrap();
                return self.match_res(&res, &t, place, fail, ps);
            }
            PatKind::Struct(_, fps) => {
                let res = self.info.pat_res.get(&pat.id).cloned().unwrap();
                let (ty, variant) = match &res {
                    PatRes::Variant(ty, v) => (ty.clone(), Some(*v)),
                    PatRes::Struct(ty) => (ty.clone(), None),
                    _ => (t.clone(), None),
                };
                if let (Ty::Adt(a, _), Some(v)) = (&ty, variant) {
                    self.tag_check(*a, v, place, fail);
                }
                let names = match (&ty, variant) {
                    (Ty::Adt(a, _), Some(v)) => self.g.prog.variant_fields(*a, v),
                    (Ty::Adt(a, _), None) => self.g.prog.struct_fields(*a),
                    _ => Vec::new(),
                };
                let (offs, _) = self.field_offsets(&ty, variant);
                for (n, fp) in fps {
                    let i = names.iter().position(|(x, _)| x == n).unwrap();
                    let sub = self.slot(4, 4);
                    self.a().load(A0, FP, place, 4, false);
                    self.a().addi(A0, A0, offs[i] as i32);
                    self.a().store(A0, FP, sub, 4);
                    self.match_pat(fp, sub, fail)?;
                }
            }
            PatKind::Path(_) => {
                let res = self.info.pat_res.get(&pat.id).cloned().unwrap();
                return self.match_res(&res, &t, place, fail, &[]);
            }
            PatKind::Or(alts) => {
                let ok = self.a().new_label();
                for (i, alt) in alts.iter().enumerate() {
                    let next = if i + 1 == alts.len() {
                        fail
                    } else {
                        self.a().new_label()
                    };
                    self.match_pat(alt, place, next)?;
                    self.a().j(ok);
                    if i + 1 != alts.len() {
                        self.a().bind(next);
                    }
                }
                self.a().bind(ok);
            }
            PatKind::Ref(inner) => {
                self.a().load(A0, FP, place, 4, false);
                self.a().load(A0, A0, 0, 4, false);
                let sub = self.slot(4, 4);
                self.a().store(A0, FP, sub, 4);
                self.match_pat(inner, sub, fail)?;
            }
        }
        Ok(())
    }

    fn call_slots(&mut self, label: Label, vals: &[(i32, Ty)]) -> Result<()> {
        let mut area = 0;
        for (_, t) in vals {
            area += (self.layout(t).0.max(1) as i32 + 3) & !3;
        }
        let area = (area + 15) & !15;
        self.a().addi(SP, SP, -area);
        self.depth += area / 4;
        let mut off = 0;
        for (slot, t) in vals {
            let (s, al) = self.layout(t);
            self.frame_addr(T5, *slot);
            self.a().addi(T4, SP, off);
            self.copy(T4, T5, s, al);
            off += (s.max(1) as i32 + 3) & !3;
        }
        self.a().call(label);
        self.a().addi(SP, SP, area);
        self.depth -= area / 4;
        Ok(())
    }

    fn tag_check(&mut self, a: AdtId, v: u32, place: i32, fail: Label) {
        let d = self.g.prog.discriminant(a, v);
        self.a().load(A0, FP, place, 4, false);
        self.a().load(T0, A0, 0, 4, false);
        self.a().li(T1, d as i32);
        self.a().branch(1, T0, T1, fail);
    }

    fn match_res(
        &mut self,
        res: &PatRes,
        t: &Ty,
        place: i32,
        fail: Label,
        ps: &[Pat],
    ) -> Result<()> {
        match res {
            PatRes::Variant(ty, v) => {
                if let Ty::Adt(a, _) = ty {
                    self.tag_check(*a, *v, place, fail);
                }
                let (offs, _) = self.field_offsets(ty, Some(*v));
                self.match_fields(ps, &offs, place, fail)
            }
            PatRes::Struct(ty) => {
                let (offs, _) = self.field_offsets(ty, None);
                self.match_fields(ps, &offs, place, fail)
            }
            PatRes::Const(c) => {
                let ci = &self.g.prog.consts[*c as usize];
                let v = self.g.const_int_expr(ci.module, &ci.value)?;
                self.a().load(A0, FP, place, 4, false);
                self.load_value(t);
                self.a().li(T1, v as i32);
                self.a().branch(1, A0, T1, fail);
                Ok(())
            }
            PatRes::StrEq(_) => Ok(()),
        }
    }

    fn match_fields(&mut self, ps: &[Pat], offs: &[u32], place: i32, fail: Label) -> Result<()> {
        let rest = ps.iter().position(|p| matches!(p.kind, PatKind::Rest));
        let idxs: Vec<usize> = match rest {
            None => (0..ps.len()).collect(),
            Some(r) => {
                let after = ps.len() - r - 1;
                (0..r).chain(offs.len() - after..offs.len()).collect()
            }
        };
        let pats: Vec<&Pat> = ps
            .iter()
            .filter(|p| !matches!(p.kind, PatKind::Rest))
            .collect();
        for (p, i) in pats.iter().zip(idxs) {
            let sub = self.slot(4, 4);
            self.a().load(A0, FP, place, 4, false);
            self.a().addi(A0, A0, offs[i] as i32);
            self.a().store(A0, FP, sub, 4);
            self.match_pat(p, sub, fail)?;
        }
        Ok(())
    }
}
