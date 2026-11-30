//! Program-wide tables: items, modules, name resolution, types and layout.

use crate::ast::*;
use crate::{err, Result, Span};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

pub type ModId = u32;
pub type FnId = u32;
pub type AdtId = u32;
pub type ImplId = u32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum IntTy {
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    Isize,
    Usize,
}

impl IntTy {
    pub fn signed(self) -> bool {
        matches!(self, IntTy::I8 | IntTy::I16 | IntTy::I32 | IntTy::Isize)
    }
    pub fn bytes(self) -> u32 {
        match self {
            IntTy::I8 | IntTy::U8 => 1,
            IntTy::I16 | IntTy::U16 => 2,
            _ => 4,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            IntTy::I8 => "i8",
            IntTy::U8 => "u8",
            IntTy::I16 => "i16",
            IntTy::U16 => "u16",
            IntTy::I32 => "i32",
            IntTy::U32 => "u32",
            IntTy::Isize => "isize",
            IntTy::Usize => "usize",
        }
    }
    pub fn from_name(s: &str) -> Option<IntTy> {
        Some(match s {
            "i8" => IntTy::I8,
            "u8" => IntTy::U8,
            "i16" => IntTy::I16,
            "u16" => IntTy::U16,
            "i32" => IntTy::I32,
            "u32" => IntTy::U32,
            "isize" => IntTy::Isize,
            "usize" => IntTy::Usize,
            _ => return None,
        })
    }
    pub fn min_max(self) -> (i64, i64) {
        match self {
            IntTy::I8 => (-128, 127),
            IntTy::U8 => (0, 255),
            IntTy::I16 => (-32768, 32767),
            IntTy::U16 => (0, 65535),
            IntTy::I32 | IntTy::Isize => (i32::MIN as i64, i32::MAX as i64),
            IntTy::U32 | IntTy::Usize => (0, u32::MAX as i64),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Ty {
    Int(IntTy),
    Bool,
    Char,
    #[default]
    Unit,
    Never,
    Str,
    Ref(Box<Ty>, bool),
    Ptr(Box<Ty>, bool),
    Array(Box<Ty>, u32),
    Slice(Box<Ty>),
    Tuple(Vec<Ty>),
    Adt(AdtId, Vec<Ty>),
    Var(u32),
}

impl Ty {
    pub fn usize() -> Ty {
        Ty::Int(IntTy::Usize)
    }
    pub fn str_ref() -> Ty {
        Ty::Ref(Box::new(Ty::Str), false)
    }
    pub fn is_unsized(&self) -> bool {
        matches!(self, Ty::Str | Ty::Slice(_))
    }
    pub fn subst_vars(&self, f: &dyn Fn(u32) -> Option<Ty>) -> Ty {
        match self {
            Ty::Var(v) => match f(*v) {
                Some(t) => t.subst_vars(f),
                None => self.clone(),
            },
            Ty::Ref(t, m) => Ty::Ref(Box::new(t.subst_vars(f)), *m),
            Ty::Ptr(t, m) => Ty::Ptr(Box::new(t.subst_vars(f)), *m),
            Ty::Array(t, n) => Ty::Array(Box::new(t.subst_vars(f)), *n),
            Ty::Slice(t) => Ty::Slice(Box::new(t.subst_vars(f))),
            Ty::Tuple(v) => Ty::Tuple(v.iter().map(|t| t.subst_vars(f)).collect()),
            Ty::Adt(a, v) => Ty::Adt(*a, v.iter().map(|t| t.subst_vars(f)).collect()),
            _ => self.clone(),
        }
    }
    pub fn has_vars(&self) -> bool {
        match self {
            Ty::Var(_) => true,
            Ty::Ref(t, _) | Ty::Ptr(t, _) | Ty::Array(t, _) | Ty::Slice(t) => t.has_vars(),
            Ty::Tuple(v) | Ty::Adt(_, v) => v.iter().any(|t| t.has_vars()),
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Def {
    Fn(FnId),
    Adt(AdtId),
    Variant(AdtId, u32),
    Const(u32),
    Static(u32),
    Mod(ModId),
    Trait,
    Prim(PrimTy),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrimTy {
    Int(IntTy),
    Bool,
    Char,
    Str,
}

pub struct Module {
    pub parent: Option<ModId>,
    pub names: BTreeMap<String, Def>,
}

pub struct FnItem {
    pub def: FnDef,
    pub module: ModId,
    pub impl_id: Option<ImplId>,
}

pub enum AdtKind {
    Struct(Fields),
    Enum(Vec<Variant>),
}

pub struct AdtItem {
    pub name: String,
    pub generics: Vec<String>,
    pub kind: AdtKind,
    pub module: ModId,
}

impl AdtItem {
    pub fn is_enum(&self) -> bool {
        matches!(self.kind, AdtKind::Enum(_))
    }
    pub fn variants(&self) -> &[Variant] {
        match &self.kind {
            AdtKind::Enum(v) => v,
            AdtKind::Struct(_) => &[],
        }
    }
    pub fn variant_index(&self, name: &str) -> Option<u32> {
        self.variants()
            .iter()
            .position(|v| v.name == name)
            .map(|i| i as u32)
    }
}

pub struct ImplItem {
    pub generics: Vec<String>,
    pub self_ty: TypeExpr,
    pub module: ModId,
    pub fns: Vec<FnId>,
    pub consts: Vec<(String, TypeExpr, Expr)>,
}

pub struct ConstItem {
    pub name: String,
    pub ty: TypeExpr,
    pub value: Expr,
    pub module: ModId,
}

pub struct StaticItem {
    pub name: String,
    pub ty: TypeExpr,
    pub value: Expr,
    pub module: ModId,
}

pub struct Program {
    pub mods: Vec<Module>,
    pub fns: Vec<FnItem>,
    pub adts: Vec<AdtItem>,
    pub impls: Vec<ImplItem>,
    pub consts: Vec<ConstItem>,
    pub statics: Vec<StaticItem>,
    pub root: ModId,
    pub std: ModId,
    /// Well-known prelude types.
    pub box_id: AdtId,
    pub vec_id: AdtId,
    pub string_id: AdtId,
    pub option_id: AdtId,
    pub result_id: AdtId,
}

pub enum Resolved {
    Def(Def),
    /// `Type::name` (associated function, constant, or variant of a type
    /// given by a TypeExpr).
    Assoc(TypeExpr, String),
}

fn prim(name: &str) -> Option<PrimTy> {
    if let Some(i) = IntTy::from_name(name) {
        return Some(PrimTy::Int(i));
    }
    Some(match name {
        "bool" => PrimTy::Bool,
        "char" => PrimTy::Char,
        "str" => PrimTy::Str,
        _ => return None,
    })
}

/// File loader callback: (directory-relative module path, e.g. "a/b")
/// -> source text.
pub type Loader<'a> = &'a mut dyn FnMut(&str) -> Option<String>;

impl Program {
    /// Builds the program from the prelude and the main file's items.
    pub fn build(
        prelude: Vec<Item>,
        main: Vec<Item>,
        loader: Loader,
        next_id: &mut NodeId,
    ) -> Result<Program> {
        let mut p = Program {
            mods: Vec::new(),
            fns: Vec::new(),
            adts: Vec::new(),
            impls: Vec::new(),
            consts: Vec::new(),
            statics: Vec::new(),
            root: 0,
            std: 0,
            box_id: 0,
            vec_id: 0,
            string_id: 0,
            option_id: 0,
            result_id: 0,
        };
        let mut uses = Vec::new();
        p.std = p.add_module(None);
        p.collect(p.std, prelude, &mut uses, "", loader, next_id)?;
        p.root = p.add_module(None);
        p.collect(p.root, main, &mut uses, "", loader, next_id)?;
        p.resolve_uses(uses)?;
        let find = |p: &Program, n: &str| -> Result<AdtId> {
            match p.mods[p.std as usize].names.get(n) {
                Some(Def::Adt(a)) => Ok(*a),
                _ => Err(err(Span::default(), &format!("prelude is missing `{n}`"))),
            }
        };
        p.box_id = find(&p, "Box")?;
        p.vec_id = find(&p, "Vec")?;
        p.string_id = find(&p, "String")?;
        p.option_id = find(&p, "Option")?;
        p.result_id = find(&p, "Result")?;
        Ok(p)
    }

    fn add_module(&mut self, parent: Option<ModId>) -> ModId {
        self.mods.push(Module {
            parent,
            names: BTreeMap::new(),
        });
        (self.mods.len() - 1) as ModId
    }

    fn define(&mut self, m: ModId, name: &str, d: Def) {
        self.mods[m as usize].names.insert(name.to_string(), d);
    }

    fn collect(
        &mut self,
        m: ModId,
        items: Vec<Item>,
        uses: &mut Vec<(ModId, Vec<String>, Option<String>)>,
        dir: &str,
        loader: Loader,
        next_id: &mut NodeId,
    ) -> Result<()> {
        for it in items {
            match it {
                Item::Fn(f) => {
                    let id = self.fns.len() as FnId;
                    let name = f.name.clone();
                    self.fns.push(FnItem {
                        def: f,
                        module: m,
                        impl_id: None,
                    });
                    self.define(m, &name, Def::Fn(id));
                }
                Item::Struct(s) => {
                    let id = self.adts.len() as AdtId;
                    let name = s.name.clone();
                    self.adts.push(AdtItem {
                        name: s.name,
                        generics: s.generics,
                        kind: AdtKind::Struct(s.fields),
                        module: m,
                    });
                    self.define(m, &name, Def::Adt(id));
                }
                Item::Enum(e) => {
                    let id = self.adts.len() as AdtId;
                    let name = e.name.clone();
                    self.adts.push(AdtItem {
                        name: e.name,
                        generics: e.generics,
                        kind: AdtKind::Enum(e.variants),
                        module: m,
                    });
                    self.define(m, &name, Def::Adt(id));
                }
                Item::Impl(i) => {
                    let iid = self.impls.len() as ImplId;
                    let mut fns = Vec::new();
                    for f in i.fns {
                        let id = self.fns.len() as FnId;
                        self.fns.push(FnItem {
                            def: f,
                            module: m,
                            impl_id: Some(iid),
                        });
                        fns.push(id);
                    }
                    self.impls.push(ImplItem {
                        generics: i.generics,
                        self_ty: i.self_ty,
                        module: m,
                        fns,
                        consts: i.consts,
                    });
                }
                Item::Trait(name) => self.define(m, &name, Def::Trait),
                Item::Const(name, ty, value) => {
                    let id = self.consts.len() as u32;
                    self.consts.push(ConstItem {
                        name: name.clone(),
                        ty,
                        value,
                        module: m,
                    });
                    self.define(m, &name, Def::Const(id));
                }
                Item::Static(name, _mutable, ty, value) => {
                    let id = self.statics.len() as u32;
                    self.statics.push(StaticItem {
                        name: name.clone(),
                        ty,
                        value,
                        module: m,
                    });
                    self.define(m, &name, Def::Static(id));
                }
                Item::Mod(name, items) if name.is_empty() => {
                    // flattened `use` group
                    self.collect(m, items, uses, dir, loader, next_id)?;
                }
                Item::Mod(name, items) => {
                    let sub = self.add_module(Some(m));
                    self.define(m, &name, Def::Mod(sub));
                    let subdir = format!("{dir}{name}/");
                    self.collect(sub, items, uses, &subdir, loader, next_id)?;
                }
                Item::ModFile(name, span) => {
                    let rel = format!("{dir}{name}");
                    let src = loader(&rel)
                        .ok_or_else(|| err(span, &format!("cannot find module file `{rel}.rs`")))?;
                    let file = crate::add_file(&rel);
                    let toks = crate::lexer::lex(&src, file)?;
                    let items = crate::parser::Parser::new(&toks, next_id).file()?;
                    let sub = self.add_module(Some(m));
                    self.define(m, &name, Def::Mod(sub));
                    let subdir = format!("{dir}{name}/");
                    self.collect(sub, items, uses, &subdir, loader, next_id)?;
                }
                Item::Use(path, alias) => uses.push((m, path, Some(alias))),
                Item::UseGlob(path) => uses.push((m, path, None)),
            }
        }
        Ok(())
    }

    fn resolve_uses(&mut self, mut uses: Vec<(ModId, Vec<String>, Option<String>)>) -> Result<()> {
        // Iterate until no progress (uses may refer to other uses).
        loop {
            let mut progress = false;
            let mut rest = Vec::new();
            for (m, path, alias) in uses {
                let segs: Vec<PathSeg> = path
                    .iter()
                    .map(|s| PathSeg {
                        name: s.clone(),
                        generics: Vec::new(),
                    })
                    .collect();
                let p = Path {
                    segs,
                    span: Span::default(),
                };
                let r = if p.segs.is_empty() {
                    None
                } else {
                    self.resolve_path(m, &p).ok()
                };
                match (r, &alias) {
                    (Some(Resolved::Def(d)), Some(a)) => {
                        self.define(m, a, d);
                        progress = true;
                    }
                    (Some(Resolved::Def(Def::Mod(src))), None) => {
                        let names: Vec<(String, Def)> = self.mods[src as usize]
                            .names
                            .iter()
                            .map(|(k, v)| (k.clone(), *v))
                            .collect();
                        for (k, v) in names {
                            self.mods[m as usize].names.entry(k).or_insert(v);
                        }
                        progress = true;
                    }
                    (Some(Resolved::Def(Def::Adt(a))), None) => {
                        let names: Vec<String> = self.adts[a as usize]
                            .variants()
                            .iter()
                            .map(|v| v.name.clone())
                            .collect();
                        for (i, n) in names.iter().enumerate() {
                            self.mods[m as usize]
                                .names
                                .entry(n.clone())
                                .or_insert(Def::Variant(a, i as u32));
                        }
                        progress = true;
                    }
                    _ => rest.push((m, path, alias)),
                }
            }
            if rest.is_empty() {
                return Ok(());
            }
            if !progress {
                // Unresolvable `use std::...` items are ignored (the
                // prelude provides what is supported).
                for (_, path, _) in &rest {
                    let first = path.first().map(|s| s.as_str());
                    if !matches!(first, Some("std" | "core" | "alloc")) {
                        return Err(err(
                            Span::default(),
                            &format!("unresolved import `{}`", path.join("::")),
                        ));
                    }
                }
                return Ok(());
            }
            uses = rest;
        }
    }

    fn lookup(&self, m: ModId, name: &str) -> Option<Def> {
        if let Some(d) = self.mods[m as usize].names.get(name) {
            return Some(*d);
        }
        // Items of enclosing modules are visible in nested bodies (a
        // convenience: Rust would require `use super::*`).
        let mut cur = self.mods[m as usize].parent;
        while let Some(p) = cur {
            if let Some(d) = self.mods[p as usize].names.get(name) {
                return Some(*d);
            }
            cur = self.mods[p as usize].parent;
        }
        if let Some(d) = self.mods[self.std as usize].names.get(name) {
            return Some(*d);
        }
        prim(name).map(Def::Prim)
    }

    /// Resolves a path in module `m`.
    pub fn resolve_path(&self, m: ModId, path: &Path) -> Result<Resolved> {
        let segs = &path.segs;
        let mut i = 0;
        let mut cur: Option<Def> = None;
        let first = segs[0].name.as_str();
        match first {
            "crate" => {
                cur = Some(Def::Mod(self.root));
                i = 1;
            }
            "self" if segs.len() > 1 => {
                cur = Some(Def::Mod(m));
                i = 1;
            }
            "super" => {
                let mut mm = m;
                while i < segs.len() && segs[i].name == "super" {
                    mm = self.mods[mm as usize]
                        .parent
                        .ok_or_else(|| err(path.span, "`super` at the crate root"))?;
                    i += 1;
                }
                cur = Some(Def::Mod(mm));
            }
            "std" | "core" | "alloc" => {
                // Skip std module segments down to the item.
                i = 1;
                while i + 1 < segs.len()
                    && !matches!(
                        self.mods[self.std as usize].names.get(&segs[i].name),
                        Some(Def::Adt(_)) | Some(Def::Mod(_))
                    )
                {
                    i += 1;
                }
                cur = Some(Def::Mod(self.std));
            }
            _ => {}
        }
        if cur.is_none() {
            let d = self
                .lookup(m, first)
                .ok_or_else(|| err(path.span, &format!("cannot find `{first}` in this scope")))?;
            cur = Some(d);
            i = 1;
        }
        let mut cur = cur.unwrap();
        while i < segs.len() {
            let name = &segs[i].name;
            match cur {
                Def::Mod(mm) => {
                    cur = match self.mods[mm as usize].names.get(name.as_str()) {
                        Some(d) => *d,
                        None if mm == self.std => self.lookup(mm, name).ok_or_else(|| {
                            err(path.span, &format!("cannot find `{name}` in std"))
                        })?,
                        None => {
                            return Err(err(path.span, &format!("cannot find `{name}` in module")))
                        }
                    };
                }
                Def::Adt(a) => {
                    if let Some(v) = self.adts[a as usize].variant_index(name) {
                        if i + 1 == segs.len() {
                            return Ok(Resolved::Def(Def::Variant(a, v)));
                        }
                    }
                    let ty_path = Path {
                        segs: segs[..i].to_vec(),
                        span: path.span,
                    };
                    if i + 1 != segs.len() {
                        return Err(err(path.span, "unsupported path"));
                    }
                    return Ok(Resolved::Assoc(TypeExpr::Path(ty_path), name.clone()));
                }
                Def::Prim(_) => {
                    let ty_path = Path {
                        segs: segs[..i].to_vec(),
                        span: path.span,
                    };
                    return Ok(Resolved::Assoc(TypeExpr::Path(ty_path), name.clone()));
                }
                _ => return Err(err(path.span, "unexpected path segment")),
            }
            i += 1;
        }
        Ok(Resolved::Def(cur))
    }

    // ---- layout ----

    /// (size, align) of a concrete type.
    pub fn layout(&self, ty: &Ty) -> (u32, u32) {
        match ty {
            Ty::Int(i) => (i.bytes(), i.bytes()),
            Ty::Bool => (1, 1),
            Ty::Char => (4, 4),
            Ty::Unit | Ty::Never => (0, 1),
            Ty::Str | Ty::Slice(_) => (0, 1),
            Ty::Ref(t, _) | Ty::Ptr(t, _) => {
                if t.is_unsized() {
                    (8, 4)
                } else {
                    (4, 4)
                }
            }
            Ty::Array(t, n) => {
                let (s, a) = self.layout(t);
                (s * n, a)
            }
            Ty::Tuple(v) => {
                let (_, s, a) = self.fields_layout(v);
                (s, a)
            }
            Ty::Adt(id, args) => {
                let adt = &self.adts[*id as usize];
                match &adt.kind {
                    AdtKind::Struct(_) => {
                        let tys = self.struct_field_tys(*id, args);
                        let (_, s, a) = self.fields_layout(&tys);
                        (s, a)
                    }
                    AdtKind::Enum(vs) => {
                        let mut payload = 0;
                        let mut align = 4;
                        for v in 0..vs.len() {
                            let tys = self.variant_field_tys(*id, v as u32, args);
                            let (_, s, a) = self.fields_layout(&tys);
                            payload = payload.max(s);
                            align = align.max(a);
                        }
                        let off = 4u32.next_multiple_of(align);
                        ((off + payload).next_multiple_of(align), align)
                    }
                }
            }
            Ty::Var(_) => (4, 4),
        }
    }

    /// Field offsets, total size and alignment of a C-like record.
    pub fn fields_layout(&self, tys: &[Ty]) -> (Vec<u32>, u32, u32) {
        let mut off: u32 = 0;
        let mut align: u32 = 1;
        let mut offs = Vec::new();
        for t in tys {
            let (s, a) = self.layout(t);
            off = off.next_multiple_of(a);
            offs.push(off);
            off += s;
            align = align.max(a);
        }
        (offs, off.next_multiple_of(align), align)
    }

    /// Offset of an enum's payload.
    pub fn enum_payload_offset(&self, ty: &Ty) -> u32 {
        let (_, a) = self.layout(ty);
        4u32.next_multiple_of(a)
    }

    pub fn struct_fields(&self, id: AdtId) -> Vec<(String, TypeExpr)> {
        match &self.adts[id as usize].kind {
            AdtKind::Struct(f) => fields_list(f),
            _ => Vec::new(),
        }
    }

    pub fn struct_field_tys(&self, id: AdtId, args: &[Ty]) -> Vec<Ty> {
        let adt = &self.adts[id as usize];
        let env = generic_env(&adt.generics, args);
        self.struct_fields(id)
            .iter()
            .map(|(_, t)| self.lower_type_infallible(adt.module, t, &env))
            .collect()
    }

    pub fn variant_fields(&self, id: AdtId, v: u32) -> Vec<(String, TypeExpr)> {
        fields_list(&self.adts[id as usize].variants()[v as usize].fields)
    }

    pub fn variant_field_tys(&self, id: AdtId, v: u32, args: &[Ty]) -> Vec<Ty> {
        let adt = &self.adts[id as usize];
        let env = generic_env(&adt.generics, args);
        self.variant_fields(id, v)
            .iter()
            .map(|(_, t)| self.lower_type_infallible(adt.module, t, &env))
            .collect()
    }

    /// Discriminant value of a variant.
    pub fn discriminant(&self, id: AdtId, v: u32) -> u32 {
        let mut d: i64 = -1;
        for (i, var) in self.adts[id as usize].variants().iter().enumerate() {
            d = match &var.discriminant {
                Some(e) => crate::check::const_int(e).unwrap_or(d + 1),
                None => d + 1,
            };
            if i as u32 == v {
                break;
            }
        }
        d as u32
    }

    fn lower_type_infallible(&self, m: ModId, t: &TypeExpr, env: &BTreeMap<String, Ty>) -> Ty {
        self.lower_type(m, t, env).unwrap_or(Ty::Unit)
    }

    /// Converts a type expression to a type (generic names from `env`).
    pub fn lower_type(&self, m: ModId, t: &TypeExpr, env: &BTreeMap<String, Ty>) -> Result<Ty> {
        Ok(match t {
            TypeExpr::Ref(mutable, inner) => {
                Ty::Ref(Box::new(self.lower_type(m, inner, env)?), *mutable)
            }
            TypeExpr::Ptr(mutable, inner) => {
                Ty::Ptr(Box::new(self.lower_type(m, inner, env)?), *mutable)
            }
            TypeExpr::Slice(inner) => Ty::Slice(Box::new(self.lower_type(m, inner, env)?)),
            TypeExpr::Array(inner, n) => {
                let n = self.const_usize(m, n)?;
                Ty::Array(Box::new(self.lower_type(m, inner, env)?), n)
            }
            TypeExpr::Tuple(v) => {
                if v.is_empty() {
                    Ty::Unit
                } else {
                    Ty::Tuple(
                        v.iter()
                            .map(|t| self.lower_type(m, t, env))
                            .collect::<Result<_>>()?,
                    )
                }
            }
            TypeExpr::Never => Ty::Never,
            TypeExpr::Infer => return Err(err(Span::default(), "`_` is not allowed here")),
            TypeExpr::Path(p) => {
                if p.segs.len() == 1 {
                    if let Some(t) = env.get(&p.segs[0].name) {
                        return Ok(t.clone());
                    }
                }
                match self.resolve_path(m, p)? {
                    Resolved::Def(Def::Prim(pt)) => match pt {
                        PrimTy::Int(i) => Ty::Int(i),
                        PrimTy::Bool => Ty::Bool,
                        PrimTy::Char => Ty::Char,
                        PrimTy::Str => Ty::Str,
                    },
                    Resolved::Def(Def::Adt(a)) => {
                        let adt = &self.adts[a as usize];
                        let given = &p.segs.last().unwrap().generics;
                        if given.len() != adt.generics.len() {
                            return Err(err(
                                p.span,
                                &format!(
                                    "`{}` needs {} type argument(s)",
                                    adt.name,
                                    adt.generics.len()
                                ),
                            ));
                        }
                        let args = given
                            .iter()
                            .map(|t| self.lower_type(m, t, env))
                            .collect::<Result<_>>()?;
                        Ty::Adt(a, args)
                    }
                    _ => return Err(err(p.span, &format!("`{}` is not a type", p.last()))),
                }
            }
        })
    }

    /// Evaluates a constant `usize` expression (array lengths).
    pub fn const_usize(&self, m: ModId, e: &Expr) -> Result<u32> {
        if let Some(v) = crate::check::const_int(e) {
            return Ok(v as u32);
        }
        if let ExprKind::Path(p) = &e.kind {
            if let Ok(Resolved::Def(Def::Const(c))) = self.resolve_path(m, p) {
                let c = &self.consts[c as usize];
                return self.const_usize(c.module, &c.value);
            }
        }
        Err(err(e.span, "array length must be a constant"))
    }

    /// Display name of a type (for messages).
    pub fn ty_name(&self, t: &Ty) -> String {
        match t {
            Ty::Int(i) => i.name().to_string(),
            Ty::Bool => "bool".into(),
            Ty::Char => "char".into(),
            Ty::Unit => "()".into(),
            Ty::Never => "!".into(),
            Ty::Str => "str".into(),
            Ty::Ref(t, m) => format!("&{}{}", if *m { "mut " } else { "" }, self.ty_name(t)),
            Ty::Ptr(t, m) => format!("*{} {}", if *m { "mut" } else { "const" }, self.ty_name(t)),
            Ty::Array(t, n) => format!("[{}; {n}]", self.ty_name(t)),
            Ty::Slice(t) => format!("[{}]", self.ty_name(t)),
            Ty::Tuple(v) => format!(
                "({})",
                v.iter()
                    .map(|t| self.ty_name(t))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Ty::Adt(a, args) => {
                let n = &self.adts[*a as usize].name;
                if args.is_empty() {
                    n.clone()
                } else {
                    format!(
                        "{n}<{}>",
                        args.iter()
                            .map(|t| self.ty_name(t))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                }
            }
            Ty::Var(_) => "_".into(),
        }
    }
}

pub fn fields_list(f: &Fields) -> Vec<(String, TypeExpr)> {
    match f {
        Fields::Named(v) => v.clone(),
        Fields::Tuple(v) => v
            .iter()
            .enumerate()
            .map(|(i, t)| (i.to_string(), t.clone()))
            .collect(),
        Fields::Unit => Vec::new(),
    }
}

pub fn generic_env(names: &[String], args: &[Ty]) -> BTreeMap<String, Ty> {
    names.iter().cloned().zip(args.iter().cloned()).collect()
}

/// The `(tag, payload)` description of type heads used for method lookup.
pub fn same_head(a: &Ty, b: &Ty) -> bool {
    match (a, b) {
        (Ty::Adt(x, _), Ty::Adt(y, _)) => x == y,
        (Ty::Int(x), Ty::Int(y)) => x == y,
        (Ty::Ptr(_, x), Ty::Ptr(_, y)) => x == y,
        (Ty::Ref(_, _), Ty::Ref(_, _)) => true,
        (Ty::Slice(_), Ty::Slice(_)) | (Ty::Array(..), Ty::Array(..)) => true,
        (Ty::Bool, Ty::Bool) | (Ty::Char, Ty::Char) | (Ty::Str, Ty::Str) => true,
        _ => false,
    }
}

pub fn _unused() -> Vec<u8> {
    vec![]
}
