//! Type checking of one monomorphized function instance.
//!
//! Generic functions are checked once per set of concrete type arguments
//! ("template" style), so trait bounds never need to be reasoned about.

use crate::ast::*;
use crate::sema::*;
use crate::{err, Result, Span};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Instance {
    pub fn_id: FnId,
    pub args: Vec<Ty>,
}

#[derive(Debug, Clone)]
pub enum Callee {
    Fn(Instance),
    /// Tuple struct or tuple variant constructor.
    Ctor(Ty, Option<u32>),
    Intrinsic(String, Vec<Ty>),
}

#[derive(Debug, Clone)]
pub enum PathRes {
    Local(u32),
    /// Unit struct or unit variant value.
    Unit(Ty, Option<u32>),
    Const(u32),
    Static(u32),
    /// Built-in constant (e.g. `i32::MAX`).
    Value(i64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Adj {
    Deref,
    DerefBox,
    /// Array place viewed as a slice (method receivers only).
    Unsize(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoRef {
    None,
    Ref,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Coercion {
    ArrayToSlice(u32),
    VecToSlice,
    StringToStr,
    BoxDeref,
}

#[derive(Debug, Clone)]
pub enum PatRes {
    Variant(Ty, u32),
    Struct(Ty),
    Const(u32),
    StrEq(Instance),
}

#[derive(Debug, Clone)]
pub struct Local {
    pub name: String,
    pub ty: Ty,
}

#[derive(Default)]
pub struct FnInfo {
    pub ty: BTreeMap<NodeId, Ty>,
    pub path: BTreeMap<NodeId, PathRes>,
    pub call: BTreeMap<NodeId, Callee>,
    pub method: BTreeMap<NodeId, (Instance, Vec<Adj>, AutoRef)>,
    /// Field access: auto-derefs, field index.
    pub field: BTreeMap<NodeId, (Vec<Adj>, u32)>,
    /// Indexing: auto-derefs of the base.
    pub index: BTreeMap<NodeId, Vec<Adj>>,
    pub coerce: BTreeMap<NodeId, Coercion>,
    pub pat_bind: BTreeMap<NodeId, u32>,
    pub pat_deref: BTreeMap<NodeId, u32>,
    pub pat_res: BTreeMap<NodeId, PatRes>,
    pub expanded: BTreeMap<NodeId, Expr>,
    pub locals: Vec<Local>,
    /// Local ids of the parameters (including `self`).
    pub params: Vec<u32>,
    pub ret: Ty,
}

pub struct Checker<'p> {
    pub prog: &'p Program,
    pub module: ModId,
    env: BTreeMap<String, Ty>,
    vars: Vec<Option<Ty>>,
    int_vars: Vec<bool>,
    scopes: Vec<Vec<(String, u32)>>,
    info: FnInfo,
    next_id: &'p mut NodeId,
    loops: Vec<(Option<String>, Option<Ty>)>,
    /// Deferred integer-literal range checks: (node, type).
    lits: Vec<(NodeId, u64, Span)>,
}

/// Evaluates an integer constant expression made of literals.
pub fn const_int(e: &Expr) -> Option<i64> {
    match &e.kind {
        ExprKind::Int(v, _) => Some(*v as i64),
        ExprKind::Byte(b) => Some(*b as i64),
        ExprKind::Char(c) => Some(*c as i64),
        ExprKind::Unary(UnOp::Neg, x) => const_int(x).map(|v| -v),
        ExprKind::Binary(op, a, b) => {
            let (a, b) = (const_int(a)?, const_int(b)?);
            Some(match op {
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
                _ => return None,
            })
        }
        ExprKind::Cast(x, _) => const_int(x),
        ExprKind::Block(b) if b.stmts.is_empty() => const_int(b.tail.as_ref()?),
        _ => None,
    }
}

fn path1(name: &str, span: Span) -> Path {
    Path {
        segs: vec![PathSeg {
            name: name.to_string(),
            generics: Vec::new(),
        }],
        span,
    }
}

impl<'p> Checker<'p> {
    pub fn new(prog: &'p Program, next_id: &'p mut NodeId) -> Self {
        Checker {
            prog,
            module: prog.root,
            env: BTreeMap::new(),
            vars: Vec::new(),
            int_vars: Vec::new(),
            scopes: Vec::new(),
            info: FnInfo::default(),
            next_id,
            loops: Vec::new(),
            lits: Vec::new(),
        }
    }

    fn id(&mut self) -> NodeId {
        *self.next_id += 1;
        *self.next_id
    }

    // ---- inference ----

    fn fresh(&mut self) -> Ty {
        self.vars.push(None);
        self.int_vars.push(false);
        Ty::Var((self.vars.len() - 1) as u32)
    }

    fn fresh_int(&mut self) -> Ty {
        let t = self.fresh();
        if let Ty::Var(v) = t {
            self.int_vars[v as usize] = true;
        }
        t
    }

    fn shallow(&self, t: &Ty) -> Ty {
        let mut t = t.clone();
        while let Ty::Var(v) = t {
            match &self.vars[v as usize] {
                Some(b) => t = b.clone(),
                None => break,
            }
        }
        t
    }

    pub fn resolve(&self, t: &Ty) -> Ty {
        t.subst_vars(&|v| self.vars[v as usize].clone())
    }

    fn unify(&mut self, a: &Ty, b: &Ty) -> bool {
        let (a, b) = (self.shallow(a), self.shallow(b));
        match (&a, &b) {
            (Ty::Var(x), Ty::Var(y)) if x == y => true,
            (Ty::Var(x), Ty::Var(y)) => {
                if self.int_vars[*x as usize] {
                    self.int_vars[*y as usize] = true;
                }
                self.vars[*x as usize] = Some(b.clone());
                true
            }
            (Ty::Var(x), t) | (t, Ty::Var(x)) => {
                if self.int_vars[*x as usize] && !matches!(t, Ty::Int(_)) {
                    return false;
                }
                self.vars[*x as usize] = Some(t.clone());
                true
            }
            (Ty::Never, _) | (_, Ty::Never) => true,
            (Ty::Ref(x, m), Ty::Ref(y, n)) => m == n && self.unify(x, y),
            (Ty::Ptr(x, m), Ty::Ptr(y, n)) => m == n && self.unify(x, y),
            (Ty::Array(x, m), Ty::Array(y, n)) => m == n && self.unify(x, y),
            (Ty::Slice(x), Ty::Slice(y)) => self.unify(x, y),
            (Ty::Tuple(x), Ty::Tuple(y)) => {
                x.len() == y.len()
                    && x.clone()
                        .iter()
                        .zip(y.clone().iter())
                        .all(|(a, b)| self.unify(a, b))
            }
            (Ty::Adt(x, xa), Ty::Adt(y, ya)) => {
                x == y
                    && xa
                        .clone()
                        .iter()
                        .zip(ya.clone().iter())
                        .all(|(a, b)| self.unify(a, b))
            }
            _ => a == b,
        }
    }

    fn snapshot(&self) -> (Vec<Option<Ty>>, Vec<bool>) {
        (self.vars.clone(), self.int_vars.clone())
    }

    fn restore(&mut self, s: (Vec<Option<Ty>>, Vec<bool>)) {
        self.vars = s.0;
        self.int_vars = s.1;
    }

    fn try_unify(&mut self, a: &Ty, b: &Ty) -> bool {
        let s = self.snapshot();
        if self.unify(a, b) {
            true
        } else {
            self.restore(s);
            false
        }
    }

    fn expect_ty(&mut self, span: Span, actual: &Ty, expected: &Ty) -> Result<()> {
        if self.unify(actual, expected) {
            Ok(())
        } else {
            Err(err(
                span,
                &format!(
                    "mismatched types: expected `{}`, found `{}`",
                    self.prog.ty_name(&self.resolve(expected)),
                    self.prog.ty_name(&self.resolve(actual))
                ),
            ))
        }
    }

    /// Checks `e` against `expected`, allowing the supported coercions.
    fn check_coerce(&mut self, e: &Expr, expected: &Ty) -> Result<Ty> {
        let actual = self.check_expr(e, Some(expected))?;
        self.coerce(e, &actual, expected)?;
        Ok(expected.clone())
    }

    fn coerce(&mut self, e: &Expr, actual: &Ty, expected: &Ty) -> Result<()> {
        if self.try_unify(actual, expected) {
            return Ok(());
        }
        let (a, x) = (self.resolve(actual), self.resolve(expected));
        if let (Ty::Ref(ai, am), Ty::Ref(xi, xm)) = (&a, &x) {
            if *am || !*xm {
                // &mut T -> &T
                if self.try_unify(ai, xi) {
                    return Ok(());
                }
                let p = self.prog;
                let c = match (&**ai, &**xi) {
                    (Ty::Array(t, n), Ty::Slice(u)) if self.try_unify(t, u) => {
                        Some(Coercion::ArrayToSlice(*n))
                    }
                    (Ty::Adt(v, args), Ty::Slice(u))
                        if *v == p.vec_id && self.try_unify(&args[0], u) =>
                    {
                        Some(Coercion::VecToSlice)
                    }
                    (Ty::Adt(s, _), Ty::Str) if *s == p.string_id => Some(Coercion::StringToStr),
                    (Ty::Adt(b, args), t) if *b == p.box_id && self.try_unify(&args[0], t) => {
                        Some(Coercion::BoxDeref)
                    }
                    _ => None,
                };
                if let Some(c) = c {
                    self.info.coerce.insert(e.id, c);
                    return Ok(());
                }
            }
        }
        self.expect_ty(e.span, actual, expected)
    }

    // ---- scopes ----

    fn push_scope(&mut self) {
        self.scopes.push(Vec::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    fn add_local(&mut self, name: &str, ty: Ty) -> u32 {
        let id = self.info.locals.len() as u32;
        self.info.locals.push(Local {
            name: name.to_string(),
            ty,
        });
        self.scopes.last_mut().unwrap().push((name.to_string(), id));
        id
    }

    fn find_local(&self, name: &str) -> Option<u32> {
        for s in self.scopes.iter().rev() {
            for (n, id) in s.iter().rev() {
                if n == name {
                    return Some(*id);
                }
            }
        }
        None
    }

    // ---- types ----

    fn lower(&mut self, t: &TypeExpr) -> Result<Ty> {
        self.lower_infer(t, false)
    }

    /// Lowers a type; `_` and (with `infer_args`) missing generic
    /// arguments become inference variables.
    fn lower_infer(&mut self, t: &TypeExpr, infer_args: bool) -> Result<Ty> {
        Ok(match t {
            TypeExpr::Infer => self.fresh(),
            TypeExpr::Ref(m, i) => Ty::Ref(Box::new(self.lower_infer(i, infer_args)?), *m),
            TypeExpr::Ptr(m, i) => Ty::Ptr(Box::new(self.lower_infer(i, infer_args)?), *m),
            TypeExpr::Slice(i) => Ty::Slice(Box::new(self.lower_infer(i, infer_args)?)),
            TypeExpr::Array(i, n) => {
                let n = self.prog.const_usize(self.module, n)?;
                Ty::Array(Box::new(self.lower_infer(i, infer_args)?), n)
            }
            TypeExpr::Tuple(v) if v.is_empty() => Ty::Unit,
            TypeExpr::Tuple(v) => Ty::Tuple(
                v.iter()
                    .map(|t| self.lower_infer(t, infer_args))
                    .collect::<Result<_>>()?,
            ),
            TypeExpr::Path(p) => {
                if p.segs.len() == 1 && p.segs[0].generics.is_empty() {
                    if let Some(t) = self.env.get(&p.segs[0].name) {
                        return Ok(t.clone());
                    }
                }
                if let Ok(Resolved::Def(Def::Adt(a))) = self.prog.resolve_path(self.module, p) {
                    let adt = &self.prog.adts[a as usize];
                    let given = &p.segs.last().unwrap().generics;
                    if given.is_empty() && !adt.generics.is_empty() && infer_args {
                        let n = adt.generics.len();
                        let args = (0..n).map(|_| self.fresh()).collect();
                        return Ok(Ty::Adt(a, args));
                    }
                    if given.len() == adt.generics.len() {
                        let args = given
                            .iter()
                            .map(|t| self.lower_infer(t, infer_args))
                            .collect::<Result<_>>()?;
                        return Ok(Ty::Adt(a, args));
                    }
                }
                self.prog.lower_type(self.module, t, &self.env)?
            }
            _ => self.prog.lower_type(self.module, t, &self.env)?,
        })
    }

    // ---- instances ----

    /// Instantiates function `fid` with fresh variables for its generics
    /// (impl generics first). Returns (instance, param types, return type).
    fn instantiate(
        &mut self,
        fid: FnId,
        impl_args: Option<Vec<Ty>>,
        fn_args: &[TypeExpr],
    ) -> Result<(Instance, Vec<Ty>, Ty)> {
        let f = &self.prog.fns[fid as usize];
        let mut env = BTreeMap::new();
        let mut args = Vec::new();
        let mut self_ty = None;
        if let Some(iid) = f.impl_id {
            let imp = &self.prog.impls[iid as usize];
            let ia = match impl_args {
                Some(a) => a,
                None => imp.generics.iter().map(|_| self.fresh()).collect(),
            };
            for (n, t) in imp.generics.iter().zip(ia.iter()) {
                env.insert(n.clone(), t.clone());
            }
            args.extend(ia);
            let saved = core::mem::replace(&mut self.env, env.clone());
            let saved_m = self.module;
            self.module = imp.module;
            let st = self.lower(&imp.self_ty);
            self.env = saved;
            self.module = saved_m;
            let st = st?;
            env.insert("Self".to_string(), st.clone());
            self_ty = Some(st);
        }
        let def = &self.prog.fns[fid as usize].def;
        let mut gen_args = Vec::new();
        for (i, g) in def.generics.iter().enumerate() {
            let t = match fn_args.get(i) {
                Some(te) => self.lower_infer(te, true)?,
                None => self.fresh(),
            };
            env.insert(g.clone(), t.clone());
            gen_args.push(t);
        }
        args.extend(gen_args);
        let saved = core::mem::replace(&mut self.env, env);
        let saved_m = self.module;
        self.module = f.module;
        let mut params = Vec::new();
        if let (Some(k), Some(st)) = (def.self_kind, &self_ty) {
            params.push(match k {
                SelfKind::Value => st.clone(),
                SelfKind::Ref => Ty::Ref(Box::new(st.clone()), false),
                SelfKind::RefMut => Ty::Ref(Box::new(st.clone()), true),
            });
        }
        let r = (|| -> Result<(Vec<Ty>, Ty)> {
            let mut ps = Vec::new();
            for p in &def.params {
                ps.push(self.lower(&p.ty)?);
            }
            let ret = match &def.ret {
                Some(t) => self.lower(t)?,
                None => Ty::Unit,
            };
            Ok((ps, ret))
        })();
        self.env = saved;
        self.module = saved_m;
        let (ps, ret) = r?;
        params.extend(ps);
        Ok((Instance { fn_id: fid, args }, params, ret))
    }

    fn std_fn(&self, name: &str) -> Option<FnId> {
        match self.prog.mods[self.prog.std as usize].names.get(name) {
            Some(Def::Fn(f)) => Some(*f),
            _ => None,
        }
    }

    /// Finds a method `name` for receiver type `recv` (auto-deref).
    /// Returns (fn, impl args, adjustments).
    fn lookup_method(&mut self, recv: &Ty, name: &str) -> Option<(FnId, Vec<Ty>, Vec<Adj>)> {
        let mut t = self.resolve(recv);
        let mut adjs = Vec::new();
        for _ in 0..8 {
            for (iid, imp) in self.prog.impls.iter().enumerate() {
                for &fid in &imp.fns {
                    let f = &self.prog.fns[fid as usize].def;
                    if f.name != name || f.self_kind.is_none() {
                        continue;
                    }
                    let snap = self.snapshot();
                    let ia: Vec<Ty> = imp.generics.iter().map(|_| self.fresh()).collect();
                    let env = generic_env(&imp.generics, &ia);
                    let saved = core::mem::replace(&mut self.env, env);
                    let saved_m = self.module;
                    self.module = imp.module;
                    let st = self.lower(&imp.self_ty);
                    self.env = saved;
                    self.module = saved_m;
                    if let Ok(st) = st {
                        if same_head(&self.resolve(&st), &t) && self.unify(&st, &t) {
                            let _ = iid;
                            return Some((fid, ia, adjs));
                        }
                    }
                    self.restore(snap);
                }
            }
            t = match t {
                Ty::Ref(inner, _) => {
                    adjs.push(Adj::Deref);
                    self.resolve(&inner)
                }
                Ty::Adt(b, args) if b == self.prog.box_id => {
                    adjs.push(Adj::DerefBox);
                    self.resolve(&args[0])
                }
                Ty::Array(el, n) => {
                    adjs.push(Adj::Unsize(n));
                    Ty::Slice(el)
                }
                _ => return None,
            };
        }
        None
    }

    /// Finds an associated function `name` of type `ty`.
    fn lookup_assoc(&mut self, ty: &Ty, name: &str) -> Option<(FnId, Vec<Ty>)> {
        for imp in self.prog.impls.iter() {
            for &fid in &imp.fns {
                if self.prog.fns[fid as usize].def.name != name {
                    continue;
                }
                let snap = self.snapshot();
                let ia: Vec<Ty> = imp.generics.iter().map(|_| self.fresh()).collect();
                let env = generic_env(&imp.generics, &ia);
                let saved = core::mem::replace(&mut self.env, env);
                let saved_m = self.module;
                self.module = imp.module;
                let st = self.lower(&imp.self_ty);
                self.env = saved;
                self.module = saved_m;
                if let Ok(st) = st {
                    if same_head(&self.resolve(&st), &self.resolve(ty)) && self.unify(&st, ty) {
                        return Some((fid, ia));
                    }
                }
                self.restore(snap);
            }
        }
        None
    }

    // ---- functions ----

    pub fn check_fn(mut self, inst: &Instance) -> Result<FnInfo> {
        let f = &self.prog.fns[inst.fn_id as usize];
        self.module = f.module;
        let mut i = 0;
        if let Some(iid) = f.impl_id {
            let imp = &self.prog.impls[iid as usize];
            for g in &imp.generics {
                self.env.insert(g.clone(), inst.args[i].clone());
                i += 1;
            }
            self.module = imp.module;
            let st = self.lower(&imp.self_ty)?;
            self.env.insert("Self".to_string(), st);
            self.module = f.module;
        }
        for g in &f.def.generics {
            self.env.insert(g.clone(), inst.args[i].clone());
            i += 1;
        }
        // Signature with the concrete generic arguments in `self.env`.
        let mut params = Vec::new();
        if let Some(k) = f.def.self_kind {
            let st = self
                .env
                .get("Self")
                .cloned()
                .ok_or_else(|| err(f.def.span, "`self` outside of an impl"))?;
            params.push(match k {
                SelfKind::Value => st,
                SelfKind::Ref => Ty::Ref(Box::new(st), false),
                SelfKind::RefMut => Ty::Ref(Box::new(st), true),
            });
        }
        for p in &f.def.params {
            params.push(self.lower(&p.ty)?);
        }
        let ret = match &f.def.ret {
            Some(t) => self.lower(t)?,
            None => Ty::Unit,
        };
        self.info.ret = ret.clone();
        self.push_scope();
        let mut pi = 0;
        if f.def.self_kind.is_some() {
            let id = self.add_local("self", params[0].clone());
            self.info.params.push(id);
            pi = 1;
        }
        for (p, t) in f.def.params.iter().zip(params[pi..].iter()) {
            let name = match &p.pat.kind {
                PatKind::Bind {
                    name, sub: None, ..
                } => name.clone(),
                PatKind::Wild => "_".to_string(),
                _ => {
                    return Err(err(
                        p.pat.span,
                        "only simple parameter patterns are supported",
                    ))
                }
            };
            let id = self.add_local(&name, t.clone());
            self.info.pat_bind.insert(p.pat.id, id);
            self.info.params.push(id);
        }
        let body = f
            .def
            .body
            .as_ref()
            .ok_or_else(|| err(f.def.span, "function has no body"))?;
        let bt = self.check_block(body, Some(&ret))?;
        if let Some(tail) = &body.tail {
            self.coerce(tail, &bt, &ret)?;
        } else if !matches!(self.shallow(&bt), Ty::Never) {
            let diverges = matches!(body.stmts.last(), Some(Stmt::Expr(e)) if matches!(self.info.ty.get(&e.id).map(|t| self.shallow(t)), Some(Ty::Never)));
            if !diverges {
                self.expect_ty(f.def.span, &Ty::Unit, &ret)?;
            }
        }
        self.pop_scope();
        self.finish()
    }

    fn finish(mut self) -> Result<FnInfo> {
        // Default integer variables to i32.
        for v in 0..self.vars.len() {
            if self.int_vars[v] && self.shallow(&Ty::Var(v as u32)).has_vars() {
                let t = self.shallow(&Ty::Var(v as u32));
                if let Ty::Var(x) = t {
                    self.vars[x as usize] = Some(Ty::Int(IntTy::I32));
                }
            }
        }
        let check = |c: &Checker, t: &Ty, span: Span| -> Result<Ty> {
            let r = c.resolve(t);
            if r.has_vars() {
                return Err(err(span, "type annotations needed"));
            }
            Ok(r)
        };
        let mut info = core::mem::take(&mut self.info);
        let keys: Vec<NodeId> = info.ty.keys().copied().collect();
        for k in keys {
            let t = info.ty[&k].clone();
            info.ty.insert(k, self.resolve(&t));
        }
        for l in info.locals.iter_mut() {
            l.ty = check(&self, &l.ty, Span::default())?;
        }
        for c in info.call.values_mut() {
            match c {
                Callee::Fn(i) => i.args = i.args.iter().map(|t| self.resolve(t)).collect(),
                Callee::Ctor(t, _) => *t = self.resolve(t),
                Callee::Intrinsic(_, a) => *a = a.iter().map(|t| self.resolve(t)).collect(),
            }
        }
        for m in info.method.values_mut() {
            m.0.args = m.0.args.iter().map(|t| self.resolve(t)).collect();
        }
        for p in info.path.values_mut() {
            if let PathRes::Unit(t, _) = p {
                *t = self.resolve(t);
            }
        }
        for p in info.pat_res.values_mut() {
            match p {
                PatRes::Variant(t, _) | PatRes::Struct(t) => *t = self.resolve(t),
                _ => {}
            }
        }
        for i in info.call.values() {
            if let Callee::Fn(i) = i {
                if i.args.iter().any(|t| t.has_vars()) {
                    return Err(err(
                        Span::default(),
                        "type annotations needed (generic call)",
                    ));
                }
            }
        }
        for (id, v, span) in &self.lits {
            if let Some(Ty::Int(it)) = info.ty.get(id) {
                let (_, max) = it.min_max();
                if *v as i64 > max && !(it.signed() && *v as i64 == max + 1) {
                    return Err(err(
                        *span,
                        &format!("literal out of range for `{}`", it.name()),
                    ));
                }
            }
        }
        info.ret = self.resolve(&info.ret);
        Ok(info)
    }

    // ---- statements and blocks ----

    fn check_block(&mut self, b: &Block, expected: Option<&Ty>) -> Result<Ty> {
        self.push_scope();
        let mut diverges = false;
        for s in &b.stmts {
            match s {
                Stmt::Let(pat, ty, init) => {
                    let t = match ty {
                        Some(t) => self.lower_infer(t, true)?,
                        None => self.fresh(),
                    };
                    if let Some(e) = init {
                        let et = self.check_expr(e, Some(&t))?;
                        if matches!(self.shallow(&et), Ty::Never) {
                            diverges = true;
                        }
                        self.coerce(e, &et, &t)?;
                    }
                    self.check_pat(pat, &t, false, true)?;
                }
                Stmt::Expr(e) => {
                    let t = self.check_expr(e, None)?;
                    if matches!(self.shallow(&t), Ty::Never) {
                        diverges = true;
                    }
                }
                Stmt::Item(it) => {
                    return Err(err(
                        b.span,
                        &format!(
                            "items inside function bodies are not supported ({})",
                            item_name(it)
                        ),
                    ))
                }
            }
        }
        let t = match &b.tail {
            Some(e) => self.check_expr(e, expected)?,
            None if diverges => Ty::Never,
            None => Ty::Unit,
        };
        self.pop_scope();
        Ok(t)
    }

    // ---- expressions ----

    fn record(&mut self, e: &Expr, t: Ty) -> Ty {
        self.info.ty.insert(e.id, t.clone());
        t
    }

    pub fn check_expr(&mut self, e: &Expr, expected: Option<&Ty>) -> Result<Ty> {
        let t = self.check_expr_inner(e, expected)?;
        Ok(self.record(e, t))
    }

    fn check_expanded(&mut self, e: &Expr, new: Expr, expected: Option<&Ty>) -> Result<Ty> {
        let t = self.check_expr(&new, expected)?;
        self.info.expanded.insert(e.id, new);
        Ok(t)
    }

    fn is_stringy(&self, t: &Ty) -> bool {
        match self.resolve(t) {
            Ty::Ref(inner, _) => self.is_stringy(&inner),
            Ty::Str => true,
            Ty::Adt(a, _) => a == self.prog.string_id,
            _ => false,
        }
    }

    fn check_expr_inner(&mut self, e: &Expr, expected: Option<&Ty>) -> Result<Ty> {
        let span = e.span;
        match &e.kind {
            ExprKind::Int(v, suffix) => {
                let t = match suffix {
                    Some(s) => Ty::Int(
                        IntTy::from_name(s)
                            .ok_or_else(|| err(span, "unsupported integer suffix"))?,
                    ),
                    None => {
                        let t = self.fresh_int();
                        if let Some(x) = expected {
                            let _ = self.try_unify(&t, x);
                        }
                        t
                    }
                };
                self.lits.push((e.id, *v, span));
                Ok(t)
            }
            ExprKind::Bool(_) => Ok(Ty::Bool),
            ExprKind::Char(_) => Ok(Ty::Char),
            ExprKind::Byte(_) => Ok(Ty::Int(IntTy::U8)),
            ExprKind::Str(_) => Ok(Ty::str_ref()),
            ExprKind::Path(p) => self.check_path(e, p, expected),
            ExprKind::Call(callee, args) => self.check_call(e, callee, args, expected),
            ExprKind::MethodCall(recv, seg, args) => self.check_method(e, recv, seg, args),
            ExprKind::Field(base, name) => {
                let bt = self.check_expr(base, None)?;
                let mut t = self.resolve(&bt);
                let mut adjs = Vec::new();
                loop {
                    match &t {
                        Ty::Ref(inner, _) => {
                            adjs.push(Adj::Deref);
                            t = self.resolve(inner);
                        }
                        Ty::Adt(b, args) if *b == self.prog.box_id => {
                            adjs.push(Adj::DerefBox);
                            t = self.resolve(&args[0]);
                        }
                        _ => break,
                    }
                }
                let (idx, ft) = match &t {
                    Ty::Tuple(v) => {
                        let i: usize = name.parse().map_err(|_| err(span, "no such field"))?;
                        (
                            i,
                            v.get(i)
                                .cloned()
                                .ok_or_else(|| err(span, "tuple index out of range"))?,
                        )
                    }
                    Ty::Adt(a, args) if !self.prog.adts[*a as usize].is_enum() => {
                        let fields = self.prog.struct_fields(*a);
                        let i = fields.iter().position(|(n, _)| n == name).ok_or_else(|| {
                            err(
                                span,
                                &format!("no field `{name}` on `{}`", self.prog.ty_name(&t)),
                            )
                        })?;
                        (i, self.prog.struct_field_tys(*a, args)[i].clone())
                    }
                    Ty::Var(_) => {
                        return Err(err(span, "type annotations needed before field access"))
                    }
                    _ => {
                        return Err(err(
                            span,
                            &format!("no field `{name}` on `{}`", self.prog.ty_name(&t)),
                        ))
                    }
                };
                self.info.field.insert(e.id, (adjs, idx as u32));
                Ok(ft)
            }
            ExprKind::Index(base, idx) => {
                let bt = self.check_expr(base, None)?;
                let mut t = self.resolve(&bt);
                let mut adjs = Vec::new();
                loop {
                    match &t {
                        Ty::Ref(inner, _) => {
                            adjs.push(Adj::Deref);
                            t = self.resolve(inner);
                        }
                        Ty::Adt(b, args) if *b == self.prog.box_id => {
                            adjs.push(Adj::DerefBox);
                            t = self.resolve(&args[0]);
                        }
                        _ => break,
                    }
                }
                self.info.index.insert(e.id, adjs);
                let is_range = matches!(idx.kind, ExprKind::Range(..));
                if is_range {
                    if let ExprKind::Range(lo, hi, _) = &idx.kind {
                        for x in [lo, hi].into_iter().flatten() {
                            self.check_coerce(x, &Ty::usize())?;
                        }
                    }
                    self.record(idx, Ty::Unit);
                } else {
                    self.check_coerce(idx, &Ty::usize())?;
                }
                let elem = match &t {
                    Ty::Array(el, _) | Ty::Slice(el) => (**el).clone(),
                    Ty::Adt(v, args) if *v == self.prog.vec_id => args[0].clone(),
                    Ty::Str | Ty::Adt(..)
                        if is_range
                            && (t == Ty::Str
                                || matches!(t, Ty::Adt(s, _) if s == self.prog.string_id)) =>
                    {
                        return Ok(Ty::Str)
                    }
                    _ => {
                        return Err(err(
                            span,
                            &format!("cannot index `{}`", self.prog.ty_name(&t)),
                        ))
                    }
                };
                Ok(if is_range {
                    Ty::Slice(Box::new(elem))
                } else {
                    elem
                })
            }
            ExprKind::Unary(op, x) => {
                let t = self.check_expr(x, expected)?;
                let r = self.resolve(&t);
                match (op, &r) {
                    (UnOp::Not, Ty::Bool) | (UnOp::Not, Ty::Int(_)) | (UnOp::Neg, Ty::Int(_)) => {
                        Ok(r)
                    }
                    (_, Ty::Var(_)) => Ok(t),
                    _ => Err(err(span, "invalid operand for unary operator")),
                }
            }
            ExprKind::Ref(m, x) => {
                let inner_expect = match expected.map(|t| self.resolve(t)) {
                    Some(Ty::Ref(i, _)) => Some(*i),
                    _ => None,
                };
                let t = self.check_expr(x, inner_expect.as_ref())?;
                Ok(Ty::Ref(Box::new(t), *m))
            }
            ExprKind::Deref(x) => {
                let t = self.check_expr(x, None)?;
                match self.resolve(&t) {
                    Ty::Ref(i, _) | Ty::Ptr(i, _) => Ok(*i),
                    Ty::Adt(b, args) if b == self.prog.box_id => Ok(args[0].clone()),
                    other => Err(err(
                        span,
                        &format!("cannot dereference `{}`", self.prog.ty_name(&other)),
                    )),
                }
            }
            ExprKind::Binary(op, a, b) => self.check_binary(e, *op, a, b),
            ExprKind::Assign(lhs, rhs) => {
                let lt = self.check_expr(lhs, None)?;
                self.check_coerce(rhs, &lt)?;
                Ok(Ty::Unit)
            }
            ExprKind::AssignOp(op, lhs, rhs) => {
                let lt = self.check_expr(lhs, None)?;
                if matches!(op, BinOp::Shl | BinOp::Shr) {
                    let rt = self.check_expr(rhs, None)?;
                    let _ = rt;
                } else if self.is_stringy(&lt) && *op == BinOp::Add {
                    return Err(err(span, "use push_str instead of `+=` on strings"));
                } else {
                    self.check_coerce(rhs, &lt)?;
                }
                Ok(Ty::Unit)
            }
            ExprKind::Cast(x, te) => {
                let target = self.lower(te)?;
                let hint = if matches!(target, Ty::Int(_)) && matches!(x.kind, ExprKind::Int(..)) {
                    Some(target.clone())
                } else {
                    None
                };
                let t = self.check_expr(x, hint.as_ref())?;
                let s = self.resolve(&t);
                let fieldless_enum = matches!(&s, Ty::Adt(a, _) if self.prog.adts[*a as usize].is_enum()
                    && self.prog.adts[*a as usize].variants().iter().all(|v| matches!(v.fields, Fields::Unit)));
                let ok = (fieldless_enum && matches!(target, Ty::Int(_)))
                    || matches!(
                        (&s, &target),
                        (Ty::Int(_) | Ty::Var(_), Ty::Int(_))
                            | (Ty::Bool | Ty::Char, Ty::Int(_))
                            | (Ty::Int(IntTy::U8), Ty::Char)
                            | (Ty::Ptr(..) | Ty::Ref(..), Ty::Ptr(..))
                            | (Ty::Ptr(..), Ty::Int(_))
                            | (Ty::Int(_) | Ty::Var(_), Ty::Ptr(..))
                    );
                if !ok {
                    return Err(err(
                        span,
                        &format!(
                            "unsupported cast from `{}` to `{}`",
                            self.prog.ty_name(&s),
                            self.prog.ty_name(&target)
                        ),
                    ));
                }
                if let Ty::Var(_) = s {
                    // an unconstrained integer literal being cast
                    let d = if matches!(target, Ty::Ptr(..)) {
                        Ty::usize()
                    } else {
                        Ty::Int(IntTy::I32)
                    };
                    self.unify(&t, &d);
                }
                Ok(target)
            }
            ExprKind::If(c, then, els) => {
                self.check_coerce(c, &Ty::Bool)?;
                self.check_branches(then, els.as_deref(), expected)
            }
            ExprKind::IfLet(pat, scrut, then, els) => {
                let st = self.check_expr(scrut, None)?;
                self.push_scope();
                self.check_pat(pat, &st, false, false)?;
                let r = self.check_branches(then, els.as_deref(), expected);
                self.pop_scope();
                r
            }
            ExprKind::While(label, c, body) => {
                self.check_coerce(c, &Ty::Bool)?;
                self.loops.push((label.clone(), None));
                self.check_block(body, Some(&Ty::Unit))?;
                self.loops.pop();
                Ok(Ty::Unit)
            }
            ExprKind::WhileLet(label, pat, scrut, body) => {
                let st = self.check_expr(scrut, None)?;
                self.push_scope();
                self.check_pat(pat, &st, false, false)?;
                self.loops.push((label.clone(), None));
                self.check_block(body, Some(&Ty::Unit))?;
                self.loops.pop();
                self.pop_scope();
                Ok(Ty::Unit)
            }
            ExprKind::Loop(label, body) => {
                let bt = self.fresh();
                self.loops.push((label.clone(), Some(bt.clone())));
                self.check_block(body, Some(&Ty::Unit))?;
                self.loops.pop();
                // A loop without `break` never finishes.
                if self.shallow(&bt) == bt && matches!(bt, Ty::Var(_)) {
                    let has_break = contains_break(body);
                    if !has_break {
                        return Ok(Ty::Never);
                    }
                    self.unify(&bt, &Ty::Unit);
                }
                Ok(bt)
            }
            ExprKind::For(label, pat, it, body) => {
                let ExprKind::Range(lo, hi, _) = &it.kind else {
                    return Err(err(
                        it.span,
                        "`for` loops only support ranges (`a..b`, `a..=b`)",
                    ));
                };
                let (Some(lo), Some(hi)) = (lo, hi) else {
                    return Err(err(it.span, "`for` needs a bounded range"));
                };
                let t = self.check_expr(lo, None)?;
                self.check_coerce(hi, &t)?;
                self.record(it, Ty::Unit);
                self.push_scope();
                self.check_pat(pat, &t, false, true)?;
                self.loops.push((label.clone(), None));
                self.check_block(body, Some(&Ty::Unit))?;
                self.loops.pop();
                self.pop_scope();
                Ok(Ty::Unit)
            }
            ExprKind::Match(scrut, arms) => {
                let st = self.check_expr(scrut, None)?;
                let rt = match expected {
                    Some(t) => t.clone(),
                    None => self.fresh(),
                };
                let mut any = false;
                let mut all_never = true;
                for arm in arms {
                    self.push_scope();
                    self.check_pat(&arm.pat, &st, false, false)?;
                    if let Some(g) = &arm.guard {
                        self.check_coerce(g, &Ty::Bool)?;
                    }
                    let at = self.check_expr(&arm.body, Some(&rt))?;
                    if !matches!(self.shallow(&at), Ty::Never) {
                        all_never = false;
                        self.coerce(&arm.body, &at, &rt)?;
                    }
                    any = true;
                    self.pop_scope();
                }
                if !any || all_never {
                    return Ok(Ty::Never);
                }
                Ok(rt)
            }
            ExprKind::Block(b) => self.check_block(b, expected),
            ExprKind::Return(v) => {
                let ret = self.info.ret.clone();
                match v {
                    Some(x) => {
                        self.check_coerce(x, &ret)?;
                    }
                    None => self.expect_ty(span, &Ty::Unit, &ret)?,
                }
                Ok(Ty::Never)
            }
            ExprKind::Break(label, v) => {
                let target = self.find_loop(label.as_deref(), span)?;
                let lt = self.loops[target].1.clone();
                match (v, lt) {
                    (Some(x), Some(t)) => {
                        self.check_coerce(x, &t)?;
                    }
                    (None, Some(t)) => {
                        let _ = self.unify(&t, &Ty::Unit);
                    }
                    (Some(_), None) => {
                        return Err(err(span, "`break` with a value only works in `loop`"))
                    }
                    (None, None) => {}
                }
                Ok(Ty::Never)
            }
            ExprKind::Continue(label) => {
                self.find_loop(label.as_deref(), span)?;
                Ok(Ty::Never)
            }
            ExprKind::Struct(path, fields, base) => {
                self.check_struct_lit(e, path, fields, base.as_deref(), expected)
            }
            ExprKind::Tuple(v) => {
                if v.is_empty() {
                    return Ok(Ty::Unit);
                }
                let exp: Vec<Option<Ty>> = match expected.map(|t| self.resolve(t)) {
                    Some(Ty::Tuple(ts)) if ts.len() == v.len() => {
                        ts.into_iter().map(Some).collect()
                    }
                    _ => vec![None; v.len()],
                };
                let mut tys = Vec::new();
                for (x, et) in v.iter().zip(exp.iter()) {
                    tys.push(match et {
                        Some(t) => self.check_coerce(x, t)?,
                        None => self.check_expr(x, None)?,
                    });
                }
                Ok(Ty::Tuple(tys))
            }
            ExprKind::Array(v) => {
                let el = match expected.map(|t| self.resolve(t)) {
                    Some(Ty::Array(t, _)) => *t,
                    _ => self.fresh(),
                };
                for x in v {
                    self.check_coerce(x, &el)?;
                }
                Ok(Ty::Array(Box::new(el), v.len() as u32))
            }
            ExprKind::ArrayRepeat(x, n) => {
                let el = match expected.map(|t| self.resolve(t)) {
                    Some(Ty::Array(t, _)) => *t,
                    _ => self.fresh(),
                };
                self.check_coerce(x, &el)?;
                let n = self.prog.const_usize(self.module, n)?;
                Ok(Ty::Array(Box::new(el), n))
            }
            ExprKind::Range(..) => Err(err(
                span,
                "ranges are only supported in `for` loops and slicing",
            )),
            ExprKind::Try(x) => {
                let t = self.check_expr(x, None)?;
                let ret = self.resolve(&self.info.ret);
                match (self.resolve(&t), ret) {
                    (Ty::Adt(o, args), Ty::Adt(r, _))
                        if o == self.prog.option_id && r == self.prog.option_id =>
                    {
                        Ok(args[0].clone())
                    }
                    (Ty::Adt(o, args), Ty::Adt(r, rargs))
                        if o == self.prog.result_id && r == self.prog.result_id =>
                    {
                        self.expect_ty(span, &args[1], &rargs[1])?;
                        Ok(args[0].clone())
                    }
                    _ => Err(err(
                        span,
                        "`?` needs an Option or Result in a function returning the same kind",
                    )),
                }
            }
            ExprKind::Macro(name, args) => {
                let new = self.expand_macro(name, args, span)?;
                self.check_expanded(e, new, expected)
            }
        }
    }

    fn find_loop(&self, label: Option<&str>, span: Span) -> Result<usize> {
        if self.loops.is_empty() {
            return Err(err(span, "`break`/`continue` outside of a loop"));
        }
        match label {
            None => Ok(self.loops.len() - 1),
            Some(l) => self
                .loops
                .iter()
                .rposition(|(n, _)| n.as_deref() == Some(l))
                .ok_or_else(|| err(span, &format!("unknown label `'{l}`"))),
        }
    }

    fn check_branches(
        &mut self,
        then: &Block,
        els: Option<&Expr>,
        expected: Option<&Ty>,
    ) -> Result<Ty> {
        match els {
            None => {
                self.check_block(then, Some(&Ty::Unit))?;
                Ok(Ty::Unit)
            }
            Some(x) => {
                let t1 = self.check_block(then, expected)?;
                let t2 = self.check_expr(x, Some(&t1))?;
                match (self.shallow(&t1), self.shallow(&t2)) {
                    (Ty::Never, _) => Ok(t2),
                    (_, Ty::Never) => Ok(t1),
                    _ => {
                        if let Some(tail) = &then.tail {
                            if let Some(ex) = expected {
                                self.coerce(tail, &t1, ex)?;
                                self.coerce(x, &t2, ex)?;
                                return Ok(ex.clone());
                            }
                        }
                        self.expect_ty(x.span, &t2, &t1)?;
                        Ok(t1)
                    }
                }
            }
        }
    }

    fn check_binary(&mut self, e: &Expr, op: BinOp, a: &Expr, b: &Expr) -> Result<Ty> {
        let span = e.span;
        match op {
            BinOp::And | BinOp::Or => {
                self.check_coerce(a, &Ty::Bool)?;
                self.check_coerce(b, &Ty::Bool)?;
                Ok(Ty::Bool)
            }
            BinOp::Shl | BinOp::Shr => {
                let t = self.check_expr(a, None)?;
                let rt = self.check_expr(b, None)?;
                if !matches!(self.resolve(&rt), Ty::Int(_) | Ty::Var(_)) {
                    return Err(err(span, "shift amount must be an integer"));
                }
                Ok(t)
            }
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let ta = self.check_expr(a, None)?;
                if self.is_stringy(&ta) && matches!(op, BinOp::Eq | BinOp::Ne) {
                    let tb = self.check_expr(b, None)?;
                    if !self.is_stringy(&tb) {
                        return Err(err(span, "cannot compare a string with a non-string"));
                    }
                    // __str_eq(a.as_str(), b.as_str())
                    let ma = self.mk_method(a.clone(), "as_str", vec![]);
                    let mb = self.mk_method(b.clone(), "as_str", vec![]);
                    let call = self.mk_call("__str_eq", vec![ma, mb], span);
                    let new = if op == BinOp::Ne {
                        self.mk(span, ExprKind::Unary(UnOp::Not, Box::new(call)))
                    } else {
                        call
                    };
                    return self.check_expanded(e, new, None);
                }
                let tb = self.check_expr(b, Some(&ta))?;
                // Compare through references to scalars.
                let (ra, rb) = (self.strip_refs(&ta), self.strip_refs(&tb));
                self.expect_ty(span, &rb, &ra)?;
                let r = self.resolve(&ra);
                if !matches!(
                    r,
                    Ty::Int(_) | Ty::Bool | Ty::Char | Ty::Var(_) | Ty::Ptr(..) | Ty::Unit
                ) {
                    return Err(err(
                        span,
                        &format!(
                            "comparison of `{}` values is not supported",
                            self.prog.ty_name(&r)
                        ),
                    ));
                }
                Ok(Ty::Bool)
            }
            _ => {
                let ta = self.check_expr(a, None)?;
                let tb = self.check_expr(b, Some(&ta))?;
                let (ra, rb) = (self.strip_refs(&ta), self.strip_refs(&tb));
                self.expect_ty(span, &rb, &ra)?;
                match self.resolve(&ra) {
                    Ty::Int(_) | Ty::Var(_) => Ok(ra),
                    Ty::Bool if matches!(op, BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor) => {
                        Ok(Ty::Bool)
                    }
                    t => Err(err(
                        span,
                        &format!("arithmetic on `{}` is not supported", self.prog.ty_name(&t)),
                    )),
                }
            }
        }
    }

    fn strip_refs(&self, t: &Ty) -> Ty {
        match self.resolve(t) {
            Ty::Ref(i, _) => self.strip_refs(&i),
            other => other,
        }
    }

    fn check_path(&mut self, e: &Expr, p: &Path, expected: Option<&Ty>) -> Result<Ty> {
        let span = e.span;
        if p.is_single() {
            if let Some(l) = self.find_local(&p.segs[0].name) {
                self.info.path.insert(e.id, PathRes::Local(l));
                return Ok(self.info.locals[l as usize].ty.clone());
            }
        }
        match self.prog.resolve_path(self.module, p)? {
            Resolved::Def(Def::Const(c)) => {
                let ci = &self.prog.consts[c as usize];
                let saved = self.module;
                self.module = ci.module;
                let t = self.lower(&ci.ty);
                self.module = saved;
                self.info.path.insert(e.id, PathRes::Const(c));
                t
            }
            Resolved::Def(Def::Static(s)) => {
                let si = &self.prog.statics[s as usize];
                let saved = self.module;
                self.module = si.module;
                let t = self.lower(&si.ty);
                self.module = saved;
                self.info.path.insert(e.id, PathRes::Static(s));
                t
            }
            Resolved::Def(Def::Variant(a, v)) => {
                let adt = &self.prog.adts[a as usize];
                if !matches!(adt.variants()[v as usize].fields, Fields::Unit) {
                    return Err(err(span, "tuple variants must be called with arguments"));
                }
                let args = self.adt_args(a, p, expected);
                let t = Ty::Adt(a, args);
                self.info
                    .path
                    .insert(e.id, PathRes::Unit(t.clone(), Some(v)));
                Ok(t)
            }
            Resolved::Def(Def::Adt(a)) => {
                let adt = &self.prog.adts[a as usize];
                if !matches!(adt.kind, AdtKind::Struct(Fields::Unit)) {
                    return Err(err(span, &format!("`{}` is not a value", adt.name)));
                }
                let args = self.adt_args(a, p, expected);
                let t = Ty::Adt(a, args);
                self.info.path.insert(e.id, PathRes::Unit(t.clone(), None));
                Ok(t)
            }
            Resolved::Assoc(te, name) => {
                let ty = self.lower_infer(&te, true)?;
                if let Ty::Int(i) = ty {
                    let (min, max) = i.min_max();
                    let v = match name.as_str() {
                        "MAX" => max,
                        "MIN" => min,
                        _ => return Err(err(span, &format!("unknown associated item `{name}`"))),
                    };
                    self.info.path.insert(e.id, PathRes::Value(v));
                    return Ok(ty);
                }
                Err(err(span, &format!("`{name}` must be called")))
            }
            Resolved::Def(Def::Fn(_)) => Err(err(
                span,
                "function values are not supported (call the function)",
            )),
            _ => Err(err(span, &format!("`{}` is not a value", p.last()))),
        }
    }

    /// Generic arguments for an ADT named by a path: explicit, from the
    /// expected type, or fresh.
    fn adt_args(&mut self, a: AdtId, p: &Path, expected: Option<&Ty>) -> Vec<Ty> {
        let n = self.prog.adts[a as usize].generics.len();
        for s in p.segs.iter().rev() {
            if s.generics.len() == n && n > 0 {
                if let Ok(v) = s
                    .generics
                    .iter()
                    .map(|t| self.lower_infer(t, true))
                    .collect::<Result<Vec<_>>>()
                {
                    return v;
                }
            }
        }
        if let Some(Ty::Adt(b, args)) = expected.map(|t| self.resolve(t)) {
            if b == a {
                return args;
            }
        }
        (0..n).map(|_| self.fresh()).collect()
    }

    fn check_args(&mut self, args: &[Expr], params: &[Ty], span: Span) -> Result<()> {
        if args.len() != params.len() {
            return Err(err(
                span,
                &format!(
                    "expected {} argument(s), found {}",
                    params.len(),
                    args.len()
                ),
            ));
        }
        for (a, p) in args.iter().zip(params) {
            self.check_coerce(a, p)?;
        }
        Ok(())
    }

    fn check_call(
        &mut self,
        e: &Expr,
        callee: &Expr,
        args: &[Expr],
        expected: Option<&Ty>,
    ) -> Result<Ty> {
        let span = e.span;
        let ExprKind::Path(p) = &callee.kind else {
            return Err(err(span, "only named functions can be called"));
        };
        let last = p.last().to_string();
        if last.starts_with("__") && p.segs.len() == 1 && self.std_fn(&last).is_none() {
            return self.check_intrinsic(e, &last, &p.segs[0].generics, args);
        }
        if p.is_single() && self.find_local(&last).is_some() {
            return Err(err(
                span,
                "calling local variables (closures, fn pointers) is not supported",
            ));
        }
        match self.prog.resolve_path(self.module, p)? {
            Resolved::Def(Def::Fn(fid)) => {
                let (inst, params, ret) =
                    self.instantiate(fid, None, &p.segs.last().unwrap().generics)?;
                if let Some(x) = expected {
                    let _ = self.try_unify(&ret, x);
                }
                self.check_args(args, &params, span)?;
                self.info.call.insert(e.id, Callee::Fn(inst));
                Ok(ret)
            }
            Resolved::Def(Def::Variant(a, v)) => {
                let targs = self.adt_args(a, p, expected);
                let t = Ty::Adt(a, targs.clone());
                if let Some(x) = expected {
                    let _ = self.try_unify(&t, x);
                }
                let ftys = self.prog.variant_field_tys(a, v, &targs);
                self.check_args(args, &ftys, span)?;
                self.info
                    .call
                    .insert(e.id, Callee::Ctor(t.clone(), Some(v)));
                Ok(t)
            }
            Resolved::Def(Def::Adt(a)) => {
                let targs = self.adt_args(a, p, expected);
                let t = Ty::Adt(a, targs.clone());
                if let Some(x) = expected {
                    let _ = self.try_unify(&t, x);
                }
                let ftys = self.prog.struct_field_tys(a, &targs);
                self.check_args(args, &ftys, span)?;
                self.info.call.insert(e.id, Callee::Ctor(t.clone(), None));
                Ok(t)
            }
            Resolved::Assoc(te, name) => {
                let ty = self.lower_infer(&te, true)?;
                let (fid, ia) = self.lookup_assoc(&ty, &name).ok_or_else(|| {
                    err(
                        span,
                        &format!(
                            "no function `{name}` for `{}`",
                            self.prog.ty_name(&self.resolve(&ty))
                        ),
                    )
                })?;
                let (inst, params, ret) =
                    self.instantiate(fid, Some(ia), &p.segs.last().unwrap().generics)?;
                if let Some(x) = expected {
                    let _ = self.try_unify(&ret, x);
                }
                self.check_args(args, &params, span)?;
                self.info.call.insert(e.id, Callee::Fn(inst));
                Ok(ret)
            }
            _ => Err(err(span, &format!("`{last}` is not a function"))),
        }
    }

    fn check_method(&mut self, e: &Expr, recv: &Expr, seg: &PathSeg, args: &[Expr]) -> Result<Ty> {
        let span = e.span;
        let rt = self.check_expr(recv, None)?;
        let r = self.resolve(&rt);
        if matches!(r, Ty::Var(_))
            && !self.int_vars[if let Ty::Var(v) = r { v as usize } else { 0 }]
        {
            return Err(err(span, "type annotations needed before this method call"));
        }
        // Unconstrained integer literal receivers default to i32.
        if let Ty::Var(v) = r {
            if self.int_vars[v as usize] {
                self.unify(&rt, &Ty::Int(IntTy::I32));
            }
        }
        let r = self.resolve(&rt);
        // Arrays use slice methods.
        let (fid, ia, mut adjs) = match self.lookup_method(&r, &seg.name) {
            Some(x) => x,
            None => {
                return Err(err(
                    span,
                    &format!("no method `{}` for `{}`", seg.name, self.prog.ty_name(&r)),
                ))
            }
        };
        let (inst, params, ret) = self.instantiate(fid, Some(ia), &seg.generics)?;
        let kind = self.prog.fns[fid as usize].def.self_kind.unwrap();
        let autoref = match kind {
            SelfKind::Value => AutoRef::None,
            _ => AutoRef::Ref,
        };
        // A method taking `&self` called on a reference: use it directly.
        if autoref == AutoRef::Ref && matches!(adjs.last(), Some(Adj::Deref)) && !adjs.is_empty() {
            // keep: deref to the place, then take its address
        }
        if autoref == AutoRef::None && adjs.is_empty() {
            // by-value self on the value itself
        }
        let _ = &mut adjs;
        self.check_args(args, &params[1..], span)?;
        self.info.method.insert(e.id, (inst, adjs, autoref));
        Ok(ret)
    }

    fn check_intrinsic(
        &mut self,
        e: &Expr,
        name: &str,
        generics: &[TypeExpr],
        args: &[Expr],
    ) -> Result<Ty> {
        let span = e.span;
        let g: Vec<Ty> = generics
            .iter()
            .map(|t| self.lower(t))
            .collect::<Result<_>>()?;
        let u = Ty::usize();
        let (params, ret): (Vec<Ty>, Ty) = match name {
            "__syscall" => (vec![u.clone(); 4], Ty::Int(IntTy::Isize)),
            "__size_of" | "__align_of" => (vec![], u.clone()),
            "__memcpy" => (
                vec![
                    Ty::Ptr(Box::new(Ty::Int(IntTy::U8)), true),
                    Ty::Ptr(Box::new(Ty::Int(IntTy::U8)), false),
                    u.clone(),
                ],
                Ty::Unit,
            ),
            "__str_from_raw" => (
                vec![Ty::Ptr(Box::new(Ty::Int(IntTy::U8)), false), u.clone()],
                Ty::str_ref(),
            ),
            "__str_ptr" => (
                vec![Ty::str_ref()],
                Ty::Ptr(Box::new(Ty::Int(IntTy::U8)), false),
            ),
            "__str_len" => (vec![Ty::str_ref()], u.clone()),
            "__slice_from_raw" | "__slice_from_raw_mut" => {
                let t = g
                    .first()
                    .cloned()
                    .ok_or_else(|| err(span, "missing type argument"))?;
                let m = name.ends_with("mut");
                (
                    vec![Ty::Ptr(Box::new(t.clone()), m), u.clone()],
                    Ty::Ref(Box::new(Ty::Slice(Box::new(t))), m),
                )
            }
            "__slice_ptr" => {
                let t = g
                    .first()
                    .cloned()
                    .ok_or_else(|| err(span, "missing type argument"))?;
                (
                    vec![Ty::Ref(Box::new(Ty::Slice(Box::new(t.clone()))), false)],
                    Ty::Ptr(Box::new(t), false),
                )
            }
            "__slice_len" => {
                let t = g
                    .first()
                    .cloned()
                    .ok_or_else(|| err(span, "missing type argument"))?;
                (
                    vec![Ty::Ref(Box::new(Ty::Slice(Box::new(t))), false)],
                    u.clone(),
                )
            }
            "__abort" => (vec![Ty::Int(IntTy::I32)], Ty::Never),
            _ => return Err(err(span, &format!("unknown function `{name}`"))),
        };
        self.check_args(args, &params, span)?;
        self.info
            .call
            .insert(e.id, Callee::Intrinsic(name.to_string(), g));
        Ok(ret)
    }

    fn check_struct_lit(
        &mut self,
        e: &Expr,
        path: &Path,
        fields: &[(String, Expr)],
        base: Option<&Expr>,
        expected: Option<&Ty>,
    ) -> Result<Ty> {
        let span = e.span;
        let (a, variant) = if path.is_single() && path.segs[0].name == "Self" {
            match self.env.get("Self") {
                Some(Ty::Adt(a, _)) => (*a, None),
                _ => return Err(err(span, "`Self` is not a struct here")),
            }
        } else {
            match self.prog.resolve_path(self.module, path)? {
                Resolved::Def(Def::Adt(a)) => (a, None),
                Resolved::Def(Def::Variant(a, v)) => (a, Some(v)),
                _ => return Err(err(span, "expected a struct")),
            }
        };
        let targs = if path.is_single() && path.segs[0].name == "Self" {
            match self.env.get("Self") {
                Some(Ty::Adt(_, args)) => args.clone(),
                _ => Vec::new(),
            }
        } else {
            self.adt_args(a, path, expected)
        };
        let t = Ty::Adt(a, targs.clone());
        if let Some(x) = expected {
            let _ = self.try_unify(&t, x);
        }
        let (names, tys) = match variant {
            None => (
                self.prog.struct_fields(a),
                self.prog.struct_field_tys(a, &targs),
            ),
            Some(v) => (
                self.prog.variant_fields(a, v),
                self.prog.variant_field_tys(a, v, &targs),
            ),
        };
        for (n, x) in fields {
            let i = names
                .iter()
                .position(|(fname, _)| fname == n)
                .ok_or_else(|| err(x.span, &format!("no field `{n}`")))?;
            self.check_coerce(x, &tys[i])?;
        }
        if let Some(b) = base {
            self.check_coerce(b, &t)?;
        } else if fields.len() != names.len() {
            return Err(err(span, "missing fields in struct literal"));
        }
        self.info
            .call
            .insert(e.id, Callee::Ctor(t.clone(), variant));
        Ok(t)
    }

    // ---- patterns ----

    /// Checks `pat` against `ty`. `by_ref`: default binding mode is by
    /// reference (match ergonomics). `irrefutable`: let/for/param.
    fn check_pat(&mut self, pat: &Pat, ty: &Ty, by_ref: bool, irrefutable: bool) -> Result<()> {
        let span = pat.span;
        self.info.ty.insert(pat.id, ty.clone());
        // Match ergonomics: non-binding patterns see through references.
        let structural = matches!(
            pat.kind,
            PatKind::Tuple(_)
                | PatKind::TupleStruct(..)
                | PatKind::Struct(..)
                | PatKind::Lit(_)
                | PatKind::Range(..)
                | PatKind::Path(_)
        ) || matches!(&pat.kind, PatKind::Bind { name, sub: None, .. } if self.unit_like(name).is_some());
        let mut t = self.resolve(ty);
        let mut by_ref = by_ref;
        if structural {
            let mut n = 0;
            while let Ty::Ref(inner, _) = &t {
                // string literal patterns compare against &str directly
                if matches!(&pat.kind, PatKind::Lit(l) if matches!(l.kind, ExprKind::Str(_)))
                    && **inner == Ty::Str
                {
                    break;
                }
                t = self.resolve(inner);
                n += 1;
                by_ref = true;
            }
            if n > 0 {
                self.info.pat_deref.insert(pat.id, n);
                self.info.ty.insert(pat.id, t.clone());
            }
        }
        match &pat.kind {
            PatKind::Wild | PatKind::Rest => Ok(()),
            PatKind::Bind {
                name,
                mutable: _,
                by_ref: explicit_ref,
                sub,
            } => {
                if sub.is_none() {
                    if let Some(res) = self.unit_like(name) {
                        return self.check_path_pat(pat, &t, res);
                    }
                }
                let bt = if by_ref || *explicit_ref {
                    Ty::Ref(Box::new(ty.clone()), false)
                } else {
                    ty.clone()
                };
                let id = self.add_local(name, bt);
                self.info.pat_bind.insert(pat.id, id);
                if let Some(s) = sub {
                    self.check_pat(s, ty, by_ref, irrefutable)?;
                }
                Ok(())
            }
            PatKind::Lit(l) => {
                if let ExprKind::Str(_) = l.kind {
                    if !self.is_stringy(&t) {
                        return Err(err(span, "string pattern on a non-string"));
                    }
                    let f = self
                        .std_fn("__str_eq")
                        .ok_or_else(|| err(span, "prelude lacks __str_eq"))?;
                    self.info.pat_res.insert(
                        pat.id,
                        PatRes::StrEq(Instance {
                            fn_id: f,
                            args: vec![],
                        }),
                    );
                    self.record(l, Ty::str_ref());
                    return Ok(());
                }
                let lt = self.check_expr(l, Some(&t))?;
                self.expect_ty(span, &lt, &t)
            }
            PatKind::Range(lo, hi) => {
                let a = self.check_expr(lo, Some(&t))?;
                self.expect_ty(span, &a, &t)?;
                let b = self.check_expr(hi, Some(&t))?;
                self.expect_ty(span, &b, &t)
            }
            PatKind::Tuple(ps) if ps.is_empty() => self.expect_ty(span, &Ty::Unit, &t),
            PatKind::Tuple(ps) => {
                let tys = match &t {
                    Ty::Tuple(v) => v.clone(),
                    Ty::Var(_) => {
                        let v: Vec<Ty> = ps.iter().map(|_| self.fresh()).collect();
                        self.unify(&t, &Ty::Tuple(v.clone()));
                        v
                    }
                    _ => return Err(err(span, "expected a tuple")),
                };
                self.check_seq_pats(ps, &tys, by_ref, irrefutable, span)
            }
            PatKind::TupleStruct(p, ps) => {
                let (a, v) = match self.prog.resolve_path(self.module, p)? {
                    Resolved::Def(Def::Variant(a, v)) => (a, Some(v)),
                    Resolved::Def(Def::Adt(a)) => (a, None),
                    _ => return Err(err(span, "expected a tuple struct or variant")),
                };
                let args = self.adt_args(a, p, Some(&t));
                let at = Ty::Adt(a, args.clone());
                self.expect_ty(span, &at, &t)?;
                let tys = match v {
                    Some(v) => self.prog.variant_field_tys(a, v, &args),
                    None => self.prog.struct_field_tys(a, &args),
                };
                self.info.pat_res.insert(
                    pat.id,
                    match v {
                        Some(v) => PatRes::Variant(at, v),
                        None => PatRes::Struct(at),
                    },
                );
                self.check_seq_pats(ps, &tys, by_ref, irrefutable, span)
            }
            PatKind::Struct(p, fps) => {
                let (a, v) = match self.prog.resolve_path(self.module, p)? {
                    Resolved::Def(Def::Variant(a, v)) => (a, Some(v)),
                    Resolved::Def(Def::Adt(a)) => (a, None),
                    _ => return Err(err(span, "expected a struct or variant")),
                };
                let args = self.adt_args(a, p, Some(&t));
                let at = Ty::Adt(a, args.clone());
                self.expect_ty(span, &at, &t)?;
                let (names, tys) = match v {
                    Some(v) => (
                        self.prog.variant_fields(a, v),
                        self.prog.variant_field_tys(a, v, &args),
                    ),
                    None => (
                        self.prog.struct_fields(a),
                        self.prog.struct_field_tys(a, &args),
                    ),
                };
                self.info.pat_res.insert(
                    pat.id,
                    match v {
                        Some(v) => PatRes::Variant(at, v),
                        None => PatRes::Struct(at),
                    },
                );
                for (n, fp) in fps {
                    let i = names
                        .iter()
                        .position(|(x, _)| x == n)
                        .ok_or_else(|| err(fp.span, &format!("no field `{n}`")))?;
                    self.check_pat(fp, &tys[i], by_ref, irrefutable)?;
                }
                Ok(())
            }
            PatKind::Path(p) => {
                let res = match self.prog.resolve_path(self.module, p)? {
                    Resolved::Def(d) => d,
                    _ => return Err(err(span, "unsupported pattern")),
                };
                self.check_path_pat(pat, &t, res)
            }
            PatKind::Or(alts) => {
                // All alternatives bind the same names to the same locals.
                let before = self.scopes.last().unwrap().len();
                self.check_pat(&alts[0], ty, by_ref, irrefutable)?;
                let bound: Vec<(String, u32)> = self.scopes.last().unwrap()[before..].to_vec();
                for alt in &alts[1..] {
                    let mark = self.scopes.last().unwrap().len();
                    self.check_pat(alt, ty, by_ref, irrefutable)?;
                    let new: Vec<(String, u32)> =
                        self.scopes.last_mut().unwrap().drain(mark..).collect();
                    for (n, id) in new {
                        let target = bound
                            .iter()
                            .find(|(b, _)| *b == n)
                            .ok_or_else(|| err(span, "or-patterns must bind the same names"))?
                            .1;
                        // Remap pattern bindings of this alternative.
                        for l in self.info.pat_bind.values_mut() {
                            if *l == id {
                                *l = target;
                            }
                        }
                    }
                }
                Ok(())
            }
            PatKind::Ref(inner) => match &t {
                Ty::Ref(i, _) => {
                    let i = (**i).clone();
                    self.check_pat(inner, &i, false, irrefutable)
                }
                _ => Err(err(span, "expected a reference")),
            },
        }
    }

    fn check_seq_pats(
        &mut self,
        ps: &[Pat],
        tys: &[Ty],
        by_ref: bool,
        irrefutable: bool,
        span: Span,
    ) -> Result<()> {
        let rest = ps.iter().position(|p| matches!(p.kind, PatKind::Rest));
        match rest {
            None => {
                if ps.len() != tys.len() {
                    return Err(err(span, "wrong number of fields in pattern"));
                }
                for (p, t) in ps.iter().zip(tys) {
                    self.check_pat(p, t, by_ref, irrefutable)?;
                }
            }
            Some(r) => {
                let after = ps.len() - r - 1;
                for (p, t) in ps[..r].iter().zip(tys) {
                    self.check_pat(p, t, by_ref, irrefutable)?;
                }
                for (p, t) in ps[r + 1..].iter().zip(&tys[tys.len() - after..]) {
                    self.check_pat(p, t, by_ref, irrefutable)?;
                }
            }
        }
        Ok(())
    }

    /// A single identifier that names a unit variant, unit struct or const.
    fn unit_like(&self, name: &str) -> Option<Def> {
        if self.find_local(name).is_some() && !name.chars().next().is_some_and(|c| c.is_uppercase())
        {
            return None;
        }
        let p = path1(name, Span::default());
        match self.prog.resolve_path(self.module, &p) {
            Ok(Resolved::Def(d @ Def::Variant(a, v))) => matches!(
                self.prog.adts[a as usize].variants()[v as usize].fields,
                Fields::Unit
            )
            .then_some(d),
            Ok(Resolved::Def(d @ Def::Const(_))) => Some(d),
            Ok(Resolved::Def(d @ Def::Adt(a))) => matches!(
                self.prog.adts[a as usize].kind,
                AdtKind::Struct(Fields::Unit)
            )
            .then_some(d),
            _ => None,
        }
    }

    fn check_path_pat(&mut self, pat: &Pat, t: &Ty, d: Def) -> Result<()> {
        let span = pat.span;
        match d {
            Def::Variant(a, v) => {
                let args = match self.resolve(t) {
                    Ty::Adt(b, args) if b == a => args,
                    _ => (0..self.prog.adts[a as usize].generics.len())
                        .map(|_| self.fresh())
                        .collect(),
                };
                let at = Ty::Adt(a, args);
                self.expect_ty(span, &at, t)?;
                self.info.pat_res.insert(pat.id, PatRes::Variant(at, v));
                Ok(())
            }
            Def::Const(c) => {
                let ci = &self.prog.consts[c as usize];
                let saved = self.module;
                self.module = ci.module;
                let ct = self.lower(&ci.ty);
                self.module = saved;
                self.expect_ty(span, &ct?, t)?;
                self.info.pat_res.insert(pat.id, PatRes::Const(c));
                Ok(())
            }
            Def::Adt(a) => {
                let at = Ty::Adt(a, Vec::new());
                self.expect_ty(span, &at, t)?;
                self.info.pat_res.insert(pat.id, PatRes::Struct(at));
                Ok(())
            }
            _ => Err(err(span, "unsupported pattern")),
        }
    }

    // ---- macro expansion ----

    fn mk(&mut self, span: Span, kind: ExprKind) -> Expr {
        Expr {
            id: self.id(),
            span,
            kind,
        }
    }

    fn mk_path(&mut self, name: &str, span: Span) -> Expr {
        let p = path1(name, span);
        self.mk(span, ExprKind::Path(p))
    }

    fn mk_call(&mut self, name: &str, args: Vec<Expr>, span: Span) -> Expr {
        let f = self.mk_path(name, span);
        self.mk(span, ExprKind::Call(Box::new(f), args))
    }

    fn mk_method(&mut self, recv: Expr, name: &str, args: Vec<Expr>) -> Expr {
        let span = recv.span;
        self.mk(
            span,
            ExprKind::MethodCall(
                Box::new(recv),
                PathSeg {
                    name: name.to_string(),
                    generics: Vec::new(),
                },
                args,
            ),
        )
    }

    fn mk_str(&mut self, s: &str, span: Span) -> Expr {
        self.mk(span, ExprKind::Str(s.to_string()))
    }

    fn mk_pat_bind(&mut self, name: &str, mutable: bool, span: Span) -> Pat {
        Pat {
            id: self.id(),
            span,
            kind: PatKind::Bind {
                name: name.to_string(),
                mutable,
                by_ref: false,
                sub: None,
            },
        }
    }

    /// Builds statements that append a formatted string to `var`.
    fn format_into(&mut self, var: &str, args: &[Expr], span: Span) -> Result<Vec<Stmt>> {
        let Some(first) = args.first() else {
            return Ok(Vec::new());
        };
        let ExprKind::Str(fmt) = &first.kind else {
            return Err(err(span, "format string must be a literal"));
        };
        let fmt = fmt.clone();
        let mut out = Vec::new();
        let mut next = 1;
        let mut lit = String::new();
        let b: Vec<char> = fmt.chars().collect();
        let mut i = 0;
        while i < b.len() {
            let c = b[i];
            if c == '{' && b.get(i + 1) == Some(&'{') {
                lit.push('{');
                i += 2;
                continue;
            }
            if c == '}' && b.get(i + 1) == Some(&'}') {
                lit.push('}');
                i += 2;
                continue;
            }
            if c == '{' {
                let end = b[i..]
                    .iter()
                    .position(|&x| x == '}')
                    .ok_or_else(|| err(span, "unterminated `{` in format string"))?
                    + i;
                let spec: String = b[i + 1..end].iter().collect();
                let (name, fmt_spec) = match spec.find(':') {
                    Some(k) => (spec[..k].to_string(), spec[k + 1..].to_string()),
                    None => (spec.clone(), String::new()),
                };
                if !lit.is_empty() {
                    let v = self.mk_path(var, span);
                    let s = self.mk_str(&lit, span);
                    out.push(Stmt::Expr(self.mk_method(v, "push_str", vec![s])));
                    lit.clear();
                }
                let arg = if name.is_empty() {
                    let a = args
                        .get(next)
                        .cloned()
                        .ok_or_else(|| err(span, "missing format argument"))?;
                    next += 1;
                    a
                } else if let Ok(n) = name.parse::<usize>() {
                    args.get(n + 1)
                        .cloned()
                        .ok_or_else(|| err(span, "missing format argument"))?
                } else {
                    self.mk_path(&name, span)
                };
                let method = match fmt_spec.as_str() {
                    "" => "__fmt",
                    "?" => "__fmt_debug",
                    _ => {
                        return Err(err(
                            span,
                            &format!("unsupported format spec `{{:{fmt_spec}}}`"),
                        ))
                    }
                };
                let v = self.mk_path(var, span);
                let rv = self.mk(span, ExprKind::Ref(true, Box::new(v)));
                out.push(Stmt::Expr(self.mk_method(arg, method, vec![rv])));
                i = end + 1;
                continue;
            }
            lit.push(c);
            i += 1;
        }
        if !lit.is_empty() {
            let v = self.mk_path(var, span);
            let s = self.mk_str(&lit, span);
            out.push(Stmt::Expr(self.mk_method(v, "push_str", vec![s])));
        }
        Ok(out)
    }

    fn string_new_stmt(&mut self, var: &str, span: Span) -> Stmt {
        let p = Path {
            segs: vec![
                PathSeg {
                    name: "String".to_string(),
                    generics: Vec::new(),
                },
                PathSeg {
                    name: "new".to_string(),
                    generics: Vec::new(),
                },
            ],
            span,
        };
        let f = self.mk(span, ExprKind::Path(p));
        let call = self.mk(span, ExprKind::Call(Box::new(f), Vec::new()));
        let pat = self.mk_pat_bind(var, true, span);
        Stmt::Let(pat, None, Some(call))
    }

    fn block_expr(&mut self, stmts: Vec<Stmt>, tail: Option<Expr>, span: Span) -> Expr {
        self.mk(
            span,
            ExprKind::Block(Block {
                stmts,
                tail: tail.map(Box::new),
                span,
            }),
        )
    }

    /// `{ let mut s = String::new(); <format>; f(s) }`
    fn formatted(
        &mut self,
        args: &[Expr],
        newline: bool,
        span: Span,
        finish: &dyn Fn(&mut Self, Expr) -> Expr,
    ) -> Result<Expr> {
        let var = "__fmt_buf";
        let mut stmts = vec![self.string_new_stmt(var, span)];
        stmts.extend(self.format_into(var, args, span)?);
        if newline {
            let v = self.mk_path(var, span);
            let s = self.mk_str("\n", span);
            stmts.push(Stmt::Expr(self.mk_method(v, "push_str", vec![s])));
        }
        let v = self.mk_path(var, span);
        let tail = finish(self, v);
        Ok(self.block_expr(stmts, Some(tail), span))
    }

    fn expand_macro(&mut self, name: &str, args: &[Expr], span: Span) -> Result<Expr> {
        let write = |fd: i32| {
            move |c: &mut Self, v: Expr| {
                let fd = c.mk(span, ExprKind::Int(fd as u64, Some("i32".to_string())));
                let s = c.mk_method(v, "as_str", vec![]);
                c.mk_call("__write_str", vec![fd, s], span)
            }
        };
        let panic_with = |c: &mut Self, v: Expr| {
            let s = c.mk_method(v, "as_str", vec![]);
            c.mk_call("__panic", vec![s], span)
        };
        match name {
            "println" => self.formatted(args, true, span, &write(1)),
            "print" => self.formatted(args, false, span, &write(1)),
            "eprintln" => self.formatted(args, true, span, &write(2)),
            "eprint" => self.formatted(args, false, span, &write(2)),
            "format" => self.formatted(args, false, span, &|_, v| v),
            "panic" => {
                if args.is_empty() {
                    let s = self.mk_str("explicit panic", span);
                    return Ok(self.mk_call("__panic", vec![s], span));
                }
                self.formatted(args, false, span, &panic_with)
            }
            "unreachable" | "todo" | "unimplemented" => {
                let msg = match name {
                    "unreachable" => "internal error: entered unreachable code",
                    "todo" => "not yet implemented",
                    _ => "not implemented",
                };
                let s = self.mk_str(msg, span);
                Ok(self.mk_call("__panic", vec![s], span))
            }
            "assert" => {
                let cond = args
                    .first()
                    .cloned()
                    .ok_or_else(|| err(span, "assert! needs a condition"))?;
                let fail = if args.len() > 1 {
                    self.formatted(&args[1..], false, span, &panic_with)?
                } else {
                    let s = self.mk_str("assertion failed", span);
                    self.mk_call("__panic", vec![s], span)
                };
                let not = self.mk(span, ExprKind::Unary(UnOp::Not, Box::new(cond)));
                let then = Block {
                    stmts: vec![Stmt::Expr(fail)],
                    tail: None,
                    span,
                };
                Ok(self.mk(span, ExprKind::If(Box::new(not), then, None)))
            }
            "assert_eq" | "assert_ne" => {
                if args.len() < 2 {
                    return Err(err(span, "assert_eq! needs two values"));
                }
                let l = self.mk_pat_bind("__left", false, span);
                let r = self.mk_pat_bind("__right", false, span);
                let s1 = Stmt::Let(l, None, Some(args[0].clone()));
                let s2 = Stmt::Let(r, None, Some(args[1].clone()));
                let lv = self.mk_path("__left", span);
                let rv = self.mk_path("__right", span);
                let op = if name == "assert_eq" {
                    BinOp::Ne
                } else {
                    BinOp::Eq
                };
                let cond = self.mk(span, ExprKind::Binary(op, Box::new(lv), Box::new(rv)));
                let msg = if name == "assert_eq" {
                    "assertion `left == right` failed\n  left: {}\n right: {}"
                } else {
                    "assertion `left != right` failed\n  left: {}\n right: {}"
                };
                let m = self.mk_str(msg, span);
                let a = self.mk_path("__left", span);
                let b = self.mk_path("__right", span);
                let fail = self.formatted(&[m, a, b], false, span, &panic_with)?;
                let then = Block {
                    stmts: vec![Stmt::Expr(fail)],
                    tail: None,
                    span,
                };
                let iff = self.mk(span, ExprKind::If(Box::new(cond), then, None));
                Ok(self.block_expr(vec![s1, s2, Stmt::Expr(iff)], None, span))
            }
            "vec" => {
                let var = "__vec";
                let p = Path {
                    segs: vec![
                        PathSeg {
                            name: "Vec".to_string(),
                            generics: Vec::new(),
                        },
                        PathSeg {
                            name: "new".to_string(),
                            generics: Vec::new(),
                        },
                    ],
                    span,
                };
                let f = self.mk(span, ExprKind::Path(p));
                let call = self.mk(span, ExprKind::Call(Box::new(f), Vec::new()));
                let pat = self.mk_pat_bind(var, true, span);
                let mut stmts = vec![Stmt::Let(pat, None, Some(call))];
                for a in args {
                    let v = self.mk_path(var, span);
                    stmts.push(Stmt::Expr(self.mk_method(v, "push", vec![a.clone()])));
                }
                let tail = self.mk_path(var, span);
                Ok(self.block_expr(stmts, Some(tail), span))
            }
            "vec_repeat" => {
                // Elements with a `clone` method (Vec, String, ...) are
                // cloned for each slot, like Rust's `vec![x; n]`.
                let et = self.check_expr(&args[0], None)?;
                let et = self.resolve(&et);
                if self.lookup_method(&et, "clone").is_none() {
                    return Ok(self.mk_call("__vec_from_elem", args.to_vec(), span));
                }
                let pe = self.mk_pat_bind("__elem", false, span);
                let pv = self.mk_pat_bind("__vec", true, span);
                let pi = self.mk_pat_bind("__i", true, span);
                let pn = self.mk_pat_bind("__n", false, span);
                let s_e = Stmt::Let(pe, None, Some(args[0].clone()));
                let s_n = Stmt::Let(
                    pn,
                    Some(TypeExpr::Path(path1("usize", span))),
                    Some(args[1].clone()),
                );
                let wc = Path {
                    segs: vec![
                        PathSeg {
                            name: "Vec".to_string(),
                            generics: Vec::new(),
                        },
                        PathSeg {
                            name: "with_capacity".to_string(),
                            generics: Vec::new(),
                        },
                    ],
                    span,
                };
                let wcf = self.mk(span, ExprKind::Path(wc));
                let nref = self.mk_path("__n", span);
                let newv = self.mk(span, ExprKind::Call(Box::new(wcf), vec![nref]));
                let s_v = Stmt::Let(pv, None, Some(newv));
                let zero = self.mk(span, ExprKind::Int(0, None));
                let s_i = Stmt::Let(pi, Some(TypeExpr::Path(path1("usize", span))), Some(zero));
                let iv = self.mk_path("__i", span);
                let nv = self.mk_path("__n", span);
                let cond = self.mk(
                    span,
                    ExprKind::Binary(BinOp::Lt, Box::new(iv), Box::new(nv)),
                );
                let ev = self.mk_path("__elem", span);
                let cl = self.mk_method(ev, "clone", vec![]);
                let vv = self.mk_path("__vec", span);
                let push = self.mk_method(vv, "push", vec![cl]);
                let iv2 = self.mk_path("__i", span);
                let one = self.mk(span, ExprKind::Int(1, None));
                let inc = self.mk(
                    span,
                    ExprKind::AssignOp(BinOp::Add, Box::new(iv2), Box::new(one)),
                );
                let body = Block {
                    stmts: vec![Stmt::Expr(push), Stmt::Expr(inc)],
                    tail: None,
                    span,
                };
                let wl = self.mk(span, ExprKind::While(None, Box::new(cond), body));
                let tail = self.mk_path("__vec", span);
                Ok(self.block_expr(vec![s_e, s_n, s_v, s_i, Stmt::Expr(wl)], Some(tail), span))
            }
            _ => Err(err(span, &format!("unsupported macro `{name}!`"))),
        }
    }
}

fn contains_break(b: &Block) -> bool {
    fn e(x: &Expr, depth: u32) -> bool {
        match &x.kind {
            ExprKind::Break(None, _) => depth == 0,
            ExprKind::Break(Some(_), _) => true,
            ExprKind::Loop(_, b)
            | ExprKind::While(_, _, b)
            | ExprKind::WhileLet(_, _, _, b)
            | ExprKind::For(_, _, _, b) => blk(b, depth + 1),
            ExprKind::Block(b) => blk(b, depth),
            ExprKind::If(c, t, els) => {
                e(c, depth) || blk(t, depth) || els.as_ref().is_some_and(|x| e(x, depth))
            }
            ExprKind::IfLet(_, s, t, els) => {
                e(s, depth) || blk(t, depth) || els.as_ref().is_some_and(|x| e(x, depth))
            }
            ExprKind::Match(s, arms) => e(s, depth) || arms.iter().any(|a| e(&a.body, depth)),
            _ => false,
        }
    }
    fn blk(b: &Block, depth: u32) -> bool {
        b.stmts.iter().any(|s| match s {
            Stmt::Expr(x) => e(x, depth),
            Stmt::Let(_, _, Some(x)) => e(x, depth),
            _ => false,
        }) || b.tail.as_ref().is_some_and(|x| e(x, depth))
    }
    blk(b, 0)
}

fn item_name(it: &Item) -> &'static str {
    match it {
        Item::Fn(_) => "fn",
        Item::Struct(_) => "struct",
        Item::Enum(_) => "enum",
        Item::Impl(_) => "impl",
        _ => "item",
    }
}
